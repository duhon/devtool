//! Artemis over STOMP 1.2 (`stomp://user:password@host:61613`) through a Host `tcp` session:
//! SEND, PUBLISH, RECEIVE and SUBSCRIBE without the web console. The management commands need
//! Jolokia, and STOMP cannot browse a queue without consuming it.

use crate::action::{self, Command};
use crate::jolokia::{self, MASK};
use serde_json::{Map, Value, json};
use services_sdk::lang::table::{self, Column, Kind};
use services_sdk::{Failure, driver, tcp};

pub const PORT: u16 = 61613;
/// How long RECEIVE waits for one more message after the subscription or the last message.
pub const QUIET_MS: u32 = 1_000;
/// Connecting and each answer of the broker a run waits for.
pub const ANSWER_MS: u32 = 15_000;
/// The output a SUBSCRIBE streams before it stops.
pub const OUTPUT_LIMIT: usize = 1 << 20;
/// Frames the debug shows.
const FRAMES: usize = 50;
/// Message headers that are not properties; the transport ones are left out of the row.
const HEADERS: [&str; 10] = [
    "destination",
    "destination-type",
    "expires",
    "priority",
    "persistent",
    "redelivered",
    "content-type",
    "correlation-id",
    "reply-to",
    "type",
];
/// The `receipt` a sender asked for stays on the message in Artemis.
const TRANSPORT: [&str; 6] = [
    "message-id",
    "timestamp",
    "subscription",
    "ack",
    "content-length",
    "receipt",
];

/// Whether `#target` is a STOMP URL: `stomp://`, or `stomp+ssl://` / `stomps://` for TLS.
pub fn is_stomp(url: &str) -> bool {
    tls(url).is_some()
}

fn tls(url: &str) -> Option<bool> {
    let (scheme, _) = url.trim().split_once("://")?;
    match scheme.to_ascii_lowercase().as_str() {
        "stomp" => Some(false),
        "stomp+ssl" | "stomps" => Some(true),
        _ => None,
    }
}

/// The broker's STOMP acceptor from `#target`.
#[derive(Debug, PartialEq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub login: Option<String>,
    pub passcode: Option<String>,
    /// The URL with the passcode masked.
    pub shown: String,
}

pub fn target(url: &str) -> Result<Target, String> {
    let url = url.trim();
    let invalid = || format!("Invalid STOMP URL: {url}");
    let tls = tls(url).ok_or_else(invalid)?;
    let parsed = url::Url::parse(url).map_err(|_| invalid())?;
    let host = parsed
        .host_str()
        .map(|host| host.trim_start_matches('[').trim_end_matches(']'))
        .filter(|host| !host.is_empty())
        .ok_or_else(invalid)?;
    if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() {
        return Err("A STOMP target is only stomp://user:password@host:61613".into());
    }
    let decode = |part: &str| {
        percent_encoding::percent_decode_str(part)
            .decode_utf8()
            .map(|part| part.into_owned())
            .map_err(|_| invalid())
    };
    let mut shown = parsed.clone();
    if parsed.password().is_some() {
        let _ = shown.set_password(Some(MASK));
    }
    Ok(Target {
        host: host.to_owned(),
        port: parsed.port().unwrap_or(PORT),
        tls,
        login: Some(decode(parsed.username())?).filter(|login| !login.is_empty()),
        passcode: parsed.password().map(decode).transpose()?,
        shown: shown.into(),
    })
}

/// A command over STOMP from the resolved sections.
#[derive(Debug)]
pub struct Request {
    /// `#action` as written.
    text: String,
    pub command: Command,
    destination: String,
    selector: String,
    limit: u64,
    properties: Vec<(String, String)>,
    body: String,
    persistent: bool,
    pub columns: table::Options,
    pub target: Target,
}

impl Request {
    pub fn parse(params: &Value) -> Result<Self, String> {
        let target = target(params["url"].as_str().unwrap_or_default())?;
        let text = params["action"].as_str().unwrap_or_default().trim();
        let text = if text.is_empty() { "QUEUES" } else { text };
        let action = action::parse(text)?;
        let command = action.command;
        let name = command.name();
        if !matches!(
            command,
            Command::Send | Command::Publish | Command::Receive | Command::Subscribe
        ) {
            return Err(format!(
                "{name} needs the web console: #target http://host:8161. STOMP only does SEND, PUBLISH, RECEIVE and SUBSCRIBE"
            ));
        }
        if params["headers"]
            .as_object()
            .is_some_and(|headers| !headers.is_empty())
        {
            return Err(
                "Over STOMP #metadata takes only Message-Persistent; set message properties with SET"
                    .into(),
            );
        }
        let sends = matches!(command, Command::Send | Command::Publish);
        let body = params["payload"].as_str().unwrap_or_default().to_owned();
        if !sends && !body.trim().is_empty() {
            return Err(format!("{name} takes no #payload"));
        }
        let persistent = match params["persistent"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "" => true,
            _ if !sends => {
                return Err(format!(
                    "Message-Persistent applies to SEND or PUBLISH, not {name}"
                ));
            }
            "true" | "yes" => true,
            "false" | "no" => false,
            _ => return Err("Message-Persistent must be true or false".into()),
        };
        let columns = table::Options::parse(
            params["columnsType"].as_str(),
            params["columnsSize"].as_str(),
        )?;
        let mut known: Vec<Column> = jolokia::column_names(command)
            .into_iter()
            .map(|name| Column::new(name, Kind::Text))
            .collect();
        columns.apply(&mut known)?;
        let properties = action
            .properties
            .iter()
            .map(|(name, value)| (name.clone(), value.as_str().unwrap_or_default().to_owned()))
            .collect();
        Ok(Self {
            text: text.to_owned(),
            command,
            destination: action.resource,
            selector: action.selector,
            limit: action.limit.max(1),
            properties,
            body,
            persistent,
            columns,
            target,
        })
    }

    /// The tcp session the run talks over.
    pub fn session(&self) -> tcp::Request {
        let mut request = tcp::Request::session(&self.target.host, self.target.port);
        request.tls = self.target.tls;
        request.connect_ms = Some(ANSWER_MS.into());
        request
    }

    fn anycast(&self) -> bool {
        matches!(self.command, Command::Send | Command::Receive)
    }
}

/// A STOMP frame: its command, headers in order and body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub command: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Frame {
    pub fn new(command: &str) -> Self {
        Self {
            command: command.into(),
            ..Self::default()
        }
    }

    pub fn with(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// The first value of a header, as STOMP 1.2 reads repeated ones.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }

    /// The frame on the wire. The body goes without `content-length`, so Artemis takes it as a
    /// text message; a body cannot hold NUL then.
    pub fn encode(&self) -> Vec<u8> {
        let escaped = !matches!(self.command.as_str(), "CONNECT" | "CONNECTED");
        let mut bytes = format!("{}\n", self.command).into_bytes();
        for (name, value) in &self.headers {
            let (name, value) = if escaped {
                (escape(name), escape(value))
            } else {
                (name.clone(), value.clone())
            };
            bytes.extend(format!("{name}:{value}\n").into_bytes());
        }
        bytes.push(b'\n');
        bytes.extend(&self.body);
        bytes.push(0);
        bytes
    }

    /// The frame as the debug shows it, the passcode masked.
    fn shown(&self, direction: &str) -> Value {
        let headers: Map<String, Value> = self
            .headers
            .iter()
            .map(|(name, value)| {
                let value = if name == "passcode" { MASK } else { value };
                (name.clone(), json!(value))
            })
            .collect();
        json!({"frame": format!("{direction} {}", self.command), "headers": headers, "bytes": self.body.len()})
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace(':', "\\c")
}

fn unescape(text: &str) -> Result<String, String> {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        if char != '\\' {
            plain.push(char);
            continue;
        }
        plain.push(match chars.next() {
            Some('\\') => '\\',
            Some('n') => '\n',
            Some('r') => '\r',
            Some('c') => ':',
            other => {
                return Err(format!(
                    "Invalid STOMP header escape: \\{}",
                    other.unwrap_or(' ')
                ));
            }
        });
    }
    Ok(plain)
}

/// Frames from the bytes as they arrive, in pieces of any size; heart-beats are skipped.
#[derive(Debug, Default)]
pub struct Decoder {
    buffer: Vec<u8>,
}

impl Decoder {
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Frame>, String> {
        self.buffer.extend_from_slice(bytes);
        let mut frames = vec![];
        loop {
            let beats = self
                .buffer
                .iter()
                .take_while(|byte| matches!(byte, b'\n' | b'\r'))
                .count();
            self.buffer.drain(..beats);
            let Some((head, start)) = head_end(&self.buffer) else {
                break;
            };
            let head = std::str::from_utf8(&self.buffer[..head])
                .map_err(|_| "The broker sent a STOMP frame with invalid UTF-8 headers")?;
            let mut lines = head.lines();
            let mut frame = Frame::new(lines.next().unwrap_or_default().trim_end_matches('\r'));
            let escaped = frame.command != "CONNECTED";
            for line in lines {
                let line = line.trim_end_matches('\r');
                let (name, value) = line.split_once(':').unwrap_or((line, ""));
                let (name, value) = if escaped {
                    (unescape(name)?, unescape(value)?)
                } else {
                    (name.to_owned(), value.to_owned())
                };
                frame.headers.push((name, value));
            }
            let end = match frame.get("content-length") {
                Some(length) => {
                    let length: usize = length
                        .trim()
                        .parse()
                        .map_err(|_| format!("Invalid STOMP content-length: {length}"))?;
                    if self.buffer.len() <= start + length {
                        break;
                    }
                    if self.buffer[start + length] != 0 {
                        return Err("A STOMP frame does not end after its content-length".into());
                    }
                    start + length
                }
                None => match self.buffer[start..].iter().position(|byte| *byte == 0) {
                    Some(nul) => start + nul,
                    None => break,
                },
            };
            frame.body = self.buffer[start..end].to_vec();
            self.buffer.drain(..=end);
            frames.push(frame);
        }
        Ok(frames)
    }
}

/// Where the headers end and the body starts: at the first empty line.
fn head_end(buffer: &[u8]) -> Option<(usize, usize)> {
    let mut at = 0;
    while let Some(newline) = buffer[at..].iter().position(|byte| *byte == b'\n') {
        let line = &buffer[at..at + newline];
        if line.is_empty() || line == b"\r" {
            return Some((at, at + newline + 1));
        }
        at += newline + 1;
    }
    None
}

/// What a session asks the module to do.
#[derive(Debug, PartialEq)]
pub enum Act {
    Write(Vec<u8>),
    /// A timer: its number and length; only the last one counts.
    Wait(u64, u32),
    /// A line of SUBSCRIBE output.
    Output(String),
    /// The grid, or why it failed.
    Done(Result<Value, String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Connecting,
    Sending,
    Subscribing,
    Receiving,
    Closing,
    Done,
}

/// One run over STOMP: log in, send or subscribe, then the messages until the run is done.
#[derive(Debug)]
pub struct Session {
    pub request: Request,
    decoder: Decoder,
    phase: Phase,
    rows: Vec<Value>,
    output: usize,
    waits: u64,
    frames: Vec<Value>,
    unshown: usize,
}

impl Session {
    pub fn new(request: Request) -> Self {
        Self {
            request,
            decoder: Decoder::default(),
            phase: Phase::Connecting,
            rows: vec![],
            output: 0,
            waits: 0,
            frames: vec![],
            unshown: 0,
        }
    }

    /// The deadline of connecting and logging in.
    pub fn start(&mut self) -> Vec<Act> {
        vec![self.wait(ANSWER_MS)]
    }

    /// An answer of the tcp session.
    pub fn reply(&mut self, result: Result<Value, Failure>) -> Vec<Act> {
        let value = match result {
            Ok(value) => value,
            Err(failure) => return self.finish(Err(failure.message)),
        };
        match tcp::Event::parse(&value) {
            Ok(tcp::Event::Connected { .. }) => self.connected(),
            Ok(tcp::Event::Written { .. }) => vec![],
            Ok(tcp::Event::ChunkBase64(data)) => match driver::decode(&data) {
                Ok(bytes) => self.received(&bytes),
                Err(error) => self.finish(Err(error)),
            },
            Ok(tcp::Event::Chunk(text)) => self.received(text.as_bytes()),
            Err(_) => self.ended(),
        }
    }

    fn connected(&mut self) -> Vec<Act> {
        if self.phase != Phase::Connecting {
            return vec![];
        }
        let target = &self.request.target;
        let mut frame = Frame::new("CONNECT")
            .with("accept-version", "1.2")
            .with("host", &target.host)
            .with("heart-beat", "0,0");
        if let Some(login) = &target.login {
            frame = frame.with("login", login);
        }
        if let Some(passcode) = &target.passcode {
            frame = frame.with("passcode", passcode);
        }
        vec![self.write(frame)]
    }

    pub fn received(&mut self, bytes: &[u8]) -> Vec<Act> {
        let frames = match self.decoder.feed(bytes) {
            Ok(frames) => frames,
            Err(error) => return self.finish(Err(error)),
        };
        let mut acts = vec![];
        for frame in frames {
            if self.phase == Phase::Done {
                break;
            }
            self.log(frame.shown("<"));
            acts.extend(self.frame(frame));
        }
        acts
    }

    fn frame(&mut self, frame: Frame) -> Vec<Act> {
        if frame.command == "ERROR" {
            let message = frame.get("message").unwrap_or("ERROR").trim();
            let details = String::from_utf8_lossy(&frame.body);
            let details = details.trim();
            return self.finish(Err(if details.is_empty() || details == message {
                format!("Artemis STOMP error: {message}")
            } else {
                format!("Artemis STOMP error: {message}: {details}")
            }));
        }
        let command = self.request.command;
        match (self.phase, frame.command.as_str()) {
            (Phase::Connecting, "CONNECTED") => self.logged_in(),
            (Phase::Sending, "RECEIPT") => {
                let key = if command == Command::Send {
                    "queue"
                } else {
                    "address"
                };
                let row = json!({key: self.request.destination, "message-id": null});
                let columns = jolokia::column_names(command);
                self.finish(Ok(jolokia::grid(&columns, json!({}), vec![row])))
            }
            (Phase::Subscribing, "RECEIPT") if command == Command::Subscribe => {
                self.phase = Phase::Receiving;
                self.waits += 1;
                let line = json!({"type": "subscribed", "address": self.request.destination});
                self.output(format!("{line}\n"))
            }
            (Phase::Subscribing, "RECEIPT") => {
                self.phase = Phase::Receiving;
                vec![self.wait(QUIET_MS)]
            }
            (Phase::Subscribing | Phase::Receiving, "MESSAGE") => self.message(&frame),
            (Phase::Closing, "RECEIPT") => self.received_all(),
            (Phase::Closing, "MESSAGE") => vec![],
            (_, other) => self.finish(Err(format!(
                "Unexpected STOMP {other} frame from the broker"
            ))),
        }
    }

    fn logged_in(&mut self) -> Vec<Act> {
        let request = &self.request;
        let routing = if request.anycast() {
            "ANYCAST"
        } else {
            "MULTICAST"
        };
        let frame = if matches!(request.command, Command::Send | Command::Publish) {
            self.phase = Phase::Sending;
            let mut frame = Frame::new("SEND")
                .with("destination", &request.destination)
                .with("destination-type", routing)
                .with("persistent", &request.persistent.to_string());
            for (name, value) in &request.properties {
                frame = frame.with(name, value);
            }
            frame.body = request.body.clone().into_bytes();
            frame.with("receipt", "sent")
        } else {
            self.phase = Phase::Subscribing;
            let ack = if request.command == Command::Receive {
                "client-individual"
            } else {
                "auto"
            };
            let mut frame = Frame::new("SUBSCRIBE")
                .with("id", "1")
                .with("destination", &request.destination)
                .with("destination-type", routing)
                .with("ack", ack);
            if !request.selector.is_empty() {
                frame = frame.with("selector", &request.selector);
            }
            frame.with("receipt", "subscribed")
        };
        vec![self.write(frame), self.wait(ANSWER_MS)]
    }

    fn message(&mut self, frame: &Frame) -> Vec<Act> {
        let row = row(frame);
        if self.request.command == Command::Subscribe {
            let mut line = json!({"type": "message"});
            line.as_object_mut()
                .expect("an object")
                .extend(row.as_object().cloned().unwrap_or_default());
            return self.output(format!("{line}\n"));
        }
        if self.rows.len() as u64 >= self.request.limit {
            return vec![];
        }
        self.rows.push(row);
        let mut acts = vec![];
        if let Some(ack) = frame.get("ack") {
            acts.push(self.write(Frame::new("ACK").with("id", ack)));
        }
        if self.rows.len() as u64 >= self.request.limit {
            acts.extend(self.close());
        } else {
            acts.push(self.wait(QUIET_MS));
        }
        acts
    }

    fn output(&mut self, line: String) -> Vec<Act> {
        if self.output + line.len() > OUTPUT_LIMIT {
            return self.finish(Err(
                "SUBSCRIBE output reached the 1 MiB history limit; run it again".into(),
            ));
        }
        self.output += line.len();
        vec![Act::Output(line)]
    }

    /// Disconnects once the broker has the acknowledgements; unacknowledged messages go back to
    /// the queue.
    fn close(&mut self) -> Vec<Act> {
        self.phase = Phase::Closing;
        vec![
            self.write(Frame::new("DISCONNECT").with("receipt", "bye")),
            self.wait(ANSWER_MS),
        ]
    }

    fn received_all(&mut self) -> Vec<Act> {
        let rows = std::mem::take(&mut self.rows);
        self.finish(Ok(jolokia::message_grid(rows)))
    }

    /// A timer went off.
    pub fn timer(&mut self, number: u64) -> Vec<Act> {
        if number != self.waits {
            return vec![];
        }
        match self.phase {
            Phase::Receiving if self.request.command == Command::Receive => self.close(),
            Phase::Done => vec![],
            _ => self.finish(Err(format!(
                "The broker did not answer over STOMP in {} s",
                ANSWER_MS / 1000
            ))),
        }
    }

    /// The connection closed.
    pub fn ended(&mut self) -> Vec<Act> {
        match self.phase {
            Phase::Closing => self.received_all(),
            Phase::Done => vec![],
            _ => self.finish(Err("The broker closed the STOMP connection".into())),
        }
    }

    fn finish(&mut self, result: Result<Value, String>) -> Vec<Act> {
        if self.phase == Phase::Done {
            return vec![];
        }
        self.phase = Phase::Done;
        vec![Act::Done(result)]
    }

    fn write(&mut self, frame: Frame) -> Act {
        self.log(frame.shown(">"));
        Act::Write(frame.encode())
    }

    fn wait(&mut self, ms: u32) -> Act {
        self.waits += 1;
        Act::Wait(self.waits, ms)
    }

    fn log(&mut self, frame: Value) {
        if self.frames.len() < FRAMES {
            self.frames.push(frame);
        } else {
            self.unshown += 1;
        }
    }

    pub fn debug(&self) -> Value {
        let target = &self.request.target;
        let mut debug = json!({
            "driver": "tcp", "protocol": "STOMP 1.2", "target": target.shown,
            "host": target.host, "port": target.port, "tls": target.tls,
            "action": self.request.text, "frames": self.frames,
        });
        if self.unshown > 0 {
            debug["framesNotShown"] = json!(self.unshown);
        }
        debug
    }
}

/// A MESSAGE as a row of [`jolokia::message_grid`]: the custom headers are its properties.
fn row(frame: &Frame) -> Value {
    let mut properties = Map::new();
    let mut headers = Map::new();
    for (name, value) in &frame.headers {
        if TRANSPORT.contains(&name.as_str()) {
            continue;
        }
        let into = if HEADERS.contains(&name.as_str()) {
            &mut headers
        } else {
            &mut properties
        };
        into.entry(name.clone()).or_insert_with(|| json!(value));
    }
    let timestamp = match frame.get("timestamp").and_then(|ms| ms.parse::<i64>().ok()) {
        Some(ms) if ms > 0 => json!(jolokia::utc(ms)),
        _ => json!(frame.get("timestamp")),
    };
    json!({
        "message-id": frame.get("message-id"), "timestamp": timestamp,
        "body": String::from_utf8_lossy(&frame.body), "properties": properties, "headers": headers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_take_the_login_and_default_port() {
        let target = target("stomp://user:p%40ss@broker").unwrap();
        assert_eq!(
            target,
            Target {
                host: "broker".into(),
                port: PORT,
                tls: false,
                login: Some("user".into()),
                passcode: Some("p@ss".into()),
                shown: "stomp://user:******@broker".into(),
            }
        );
        let secure = super::target("stomp+ssl://[::1]:61614").unwrap();
        assert_eq!(
            (secure.host.as_str(), secure.port, secure.tls),
            ("::1", 61614, true)
        );
        assert!(super::target("stomps://broker").unwrap().tls);
        assert_eq!(
            super::target("stomp://broker/queue").unwrap_err(),
            "A STOMP target is only stomp://user:password@host:61613"
        );
        assert!(!is_stomp("http://broker:8161"));
    }

    #[test]
    fn frames_escape_headers_and_decode_in_pieces() {
        let mut sent = Frame::new("SEND").with("key:1", "a\nb\\c");
        sent.body = b"hi".to_vec();
        assert_eq!(sent.encode(), b"SEND\nkey\\c1:a\\nb\\\\c\n\nhi\0");
        let connect = Frame::new("CONNECT").with("passcode", "a:b").encode();
        assert_eq!(connect, b"CONNECT\npasscode:a:b\n\n\0");

        let mut decoder = Decoder::default();
        let wire = b"\n\r\nMESSAGE\r\nkey\\c1:a\\nb\ncontent-length:3\n\nx\0y\0\nRECEIPT\nreceipt-id:bye\n\n\0";
        let (first, rest) = wire.split_at(20);
        assert_eq!(decoder.feed(first).unwrap(), vec![]);
        let frames = decoder.feed(rest).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].command, "MESSAGE");
        assert_eq!(frames[0].get("key:1"), Some("a\nb"));
        assert_eq!(frames[0].body, b"x\0y");
        assert_eq!(frames[1].get("receipt-id"), Some("bye"));
        assert!(Decoder::default().feed(b"MESSAGE\nbad:\\t\n\n\0").is_err());
    }

    #[test]
    fn a_message_row_splits_properties_from_headers() {
        let frame = Frame::new("MESSAGE")
            .with("message-id", "42")
            .with("timestamp", "0")
            .with("destination", "orders")
            .with("subscription", "1")
            .with("receipt", "sent")
            .with("tenant", "t1")
            .with("tenant", "t2");
        let row = row(&Frame {
            body: b"{}".to_vec(),
            ..frame
        });
        assert_eq!(
            row,
            json!({"message-id":"42","timestamp":"0","body":"{}",
                "properties":{"tenant":"t1"},"headers":{"destination":"orders"}})
        );
    }
}
