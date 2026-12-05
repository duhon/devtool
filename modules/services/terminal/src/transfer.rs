//! Export and import of a Terminal check as a command line: a local shell target is the
//! command itself, an ssh target is `ssh … 'command'`.

use crate::{build_command, parse_argv, parts};
use services_sdk::Check;
use services_sdk::lang::curl::quote;
use services_sdk::lang::key_value;

/// `ssh` options that take a value in the next word.
const SSH_VALUE_FLAGS: &str = "BbcDEeFIiJLlmOopQRSWw";

const SHELLS: [&str; 6] = ["sh", "bash", "zsh", "dash", "ksh", "fish"];

fn is_ssh(program: &str) -> bool {
    program.rsplit('/').next() == Some("ssh")
}

fn takes_value(flag: &str) -> bool {
    let mut chars = flag.chars();
    chars.next() == Some('-')
        && chars
            .next()
            .is_some_and(|c| SSH_VALUE_FLAGS.contains(c) && chars.next().is_none())
}

/// A word as it is written in the `#target` line.
fn target_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if plain { word.into() } else { quote(word) }
}

/// Whether the words are a bare shell reading its script from the last argument.
fn local_shell(argv: &[String]) -> bool {
    argv.len() == 2
        && SHELLS.contains(&argv[0].rsplit('/').next().unwrap_or_default())
        && argv[1].starts_with('-')
        && argv[1].ends_with('c')
}

/// One option per line; a flag keeps its value on its line, words are quoted.
fn lines(program: &str, args: &[String], command: &str) -> String {
    let mut lines = vec![program.to_owned()];
    let mut at = 0;
    while at < args.len() {
        let word = &args[at];
        let mut line = if word.starts_with('-') {
            word.clone()
        } else {
            quote(word)
        };
        if takes_value(word)
            && let Some(value) = args.get(at + 1)
        {
            line = format!("{line} {}", quote(value));
            at += 1;
        }
        lines.push(format!("  {line}"));
        at += 1;
    }
    lines.push(format!("  {}", quote(command)));
    lines.join(" \\\n")
}

/// The command line of a check with its variables resolved. `#metadata` becomes an `export`
/// prefix of the command, as a run does.
pub fn export(check: &Check) -> Result<String, String> {
    let (endpoint, command) = parts(check);
    let argv = parse_argv(endpoint)?;
    let Some((program, args)) = argv.split_first() else {
        return Err("#target must not be empty".into());
    };
    if command.trim().is_empty() {
        return Err("command is required".into());
    }
    let env = key_value::pairs(check.text_of("metadata"));
    let command = build_command(command, &env);
    if local_shell(&argv) {
        return Ok(command);
    }
    Ok(lines(program, args, &command))
}

/// Removes backslash-newline continuations outside single quotes, which keep them.
fn join_lines(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    let mut single = false;
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                single = !single;
                out.push(c);
            }
            '\\' if !single && chars.peek() == Some(&'\n') => {
                chars.next();
                out.push(' ');
            }
            '\\' if !single && chars.peek() == Some(&'\r') => {
                chars.next();
                chars.next_if_eq(&'\n');
                out.push(' ');
            }
            '\\' if !single => {
                out.push(c);
                out.extend(chars.next());
            }
            _ => out.push(c),
        }
    }
    out
}

/// A check from an `ssh` command line; any other text runs in the local shell.
pub fn import(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("The command is empty".into());
    }
    let first = text.split_whitespace().next().unwrap_or_default();
    if !is_ssh(first) {
        return Ok(format!("#target\nbash -c\n#payload\n{text}"));
    }
    let words =
        parse_argv(&join_lines(text)).map_err(|error| error.replace("#target", "the command"))?;
    let mut target = vec![words[0].clone()];
    let mut at = 1;
    let mut host = false;
    while at < words.len() {
        let word = &words[at];
        if word == "--" {
            at += 1;
            continue;
        }
        if !host && word.starts_with('-') {
            target.push(word.clone());
            if takes_value(word)
                && let Some(value) = words.get(at + 1)
            {
                target.push(value.clone());
                at += 1;
            }
            at += 1;
            continue;
        }
        if host {
            break;
        }
        host = true;
        target.push(word.clone());
        at += 1;
    }
    if !host {
        return Err("ssh needs a host".into());
    }
    let command = words[at..].join(" ");
    if command.trim().is_empty() {
        return Err("ssh needs a command to run: ssh host 'command'".into());
    }
    let target: Vec<_> = target.iter().map(|word| target_word(word)).collect();
    Ok(format!(
        "#target\n{}\n#payload\n{command}",
        target.join(" ")
    ))
}
