//! Export and import as a `kcat` command line.

use crate::action::{self, broker};
use kafka_contract::Start;
use services_sdk::{
    Check,
    lang::{curl, key_value},
};

const MULTILINE_DELIMITER: &str = "\\x1e";

fn no_equivalent(command: &str) -> String {
    format!("{command} has no kcat equivalent")
}

fn topic(words: &[String]) -> Result<String, String> {
    let word = words.get(1).ok_or("Missing topic in #action")?;
    let name = word.strip_prefix('/').unwrap_or(word);
    if name.is_empty() {
        return Err("Topic name is required".into());
    }
    Ok(name.into())
}

fn number<T: std::str::FromStr>(words: &[String], at: usize, what: &str) -> Result<T, String> {
    words
        .get(at)
        .and_then(|word| word.parse().ok())
        .ok_or_else(|| format!("Invalid {what}"))
}

/// A kcat `-o` value.
fn offset(start: &Start) -> String {
    match start {
        Start::Beginning => "beginning".into(),
        Start::End => "end".into(),
        Start::Last(count) => format!("-{count}"),
        Start::Offset(offset) => offset.to_string(),
        Start::Timestamp(millis) => format!("s@{millis}"),
    }
}

/// The options that map to `-X` properties; Console-only options are skipped.
fn properties(options: &str) -> Result<Vec<(String, String)>, String> {
    let mut properties = Vec::new();
    for (name, value) in key_value::pairs(options) {
        let property = match name.to_ascii_lowercase().as_str() {
            "format" | "timeout" | "max-bytes" | "scan-limit" | "transform" | "repeat"
            | "repeat-until" | "payload-encoding" => {
                if name.eq_ignore_ascii_case("payload-encoding")
                    && !matches!(value.to_ascii_lowercase().as_str(), "text" | "json")
                {
                    return Err("Payload-Encoding base64 has no kcat equivalent".into());
                }
                continue;
            }
            "isolation" => {
                if value.eq_ignore_ascii_case("read-uncommitted") {
                    ("isolation.level", "read_uncommitted".into())
                } else {
                    continue;
                }
            }
            "security-protocol" => ("security.protocol", value.to_ascii_lowercase()),
            "sasl-mechanism" => ("sasl.mechanisms", value.to_ascii_uppercase()),
            "sasl-username" => ("sasl.username", value),
            "sasl-password" => ("sasl.password", value),
            "ca-pem" => ("ssl.ca.pem", value),
            "certificate-pem" => ("ssl.certificate.pem", value),
            "key-pem" => ("ssl.key.pem", value),
            "sasl-token" => return Err("Sasl-Token has no kcat equivalent".into()),
            "tombstone" => {
                if value.eq_ignore_ascii_case("true") {
                    return Err("Tombstone has no kcat equivalent".into());
                }
                continue;
            }
            _ => return Err(format!("Unknown Kafka option {name:?}")),
        };
        properties.push((property.0.to_owned(), property.1));
    }
    Ok(properties)
}

/// A `kcat` command line for a check.
pub fn export(check: &Check) -> Result<String, String> {
    let brokers = check
        .text_of("target")
        .split(',')
        .map(broker)
        .filter(|address| !address.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    if brokers.is_empty() {
        return Err("#target needs at least one broker".into());
    }
    let words = action::words(check.text_of("action"))?;
    let command = words
        .first()
        .map(|word| word.to_ascii_uppercase())
        .unwrap_or_else(|| "TOPICS".into());
    let mut parts = vec![format!("-b {}", curl::quote(&brokers))];
    let mut body = None;
    let mut metadata = Vec::new();
    match command.as_str() {
        "BROKERS" | "TOPICS" | "DESCRIBE" => {
            parts.push("-L".into());
            if command == "DESCRIBE" {
                parts.push(format!("-t {}", curl::quote(&topic(&words)?)));
            }
            let rest = if command == "DESCRIBE" { 2 } else { 1 };
            if words.len() > rest
                && !(words.len() == rest + 2 && words[rest].eq_ignore_ascii_case("LIMIT"))
            {
                return Err(format!("Unexpected arguments after {command}"));
            }
        }
        "READ" | "TAIL" => {
            parts.push("-C".into());
            parts.push(format!("-t {}", curl::quote(&topic(&words)?)));
            let mut partition = None;
            let mut start = if command == "TAIL" {
                Start::End
            } else {
                Start::Last(20)
            };
            let mut limit: u64 = if command == "READ" { 20 } else { 100 };
            let mut at = 2;
            while at < words.len() {
                let clause = words[at].to_ascii_uppercase();
                at += 1;
                match clause.as_str() {
                    "PARTITION" | "PARTITIONS" => {
                        partition = Some(number::<i32>(&words, at, "partition")?);
                        at += 1;
                        if words.get(at).is_some_and(|word| word == ",") {
                            return Err("kcat reads one partition at a time".into());
                        }
                    }
                    "FROM" => start = action::start(&words, &mut at)?,
                    "LIMIT" => {
                        limit = number(&words, at, "limit")?;
                        at += 1;
                    }
                    "WHERE" => {
                        return Err(
                            "WHERE has no kcat equivalent; filter the output with grep".into()
                        );
                    }
                    _ => return Err(format!("Unexpected {clause} in {command}")),
                }
            }
            if let Some(partition) = partition {
                parts.push(format!("-p {partition}"));
            }
            parts.push(format!("-o {}", curl::quote(&offset(&start))));
            parts.push(format!("-c {limit}"));
            if command == "READ" {
                parts.push("-e".into());
            }
        }
        "PRODUCE" => {
            parts.push("-P".into());
            parts.push(format!("-t {}", curl::quote(&topic(&words)?)));
            match words.len() {
                2 => {}
                4 if words[2].eq_ignore_ascii_case("PARTITION") => {
                    parts.push(format!("-p {}", number::<i32>(&words, 3, "partition")?));
                }
                _ => return Err("Unexpected arguments after PRODUCE".into()),
            }
            for (name, value) in key_value::pairs(check.text_of("metadata")) {
                metadata.push(match name.to_ascii_lowercase().as_str() {
                    "key" => format!("-k {}", curl::quote(&value)),
                    "header" => format!("-H {}", curl::quote(&value)),
                    "null-header" => format!("-H {}", curl::quote(&value)),
                    _ => return Err(format!("{name} has no kcat equivalent")),
                });
            }
            let payload = check.text_of("payload");
            let text = payload.strip_suffix('\n').unwrap_or(payload);
            if text.is_empty() {
                return Err("PRODUCE needs a #payload for kcat".into());
            }
            if text.contains('\n') {
                parts.push(format!("-D {}", curl::quote(MULTILINE_DELIMITER)));
            }
            body = Some(text.to_owned());
        }
        _ => return Err(no_equivalent(&command)),
    }
    parts.extend(metadata);
    for (name, value) in properties(check.text_of("options"))? {
        parts.push(format!("-X {}", curl::quote(&format!("{name}={value}"))));
    }
    let mut lines = vec!["kcat".to_owned()];
    lines.extend(parts.into_iter().map(|part| format!("  {part}")));
    let mut text = lines.join(" \\\n");
    if let Some(body) = body {
        let mut tag = "EOF".to_owned();
        while body.lines().any(|line| line == tag) {
            tag.push('_');
        }
        text.push_str(&format!(" <<'{tag}'\n{body}\n{tag}"));
    }
    Ok(text)
}

/// The command and the heredoc body of a command line that has one.
fn heredoc(text: &str) -> Result<(String, Option<String>), String> {
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let Some(at) = line.find("<<") else { continue };
        let rest = line[at + 2..].trim_start_matches('-').trim_start();
        let word = rest.split_whitespace().next().unwrap_or("");
        let tag = word.trim_matches(['\'', '"']);
        if tag.is_empty() {
            continue;
        }
        let end = lines[i + 1..]
            .iter()
            .position(|line| line.trim_end() == tag)
            .map(|offset| i + 1 + offset)
            .ok_or("Unterminated heredoc")?;
        let mut command: Vec<String> = lines[..i].iter().map(|line| (*line).into()).collect();
        let after = rest[rest.find(word).unwrap_or(0) + word.len()..].trim();
        command.push(format!("{} {after}", &line[..at]));
        command.extend(lines[end + 1..].iter().map(|line| (*line).into()));
        return Ok((command.join("\n"), Some(lines[i + 1..end].join("\n"))));
    }
    Ok((text.to_owned(), None))
}

/// The payload of an `echo`/`printf` that feeds the command, and the words of the command.
fn piped(words: Vec<String>) -> Result<(Vec<String>, Option<String>), String> {
    let Some(bar) = words.iter().position(|word| word == "|") else {
        return Ok((words, None));
    };
    let payload = match &words[..bar] {
        [echo, text] if echo == "echo" => text.clone(),
        [echo, flag, text] if echo == "echo" && flag == "-n" => text.clone(),
        [printf, format, text] if printf == "printf" && format.starts_with("%s") => text.clone(),
        _ => return Err("Only echo or printf may feed kcat".into()),
    };
    Ok((words[bar + 1..].to_vec(), Some(payload)))
}

/// A check from a `kcat` command line.
pub fn import(command: &str) -> Result<String, String> {
    let (command, body) = heredoc(command)?;
    let (words, pipe) = piped(curl::shell_words(&command)?)?;
    if body.is_some() && pipe.is_some() {
        return Err("Give the payload once, by heredoc or by pipe".into());
    }
    let payload = body.or(pipe);
    if !words
        .first()
        .is_some_and(|word| word == "kcat" || word == "kafkacat")
    {
        return Err("Command must start with \"kcat\"".into());
    }
    let mut mode = None;
    let (mut brokers, mut topic, mut partition, mut start, mut limit) =
        (None, None, None, None, None);
    let (mut key, mut headers, mut properties) = (None, Vec::new(), Vec::new());
    let (mut exit, mut delimiter) = (false, false);
    let mut args = Vec::new();
    for word in &words[1..] {
        if word.len() > 2
            && word.starts_with('-')
            && word[1..].chars().all(|c| "CPLequ".contains(c))
        {
            args.extend(word[1..].chars().map(|c| format!("-{c}")));
        } else {
            args.push(word.clone());
        }
    }
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        if matches!(flag, "-L" | "-C" | "-P") {
            if mode.replace(flag.chars().nth(1).unwrap_or('L')).is_some() {
                return Err("Use one of -L, -C and -P".into());
            }
        } else if flag == "-e" {
            exit = true;
        } else if matches!(flag, "-q" | "-u") {
        } else if matches!(
            flag,
            "-b" | "-t" | "-p" | "-o" | "-c" | "-k" | "-H" | "-X" | "-D"
        ) {
            i += 1;
            let value = args
                .get(i)
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))?;
            match flag {
                "-b" => brokers = Some(value),
                "-t" => topic = Some(value),
                "-p" => partition = Some(value.parse::<i32>().map_err(|_| "Invalid -p partition")?),
                "-o" => start = Some(import_start(&value)?),
                "-c" => limit = Some(value.parse::<u64>().map_err(|_| "Invalid -c count")?),
                "-k" => key = Some(value),
                "-H" => headers.push(value),
                "-D" => {
                    if value != MULTILINE_DELIMITER {
                        return Err(format!("Delimiter {value:?} is not supported"));
                    }
                    delimiter = true;
                }
                _ => properties.push(import_property(&value)?),
            }
        } else {
            return Err(format!("Unsupported kcat argument {flag:?}"));
        }
        i += 1;
    }
    let brokers = brokers.ok_or("kcat needs -b brokers")?;
    let quoted = |name: &str| {
        if name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        {
            format!("/{name}")
        } else {
            format!("'/{}'", name.replace('\'', "''"))
        }
    };
    let mut metadata = Vec::new();
    let action = match mode.ok_or("Specify -L, -C or -P")? {
        'L' => {
            if partition.is_some() || start.is_some() || limit.is_some() || payload.is_some() {
                return Err("-p, -o, -c and payloads do not apply to -L".into());
            }
            match &topic {
                Some(name) => format!("DESCRIBE {}", quoted(name)),
                None => "TOPICS".into(),
            }
        }
        'C' => {
            if payload.is_some() || delimiter {
                return Err("-C takes no payload or -D".into());
            }
            let name = topic.ok_or("-C needs -t topic")?;
            let mut action = format!("{} {}", if exit { "READ" } else { "TAIL" }, quoted(&name));
            if let Some(partition) = partition {
                action.push_str(&format!(" PARTITION {partition}"));
            }
            action.push_str(&format!(" FROM {}", start.unwrap_or_else(|| "END".into())));
            if let Some(limit) = limit {
                action.push_str(&format!(" LIMIT {limit}"));
            }
            action
        }
        _ => {
            if start.is_some() || limit.is_some() || exit {
                return Err("-o, -c and -e do not apply to -P".into());
            }
            let name = topic.ok_or("-P needs -t topic")?;
            if let Some(key) = key {
                metadata.push(format!("Key: {key}"));
            }
            for header in headers {
                metadata.push(match header.split_once('=') {
                    Some(_) => format!("Header: {header}"),
                    None => format!("Null-Header: {header}"),
                });
            }
            if payload.is_none() {
                return Err("-P needs a payload by heredoc or pipe".into());
            }
            let mut action = format!("PRODUCE {}", quoted(&name));
            if let Some(partition) = partition {
                action.push_str(&format!(" PARTITION {partition}"));
            }
            action
        }
    };
    let mut sections = vec![format!("#target\n{brokers}"), format!("#action\n{action}")];
    if !metadata.is_empty() {
        sections.push(format!("#metadata\n{}", metadata.join("\n")));
    }
    if !properties.is_empty() {
        let lines: Vec<_> = properties
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect();
        sections.push(format!("#options\n{}", lines.join("\n")));
    }
    if let Some(payload) = payload {
        sections.push(format!("#payload\n{payload}"));
    }
    Ok(sections.join("\n"))
}

fn import_start(value: &str) -> Result<String, String> {
    match value {
        "beginning" => Ok("BEGINNING".into()),
        "end" => Ok("END".into()),
        _ => {
            if let Some(millis) = value.strip_prefix("s@") {
                let millis: i64 = millis.parse().map_err(|_| "Invalid -o timestamp")?;
                return Ok(format!("TIMESTAMP {millis}"));
            }
            match value.parse::<i64>() {
                Ok(count) if count < 0 => Ok(format!("LAST {}", count.unsigned_abs())),
                Ok(offset) => Ok(format!("OFFSET {offset}")),
                Err(_) => Err(format!("Unsupported -o value {value:?}")),
            }
        }
    }
}

fn import_property(value: &str) -> Result<(&'static str, String), String> {
    let (name, setting) = value.split_once('=').ok_or("-X takes property=value")?;
    let setting = setting.to_owned();
    Ok(match name {
        "security.protocol" => ("Security-Protocol", setting),
        "sasl.mechanism" | "sasl.mechanisms" => ("Sasl-Mechanism", setting),
        "sasl.username" => ("Sasl-Username", setting),
        "sasl.password" => ("Sasl-Password", setting),
        "ssl.ca.pem" => ("Ca-Pem", setting),
        "ssl.certificate.pem" => ("Certificate-Pem", setting),
        "ssl.key.pem" => ("Key-Pem", setting),
        "isolation.level" => ("Isolation", setting.replace('_', "-")),
        _ => return Err(format!("Unsupported -X property {name:?}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use services_sdk::wire::Section;

    fn check(text: &str) -> Check {
        let mut sections: Vec<Section> = Vec::new();
        for (line, text) in text.split('\n').enumerate() {
            if let Some(name) = text.strip_prefix('#') {
                sections.push(Section {
                    name: name.into(),
                    text: String::new(),
                    line: line as u32,
                });
            } else if let Some(section) = sections.last_mut() {
                if !section.text.is_empty() {
                    section.text.push('\n');
                }
                section.text.push_str(text);
            }
        }
        Check {
            service: "kafka".into(),
            text: text.into(),
            sections,
            ..Check::default()
        }
    }

    fn export_text(text: &str) -> Result<String, String> {
        export(&check(text))
    }

    #[test]
    fn exports_read_exactly() {
        let text = "#target\nkafka.example:9092\n#action\nREAD /orders PARTITION 2 FROM LAST 5 LIMIT 10\n#options\nSecurity-Protocol: SASL_SSL\nSasl-Mechanism: scram-sha-512\nSasl-Username: alice\nSasl-Password: it's";
        assert_eq!(
            export_text(text).unwrap(),
            "kcat \\\n  -b 'kafka.example:9092' \\\n  -C \\\n  -t 'orders' \\\n  -p 2 \\\n  -o '-5' \\\n  -c 10 \\\n  -e \\\n  -X 'security.protocol=sasl_ssl' \\\n  -X 'sasl.mechanisms=SCRAM-SHA-512' \\\n  -X 'sasl.username=alice' \\\n  -X 'sasl.password=it'\\''s'"
        );
    }

    #[test]
    fn exports_modes() {
        assert_eq!(
            export_text("#target\nkafka://kafka.example:9092,b.example:9092\n#action\nTOPICS")
                .unwrap(),
            "kcat \\\n  -b 'kafka.example:9092,b.example:9092' \\\n  -L"
        );
        assert_eq!(
            export_text("#target\nkafka.example:9092\n#action\nDESCRIBE /orders").unwrap(),
            "kcat \\\n  -b 'kafka.example:9092' \\\n  -L \\\n  -t 'orders'"
        );
        assert_eq!(
            export_text("#target\nkafka.example:9092\n#action\nTAIL /orders FROM TIMESTAMP 1700000000000\n#options\nIsolation: read-uncommitted").unwrap(),
            "kcat \\\n  -b 'kafka.example:9092' \\\n  -C \\\n  -t 'orders' \\\n  -o 's@1700000000000' \\\n  -c 100 \\\n  -X 'isolation.level=read_uncommitted'"
        );
    }

    #[test]
    fn exports_produce_with_heredoc() {
        let text = "#target\nkafka.example:9092\n#action\nPRODUCE /orders PARTITION 1\n#metadata\nKey: order-1\nHeader: type=created\nNull-Header: flag\n#payload\n{\n  \"id\": 1\n}";
        assert_eq!(
            export_text(text).unwrap(),
            "kcat \\\n  -b 'kafka.example:9092' \\\n  -P \\\n  -t 'orders' \\\n  -p 1 \\\n  -D '\\x1e' \\\n  -k 'order-1' \\\n  -H 'type=created' \\\n  -H 'flag' <<'EOF'\n{\n  \"id\": 1\n}\nEOF"
        );
    }

    #[test]
    fn imports_multiline_and_one_line_forms() {
        let expected = "#target\nkafka.example:9092\n#action\nREAD /orders PARTITION 2 FROM LAST 5 LIMIT 10\n#options\nSecurity-Protocol: sasl_ssl";
        assert_eq!(
            import("kcat \\\n  -b 'kafka.example:9092' \\\n  -C -t orders -p 2 \\\n  -o -5 -c 10 -e \\\n  -X security.protocol=sasl_ssl").unwrap(),
            expected
        );
        assert_eq!(
            import("kcat -b kafka.example:9092 -Ce -t orders -p 2 -o -5 -c 10 -X security.protocol=sasl_ssl").unwrap(),
            expected
        );
        assert_eq!(
            import("kcat -b kafka.example:9092 -C -t orders -o s@5").unwrap(),
            "#target\nkafka.example:9092\n#action\nTAIL /orders FROM TIMESTAMP 5"
        );
        assert_eq!(
            import("kcat -b kafka.example:9092 -L").unwrap(),
            "#target\nkafka.example:9092\n#action\nTOPICS"
        );
        assert_eq!(
            import("echo 'hello' | kcat -b kafka.example:9092 -P -t orders -k k1 -H a=b -H flag")
                .unwrap(),
            "#target\nkafka.example:9092\n#action\nPRODUCE /orders\n#metadata\nKey: k1\nHeader: a=b\nNull-Header: flag\n#payload\nhello"
        );
    }

    #[test]
    fn round_trips() {
        for text in [
            "#target\nkafka.example:9092\n#action\nREAD /orders FROM OFFSET 7 LIMIT 3",
            "#target\nkafka.example:9092\n#action\nTAIL /orders PARTITION 0 FROM END LIMIT 100\n#options\nSecurity-Protocol: ssl",
            "#target\nkafka.example:9092\n#action\nDESCRIBE /orders",
            "#target\nkafka.example:9092\n#action\nPRODUCE /orders\n#metadata\nKey: k\nHeader: a=b\n#payload\n{\n  \"id\": 1\n}",
            "#target\nkafka.example:9092\n#action\nPRODUCE /orders\n#payload\nhello",
        ] {
            assert_eq!(import(&export_text(text).unwrap()).unwrap(), text);
        }
    }

    #[test]
    fn rejects_what_kcat_cannot_say() {
        for (action, extra, message) in [
            ("LAG /group", "", "LAG has no kcat equivalent"),
            ("CREATE /orders", "", "CREATE has no kcat equivalent"),
            ("OFFSETS /orders", "", "OFFSETS has no kcat equivalent"),
            (
                "READ /orders WHERE KEY = 'a'",
                "",
                "WHERE has no kcat equivalent",
            ),
            ("READ /orders PARTITIONS 1,2", "", "one partition"),
            ("PRODUCE /orders", "", "needs a #payload"),
            (
                "READ /orders",
                "\n#options\nSasl-Token: t",
                "Sasl-Token has no kcat",
            ),
        ] {
            let error = export_text(&format!(
                "#target\nkafka.example:9092\n#action\n{action}{extra}"
            ))
            .unwrap_err();
            assert!(error.contains(message), "{action}: {error}");
        }
        for command in [
            "kcat -b kafka.example:9092 -C -t orders -J",
            "kcat -b kafka.example:9092 -C -t orders -o stored",
            "kcat -b kafka.example:9092 -C -t orders -X queued.min.messages=1",
            "kcat -b kafka.example:9092 -P -t orders",
            "kcat -t orders -C",
            "kcat -b kafka.example:9092 -C",
            "curl https://example.test",
        ] {
            assert!(import(command).is_err(), "{command}");
        }
    }
}
