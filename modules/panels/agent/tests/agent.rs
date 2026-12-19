use serde_json::{Value, json};
use services_module_agent::{Agent, Msg};
use services_sdk::{Cmd, Event, Module};

fn names(cmds: &[Cmd]) -> Vec<&str> {
    cmds.iter().map(|cmd| cmd.name.as_str()).collect()
}

fn find<'a>(cmds: &'a [Cmd], name: &str) -> &'a Cmd {
    cmds.iter()
        .find(|cmd| cmd.name == name)
        .unwrap_or_else(|| panic!("no {name} in {:?}", names(cmds)))
}

fn reply(agent: &mut Agent, tag: &str, value: Value) -> Vec<Cmd> {
    agent.update(Event::Reply {
        tag: tag.into(),
        result: Ok(value),
    })
}

/// A loaded panel in console session 1 with a blank chat open.
fn loaded() -> Agent {
    let mut agent = Agent::default();
    let cmds = agent.update(Event::Init {
        settings: json!({"instance": "w1"}),
    });
    assert_eq!(
        names(&cmds)[..4],
        ["kv.watch", "kv.get", "workspace.list", "agent.options"]
    );
    reply(&mut agent, "chats", Value::Null);
    reply(
        &mut agent,
        "sessions",
        json!({"current": 1, "sessions": [{"id": 1, "name": "Work"}]}),
    );
    reply(&mut agent, "active", Value::Null);
    agent
}

#[test]
fn a_sent_message_runs_a_turn_and_keeps_its_answer() {
    let mut agent = loaded();
    let view = format!("{:?}", agent.view());
    assert!(view.contains("agent-intro"), "{view}");
    agent.update(Event::Ui {
        msg: Msg::Draft,
        value: Some("What failed?".into()),
    });
    let cmds = agent.update(Event::Ui {
        msg: Msg::Send,
        value: None,
    });
    let turn = find(&cmds, "agent.turn");
    let tag = turn.tag.clone();
    let chat = turn.args()["sessionId"].as_str().unwrap().to_owned();
    assert!(chat.starts_with("w1-"), "{chat}");
    assert_eq!(turn.args()["prompt"], "What failed?");
    // The chat is no longer blank, so it is saved with its question.
    let saved = find(&cmds, "kv.put").args();
    assert_eq!(saved["value"][&chat]["messages"][0]["text"], "What failed?");
    // A second message waits for the running turn.
    agent.update(Event::Ui {
        msg: Msg::Draft,
        value: Some("again".into()),
    });
    let cmds = agent.update(Event::Ui {
        msg: Msg::Send,
        value: None,
    });
    assert!(!names(&cmds).contains(&"agent.turn"));

    reply(
        &mut agent,
        &tag,
        json!({"type": "copilot", "event": "assistant.message_delta",
            "data": {"messageId": "m1", "deltaContent": "The check"}}),
    );
    reply(
        &mut agent,
        &tag,
        json!({"type": "copilot", "event": "assistant.message",
            "data": {"messageId": "m1", "content": "The check timed out."}}),
    );
    let cmds = reply(&mut agent, &tag, json!({"type": "result", "result": {}}));
    let saved = find(&cmds, "kv.put").args();
    let messages = &saved["value"][&chat]["messages"];
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["text"], "The check timed out.");
    let view = format!("{:?}", agent.view());
    assert!(view.contains("agent-message-assistant-m1"), "{view}");
}

#[test]
fn page_calls_of_unknown_turns_are_revoked() {
    let mut agent = loaded();
    let cmds = agent.update(Event::ToolCall {
        tag: "call-1".into(),
        name: "page_read".into(),
        args: json!({"turn": "turn:9", "arguments": {}}),
    });
    let revoked = find(&cmds, "agent.reply");
    assert_eq!(revoked.tag, "call-1");
    assert!(revoked.args()["result"]["error"].is_string());
}

#[test]
fn a_hidden_panel_keeps_its_turn_and_shows_the_context_window() {
    let mut agent = loaded();
    let cmds = agent.update(Event::Ui {
        msg: Msg::Send,
        value: Some("Hi".into()),
    });
    let tag = find(&cmds, "agent.turn").tag.clone();
    let cmds = agent.update(Event::Hidden);
    assert!(!names(&cmds).contains(&"agent.stop"), "{:?}", names(&cmds));

    let cmds = reply(
        &mut agent,
        &tag,
        json!({"type": "copilot", "event": "session.usage_info",
            "data": {"currentTokens": 42_000, "tokenLimit": 100_000}}),
    );
    let status = find(&cmds, "status.set").args();
    assert_eq!(status["indicator"], "busy");
    assert!(
        status["text"]
            .as_str()
            .unwrap()
            .starts_with("Agent · Context 42% · "),
        "{status}"
    );
    reply(
        &mut agent,
        &tag,
        json!({"type": "copilot", "event": "assistant.usage",
            "data": {"model": "model-a", "interactionType": "conversation-agent"}}),
    );
    // A compaction call's model does not replace the chat's model.
    let cmds = reply(
        &mut agent,
        &tag,
        json!({"type": "copilot", "event": "assistant.usage",
            "data": {"model": "model-b", "interactionType": "conversation-compaction"}}),
    );
    let status = find(&cmds, "status.set").args();
    assert!(
        status["text"]
            .as_str()
            .unwrap()
            .starts_with("Agent · model-a · Context 42% · "),
        "{status}"
    );
    let cmds = reply(
        &mut agent,
        &tag,
        json!({"type": "copilot", "event": "session.compaction_start", "data": {}}),
    );
    let status = find(&cmds, "status.set").args();
    assert_eq!(
        status["text"],
        "Agent · model-a · Context 42% · Compacting…"
    );

    let cmds = reply(&mut agent, &tag, json!({"type": "result", "result": {}}));
    let status = find(&cmds, "status.set").args();
    assert_eq!(status["indicator"], "ok", "{status}");
    assert_eq!(status["text"], "Agent · model-a · Context 42% · OK");
}

#[test]
fn chats_of_another_window_are_merged_and_closed_ones_restored() {
    let mut agent = loaded();
    let other = json!({"w2-1": {"id": "w2-1", "title": "Other window", "draft": "",
        "messages": [{"id": "u", "role": "user", "text": "hello"}],
        "options": {}, "console_session": 1, "updated": 1.0, "created": 1.0,
        "closed": 2.0}});
    let cmds = agent.update(Event::Storage {
        key: "chats".into(),
    });
    assert_eq!(find(&cmds, "kv.get").tag, "chats");
    reply(&mut agent, "chats", other);
    agent.update(Event::Ui {
        msg: Msg::ToggleList,
        value: None,
    });
    let view = format!("{:?}", agent.view());
    assert!(view.contains("agent-chat-row-w2-1"), "{view}");
    agent.update(Event::Ui {
        msg: Msg::Restore("w2-1".into()),
        value: None,
    });
    let view = format!("{:?}", agent.view());
    assert!(view.contains("agent-chat-w2-1"), "{view}");
    assert!(view.contains("agent-message-user-u"), "{view}");
}

#[test]
fn chats_of_a_session_another_window_just_made_stay_open() {
    let mut agent = loaded();
    let list =
        |next: u64| json!({"current": 1, "sessions": [{"id": 1, "name": "Work"}], "next": next});
    reply(&mut agent, "sessions", list(2));
    // Session 2 was made in another window after this one read the list.
    let chats = json!({"w2-1": {"id": "w2-1", "title": "Other window", "draft": "",
        "messages": [{"id": "u", "role": "user", "text": "hello"}],
        "options": {}, "console_session": 2, "updated": 1.0, "created": 1.0}});
    let cmds = reply(&mut agent, "chats", chats);
    let saved = &find(&cmds, "kv.put").args()["value"];
    assert!(saved["w2-1"]["closed"].is_null(), "{saved}");
    // A later list without it: the session was deleted.
    let cmds = reply(&mut agent, "sessions", list(3));
    let saved = &find(&cmds, "kv.put").args()["value"];
    assert!(saved["w2-1"]["closed"].is_number(), "{saved}");
}

fn select(agent: &mut Agent, chat: &str) -> Vec<Cmd> {
    agent.update(Event::Ui {
        msg: Msg::Select,
        value: Some(format!("agent-chat-{chat}")),
    })
}

/// Sends a message in the active chat and returns the chat and its turn tag.
fn start(agent: &mut Agent, text: &str) -> (String, String) {
    let cmds = agent.update(Event::Ui {
        msg: Msg::Send,
        value: Some(text.into()),
    });
    let turn = find(&cmds, "agent.turn");
    (
        turn.args()["sessionId"].as_str().unwrap().to_owned(),
        turn.tag.clone(),
    )
}

#[test]
fn a_finished_chat_lights_its_tab_until_seen_for_half_a_second() {
    let mut agent = loaded();
    agent.update(Event::Shown);
    let (first, turn) = start(&mut agent, "first");
    assert_eq!(agent.chat_light(&first), "busy");
    agent.update(Event::Ui {
        msg: Msg::New,
        value: None,
    });
    agent.update(Event::End { tag: turn });
    assert_eq!(agent.chat_light(&first), "warning", "a stop is unseen");

    // A glance shorter than the timer leaves it unseen.
    let cmds = select(&mut agent, &first);
    let glance = find(&cmds, "timer.after").tag.clone();
    assert_eq!(
        agent.chat_light(&first),
        "idle",
        "the chat on screen is not lit"
    );
    let second = agent
        .view()
        .map(|view| format!("{view:?}"))
        .and_then(|view| {
            view.match_indices("agent-chat-w1-")
                .map(|(at, _)| view[at + 11..].split('"').next().unwrap().to_owned())
                .find(|id| *id != first)
        })
        .unwrap();
    select(&mut agent, &second);
    reply(&mut agent, &glance, Value::Null);
    assert_eq!(agent.chat_light(&first), "warning");

    let cmds = select(&mut agent, &first);
    let look = find(&cmds, "timer.after").tag.clone();
    reply(&mut agent, &look, Value::Null);
    select(&mut agent, &second);
    assert_eq!(agent.chat_light(&first), "idle", "seen");
}

#[test]
fn a_chat_tab_is_renamed_in_place() {
    let mut agent = loaded();
    agent.update(Event::Shown);
    let (chat, _) = start(&mut agent, "hello");
    agent.update(Event::Ui {
        msg: Msg::Renamed(chat.clone()),
        value: Some("  Release notes ".into()),
    });
    let view = format!("{:?}", agent.view());
    assert!(view.contains("\"Release notes\""), "{view}");
    agent.update(Event::Ui {
        msg: Msg::Renamed(chat),
        value: Some(" ".into()),
    });
    let view = format!("{:?}", agent.view());
    assert!(
        view.contains("Release notes") && view.contains("between 1 and 80 characters"),
        "{view}"
    );
}

#[test]
fn tool_questions_wait_in_the_chat_and_the_answer_goes_back_to_the_tool() {
    let mut agent = loaded();
    let (_, turn) = start(&mut agent, "Run it");
    let ask = |agent: &mut Agent, tag: &str, title: &str| {
        agent.update(Event::ToolCall {
            tag: tag.into(),
            name: "permission_request".into(),
            args: json!({"turn": turn, "arguments": {"kind": "shell", "title": title, "detail": "ls"}}),
        })
    };
    let cmds = ask(&mut agent, "call-1", "First");
    assert!(!names(&cmds).contains(&"agent.reply"));
    ask(&mut agent, "call-2", "Second");
    let view = format!("{:?}", agent.view());
    assert!(view.contains("agent-permission-allow"), "{view}");
    assert!(view.contains("First"), "{view}");
    let cmds = agent.update(Event::Ui {
        msg: Msg::Permit(true),
        value: None,
    });
    let reply = find(&cmds, "agent.reply");
    assert_eq!(
        (reply.tag.as_str(), &reply.args()["result"]),
        ("call-1", &json!({"allow": true}))
    );
    let cmds = agent.update(Event::Ui {
        msg: Msg::Permit(false),
        value: None,
    });
    assert_eq!(find(&cmds, "agent.reply").tag, "call-2");
    assert_eq!(
        find(&cmds, "agent.reply").args()["result"],
        json!({"allow": false})
    );
}

#[test]
fn password_values_are_read_only_after_the_user_allows_it_each_time() {
    let mut agent = loaded();
    let (_, turn) = start(&mut agent, "inspect");
    let metadata = json!({"origin": "https://shop.example", "url": "https://shop.example/login",
        "title": "Login", "pageId": "p1"});
    let inspect = |agent: &mut Agent, passwords: bool| {
        let cmds = agent.update(Event::ToolCall {
            tag: "call".into(),
            name: "page_inspect".into(),
            args: json!({"turn": turn, "arguments": {"pageId": "p1", "passwords": passwords}}),
        });
        let tag = find(&cmds, "page.eval").tag.clone();
        reply(agent, &tag, metadata.clone())
    };
    // Answers the inspection the page agent runs, checking what it was asked.
    let runs = |agent: &mut Agent, cmds: &[Cmd], passwords: bool| {
        let eval = find(cmds, "page.eval");
        let expression = eval.args()["expression"].as_str().unwrap().to_owned();
        assert!(
            expression.contains(&format!("\"passwords\":{passwords}")),
            "{expression}"
        );
        let cmds = reply(agent, &eval.tag.clone(), json!({"items": []}));
        assert!(names(&cmds).contains(&"agent.reply"));
    };
    let cmds = inspect(&mut agent, false);
    runs(&mut agent, &cmds, false);

    assert!(
        !names(&inspect(&mut agent, true)).contains(&"page.eval"),
        "asks first"
    );
    assert!(format!("{:?}", agent.view()).contains("agent-page-passwords"));
    let cmds = agent.update(Event::Ui {
        msg: Msg::DenyPage,
        value: None,
    });
    assert!(find(&cmds, "agent.reply").args()["result"]["error"].is_string());

    assert!(
        !names(&inspect(&mut agent, true)).contains(&"page.eval"),
        "asks again"
    );
    let cmds = agent.update(Event::Ui {
        msg: Msg::ApprovePage,
        value: None,
    });
    let tag = find(&cmds, "page.eval").tag.clone();
    let cmds = reply(&mut agent, &tag, metadata.clone());
    runs(&mut agent, &cmds, true);
    assert!(
        !names(&inspect(&mut agent, true)).contains(&"page.eval"),
        "the approval was for one call"
    );
}
