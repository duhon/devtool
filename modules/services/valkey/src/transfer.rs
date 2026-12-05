//! Export and import as a `valkey-cli` command line: the endpoint becomes connection options
//! and `#action` the command with each argument quoted.

use crate::config::{Connection, Plan};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use services_sdk::Check;
use services_sdk::lang::curl::{quote, shell_words};

/// A `valkey-cli` command line for a check.
pub fn export(check: &Check) -> Result<String, String> {
    let plan = Plan::from_check(check, true)?;
    let connection = Connection::parse(&plan)?;
    let request = &connection.request;
    let host = request.host.as_str();
    let mut lines = vec!["valkey-cli".to_owned(), format!("  --host {}", quote(host))];
    lines.push(format!("  --port {}", request.port));
    match connection.auth.as_deref() {
        Some([_, password]) => lines.push(format!("  --pass {}", quote(password))),
        Some([_, user, password]) => {
            lines.push(format!("  --user {}", quote(user)));
            lines.push(format!("  --pass {}", quote(password)));
        }
        _ => {}
    }
    if connection.database != 0 {
        lines.push(format!("  -n {}", connection.database));
    }
    if request.tls {
        lines.push("  --tls".into());
        if let Some(pem) = &request.ca_pem {
            lines.push(format!(
                "  --cacert <(printf '%s\\n' {})",
                quote(pem.trim())
            ));
        }
    }
    let (name, rest) = plan.args.split_first().expect("a command name");
    let mut command = vec![word(name)];
    command.extend(rest.iter().map(|arg| quote(arg)));
    lines.push(format!("  {}", command.join(" ")));
    Ok(lines.join(" \\\n"))
}

fn word(text: &str) -> String {
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
    {
        text.into()
    } else {
        quote(text)
    }
}

/// A command argument in `#action`: bare when plain, else single-quoted.
fn argument(text: &str) -> String {
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ":_-./,@%+=".contains(c))
    {
        text.into()
    } else {
        quote(text)
    }
}

fn encode(text: &str) -> String {
    utf8_percent_encode(text, NON_ALPHANUMERIC).to_string()
}

/// Flags that take a value, apart from those mapped to the endpoint.
const VALUED: [&str; 18] = [
    "-r",
    "-i",
    "-d",
    "-D",
    "-s",
    "-x",
    "--cacert",
    "--cacertdir",
    "--cert",
    "--key",
    "--sni",
    "--tls-ciphers",
    "--tls-ciphersuites",
    "--user",
    "--pipe-timeout",
    "--count",
    "--pattern",
    "--keystats-samples",
];

/// A check from a `valkey-cli` or `redis-cli` command line, in one line or continued over several.
pub fn import(command: &str) -> Result<String, String> {
    let words = shell_words(command)?;
    let start = words
        .iter()
        .position(|word| !is_assignment(word))
        .ok_or("Command must start with \"valkey-cli\" or \"redis-cli\"")?;
    if !matches!(words[start].as_str(), "valkey-cli" | "redis-cli") {
        return Err("Command must start with \"valkey-cli\" or \"redis-cli\"".into());
    }
    let mut password = words[..start]
        .iter()
        .find_map(|word| word.strip_prefix("REDISCLI_AUTH="))
        .map(str::to_owned);
    let (mut host, mut port, mut user, mut database, mut uri) = (None, None, None, None, None);
    let mut tls = false;
    let mut i = start + 1;
    while i < words.len() && words[i].starts_with('-') && words[i].len() > 1 {
        let word = &words[i];
        i += 1;
        let (name, attached) = match word.split_once('=').filter(|_| word.starts_with("--")) {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (word.as_str(), None),
        };
        let takes = VALUED.contains(&name)
            || matches!(
                name,
                "-h" | "-p" | "-a" | "-u" | "-n" | "--host" | "--port" | "--pass"
            );
        if name == "--tls" {
            tls = true;
        }
        if !takes {
            continue;
        }
        let value = match attached {
            Some(value) => value,
            None => {
                i += 1;
                words.get(i - 1).cloned().unwrap_or_default()
            }
        };
        match name {
            "-h" | "--host" => host = Some(value),
            "-p" | "--port" => port = Some(value),
            "-a" | "--pass" => password = Some(value),
            "--user" => user = Some(value),
            "-n" => database = Some(value),
            "-u" => uri = Some(value),
            _ => {}
        }
    }
    let args = &words[i..];
    if args.is_empty() {
        return Err("The command needs a Valkey command, for example GET key".into());
    }
    let target = match uri {
        Some(uri) => uri,
        None => {
            let mut target = String::from(if tls { "rediss://" } else { "redis://" });
            match (&user, &password) {
                (Some(user), Some(password)) => {
                    target.push_str(&format!("{}:{}@", encode(user), encode(password)));
                }
                (None, Some(password)) => target.push_str(&format!(":{}@", encode(password))),
                (Some(_), None) => return Err("A username requires a password".into()),
                (None, None) => {}
            }
            let host = host.unwrap_or_else(|| "127.0.0.1".into());
            if host.contains(':') {
                target.push_str(&format!("[{host}]"));
            } else {
                target.push_str(&host);
            }
            if let Some(port) = port {
                target.push_str(&format!(":{port}"));
            }
            if let Some(database) = database.filter(|n| n != "0") {
                target.push_str(&format!("/{database}"));
            }
            target
        }
    };
    let action = if args.iter().any(|arg| arg.contains('\n')) {
        serde_json::to_string(args).expect("strings")
    } else {
        args.iter()
            .map(|arg| argument(arg))
            .collect::<Vec<_>>()
            .join(" ")
    };
    Ok(format!("#target\n{target}\n#action\n{action}"))
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}
