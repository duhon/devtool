//! Export and import of a check as a `kubectl` command line. Owned by the language and run part.
//!
//! Export maps the sections to long-form flags, one option per line; the `#payload` of `apply`
//! and `create` goes in a quoted heredoc fed to `--filename -`. Client-only `#options`
//! (`Columns`, `Grep`, `Table-*`, `Logs`) are not exported, and neither is `Limit`: `kubectl get`
//! has no flag that cuts the list (`--chunk-size` only pages it).

use crate::action::{self, Action};
use crate::config::{self, Format, PatchType, Since};
use crate::{payload, target};
use services_sdk::Check;
use services_sdk::lang::curl::{quote, shell_words};

/// A resource, name or `key=value`: bare when the shell reads it back unchanged.
fn word(text: &str) -> String {
    let plain = !text.is_empty()
        && !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if plain { text.into() } else { quote(text) }
}

fn object(action: &Action) -> String {
    match &action.name {
        Some(name) => format!("{}/{name}", action.resource),
        None => action.resource.clone(),
    }
}

fn flag(lines: &mut Vec<String>, name: &str, value: &str) {
    lines.push(format!("  --{name} {}", quote(value)));
}

fn switch(lines: &mut Vec<String>, name: &str, on: bool) {
    if on {
        lines.push(format!("  --{name}"));
    }
}

/// A heredoc delimiter that is not a line of the payload.
fn delimiter(payload: &str) -> String {
    let mut delimiter = "EOF".to_owned();
    let mut n = 1;
    while payload.lines().any(|line| line == delimiter) {
        delimiter = format!("EOF{n}");
        n += 1;
    }
    delimiter
}

/// The `kubectl` command of a check whose variables are resolved.
pub fn export(check: &Check) -> Result<String, String> {
    let target = target::parse(check.text_of("target"))?;
    let action = action::parse(check.text_of("action"))?;
    let config = config::parse(check.text_of("metadata"), check.text_of("options"))?;
    config.validate(&action.verb)?;
    let payload_text = check.text_of("payload").trim();
    let verb = action.verb.as_str();
    let metadata = &config.metadata;
    let mut lines = vec![
        "kubectl".to_owned(),
        format!("  --context {}", quote(&target.context)),
        format!("  --namespace {}", quote(&target.namespace)),
    ];
    let mut head = match verb {
        "watch" => "get".to_owned(),
        _ => verb.to_owned(),
    };
    if verb == "auth can-i" {
        head = format!("{head} {}", word(&action.args[0]));
    }
    if !action.resource.is_empty() && verb != "events" {
        head = format!("{head} {}", word(&object(&action)));
    }
    lines.push(format!("  {head}"));
    for arg in action.args.iter().filter(|_| verb != "auth can-i") {
        lines.push(format!("  {}", word(arg)));
    }
    if verb == "events" && !action.resource.is_empty() {
        flag(&mut lines, "for", &object(&action));
    }
    if let Some(value) = &metadata.selector {
        flag(&mut lines, "selector", value);
    }
    if let Some(value) = &metadata.field_selector {
        flag(&mut lines, "field-selector", value);
    }
    if let Some(value) = &metadata.container {
        flag(&mut lines, "container", value);
    }
    if let Some(value) = metadata.tail {
        flag(&mut lines, "tail", &value.to_string());
    }
    match &metadata.since {
        Some(Since::Seconds(seconds)) => flag(&mut lines, "since", &format!("{seconds}s")),
        Some(Since::Time(time)) => flag(&mut lines, "since-time", time),
        None => {}
    }
    switch(&mut lines, "previous", metadata.previous);
    switch(&mut lines, "timestamps", metadata.timestamps);
    switch(&mut lines, "follow", metadata.follow);
    switch(&mut lines, "watch", verb == "watch");
    switch(&mut lines, "server-side", verb == "apply");
    switch(&mut lines, "force-conflicts", metadata.force);
    switch(&mut lines, "dry-run=server", metadata.dry_run);
    if let Some(value) = metadata.replicas {
        flag(&mut lines, "replicas", &value.to_string());
    }
    if let Some(value) = metadata.revision {
        let name = if verb == "rollout undo" {
            "to-revision"
        } else {
            "revision"
        };
        flag(&mut lines, name, &value.to_string());
    }
    if let Some(kind) = metadata.patch_type {
        flag(
            &mut lines,
            "type",
            match kind {
                PatchType::Merge => "merge",
                PatchType::Json => "json",
                PatchType::Strategic => "strategic",
                PatchType::Apply => {
                    return Err("kubectl patch has no apply patch type; use apply instead".into());
                }
            },
        );
    }
    if let Some(value) = metadata.grace_period {
        flag(&mut lines, "grace-period", &value.to_string());
    }
    if matches!(verb, "get" | "watch") {
        match config.options.format {
            Format::Raw => {}
            Format::Table => flag(&mut lines, "output", "wide"),
            Format::Json => flag(&mut lines, "output", "json"),
            Format::Yaml => flag(&mut lines, "output", "yaml"),
        }
    }
    match verb {
        "patch" => {
            if payload_text.is_empty() {
                return Err("patch needs the patch in #payload".into());
            }
            flag(&mut lines, "patch", payload_text);
        }
        "apply" | "create" => {
            if payload::objects(payload_text, &target.namespace)?.is_empty() {
                return Err(format!("{verb} needs the objects in #payload"));
            }
            let end = delimiter(payload_text);
            lines.push("  --filename -".into());
            return Ok(format!(
                "{} <<'{end}'\n{payload_text}\n{end}",
                lines.join(" \\\n")
            ));
        }
        _ => {}
    }
    Ok(lines.join(" \\\n"))
}

/// The command and the heredoc body of `text`, if it has one.
fn split_heredoc(text: &str) -> Result<(String, Option<String>), String> {
    let (mut single, mut double) = (false, false);
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' if !single => {
                chars.next();
            }
            '<' if !single && !double && text[at..].starts_with("<<") => {
                return heredoc(text, at);
            }
            _ => {}
        }
    }
    Ok((text.to_owned(), None))
}

fn heredoc(text: &str, at: usize) -> Result<(String, Option<String>), String> {
    let after = &text[at + 2..];
    let (indented, after) = match after.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, after),
    };
    let after = after.trim_start_matches([' ', '\t']);
    let (end, tail) = match after.chars().next() {
        Some(q @ ('\'' | '"')) => {
            let inner = &after[1..];
            let close = inner.find(q).ok_or("Unterminated heredoc delimiter")?;
            (&inner[..close], &inner[close + 1..])
        }
        _ => {
            let stop = after.find(char::is_whitespace).unwrap_or(after.len());
            (&after[..stop], &after[stop..])
        }
    };
    if end.is_empty() {
        return Err("The heredoc needs a delimiter, like <<'EOF'".into());
    }
    let (rest_of_line, body) = tail.split_once('\n').unwrap_or((tail, ""));
    let mut found = None;
    let mut collected = Vec::new();
    for line in body.lines() {
        let line = line.trim_end_matches('\r');
        if (if indented { line.trim_start() } else { line }) == end {
            found = Some(());
            break;
        }
        collected.push(line);
    }
    if found.is_none() {
        return Err(format!("The heredoc is not closed by a line with {end}"));
    }
    Ok((
        format!("{}{rest_of_line}", &text[..at]),
        Some(collected.join("\n")),
    ))
}

/// `Some(true)` for a flag that takes the next word, `Some(false)` for a switch.
fn arity(flag: &str) -> Option<bool> {
    Some(match flag {
        "--context" | "--namespace" | "-n" | "--selector" | "-l" | "--field-selector"
        | "--container" | "-c" | "--tail" | "--since" | "--since-time" | "--patch" | "--type"
        | "--replicas" | "--revision" | "--to-revision" | "--grace-period" | "--output" | "-o"
        | "--filename" | "--for" => true,
        "--previous" | "--timestamps" | "--follow" | "--watch" | "-w" | "--server-side"
        | "--force-conflicts" => false,
        _ => return None,
    })
}

fn boolean(flag: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{flag} takes true or false, not {value:?}")),
    }
}

/// A check from a `kubectl` command line; `--context` is required, the namespace defaults to
/// `default`.
pub fn import(text: &str) -> Result<String, String> {
    let (command, body) = split_heredoc(text.trim())?;
    let words = shell_words(&command)?;
    if let Some(word) = words
        .iter()
        .find(|word| matches!(word.as_str(), "|" | ";" | "&&" | "||" | ">" | ">>"))
    {
        return Err(format!(
            "{word} is not supported; import a single kubectl command"
        ));
    }
    let Some((program, args)) = words.split_first() else {
        return Err("The command is empty".into());
    };
    if program.rsplit('/').next() != Some("kubectl") {
        return Err("Expected a kubectl command".into());
    }
    // The verb is the first word that is not a flag or a flag's value.
    let mut verb = None;
    let mut at = 0;
    while at < args.len() {
        let word = &args[at];
        if word.starts_with('-') {
            let skips = !word.contains('=')
                && match word.as_str() {
                    "-p" | "-f" => false,
                    _ => arity(word) == Some(true),
                };
            at += 1 + usize::from(skips);
        } else {
            verb = Some(word.to_ascii_lowercase());
            break;
        }
    }
    let verb = verb.ok_or("The command needs a verb, like get or apply")?;
    let mut context = None;
    let mut namespace = None;
    let mut metadata: Vec<(&str, String)> = Vec::new();
    let mut format = None;
    let mut filename = None;
    let mut patch = None;
    let mut watch = false;
    let mut events_for = None;
    let mut positional: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < args.len() {
        let word = &args[at];
        at += 1;
        if !word.starts_with('-') || word == "-" {
            positional.push(word);
            continue;
        }
        let (name, inline) = match word.split_once('=') {
            Some((name, value)) if word.starts_with("--") => (name, Some(value.to_owned())),
            _ => (word.as_str(), None),
        };
        let name = match (name, verb.as_str()) {
            ("-p", "patch") => "--patch",
            ("-p", _) => "--previous",
            ("-f", "apply" | "create") => "--filename",
            ("-f", _) => "--follow",
            (name, _) => name,
        };
        if name == "--dry-run" {
            match inline.as_deref() {
                Some("server") => metadata.push(("Dry-Run", "server".into())),
                Some("none") => {}
                _ => return Err("Only --dry-run=server is supported".into()),
            }
            continue;
        }
        let Some(takes) = arity(name) else {
            return Err(format!("Unsupported option {word}"));
        };
        let value = if takes {
            match inline {
                Some(value) => value,
                None => {
                    at += 1;
                    args.get(at - 1)
                        .cloned()
                        .ok_or(format!("{name} needs a value"))?
                }
            }
        } else {
            match inline {
                Some(value) => boolean(name, &value)?.to_string(),
                None => "true".into(),
            }
        };
        let on = value == "true";
        match name {
            "--context" => context = Some(value),
            "--namespace" | "-n" => namespace = Some(value),
            "--selector" | "-l" => metadata.push(("Selector", value)),
            "--field-selector" => metadata.push(("Field-Selector", value)),
            "--container" | "-c" => metadata.push(("Container", value)),
            "--tail" if value == "-1" => {}
            "--tail" => metadata.push(("Tail", value)),
            "--since" | "--since-time" => metadata.push(("Since", value)),
            "--previous" if on => metadata.push(("Previous", value)),
            "--timestamps" if on => metadata.push(("Timestamps", value)),
            "--follow" if on => metadata.push(("Follow", value)),
            "--watch" | "-w" => watch = on,
            "--server-side" => {}
            "--force-conflicts" if on => metadata.push(("Force", value)),
            "--replicas" => metadata.push(("Replicas", value)),
            "--revision" | "--to-revision" => metadata.push(("Revision", value)),
            "--type" => metadata.push(("Patch-Type", value)),
            "--grace-period" => metadata.push(("Grace-Period", value)),
            "--patch" => patch = Some(value),
            "--filename" => filename = Some(value),
            "--for" => events_for = Some(value),
            "--output" | "-o" => {
                format = Some(match value.as_str() {
                    "wide" => "table",
                    "json" => "json",
                    "yaml" => "yaml",
                    _ => {
                        return Err(format!(
                            "Output {value:?} is not supported; use wide, json or yaml"
                        ));
                    }
                })
            }
            _ => {}
        }
    }
    let context = context.ok_or("--context is required: the check needs a Kubernetes context")?;
    let namespace = namespace.unwrap_or_else(|| "default".into());

    // The verb words come first; `rollout` and `auth` take a subcommand.
    let skip = usize::from(matches!(verb.as_str(), "rollout" | "auth")) + 1;
    let mut action = if positional.len() >= skip {
        positional[..skip].join(" ").to_ascii_lowercase()
    } else {
        verb.clone()
    };
    let rest = positional.get(skip..).unwrap_or_default();
    if action == "get" && watch {
        action = "watch".into();
    } else if watch {
        return Err("--watch is only supported for get".into());
    }
    if !matches!(
        action.as_str(),
        "api-resources" | "apply" | "create" | "events" | "get" | "watch"
    ) && format.is_some()
    {
        return Err("--output is only supported for get".into());
    }
    let mut line = action.clone();
    if let Some(object) = events_for {
        if action != "events" {
            return Err("--for is only supported for events".into());
        }
        line = format!("{line} {object}");
    }
    for word in rest {
        line = format!("{line} {word}");
    }
    let mut sections = vec![
        format!("#target\nk8s://{context}/{namespace}"),
        format!("#action\n{line}"),
    ];
    let metadata_text: String = metadata
        .iter()
        .map(|(key, value)| format!("{key}: {value}\n"))
        .collect();
    let options_text = format
        .map(|format| format!("Format: {format}"))
        .unwrap_or_default();
    let parsed = action::parse(&line)?;
    let config = config::parse(&metadata_text, &options_text)?;
    config.validate(&parsed.verb)?;
    if !metadata_text.is_empty() {
        sections.push(format!("#metadata\n{}", metadata_text.trim_end()));
    }
    if !options_text.is_empty() {
        sections.push(format!("#options\n{options_text}"));
    }
    match parsed.verb.as_str() {
        "apply" | "create" => {
            if filename.as_deref() != Some("-") {
                return Err(format!(
                    "{} reads the objects from #payload: use --filename - with a heredoc",
                    parsed.verb
                ));
            }
            let body = body.ok_or("The objects of --filename - need a heredoc: <<'EOF' … EOF")?;
            sections.push(format!("#payload\n{}", body.trim()));
        }
        "patch" => {
            let patch = patch.ok_or("patch needs --patch '<patch>'")?;
            sections.push(format!("#payload\n{}", patch.trim()));
        }
        _ => {
            if filename.is_some() || patch.is_some() || body.is_some() {
                return Err(format!("{} takes no payload", parsed.verb));
            }
        }
    }
    Ok(sections.join("\n"))
}
