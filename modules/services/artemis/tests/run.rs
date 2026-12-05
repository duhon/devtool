//! Artemis runs and discovery driven through the module's wire: the Jolokia calls a command
//! takes, one after another, and the table they end in.

use prost::Message;
use serde_json::{Value, json};
use services_module_artemis::Artemis;
use services_sdk::Linked;
use services_sdk::wire::{self, answer, event, request};

type Cmds = Vec<(String, String, Value)>;

const RUN: &str = "console:artemis:1";

/// The module and how far its clock is past the start.
#[derive(Default)]
struct Module(Linked<Artemis>, std::cell::Cell<f64>);

fn check(text: &str) -> wire::Check {
    let mut sections: Vec<wire::Section> = vec![];
    for (line, row) in text.lines().enumerate() {
        match row.strip_prefix('#') {
            Some(name) => sections.push(wire::Section {
                name: name.into(),
                text: String::new(),
                line: line as u32,
            }),
            None => {
                let section = sections.last_mut().unwrap();
                section.text = format!("{}\n{row}", section.text).trim().into();
            }
        }
    }
    wire::Check {
        columns: Vec::new(),
        text: text.into(),
        sections,
        ..wire::Check::default()
    }
}

impl Module {
    fn send(&self, kind: event::Kind) -> Cmds {
        let bytes = wire::Request {
            kind: Some(request::Kind::Update(wire::UpdateRequest {
                event: Some(wire::Event {
                    kind: Some(kind),
                    now: 1_000.0 + self.1.get(),
                }),
                view: false,
            })),
        }
        .encode_to_vec();
        let answer = wire::Answer::decode(self.0.call(&bytes).as_slice()).unwrap();
        let Some(answer::Kind::Updated(updated)) = answer.kind else {
            panic!("an update: {answer:?}")
        };
        updated
            .cmds
            .into_iter()
            .map(|cmd| {
                let args = cmd.args();
                (cmd.tag, cmd.name, args)
            })
            .collect()
    }

    fn reply(&self, tag: &str, value: Value) -> Cmds {
        self.send(event::Kind::Reply(wire::Reply {
            tag: tag.into(),
            ok: Some(serde_json::to_vec(&value).unwrap()),
            error: None,
        }))
    }

    fn run(&self, text: &str) -> Cmds {
        self.start(text, false)
    }

    fn start(&self, text: &str, transform: bool) -> Cmds {
        self.send(event::Kind::Run(wire::RunEvent {
            tag: RUN.into(),
            check: Some(check(text)),
            transform,
        }))
    }

    /// Resolves the variables of the `resolve` command `cmds` holds with `vars`.
    fn resolve(&self, cmds: &Cmds, vars: &[(&str, &str)]) -> Cmds {
        let (tag, name, args) = &cmds[cmds.len() - 1];
        assert_eq!(name, "vars.resolve");
        assert_eq!(args["mode"], "json");
        let mut text = args["text"].as_str().unwrap().to_owned();
        for (name, value) in vars {
            text = text.replace(&format!("{{{{:{name}}}}}"), value);
        }
        self.reply(tag, json!(text))
    }
}

/// A Jolokia answer of the `http` driver.
fn answer(body: Value) -> Value {
    json!({"status":200,"statusText":"OK","httpVersion":"HTTP/1.1","headers":[],"url":"","body":body.to_string()})
}

fn names(cmds: &Cmds) -> Vec<(&str, &str)> {
    cmds.iter()
        .map(|(tag, name, _)| (tag.as_str(), name.as_str()))
        .collect()
}

const BROKER: &str = "org.apache.activemq.artemis:broker=\"b\"";

#[test]
fn queues_finds_the_broker_then_lists_and_shows_a_table() {
    let module = Module::default();
    let cmds = module.run("#target\nhttp://{{:host}}:8161\n#action\nQUEUES WHERE messages > 0 LIMIT 1\n#options\nColumns-Size: queue=3");
    let cmds = module.resolve(&cmds, &[("host", "broker")]);
    assert_eq!(cmds[0].1, "driver.call", "{cmds:?}");
    assert_eq!(names(&cmds), [("console:artemis:1:call:0", "driver.call")]);
    let request = &cmds[0].2["request"];
    assert_eq!(request["url"], "http://broker:8161/console/jolokia");
    assert_eq!(
        serde_json::from_str::<Value>(request["body"].as_str().unwrap()).unwrap()["type"],
        "search"
    );
    let cmds = module.reply(
        "console:artemis:1:call:0",
        answer(json!({"status":200,"value":[BROKER]})),
    );
    assert_eq!(names(&cmds), [("console:artemis:1:call:1", "driver.call")]);
    let listed = json!({"count":"2","data":[{"name":"orders","address":"orders","messageCount":"4","routingType":"ANYCAST"}]});
    let cmds = module.reply(
        "console:artemis:1:call:1",
        answer(json!({"status":200,"value":listed.to_string()})),
    );
    assert_eq!(names(&cmds), [(RUN, "status.set"), (RUN, "run.result")]);
    assert_eq!(cmds[0].2["text"], "1 row");
    let result = &cmds[1].2;
    assert_eq!(result["outcome"], "WARNING");
    let text = result["body"].as_str().unwrap();
    assert!(text.contains("| que |"), "{text}");
    assert!(text.contains("orders"), "{text}");
    assert_eq!(result["debug"]["calls"].as_array().unwrap().len(), 2);
    assert!(
        result["debug"]["warning"]
            .as_str()
            .unwrap()
            .starts_with("Showing 1 of 2 queues")
    );
}

#[test]
fn a_transform_gets_the_grid_and_its_rows_show_as_the_table() {
    let module = Module::default();
    let cmds = module.start("#target\nhttp://a:8161\n#action\nQUEUES", true);
    module.resolve(&cmds, &[]);
    module.reply(
        "console:artemis:1:call:0",
        answer(json!({"status":200,"value":[BROKER]})),
    );
    let listed = json!({"count":"2","data":[
        {"name":"one","address":"one","messageCount":"4","routingType":"ANYCAST"},
        {"name":"two","address":"two","messageCount":"0","routingType":"ANYCAST"}]});
    let cmds = module.reply(
        "console:artemis:1:call:1",
        answer(json!({"status":200,"value":listed.to_string()})),
    );
    assert_eq!(names(&cmds), [(RUN, "run.data")]);
    let grid = &cmds[0].2["data"];
    assert_eq!(grid["rows"].as_array().unwrap().len(), 2);
    assert!(
        grid["columns"]
            .as_array()
            .unwrap()
            .contains(&json!("queue")),
        "{grid}"
    );

    let cmds = module.reply("console:artemis:1:data", json!([{"queue": "one", "x": 4}]));
    assert_eq!(names(&cmds), [(RUN, "status.set"), (RUN, "run.result")]);
    assert_eq!(cmds[0].2["text"], "1 row");
    let text = cmds[1].2["body"].as_str().unwrap();
    assert!(
        text.contains("| queue | x |") && text.contains("| one   | 4 |"),
        "{text}"
    );
    assert!(!text.contains("two"), "{text}");

    let cmds = module.start("#target\nhttp://a:8161\n#action\nQUEUES", true);
    module.resolve(&cmds, &[]);
    module.reply(
        "console:artemis:1:call:0",
        answer(json!({"status":200,"value":[BROKER]})),
    );
    module.reply(
        "console:artemis:1:call:1",
        answer(json!({"status":200,"value":listed.to_string()})),
    );
    let cmds = module.reply("console:artemis:1:data", json!(2));
    assert_eq!(names(&cmds), [(RUN, "run.result")]);
    assert_eq!(cmds[0].2["body"], "2");
    assert_eq!(cmds[0].2["language"], "json");
}

#[test]
fn checks_fail_before_any_call() {
    for (source, error) in [
        (
            "#target\nBROWSE http://broker:8161/orders",
            "#target is only the broker URL now; move BROWSE to #action",
        ),
        (
            "#target\nhttp://broker:8161\n#action\nLIST",
            "#action starts with a command: QUEUES, ADDRESSES, CONSUMERS, BROWSE, RECEIVE, SEND, PUBLISH, PURGE, MOVE, RETRY, PAUSE, RESUME, JOLOKIA, SUBSCRIBE",
        ),
        (
            "#target\nhttp://broker:8161\n#action\nBROWSE /orders\n#payload\nx",
            "BROWSE takes no #payload",
        ),
        (
            "#target\nhttp://broker:8161\n#options\nCount: 5",
            "Option \"count\" is now LIMIT n in #action",
        ),
        (
            "#target\nhttp://broker:8161\n#options\nFormat: wide",
            "Format takes table or json, not \"wide\"",
        ),
    ] {
        let cmds = Module::default().run(source);
        assert_eq!(names(&cmds), [(RUN, "run.result")], "{source}");
        assert_eq!(cmds[0].2["error"], error);
    }
    let module = Module::default();
    let cmds = module.run(
        "#target\nhttp://broker:8161\n#action\nBROWSE /q\n#metadata\nMessage-Persistent: false",
    );
    let cmds = module.resolve(&cmds, &[]);
    assert_eq!(
        cmds[0].2["error"],
        "Message-Persistent applies to SEND or PUBLISH, not BROWSE"
    );
}

#[test]
fn a_failed_call_fails_the_run_and_cancel_forgets_it() {
    let module = Module::default();
    let cmds = module.run("#target\nhttp://broker:8161\n#action\nPURGE /orders");
    module.resolve(&cmds, &[]);
    let cmds = module.send(event::Kind::Reply(wire::Reply {
        tag: "console:artemis:1:call:0".into(),
        ok: None,
        error: Some(wire::Failure {
            message: "Connection refused".into(),
            ..wire::Failure::default()
        }),
    }));
    assert_eq!(names(&cmds), [(RUN, "run.result")]);
    assert_eq!(cmds[0].2["error"], "Connection refused");

    let cmds = module.run("#target\nhttp://broker:8161\n#action\nPURGE /orders");
    module.resolve(&cmds, &[]);
    assert!(module.send(event::Kind::Cancel(RUN.into())).is_empty());
    let late = module.reply(
        "console:artemis:1:call:0",
        answer(json!({"status":200,"value":[BROKER]})),
    );
    assert!(late.is_empty());
}

#[test]
fn discovery_feeds_action_completion() {
    let module = Module::default();
    let source = "#target\nhttp://broker:8161\n#action\nBROWSE ";
    let cmds = module.send(event::Kind::Hints(wire::CompleteRequest {
        check: Some(check(source)),
        pos: source.len() as u32,
    }));
    assert_eq!(cmds[0].1, "status.set");
    let cmds = module.resolve(&cmds, &[]);
    assert_eq!(names(&cmds), [("discover:1:call:0", "driver.call")]);
    let cmds = module.reply(
        "discover:1:call:0",
        answer(json!({"status":200,"value":[BROKER]})),
    );
    let lists = [
        json!({"data":[{"name":"orders"},{"name":"$sys.x"},{"name":"tmp","temporary":"true"}]}),
        json!({"data":[{"name":"events"}]}),
    ];
    let bulk: Vec<Value> = lists
        .iter()
        .map(|list| json!({"status":200,"value":list.to_string()}))
        .collect();
    let cmds = module.reply(&cmds[0].0, answer(json!(bulk)));
    assert_eq!(cmds[0].1, "status.set");
    assert_eq!(cmds[0].2["text"], "Discovery · OK");
    let again = module.send(event::Kind::Hints(wire::CompleteRequest {
        check: Some(check(source)),
        pos: source.len() as u32,
    }));
    assert!(again.is_empty());
    module.1.set(600_000.0);
    let stale = module.send(event::Kind::Hints(wire::CompleteRequest {
        check: Some(check(source)),
        pos: source.len() as u32,
    }));
    assert_eq!(stale[0].1, "status.set", "{stale:?}");
    let cmds = module.resolve(&stale, &[]);
    assert_eq!(names(&cmds), [("discover:2:call:0", "driver.call")]);
    let failed = module.send(event::Kind::Reply(wire::Reply {
        tag: "discover:2:call:0".into(),
        ok: None,
        error: Some(services_sdk::Failure::new("down")),
    }));
    assert!(failed[0].2["text"].as_str().unwrap().contains("ERROR"));
    let bytes = wire::Request {
        kind: Some(request::Kind::Complete(wire::CompleteRequest {
            check: Some(check(source)),
            pos: source.len() as u32,
        })),
    }
    .encode_to_vec();
    let answer = wire::Answer::decode(module.0.call(&bytes).as_slice()).unwrap();
    let Some(answer::Kind::Completions(completions)) = answer.kind else {
        panic!("completions: {answer:?}")
    };
    assert!(
        completions
            .items
            .iter()
            .any(|item| item.label.contains("orders")),
        "{completions:?}"
    );
}

/// A chunk of the tcp session with `frames` as the broker sends them.
fn chunk(frames: &str) -> Value {
    use base64::Engine;
    json!({"chunkBase64": base64::engine::general_purpose::STANDARD.encode(frames)})
}

/// The frame a `driver.write` sends.
fn written(cmd: &(String, String, Value)) -> String {
    use base64::Engine;
    assert_eq!(cmd.1, "driver.write", "{cmd:?}");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cmd.2["dataBase64"].as_str().unwrap())
        .unwrap();
    String::from_utf8(bytes).unwrap()
}

const TCP: &str = "console:artemis:1:tcp";

/// Runs `text` against a `stomp://` target and logs in.
fn stomp(module: &Module, text: &str) -> Cmds {
    let cmds = module.run(text);
    let cmds = module.resolve(&cmds, &[("host", "broker")]);
    assert_eq!(
        names(&cmds),
        [
            (TCP, "driver.stream"),
            ("console:artemis:1:wait:1", "timer.after")
        ]
    );
    let request = &cmds[0].2["request"];
    assert_eq!(
        (&request["host"], &request["port"], &request["session"]),
        (&json!("broker"), &json!(61613), &json!(true))
    );
    let cmds = module.reply(TCP, json!({"connected": {"remote": null}}));
    assert_eq!(
        written(&cmds[0]),
        "CONNECT\naccept-version:1.2\nhost:broker\nheart-beat:0,0\nlogin:user\npasscode:secret\n\n\0"
    );
    module.reply(TCP, chunk("CONNECTED\nversion:1.2\n\n\0"))
}

#[test]
fn stomp_send_waits_for_the_receipt() {
    let module = Module::default();
    let cmds = stomp(
        &module,
        "#target\nstomp://user:secret@{{:host}}\n#action\nSEND /orders SET tenant = 't:1'\n#payload\nhello",
    );
    assert_eq!(
        written(&cmds[0]),
        "SEND\ndestination:orders\ndestination-type:ANYCAST\npersistent:true\ntenant:t\\c1\nreceipt:sent\n\nhello\0"
    );
    assert_eq!(cmds[1].1, "timer.after");
    let cmds = module.reply(TCP, chunk("RECEIPT\nreceipt-id:sent\n\n\0"));
    assert_eq!(
        names(&cmds),
        [
            (TCP, "driver.cancel"),
            (RUN, "status.set"),
            (RUN, "run.result")
        ]
    );
    let result = &cmds[2].2;
    assert!(result["body"].as_str().unwrap().contains("orders"));
    let debug = result["debug"].to_string();
    assert!(debug.contains("stomp://user:******@broker") && !debug.contains("secret"));
}

#[test]
fn stomp_receive_acknowledges_up_to_the_limit_then_disconnects() {
    let module = Module::default();
    let cmds = stomp(
        &module,
        "#target\nstomp://user:secret@{{:host}}\n#action\nRECEIVE /orders WHERE tenant = 't1' LIMIT 2",
    );
    assert_eq!(
        written(&cmds[0]),
        "SUBSCRIBE\nid:1\ndestination:orders\ndestination-type:ANYCAST\nack:client-individual\nselector:tenant = 't1'\nreceipt:subscribed\n\n\0"
    );
    let cmds = module.reply(TCP, chunk("RECEIPT\nreceipt-id:subscribed\n\n\0"));
    assert_eq!(names(&cmds), [("console:artemis:1:wait:3", "timer.after")]);
    let cmds = module.reply(
        TCP,
        chunk("MESSAGE\nmessage-id:7\nack:a7\ntimestamp:1714566600000\ndestination:orders\ntenant:t1\n\n{\"n\":1}\0"),
    );
    assert_eq!(written(&cmds[0]), "ACK\nid:a7\n\n\0");
    assert_eq!(cmds[1].0, "console:artemis:1:wait:4");
    assert!(
        module
            .reply("console:artemis:1:wait:3", json!(null))
            .is_empty()
    );
    let cmds = module.reply("console:artemis:1:wait:4", json!(null));
    assert_eq!(written(&cmds[0]), "DISCONNECT\nreceipt:bye\n\n\0");
    let cmds = module.reply(TCP, chunk("RECEIPT\nreceipt-id:bye\n\n\0"));
    assert_eq!(
        names(&cmds),
        [
            (TCP, "driver.cancel"),
            (RUN, "status.set"),
            (RUN, "run.result")
        ]
    );
    assert_eq!(cmds[1].2["text"], "1 row");
    let body = cmds[2].2["body"].as_str().unwrap();
    assert!(
        body.contains("2024-05-01T12:30:00.000Z") && body.contains("tenant"),
        "{body}"
    );
}

#[test]
fn stomp_subscribe_streams_until_stopped() {
    let module = Module::default();
    let cmds = stomp(
        &module,
        "#target\nstomp://user:secret@{{:host}}\n#action\nSUBSCRIBE /events",
    );
    assert!(written(&cmds[0]).contains("destination-type:MULTICAST\nack:auto\n"));
    let cmds = module.reply(
        TCP,
        chunk("RECEIPT\nreceipt-id:subscribed\n\n\0MESSAGE\nmessage-id:1\ndestination:events\n\nh"),
    );
    assert_eq!(names(&cmds), [(RUN, "run.output")]);
    assert_eq!(
        cmds[0].2["text"],
        "{\"type\":\"subscribed\",\"address\":\"events\"}\n"
    );
    let cmds = module.reply(TCP, chunk("i\0\n"));
    assert_eq!(names(&cmds), [(RUN, "run.output")]);
    assert!(
        cmds[0].2["text"]
            .as_str()
            .unwrap()
            .contains("\"body\":\"hi\"")
    );
    assert!(
        module
            .reply("console:artemis:1:wait:2", json!(null))
            .is_empty()
    );
    let cmds = module.send(services_sdk::wire::event::Kind::Cancel(RUN.into()));
    assert_eq!(names(&cmds), [(TCP, "driver.cancel")]);
}

#[test]
fn stomp_failures_end_the_run() {
    let module = Module::default();
    stomp(
        &module,
        "#target\nstomp://user:secret@{{:host}}\n#action\nSUBSCRIBE /events",
    );
    let cmds = module.reply(
        TCP,
        chunk("ERROR\nmessage:AMQ229031: Unable to validate user\n\n\0"),
    );
    assert_eq!(names(&cmds), [(TCP, "driver.cancel"), (RUN, "run.result")]);
    assert_eq!(
        cmds[1].2["error"],
        "Artemis STOMP error: AMQ229031: Unable to validate user"
    );

    let module = Module::default();
    stomp(
        &module,
        "#target\nstomp://user:secret@{{:host}}\n#action\nRECEIVE /orders",
    );
    let cmds = module.send(services_sdk::wire::event::Kind::End(TCP.into()));
    assert_eq!(cmds[1].2["error"], "The broker closed the STOMP connection");

    for (source, error) in [
        (
            "#target\nstomp://broker\n#action\nQUEUES",
            "QUEUES needs the web console: #target http://host:8161. STOMP only does SEND, PUBLISH, RECEIVE and SUBSCRIBE",
        ),
        (
            "#target\nhttp://broker:8161\n#action\nSUBSCRIBE /events",
            "SUBSCRIBE needs a STOMP target: #target stomp://user:password@host:61613",
        ),
        (
            "#target\nstomp://broker\n#action\nSEND /q\n#metadata\nX-Tenant: t1",
            "Over STOMP #metadata takes only Message-Persistent; set message properties with SET",
        ),
    ] {
        let module = Module::default();
        let cmds = module.run(source);
        let cmds = module.resolve(&cmds, &[]);
        assert_eq!(cmds[0].2["error"], error, "{source}");
    }
}
