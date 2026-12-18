use serde_json::{Value, json};
use services_module_templates::{Msg, Templates};
use services_sdk::{Cmd, Event, Module};

fn templates() -> Templates {
    Templates::with(
        "rest",
        &["requests", "headers"],
        json!([{"source": "Local", "text": r#"{"rest": {"requests": "@list Lists\nGET /items"}}"#}]),
    )
}

fn reply(templates: &mut Templates, tag: &str, value: Value) -> Vec<Cmd> {
    templates.update(Event::Reply {
        tag: tag.into(),
        result: Ok(value),
    })
}

#[test]
fn edits_are_saved_at_once_into_the_local_file() {
    let mut templates = templates();
    let commands = templates.update(Event::Ui {
        msg: Msg::Edit,
        value: Some("@mine Mine\nGET /mine".into()),
    });
    assert!(commands.iter().any(|c| c.name == "lock.acquire"));
    let read = reply(&mut templates, "templates", Value::Null);
    assert_eq!(read[0].name, "sources.read");
    // Another window saved another section meanwhile: it stays.
    let commands = reply(
        &mut templates,
        "fresh",
        json!([{"source": "Local", "text": r#"{"rest": {"requests": "@old Old\nGET /", "headers": "@h H\nX: 1"}}"#}]),
    );
    let saved = commands
        .iter()
        .find(|command| command.name == "sources.write")
        .expect("saved");
    assert_eq!(saved.args()["name"], "templates.json");
    let file: serde_json::Value =
        serde_json::from_str(saved.args()["text"].as_str().unwrap()).unwrap();
    assert_eq!(file["rest"]["requests"], "@mine Mine\nGET /mine");
    assert_eq!(file["rest"]["headers"], "@h H\nX: 1");
    assert_eq!(
        templates.library()["rest"]["requests"],
        "@mine Mine\nGET /mine"
    );
}

#[test]
fn unparsable_edits_are_saved_with_their_error() {
    let mut templates = templates();
    templates.update(Event::Ui {
        msg: Msg::Section(String::new()),
        value: Some("templates-section-headers".into()),
    });
    let commands = templates.update(Event::Ui {
        msg: Msg::Edit,
        value: Some("no name".into()),
    });
    assert!(
        commands
            .iter()
            .any(|command| command.args()["indicator"] == "error")
    );
    assert!(
        commands
            .iter()
            .any(|command| command.name == "lock.acquire")
    );
    assert_eq!(templates.library()["rest"]["headers"], "no name");
}

fn select(templates: &mut Templates, tab: &str) {
    templates.update(Event::Ui {
        msg: Msg::Section(String::new()),
        value: Some(format!("templates-section-{tab}")),
    });
}

#[test]
fn global_edits_are_stored_under_star() {
    let mut templates = templates();
    select(&mut templates, "@global");
    let commands = templates.update(Event::Ui {
        msg: Msg::Edit,
        value: Some("@host(service: {{:services}}) Host\n{{service}}".into()),
    });
    let library = templates.library();
    assert!(!library["rest"].contains_key("*"));
    assert_eq!(
        library["*"]["*"],
        "@host(service: {{:services}}) Host\n{{service}}"
    );
    assert_eq!(library["rest"]["requests"], "@list Lists\nGET /items");
    let contributed = commands
        .iter()
        .find(|command| command.name == "editor.contribute")
        .expect("contributed");
    assert_eq!(contributed.args()["templates"]["*"]["*"], library["*"]["*"]);
}

#[test]
fn global_syntax_errors_are_saved_and_shown_with_a_line_number() {
    let mut templates = templates();
    select(&mut templates, "@global");
    let text = "@ok Fine\nx\n@bad(a: ) Broken";
    let commands = templates.update(Event::Ui {
        msg: Msg::Edit,
        value: Some(text.into()),
    });
    let status = commands
        .iter()
        .find(|command| command.args()["indicator"] == "error")
        .expect("error");
    assert!(status.args()["text"].as_str().unwrap().contains("Line 3"));
    assert_eq!(templates.library()["*"]["*"], text);
    let saved = reply(&mut templates, "save", Value::Null);
    assert_eq!(saved[0].name, "lock.release");
    assert_eq!(saved[1].args()["indicator"], "error");
}
