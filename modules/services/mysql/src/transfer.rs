//! Export and import as a `mysql` command line: the `#target` URL becomes connection
//! options, a password the `MYSQL_PWD` environment variable.

use services_sdk::Check;
use services_sdk::lang::curl::{quote, shell_words};

const SCHEME: &str = "mysql://";

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// A `mysql` command line for a check.
pub fn export(check: &Check) -> Result<String, String> {
    let url = check.text_of("target").trim();
    let rest = url
        .get(..SCHEME.len())
        .filter(|scheme| scheme.eq_ignore_ascii_case(SCHEME))
        .map(|_| &url[SCHEME.len()..])
        .ok_or("#target must be a mysql:// connection string")?;
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, database) = rest.split_once('/').unwrap_or((rest, ""));
    let (credentials, address) = authority.rsplit_once('@').unwrap_or(("", authority));
    let (user, password) = credentials.split_once(':').unwrap_or((credentials, ""));
    let (host, port) = address.rsplit_once(':').unwrap_or((address, ""));
    if host.is_empty() {
        return Err("#target needs a host".into());
    }
    let sql = check.text_of("payload").trim();
    if sql.is_empty() {
        return Err("SQL query is required".into());
    }
    let mut head = String::new();
    if !password.is_empty() {
        head = format!("MYSQL_PWD={} ", quote(&decode(password)));
    }
    let mut lines = vec![format!("{head}mysql")];
    lines.push(format!("  --host={}", quote(host)));
    if !port.is_empty() {
        lines.push(format!("  --port={port}"));
    }
    if !user.is_empty() {
        lines.push(format!("  --user={}", quote(&decode(user))));
    }
    if !database.is_empty() {
        lines.push(format!("  --database={}", quote(&decode(database))));
    }
    let secure = query.split('&').any(|pair| {
        pair.split_once('=')
            .is_some_and(|(key, value)| key == "require_ssl" && value.eq_ignore_ascii_case("true"))
    });
    if secure {
        lines.push("  --ssl-mode=REQUIRED".into());
    }
    lines.push("  --table".into());
    lines.push(format!("  --execute={}", quote(sql)));
    Ok(lines.join(" \\\n"))
}

/// A check from a `mysql` command line, in one line or continued over several.
pub fn import(command: &str) -> Result<String, String> {
    let words = shell_words(command)?;
    let start = words
        .iter()
        .position(|word| !is_assignment(word))
        .ok_or("Command must start with \"mysql\"")?;
    if words[start] != "mysql" {
        return Err("Command must start with \"mysql\"".into());
    }
    let mut password = words[..start]
        .iter()
        .find_map(|word| word.strip_prefix("MYSQL_PWD="))
        .map(str::to_owned);
    let (mut host, mut port, mut user, mut database) = (None, None, None, None);
    let (mut sql, mut secure, mut vertical) = (None, false, false);
    let mut uri = None;
    let mut i = start + 1;
    while i < words.len() {
        let word = &words[i];
        i += 1;
        if let Some(long) = word.strip_prefix("--") {
            let (name, attached) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (long, None),
            };
            let takes = matches!(
                name,
                "host" | "port" | "user" | "database" | "execute" | "exec" | "ssl-mode"
            );
            let value = match attached {
                Some(value) => Some(value),
                None if takes => {
                    i += 1;
                    words.get(i - 1).cloned()
                }
                None => None,
            };
            let value = value.unwrap_or_default();
            match name {
                "host" => host = Some(value),
                "port" => port = Some(value),
                "user" => user = Some(value),
                "database" => database = Some(value),
                "execute" | "exec" => sql = Some(value),
                "password" => password = Some(value),
                "ssl-mode" => secure = !value.eq_ignore_ascii_case("DISABLED"),
                "ssl" => secure = true,
                "vertical" => vertical = true,
                _ => {}
            }
        } else if word.len() > 1 && word.starts_with('-') {
            let (name, attached) = word[1..].split_at(1);
            let takes = matches!(name, "h" | "P" | "u" | "D" | "e");
            let value = if !attached.is_empty() || !takes {
                attached.to_owned()
            } else {
                i += 1;
                words.get(i - 1).cloned().unwrap_or_default()
            };
            match name {
                "h" => host = Some(value),
                "P" => port = Some(value),
                "u" => user = Some(value),
                "D" => database = Some(value),
                "e" => sql = Some(value),
                "p" if !value.is_empty() => password = Some(value),
                "E" => vertical = true,
                _ => {}
            }
        } else if word.to_ascii_lowercase().starts_with(SCHEME) {
            uri = Some(word.clone());
        } else if database.is_none() {
            database = Some(word.clone());
        }
    }
    let sql = sql
        .map(|sql| sql.trim().to_owned())
        .filter(|sql| !sql.is_empty())
        .ok_or("The mysql command needs a query: --execute '<SQL>'")?;
    let target = match uri {
        Some(uri) => uri,
        None => {
            let mut target = String::from(SCHEME);
            let user = user.unwrap_or_default();
            let password = password.unwrap_or_default();
            if !user.is_empty() || !password.is_empty() {
                target.push_str(&encode(&user));
                if !password.is_empty() {
                    target.push(':');
                    target.push_str(&encode(&password));
                }
                target.push('@');
            }
            target.push_str(&host.filter(|h| !h.is_empty()).unwrap_or("localhost".into()));
            if let Some(port) = port.filter(|port| !port.is_empty()) {
                target.push(':');
                target.push_str(&port);
            }
            if let Some(database) = database.filter(|name| !name.is_empty()) {
                target.push('/');
                target.push_str(&encode(&database));
            }
            if secure {
                target.push_str("?require_ssl=true");
            }
            target
        }
    };
    let sql = if vertical && !sql.ends_with("\\G") {
        format!("{}\\G", sql.trim_end_matches(';'))
    } else {
        sql
    };
    Ok(format!("#target\n{target}\n#payload\n{sql}"))
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}
