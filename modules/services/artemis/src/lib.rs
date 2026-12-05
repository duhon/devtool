//! Apache ActiveMQ Artemis over its Jolokia management API: `#action` commands run as one or
//! more Jolokia calls through the Host `http` driver, their rows shown as a table. A
//! `stomp://` target sends and receives messages over STOMP through a Host `tcp` session
//! instead. Discovery reads the broker's queue and address names for `#action` completion.

pub mod action;
pub mod jolokia;
pub mod language;
pub mod stomp;

use jolokia::{Error, Reply, Request};
use serde_json::{Map, Value, json};
use services_sdk::lang::table::{self, Column, Format, Kind};
use services_sdk::lang::{curl, key_value};
use services_sdk::{
    Check, Cmd, Completions, Event, Failure, Line, Module, Rendered, Subscriptions, cmd, run,
};
use std::collections::{BTreeMap, BTreeSet};

/// Commands that send `#payload`.
const WITH_BODY: [&str; 3] = ["SEND", "PUBLISH", "JOLOKIA"];
/// The `#metadata` name that sets the message's persistence; the others are HTTP headers.
const PERSISTENT: &str = "message-persistent";
/// `#options` names and the params they fill.
const OPTIONS: [(&str, &str); 2] = [
    ("columns-type", "columnsType"),
    ("columns-size", "columnsSize"),
];
/// Options of the earlier format and where their meaning moved.
const MOVED: [(&str, &str); 6] = [
    ("count", "LIMIT n in #action"),
    ("filter", "QUEUES text (names containing it) in #action"),
    ("selector", "WHERE in #action"),
    ("durable", "Message-Persistent in #metadata"),
    ("persistent", "Message-Persistent in #metadata"),
    ("jolokia-path", "the #target path"),
];
const DISCOVER: &str = "discover:";
/// Connections whose names are kept, the most recent last.
const DISCOVERED: usize = 16;
/// How long a connection's discovery counts as known; the names keep being served after it,
/// the next hints discover again.
const CACHE_MS: f64 = 600_000.0;

/// The parts of a check a run reads, to resolve their variables at once; how it shows.
struct Plan {
    sections: Value,
    format: Option<Format>,
}

/// The check checked as written: one broker URL, a known command, a body only where the
/// command sends one and known options.
fn plan(check: &Check) -> Result<Plan, String> {
    let endpoint = check.text_of("target");
    let words: Vec<_> = endpoint.split_whitespace().collect();
    if let Some(command) = words
        .first()
        .map(|word| word.to_ascii_uppercase())
        .filter(|word| action::COMMANDS.iter().any(|c| c.name() == word))
    {
        return Err(format!(
            "#target is only the broker URL now; move {command} to #action"
        ));
    }
    if words.len() != 1 {
        return Err(
            "#target must be the broker's URL: http://host:8161 or stomp://host:61613".into(),
        );
    }
    let action = check.text_of("action");
    let command = action
        .split_whitespace()
        .next()
        .unwrap_or("QUEUES")
        .to_ascii_uppercase();
    if !action::COMMANDS.iter().any(|c| c.name() == command) {
        let names: Vec<_> = action::COMMANDS.iter().map(|c| c.name()).collect();
        return Err(format!(
            "#action starts with a command: {}",
            names.join(", ")
        ));
    }
    let body = check.text_of("payload").trim();
    if !body.is_empty() && !WITH_BODY.contains(&command.as_str()) {
        return Err(format!("{command} takes no #payload"));
    }
    let mut options = Map::new();
    let mut format = None;
    for (name, value) in key_value::pairs(check.text_of("options")) {
        let name = name.to_ascii_lowercase();
        if name == "format" {
            format = Some(Format::parse(&value)?);
            continue;
        }
        if matches!(name.as_str(), "repeat" | "repeat-until") {
            continue;
        }
        let Some(key) = OPTIONS
            .iter()
            .find(|(option, _)| *option == name)
            .map(|(_, key)| *key)
        else {
            return Err(match MOVED.iter().find(|(option, _)| *option == name) {
                Some((_, place)) => format!("Option {name:?} is now {place}"),
                None => format!(
                    "Unknown Artemis option {name:?}; use Columns-Type, Columns-Size or Format"
                ),
            });
        };
        if !value.is_empty() {
            options.insert(key.into(), json!(value));
        }
    }
    for (name, value) in key_value::pairs(check.http_metadata()) {
        if name.eq_ignore_ascii_case(PERSISTENT) && !value.is_empty() {
            options.insert("persistent".into(), json!(value));
        }
    }
    Ok(Plan {
        sections: json!({
            "url": words[0],
            "action": action,
            "headers": header_map(check),
            "payload": body,
            "options": options,
        }),
        format,
    })
}

fn header_map(check: &Check) -> Map<String, Value> {
    key_value::pairs(check.http_metadata())
        .into_iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case(PERSISTENT))
        .map(|(name, value)| (name, Value::String(value)))
        .collect()
}

/// A request from resolved sections; the options are not resolved.
fn request(resolved: Value, options: &Value) -> Result<Request, Error> {
    Request::parse(&with_options(resolved, options))
}

fn with_options(mut resolved: Value, options: &Value) -> Value {
    for (key, value) in options.as_object().into_iter().flatten() {
        resolved[key] = value.clone();
    }
    resolved
}

/// The Jolokia calls of a command or discovery: the replies so far and the call in flight.
#[derive(Debug)]
struct Calls {
    request: Request,
    replies: Vec<Reply>,
    started: f64,
    sent: f64,
}

impl Calls {
    fn new(request: Request) -> Self {
        let now = services_sdk::now();
        Self {
            request,
            replies: vec![],
            started: now,
            sent: now,
        }
    }

    fn answered(&mut self, result: Result<Value, Failure>) {
        self.replies.push(Reply {
            sent: self.sent,
            answered: services_sdk::now(),
            result,
        });
    }

    /// The next call's command, tagged `{prefix}:call:{n}`.
    fn call(&mut self, prefix: &str, next: &services_sdk::http::Request) -> Cmd {
        self.sent = services_sdk::now();
        cmd::driver(
            format!("{prefix}:call:{}", self.replies.len()),
            &next.call(),
        )
    }
}

#[derive(Debug)]
enum Stage {
    Resolving {
        options: Value,
        format: Option<Format>,
    },
    Calling {
        calls: Box<Calls>,
        format: Option<Format>,
    },
    Stomp {
        session: Box<stomp::Session>,
        format: Option<Format>,
    },
}

/// A command's grid as text: the columns with their kinds and the `Columns-*` overrides.
fn render(
    overrides: &table::Options,
    grid: &Value,
    format: Option<Format>,
) -> Result<Rendered, String> {
    let names: Vec<&str> = grid["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut columns: Vec<Column> = names
        .iter()
        .map(|name| {
            let kind = grid["columnTypes"][*name]
                .as_str()
                .and_then(Kind::parse)
                .unwrap_or_default();
            Column::new(*name, kind)
        })
        .collect();
    overrides.apply(&mut columns)?;
    let rows: Vec<Vec<Value>> = grid["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| names.iter().map(|name| row[*name].clone()).collect())
        .collect();
    Ok(Rendered {
        text: table::show(&columns, &rows, format, false),
        columns: table::types(&columns),
        language: if format == Some(Format::Json) {
            "json".into()
        } else {
            "artemis".into()
        },
        outcome: if grid["warning"].is_string() {
            "WARNING".into()
        } else {
            "OK".into()
        },
    })
}

/// What a `Transform` gave back for a grid (`.` is `{columns, columnTypes, rows, warning?}`),
/// as text: a grid, or an array of objects (columns from their keys), is a table; anything
/// else is JSON.
fn shaped(
    overrides: &table::Options,
    data: &Value,
    format: Option<Format>,
) -> Result<run::Answer, String> {
    let Some((names, _)) = table::grid(data) else {
        let rendered = Rendered {
            text: serde_json::to_string_pretty(data).expect("JSON values serialize"),
            language: "json".into(),
            outcome: "OK".into(),
            columns: Vec::new(),
        };
        return Ok(rendered.into());
    };
    let mut grid = if data.is_array() {
        json!({"rows": data})
    } else {
        data.clone()
    };
    grid["columns"] = json!(names);
    let count = grid["rows"].as_array().map_or(0, Vec::len);
    Ok(run::Answer {
        rendered: render(overrides, &grid, format)?,
        status: Some(rows(count)),
    })
}

fn rows(count: usize) -> String {
    format!("{count} {}", if count == 1 { "row" } else { "rows" })
}

/// A discovery: the connection it is for and its calls once resolved.
#[derive(Debug)]
struct Discovery {
    id: u64,
    key: String,
    calls: Option<Calls>,
}

#[derive(Debug, Default)]
pub struct Artemis {
    runs: BTreeMap<String, Stage>,
    /// The runs with a `Transform`, and those waiting for their grid back from it.
    transforms: BTreeSet<String>,
    /// Runs waiting for their `Transform`: the `Columns-*` overrides and the format.
    shaping: run::Shaping<(table::Options, Option<Format>)>,
    /// `(connection, names)` of discovered brokers, the most recent last.
    discovered: Vec<(String, Value)>,
    /// Connections discovered or tried and when, so hints do not retry them for [`CACHE_MS`].
    attempted: Vec<(String, f64)>,
    discovery: Option<Discovery>,
    discoveries: u64,
}

/// The connection of a check as written: its endpoint and headers.
fn connection(check: &Check) -> String {
    format!(
        "{}\n{}",
        check.text_of("target").trim(),
        check.http_metadata().trim()
    )
}

/// An endpoint discovery can use: one `http://` or `https://` URL with a host.
fn discoverable(check: &Check) -> bool {
    let endpoint = check.text_of("target").trim();
    let rest = ["http://", "https://"].iter().find_map(|scheme| {
        endpoint
            .get(..scheme.len())
            .filter(|head| head.eq_ignore_ascii_case(scheme))
            .map(|_| &endpoint[scheme.len()..])
    });
    rest.is_some_and(|rest| !rest.is_empty() && !rest.starts_with(['/', ':']))
        && !endpoint.contains(char::is_whitespace)
}

impl Artemis {
    /// The names discovered for the check's connection; `null` when not discovered.
    pub fn names(&self, check: &Check) -> Value {
        let key = connection(check);
        self.discovered
            .iter()
            .rev()
            .find(|(known, _)| *known == key)
            .map_or(Value::Null, |(_, names)| names.clone())
    }

    /// The run and the step a reply `tag` belongs to.
    fn owner(&self, tag: &str) -> Option<(String, String)> {
        self.runs.keys().find_map(|run| {
            let step = tag.strip_prefix(run.as_str())?.strip_prefix(':')?;
            Some((run.clone(), step.to_owned()))
        })
    }

    fn start(&mut self, run: String, check: &Check) -> Vec<Cmd> {
        let plan = match plan(check) {
            Ok(plan) => plan,
            Err(error) => return vec![cmd::fail(&run, &error, &Value::Null)],
        };
        let mut sections = plan.sections;
        let options = sections["options"].take();
        self.runs.insert(
            run.clone(),
            Stage::Resolving {
                options,
                format: plan.format,
            },
        );
        vec![run::resolve_value(format!("{run}:resolve"), &sections)]
    }

    fn step(&mut self, run: &str, step: &str, result: Result<Value, Failure>) -> Vec<Cmd> {
        let Some(stage) = self.runs.remove(run) else {
            return vec![];
        };
        let (mut calls, format) = match (stage, step) {
            (
                Stage::Stomp {
                    mut session,
                    format,
                },
                step,
            ) => {
                let acts = match step {
                    "tcp" => session.reply(result),
                    step => match step.strip_prefix("wait:").and_then(|n| n.parse().ok()) {
                        Some(number) => session.timer(number),
                        None => vec![],
                    },
                };
                return self.acted(run, session, format, acts);
            }
            (Stage::Resolving { options, format }, "resolve") => {
                let resolved = match run::resolved_value(result) {
                    Ok(resolved) => resolved,
                    Err(error) => return vec![cmd::fail(run, &error, &Value::Null)],
                };
                if stomp::is_stomp(resolved["url"].as_str().unwrap_or_default()) {
                    return match stomp::Request::parse(&with_options(resolved, &options)) {
                        Ok(request) => {
                            let call = request.session().call();
                            let mut session = Box::new(stomp::Session::new(request));
                            let acts = session.start();
                            let mut cmds = vec![cmd::driver(format!("{run}:tcp"), &call)];
                            cmds.extend(self.acted(run, session, format, acts));
                            cmds
                        }
                        Err(error) => vec![cmd::fail(run, &error, &Value::Null)],
                    };
                }
                match request(resolved, &options) {
                    Ok(request) => (Box::new(Calls::new(request)), format),
                    Err(error) => return vec![cmd::fail(run, error.message(), &Value::Null)],
                }
            }
            (Stage::Calling { mut calls, format }, step)
                if step == format!("call:{}", calls.replies.len()) =>
            {
                calls.answered(result);
                (calls, format)
            }
            (stage, _) => {
                self.runs.insert(run.to_owned(), stage);
                return vec![];
            }
        };
        let (result, mut debug) = jolokia::run(&calls.request, &calls.replies, calls.started);
        match result {
            Err(Error::Pending(next)) => {
                let command = calls.call(run, &next);
                self.runs
                    .insert(run.to_owned(), Stage::Calling { calls, format });
                vec![command]
            }
            Err(error) => vec![cmd::fail(
                run,
                error.message(),
                &jolokia::debugged(&error, debug),
            )],
            Ok(grid) => {
                if let Some(warning) = grid.get("warning") {
                    debug["warning"] = warning.clone();
                }
                self.done(run, grid, debug, calls.request.columns.clone(), format)
            }
        }
    }

    /// The grid of a run: shaped by its `Transform`, or shown as a table.
    fn done(
        &mut self,
        run: &str,
        grid: Value,
        debug: Value,
        overrides: table::Options,
        format: Option<Format>,
    ) -> Vec<Cmd> {
        if self.transforms.remove(run) {
            return vec![self.shaping.hand(run, &grid, debug, (overrides, format))];
        }
        match render(&overrides, &grid, format) {
            Ok(rendered) => {
                let count = grid["rows"].as_array().map_or(0, Vec::len);
                vec![
                    cmd::run_status(run, &rows(count)),
                    cmd::result(run, &rendered, &debug),
                ]
            }
            Err(error) => vec![cmd::fail(run, &error, &debug)],
        }
    }

    /// The commands of what a STOMP session asked for; it stays the run's stage until done.
    fn acted(
        &mut self,
        run: &str,
        session: Box<stomp::Session>,
        format: Option<Format>,
        acts: Vec<stomp::Act>,
    ) -> Vec<Cmd> {
        let tcp = format!("{run}:tcp");
        let mut cmds = vec![];
        for act in acts {
            match act {
                stomp::Act::Write(bytes) => cmds.push(cmd::write(&tcp, &bytes)),
                stomp::Act::Wait(number, ms) => {
                    cmds.push(cmd::timer(format!("{run}:wait:{number}"), ms));
                }
                stomp::Act::Output(text) => cmds.push(cmd::output(run, &text)),
                stomp::Act::Done(result) => {
                    cmds.push(cmd::cancel(&tcp));
                    let debug = session.debug();
                    match result {
                        Ok(grid) => cmds.extend(self.done(
                            run,
                            grid,
                            debug,
                            session.request.columns.clone(),
                            format,
                        )),
                        Err(error) => cmds.push(cmd::fail(run, &error, &debug)),
                    }
                    return cmds;
                }
            }
        }
        self.runs
            .insert(run.to_owned(), Stage::Stomp { session, format });
        cmds
    }

    /// A run's tcp session closed.
    fn ended(&mut self, tag: &str) -> Vec<Cmd> {
        let Some((run, "tcp")) = self
            .owner(tag)
            .as_ref()
            .map(|(r, s)| (r.clone(), s.as_str()))
        else {
            return vec![];
        };
        match self.runs.remove(&run) {
            Some(Stage::Stomp {
                mut session,
                format,
            }) => {
                let acts = session.ended();
                self.acted(&run, session, format, acts)
            }
            Some(stage) => {
                self.runs.insert(run, stage);
                vec![]
            }
            None => vec![],
        }
    }

    fn hints(&mut self, check: &Check) -> Vec<Cmd> {
        let key = connection(check);
        let known = self
            .attempted
            .iter()
            .any(|(tried, at)| *tried == key && services_sdk::now() - at < CACHE_MS);
        if !discoverable(check) || known || self.discovery.is_some() {
            return vec![];
        }
        self.discover(check)
    }

    fn discover(&mut self, check: &Check) -> Vec<Cmd> {
        if stomp::is_stomp(check.text_of("target")) {
            return vec![cmd::status(
                "Discovery · WARNING · Discovery needs the web console: http://host:8161",
                "warning",
            )];
        }
        if !discoverable(check) {
            return vec![cmd::status(
                "Discovery · WARNING · Invalid or incomplete service address for discovery",
                "warning",
            )];
        }
        self.discoveries += 1;
        let id = self.discoveries;
        let key = connection(check);
        self.attempted.retain(|(tried, _)| *tried != key);
        self.attempted.push((key.clone(), services_sdk::now()));
        self.discovery = Some(Discovery {
            id,
            key,
            calls: None,
        });
        let sections = json!({
            "url": check.text_of("target").trim(),
            "action": "QUEUES",
            "headers": header_map(check),
        });
        vec![
            cmd::status("Discovery…", "busy"),
            run::resolve_value(format!("{DISCOVER}{id}:resolve"), &sections),
        ]
    }

    fn discovering(&mut self, step: &str, result: Result<Value, Failure>) -> Vec<Cmd> {
        let Some((id, step)) = step.split_once(':') else {
            return vec![];
        };
        let Some(mut discovery) = self
            .discovery
            .take_if(|discovery| discovery.id.to_string() == id)
        else {
            return vec![];
        };
        let found = match (discovery.calls.as_mut(), step) {
            (None, "resolve") => run::resolved_value(result)
                .map_err(Error::new)
                .and_then(|resolved| Request::parse(&resolved))
                .map(|request| {
                    discovery.calls = Some(Calls::new(request));
                }),
            (Some(calls), step) if step == format!("call:{}", calls.replies.len()) => {
                calls.answered(result);
                Ok(())
            }
            _ => {
                self.discovery = Some(discovery);
                return vec![];
            }
        }
        .and_then(|()| {
            let calls = discovery.calls.as_ref().expect("resolved");
            jolokia::discover(&calls.request, &calls.replies, calls.started)
        });
        match found {
            Err(Error::Pending(next)) => {
                let prefix = format!("{DISCOVER}{}", discovery.id);
                let command = discovery
                    .calls
                    .as_mut()
                    .expect("resolved")
                    .call(&prefix, &next);
                self.discovery = Some(discovery);
                vec![command]
            }
            Err(error) => {
                let message = error.message();
                vec![
                    cmd::status(&format!("Discovery · ERROR · {message}"), "error"),
                    cmd::log("error", &format!("Artemis discovery failed: {message}")),
                ]
            }
            Ok(names) => {
                let count = |list: &str| names["names"][list].as_array().map_or(0, Vec::len);
                let (queues, addresses) = (count("queues"), count("addresses"));
                for (tried, at) in &mut self.attempted {
                    if *tried == discovery.key {
                        *at = services_sdk::now();
                    }
                }
                self.discovered.retain(|(known, _)| *known != discovery.key);
                self.discovered.push((discovery.key, names));
                if self.discovered.len() > DISCOVERED {
                    self.discovered.remove(0);
                }
                vec![
                    cmd::status_with(
                        "Discovery · OK",
                        "ok",
                        &json!({"queues": queues, "addresses": addresses}),
                    ),
                    cmd::log(
                        "info",
                        &format!(
                            "Artemis discovery found {queues} queues and {addresses} addresses"
                        ),
                    ),
                ]
            }
        }
    }

    fn reply(&mut self, tag: &str, result: Result<Value, Failure>) -> Vec<Cmd> {
        if let Some(step) = tag.strip_prefix(DISCOVER) {
            return self.discovering(step, result);
        }
        if self.shaping.owns(tag) {
            return self
                .shaping
                .reply(tag, result, |(overrides, format), data| {
                    shaped(&overrides, &data, format)
                })
                .unwrap_or_default();
        }
        match self.owner(tag) {
            Some((run, step)) => self.step(&run, &step, result),
            None => vec![],
        }
    }
}

impl Module for Artemis {
    type Msg = ();

    fn update(&mut self, event: Event<()>) -> Vec<Cmd> {
        match event {
            Event::Run {
                tag,
                check,
                transform,
            } => {
                if transform {
                    self.transforms.insert(tag.clone());
                } else {
                    self.transforms.remove(&tag);
                }
                self.start(tag, &check)
            }
            Event::Reply { tag, result } => self.reply(&tag, result),
            Event::Cancel { tag } => {
                let stage = self.runs.remove(&tag);
                self.transforms.remove(&tag);
                self.shaping.cancel(&tag);
                match stage {
                    Some(Stage::Stomp { .. }) => vec![cmd::cancel(&format!("{tag}:tcp"))],
                    _ => vec![],
                }
            }
            Event::End { tag } => self.ended(&tag),
            Event::Hints { check, .. } => self.hints(&check),
            Event::Discover(check) => self.discover(&check),
            _ => vec![],
        }
    }

    fn subscriptions(&self) -> Subscriptions {
        Subscriptions {
            run: true,
            transform: true,
            hints: true,
            discover: true,
            ..Subscriptions::default()
        }
    }

    fn export(&self, check: &Check) -> Result<String, String> {
        let plan = plan(check)?;
        if stomp::is_stomp(plan.sections["url"].as_str().unwrap_or_default()) {
            return Err("A STOMP check does not export as curl; only JOLOKIA does".into());
        }
        request(plan.sections, &Value::Null)
            .map_err(|error| error.message().to_owned())?
            .curl()
    }

    fn import(&self, text: &str) -> Result<String, String> {
        let command = curl::parse(text)?;
        let url = url::Url::parse(&command.url)
            .map_err(|_| format!("Invalid URL in the curl command: {}", command.url))?;
        let origin = url.origin().ascii_serialization();
        let mut target = url.clone();
        if url.path() == jolokia::PATH && url.query().is_none() {
            target.set_path("");
        }
        let target = target.as_str().trim_end_matches('/').to_owned();
        let body = command
            .body
            .as_deref()
            .filter(|body| !body.trim().is_empty())
            .ok_or("A Jolokia curl command needs a JSON body (--data)")?;
        if serde_json::from_str::<Value>(body).is_err() {
            return Err("The curl body is not a Jolokia JSON request".into());
        }
        let headers: Vec<String> = command
            .headers
            .iter()
            .filter(|(name, value)| {
                let default = |known: &str| value.eq_ignore_ascii_case(known);
                !(name.eq_ignore_ascii_case("content-type") && default("application/json")
                    || name.eq_ignore_ascii_case("accept") && default("application/json")
                    || name.eq_ignore_ascii_case("origin") && *value == origin)
            })
            .map(|(name, value)| format!("{name}: {value}"))
            .collect();
        let mut sections = vec![format!("#target\n{target}"), "#action\nJOLOKIA".into()];
        if !headers.is_empty() {
            sections.push(format!("#metadata\n{}", headers.join("\n")));
        }
        sections.push(format!("#payload\n{}", curl::pretty(body)));
        Ok(sections.join("\n"))
    }

    fn highlight(
        &self,
        state: &[u8],
        lines: &[String],
        columns: &[services_sdk::LineColumns],
    ) -> Vec<Line> {
        language::highlight(state, lines, columns)
    }

    fn fold(&self, check: &Check) -> Vec<services_sdk::Fold> {
        services_sdk::lang::table::folds(&check.text, &check.columns)
    }

    fn complete(&self, check: &Check, pos: u32) -> Completions {
        language::complete(check, pos as usize, &self.names(check))
    }

    fn schema(&self, check: &Check) -> Option<Value> {
        Some(self.names(check)).filter(|names| !names.is_null())
    }
}

services_sdk::export!(Artemis);
