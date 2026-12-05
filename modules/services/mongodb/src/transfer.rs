//! Export and import as a `mongosh` command line: the connection string, then the command
//! as a shell expression (`db.items.find(…)`, or `db.runCommand(…)` for any other command).

use crate::action;
use crate::config::Connection;
use crate::value;
use serde_json::{Map, Value, json};
use services_sdk::Check;
use services_sdk::lang::curl::{quote, shell_words};

const EXTENDED: [&str; 13] = [
    "$oid",
    "$date",
    "$numberLong",
    "$numberInt",
    "$numberDecimal",
    "$numberDouble",
    "$regularExpression",
    "$binary",
    "$timestamp",
    "$minKey",
    "$maxKey",
    "$uuid",
    "$symbol",
];

/// A `mongosh` command line for a check.
pub fn export(check: &Check) -> Result<String, String> {
    let connection = Connection::parse(
        check.text_of("target"),
        check.text_of("metadata"),
        check.text_of("options"),
    )?;
    let (collection, name, payload) = (
        check.text_of("collection").trim(),
        check.text_of("action").trim(),
        check.text_of("payload").trim(),
    );
    let statement = action::build(collection, name, payload)?;
    let expression = match method(collection, name, payload)? {
        Some(expression) => expression,
        None => {
            let mut command = statement.command;
            plain_ints(&mut command);
            format!("db.runCommand({})", literal(&command, 60))
        }
    };
    let db = match statement.database {
        Some(database) if database != connection.database => {
            format!("db.getSiblingDB({})", quote_js(&database))
        }
        _ => "db".into(),
    };
    let expression = expression.replacen("db", &db, 1);
    Ok(format!(
        "mongosh {} \\\n  --quiet \\\n  --eval {}",
        quote(&connection.uri),
        quote(&expression)
    ))
}

/// The shell method of the common commands whose payload maps onto it one to one.
fn method(collection: &str, action: &str, payload: &str) -> Result<Option<String>, String> {
    let mut payload = match payload {
        "" => Value::Object(Map::new()),
        text => value::parse(text).map_err(|error| format!("Invalid payload: {error}"))?,
    };
    plain_ints(&mut payload);
    let only = |keys: &[&str]| {
        payload
            .as_object()
            .is_some_and(|map| map.keys().all(|key| keys.contains(&key.as_str())))
    };
    let target = format!("db.{}", collection_access(collection));
    Ok(match action.to_ascii_lowercase().as_str() {
        "find" if only(&["filter", "projection", "sort", "limit", "skip"]) => {
            let mut args = vec![];
            if let Some(projection) = payload.get("projection") {
                let filter = payload.get("filter").cloned().unwrap_or(json!({}));
                args = vec![literal(&filter, 60), literal(projection, 60)];
            } else if let Some(filter) = payload.get("filter") {
                args.push(literal(filter, 60));
            }
            let mut text = format!("{target}.find({})", args.join(", "));
            for (key, call) in [("sort", "sort"), ("skip", "skip"), ("limit", "limit")] {
                if let Some(value) = payload.get(key) {
                    text.push_str(&format!(".{call}({})", literal(value, 60)));
                }
            }
            Some(text)
        }
        "aggregate" => match &payload {
            Value::Array(_) => Some(format!("{target}.aggregate({})", literal(&payload, 0))),
            Value::Object(map) if map.len() == 1 && map.contains_key("pipeline") => Some(format!(
                "{target}.aggregate({})",
                literal(&map["pipeline"], 0)
            )),
            _ => None,
        },
        "countdocuments" if only(&["filter"]) => Some(format!(
            "{target}.countDocuments({})",
            payload
                .get("filter")
                .map_or(String::new(), |f| literal(f, 60))
        )),
        _ => None,
    })
}

fn collection_access(collection: &str) -> String {
    let simple = collection
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !collection.starts_with(|c: char| c.is_ascii_digit());
    if simple && !collection.is_empty() {
        collection.to_owned()
    } else {
        format!("getCollection({})", quote_js(collection))
    }
}

fn quote_js(text: &str) -> String {
    serde_json::to_string(text).expect("a string")
}

fn plain_ints(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(Value::String(n)) = map.get("$numberInt")
                    && let Ok(n) = n.parse::<i64>()
                {
                    *value = json!(n);
                    return;
                }
                if let Some(Value::String(n)) = map.get("$numberDouble")
                    && let Ok(n) = n.parse::<f64>()
                    && n.is_finite()
                {
                    *value = json!(n);
                    return;
                }
            }
            map.values_mut().for_each(plain_ints);
        }
        Value::Array(items) => items.iter_mut().for_each(plain_ints),
        _ => {}
    }
}

/// The shell source of a typed value: a constructor, or `EJSON.parse` for the rest.
fn typed(value: &Value) -> Option<String> {
    let map = value.as_object()?;
    if !map.keys().any(|key| EXTENDED.contains(&key.as_str())) {
        return None;
    }
    if let (1, Some((key, Value::String(text)))) = (map.len(), map.iter().next()) {
        let call = match key.as_str() {
            "$oid" => Some("ObjectId"),
            "$date" => Some("ISODate"),
            "$numberLong" => Some("NumberLong"),
            "$numberDecimal" => Some("NumberDecimal"),
            _ => None,
        };
        if let Some(call) = call {
            return Some(format!("{call}({})", quote_js(text)));
        }
    }
    let compact = serde_json::to_string(value).expect("a value");
    let escaped = compact
        .replace('\\', "\\\\")
        .replace('`', "\\`")
        .replace("${", "\\${");
    Some(format!("EJSON.parse(`{escaped}`)"))
}

/// Typed values replaced by placeholder strings, collected in `found`.
fn hollow(value: &Value, found: &mut Vec<String>) -> Value {
    if let Some(source) = typed(value) {
        found.push(source);
        return Value::String(format!("@@{}@@", found.len() - 1));
    }
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), hollow(value, found)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|item| hollow(item, found)).collect()),
        other => other.clone(),
    }
}

/// A value as shell source: compact when it fits `inline` characters, else indented.
fn literal(value: &Value, inline: usize) -> String {
    let mut found = vec![];
    let hollowed = hollow(value, &mut found);
    let compact = serde_json::to_string(&hollowed).expect("a value");
    let mut text = if compact.len() <= inline {
        compact
    } else {
        serde_json::to_string_pretty(&hollowed).expect("a value")
    };
    for (n, source) in found.iter().enumerate() {
        text = text.replace(&format!("\"@@{n}@@\""), source);
    }
    text
}

/// A check from a `mongosh` command line, in one line or continued over several.
pub fn import(command: &str) -> Result<String, String> {
    let words = shell_words(command)?;
    if words.first().map(String::as_str) != Some("mongosh") {
        return Err("Command must start with \"mongosh\"".into());
    }
    let (mut uri, mut eval, mut host, mut port) = (None, None, None, None);
    let (mut user, mut password, mut source, mut database) = (None, None, None, None);
    let mut i = 1;
    while i < words.len() {
        let word = &words[i];
        i += 1;
        let long = word.strip_prefix("--");
        let (name, attached) = match long.and_then(|long| long.split_once('=')) {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (long.unwrap_or(word.as_str()), None),
        };
        let takes = matches!(
            name,
            "--eval"
                | "eval"
                | "host"
                | "port"
                | "username"
                | "password"
                | "db"
                | "authenticationDatabase"
                | "-u"
                | "-p"
                | "-h"
        ) && (long.is_some() || word.len() == 2);
        if !takes {
            if !word.starts_with('-') {
                if word.contains("://") {
                    uri = Some(word.clone());
                } else if word.contains(['/', ':']) {
                    uri = Some(format!("mongodb://{word}"));
                } else {
                    database = Some(word.clone());
                }
            }
            continue;
        }
        let value = match attached {
            Some(value) => value,
            None => {
                i += 1;
                words.get(i - 1).cloned().unwrap_or_default()
            }
        };
        match name.trim_start_matches('-') {
            "eval" => eval = Some(value),
            "host" | "h" => host = Some(value),
            "port" => port = Some(value),
            "username" | "u" => user = Some(value),
            "password" | "p" => password = Some(value),
            "db" => database = Some(value),
            _ => source = Some(value),
        }
    }
    let eval = eval
        .filter(|eval| !eval.trim().is_empty())
        .ok_or("The mongosh command needs --eval '<command>'")?;
    let (collection, action, payload, sibling) = parse_expression(&eval)?;
    let mut target = match uri {
        Some(uri) => uri,
        None => {
            let mut target = String::from("mongodb://");
            if let Some(user) = &user {
                target.push_str(&encode(user));
                if let Some(password) = &password {
                    target.push(':');
                    target.push_str(&encode(password));
                }
                target.push('@');
            }
            target.push_str(host.as_deref().unwrap_or("localhost"));
            if let Some(port) = port {
                target.push(':');
                target.push_str(&port);
            }
            target
        }
    };
    if let Some(source) = source
        && !target.contains("authSource=")
    {
        target.push_str(if target.contains('?') { "&" } else { "?" });
        target.push_str(&format!("authSource={}", encode(&source)));
    }
    let database = database.or(sibling);
    target = with_database(&target, database.as_deref())?;
    let mut sections = vec![format!("#target\n{target}")];
    if !collection.is_empty() {
        sections.push(format!("#collection\n{collection}"));
    }
    sections.push(format!("#action\n{action}"));
    if let Some(payload) = payload {
        sections.push(format!("#payload\n{payload}"));
    }
    Ok(sections.join("\n"))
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

/// The URI with `database` in its path when it has none; a URI without any database is an error.
fn with_database(uri: &str, database: Option<&str>) -> Result<String, String> {
    let (head, query) = uri
        .split_once('?')
        .map_or((uri, None), |(h, q)| (h, Some(q)));
    let rest = head.split_once("://").map_or("", |(_, rest)| rest);
    let present = rest
        .split_once('/')
        .is_some_and(|(_, name)| !name.is_empty());
    if present {
        return Ok(uri.to_owned());
    }
    let database =
        database.ok_or("A database is required: put it in the connection string (…/shop)")?;
    let mut out = format!("{}/{}", head.trim_end_matches('/'), encode(database));
    if let Some(query) = query {
        out.push('?');
        out.push_str(query);
    }
    Ok(out)
}

type Parsed = (String, String, Option<String>, Option<String>);

/// `(collection, action, payload, database)` of a shell expression.
fn parse_expression(source: &str) -> Result<Parsed, String> {
    let mut parser = Parser {
        chars: source.trim().trim_end_matches(';').chars().collect(),
        pos: 0,
    };
    parser.word("db")?;
    let mut sibling = None;
    let mut collection = None;
    let mut calls: Vec<(String, Vec<Value>)> = vec![];
    while parser.peek() == Some('.') {
        parser.pos += 1;
        let name = parser.identifier()?;
        if parser.peek() == Some('(') {
            let args = parser.arguments()?;
            match name.as_str() {
                "getSiblingDB" => sibling = args.first().and_then(Value::as_str).map(str::to_owned),
                "getCollection" => {
                    collection = args.first().and_then(Value::as_str).map(str::to_owned)
                }
                _ => calls.push((name, args)),
            }
        } else if collection.is_none() {
            collection = Some(name);
        } else {
            return Err("Unsupported mongosh expression".into());
        }
    }
    parser.end()?;
    let Some((method, args)) = calls.first().cloned() else {
        return Err("The expression needs a command, for example db.items.find({})".into());
    };
    let arg = |n: usize| args.get(n).cloned();
    let object = |pairs: Vec<(&str, Option<Value>)>| {
        Value::Object(
            pairs
                .into_iter()
                .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value)))
                .collect(),
        )
    };
    let collection_name = collection.clone().unwrap_or_default();
    let need = || -> Result<(), String> {
        if collection_name.is_empty() {
            Err(format!("{method} needs a collection: db.items.{method}(…)"))
        } else {
            Ok(())
        }
    };
    let (action, payload): (&str, Value) = match method.as_str() {
        "find" | "findOne" => {
            need()?;
            let mut payload = object(vec![("filter", arg(0)), ("projection", arg(1))]);
            for (call, call_args) in &calls[1..] {
                match call.as_str() {
                    "sort" | "skip" | "limit" => {
                        payload[call] = call_args.first().cloned().unwrap_or(Value::Null)
                    }
                    "toArray" | "pretty" => {}
                    _ => return Err(format!("Unsupported cursor method {call}")),
                }
            }
            if method == "findOne" {
                payload["limit"] = json!(1);
            }
            ("find", payload)
        }
        "aggregate" => {
            need()?;
            ("aggregate", arg(0).unwrap_or(json!([])))
        }
        "countDocuments" => {
            need()?;
            ("countDocuments", object(vec![("filter", arg(0))]))
        }
        "distinct" => {
            need()?;
            (
                "distinct",
                object(vec![("key", arg(0)), ("filter", arg(1))]),
            )
        }
        "insertOne" | "insertMany" => {
            need()?;
            let documents = match arg(0) {
                Some(Value::Array(documents)) => Value::Array(documents),
                Some(document) => json!([document]),
                None => return Err("insert needs a document".into()),
            };
            ("insert", object(vec![("documents", Some(documents))]))
        }
        "updateOne" | "updateMany" => {
            need()?;
            let mut pairs = vec![("filter", arg(0)), ("update", arg(1))];
            let options = arg(2);
            pairs.push((
                "upsert",
                options.as_ref().and_then(|o| o.get("upsert")).cloned(),
            ));
            if method == "updateMany" {
                pairs.push(("multi", Some(json!(true))));
            }
            ("update", object(pairs))
        }
        "deleteOne" | "deleteMany" => {
            need()?;
            let limit = if method == "deleteMany" { 0 } else { 1 };
            (
                "delete",
                object(vec![("filter", arg(0)), ("limit", Some(json!(limit)))]),
            )
        }
        "runCommand" => return run_command(arg(0), sibling),
        _ => return Err(format!("Unsupported mongosh method {method}")),
    };
    let payload = serde_json::to_string_pretty(&payload).expect("a value");
    let payload = (payload != "{}").then_some(payload);
    Ok((collection_name, action.into(), payload, sibling))
}

/// A command document as the check that runs it: its first key names the action.
fn run_command(command: Option<Value>, sibling: Option<String>) -> Result<Parsed, String> {
    let Some(Value::Object(mut map)) = command else {
        return Err("runCommand takes a command document".into());
    };
    let Some((first, target)) = map.iter().next().map(|(k, v)| (k.clone(), v.clone())) else {
        return Err("runCommand takes a command document".into());
    };
    let known = first != "runCommand" && action::names().any(|name| name == first);
    let sibling = if first == "listDatabases" {
        None
    } else {
        sibling
    };
    if !known {
        let payload = serde_json::to_string_pretty(&Value::Object(map)).expect("a value");
        return Ok((String::new(), "runCommand".into(), Some(payload), sibling));
    }
    map.remove(&first);
    let collection = target.as_str().map(str::to_owned).unwrap_or_default();
    let payload = (!map.is_empty())
        .then(|| serde_json::to_string_pretty(&Value::Object(map)).expect("a value"));
    Ok((collection, first, payload, sibling))
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&mut self) -> Option<char> {
        while self.chars.get(self.pos).is_some_and(|c| c.is_whitespace()) {
            self.pos += 1;
        }
        self.chars.get(self.pos).copied()
    }

    fn end(&mut self) -> Result<(), String> {
        match self.peek() {
            None => Ok(()),
            Some(_) => Err("Unsupported mongosh expression".into()),
        }
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("Expected {c:?} in the mongosh expression"))
        }
    }

    fn identifier(&mut self) -> Result<String, String> {
        self.peek();
        let start = self.pos;
        while self
            .chars
            .get(self.pos)
            .is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        {
            self.pos += 1;
        }
        if start == self.pos {
            return Err("Unsupported mongosh expression".into());
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn word(&mut self, expected: &str) -> Result<(), String> {
        match self.identifier()? {
            word if word == expected => Ok(()),
            _ => Err(format!("The expression must start with {expected}")),
        }
    }

    fn arguments(&mut self) -> Result<Vec<Value>, String> {
        self.expect('(')?;
        let mut args = vec![];
        while self.peek() != Some(')') {
            args.push(self.value()?);
            if self.peek() == Some(',') {
                self.pos += 1;
            } else if self.peek() != Some(')') {
                return Err("Expected ',' or ')' in the mongosh expression".into());
            }
        }
        self.pos += 1;
        Ok(args)
    }

    fn string(&mut self, quote: char) -> Result<String, String> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let c = *self.chars.get(self.pos).ok_or("Unterminated string")?;
            self.pos += 1;
            if c == quote {
                return Ok(out);
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            let e = *self.chars.get(self.pos).ok_or("Unterminated string")?;
            self.pos += 1;
            match e {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' => {
                    let hex: String = self.chars.iter().skip(self.pos).take(4).collect();
                    let code = u32::from_str_radix(&hex, 16).map_err(|_| "Bad \\u escape")?;
                    out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    self.pos += 4;
                }
                other => out.push(other),
            }
        }
    }

    /// A JavaScript literal: JSON, relaxed (unquoted keys, single quotes, trailing commas),
    /// or a mongosh type constructor.
    fn value(&mut self) -> Result<Value, String> {
        match self
            .peek()
            .ok_or("Unexpected end of the mongosh expression")?
        {
            '{' => {
                self.pos += 1;
                let mut map = Map::new();
                while self.peek() != Some('}') {
                    let key = match self.peek() {
                        Some(q @ ('"' | '\'')) => self.string(q)?,
                        _ => self.identifier()?,
                    };
                    self.expect(':')?;
                    map.insert(key, self.value()?);
                    if self.peek() == Some(',') {
                        self.pos += 1;
                    } else if self.peek() != Some('}') {
                        return Err("Expected ',' or '}' in the mongosh expression".into());
                    }
                }
                self.pos += 1;
                Ok(Value::Object(map))
            }
            '[' => {
                self.pos += 1;
                let mut items = vec![];
                while self.peek() != Some(']') {
                    items.push(self.value()?);
                    if self.peek() == Some(',') {
                        self.pos += 1;
                    } else if self.peek() != Some(']') {
                        return Err("Expected ',' or ']' in the mongosh expression".into());
                    }
                }
                self.pos += 1;
                Ok(Value::Array(items))
            }
            q @ ('"' | '\'' | '`') => Ok(Value::String(self.string(q)?)),
            c if c.is_ascii_digit() || c == '-' => {
                let start = self.pos;
                self.pos += 1;
                while self
                    .chars
                    .get(self.pos)
                    .is_some_and(|c| c.is_ascii_digit() || ".eE+-".contains(*c))
                {
                    self.pos += 1;
                }
                let text: String = self.chars[start..self.pos].iter().collect();
                serde_json::from_str(&text).map_err(|_| format!("Bad number {text}"))
            }
            _ => {
                let mut name = self.identifier()?;
                if name == "new" {
                    name = self.identifier()?;
                }
                match name.as_str() {
                    "true" => return Ok(json!(true)),
                    "false" => return Ok(json!(false)),
                    "null" => return Ok(Value::Null),
                    _ => {}
                }
                if self.peek() == Some('.') {
                    self.pos += 1;
                    name = format!("{name}.{}", self.identifier()?);
                }
                let args = self.arguments()?;
                let text = |n: usize| match args.get(n) {
                    Some(Value::String(text)) => Ok(text.clone()),
                    Some(other) => Ok(other.to_string()),
                    None => Err(format!("{name} needs an argument")),
                };
                Ok(match name.as_str() {
                    "ObjectId" => json!({"$oid": text(0)?}),
                    "ISODate" | "Date" => json!({"$date": text(0)?}),
                    "NumberLong" | "Long" => json!({"$numberLong": text(0)?}),
                    "NumberInt" | "Int32" => {
                        json!(text(0)?.parse::<i64>().map_err(|e| e.to_string())?)
                    }
                    "NumberDecimal" | "Decimal128" => json!({"$numberDecimal": text(0)?}),
                    "EJSON.parse" => serde_json::from_str(&text(0)?)
                        .map_err(|error| format!("Invalid EJSON: {error}"))?,
                    _ => return Err(format!("Unsupported mongosh value {name}(…)")),
                })
            }
        }
    }
}
