//! The OpenSearch service: `#target` (the URL with the index and API in its path),
//! `#action` (the method, GET by default), `#metadata` and a JSON `#payload`, NDJSON for bulk and multi-search, sent through the Host
//! `http` driver; completion of indices, aliases and mapped fields from discovery.

mod discovery;
pub mod schema;

use serde_json::Value;
use services_sdk::http::Request;
use services_sdk::lang::rest::{self, Language, discovery::Discovery, highlight};
use services_sdk::lang::{curl, endpoint, key_value};
use services_sdk::{
    Check, Chunk, Cmd, Completions, DriverCall, Event, Fold, Line, Module, Rendered, Subscriptions,
};

/// APIs whose body is NDJSON: one JSON document per line.
const NDJSON_APIS: [&str; 3] = ["/_bulk", "/_msearch", "/_msearch/template"];
/// Searches and bulk loads may run long.
const TIMEOUT_MS: u64 = 120_000;
const ENDPOINT: &str =
    "#target must be an http(s) URL, for example http://localhost:9200/logs-*/_search";

const LANGUAGE: Language = Language {
    sections: &["target", "action", "metadata", "payload"],
    methods: &endpoint::METHODS,
    headers: &[
        "Authorization: ",
        "Accept: application/json",
        "Content-Type: application/json",
        "Content-Type: application/x-ndjson",
    ],
    discovered_header: "OpenSearch header",
};

#[derive(Debug, Default)]
pub struct OpenSearch {
    discovery: Discovery<discovery::Cluster>,
}

/// The `http` request of a check. Unlike REST, a GET keeps its body (search); a body
/// without a Content-Type gets the JSON one, or NDJSON's for bulk and multi-search, whose
/// body then also ends with a newline. Writes are never redirected.
pub fn request(check: &Check) -> Result<Request, String> {
    let (method, url) = LANGUAGE.request_line(check)?;
    let http = url.starts_with("http://") || url.starts_with("https://");
    if !http || url.contains('#') {
        return Err(ENDPOINT.into());
    }
    let mut headers = key_value::pairs(check.http_metadata());
    let mut body = Some(check.text_of("payload").to_owned()).filter(|body| !body.is_empty());
    if let Some(body) = &mut body {
        let given = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map(|(_, value)| value.split(';').next().unwrap_or_default().trim());
        let path = endpoint::path(url).trim_end_matches('/');
        let ndjson = NDJSON_APIS.iter().any(|api| path.ends_with(api))
            || given.is_some_and(|media| media.eq_ignore_ascii_case("application/x-ndjson"));
        if ndjson && !body.ends_with('\n') {
            body.push('\n');
        }
        if given.is_none() {
            let media = if ndjson {
                "application/x-ndjson"
            } else {
                "application/json"
            };
            headers.push(("Content-Type".into(), media.into()));
        }
    }
    Ok(Request {
        headers,
        body,
        timeout_ms: Some(TIMEOUT_MS),
        redirects: Some(0),
        ..Request::new(&method, url)
    })
}

impl Module for OpenSearch {
    type Msg = ();

    fn update(&mut self, event: Event<()>) -> Vec<Cmd> {
        match event {
            Event::Document(check) => self.discovery.document(&check),
            Event::Hints { check, pos } => self.discovery.hints(&check, pos as usize),
            Event::Discover(check) => self.discovery.manual(&check),
            Event::Reply { tag, result } => self.discovery.reply(&tag, result).unwrap_or_default(),
            _ => vec![],
        }
    }

    fn subscriptions(&self) -> Subscriptions {
        Subscriptions {
            document: true,
            hints: true,
            discover: true,
            ..Subscriptions::default()
        }
    }

    fn highlight(
        &self,
        state: &[u8],
        lines: &[String],
        _: &[services_sdk::LineColumns],
    ) -> Vec<Line> {
        highlight::highlight(&LANGUAGE, state, lines)
    }

    fn complete(&self, check: &Check, pos: u32) -> Completions {
        rest::complete::complete(&LANGUAGE, &self.discovery, check, pos as usize)
    }

    fn schema(&self, check: &Check) -> Option<Value> {
        self.discovery.schema_of(check).cloned()
    }

    fn fold(&self, check: &Check) -> Vec<Fold> {
        highlight::folds(&check.text)
    }

    fn build(&self, check: &Check) -> Result<DriverCall, String> {
        Ok(request(check)?.call())
    }

    fn export(&self, check: &Check) -> Result<String, String> {
        let request = request(check)?;
        let mut lines = vec![
            "curl".to_owned(),
            format!("  --request {}", request.method),
            format!("  --url {}", curl::quote(&request.url)),
        ];
        for (name, value) in &request.headers {
            lines.push(format!(
                "  --header {}",
                curl::quote(&format!("{name}: {value}"))
            ));
        }
        if let Some(body) = &request.body {
            lines.push(format!("  --data-binary {}", curl::quote(body)));
        }
        Ok(lines.join(" \\\n"))
    }

    fn import(&self, text: &str) -> Result<String, String> {
        let command = curl::parse(text)?;
        let mut sections = vec![format!("#target\n{}", command.url)];
        if !command.method.eq_ignore_ascii_case("GET") {
            sections.push(format!("#action\n{}", command.method));
        }
        let path = endpoint::path(&command.url).trim_end_matches('/');
        let ndjson = NDJSON_APIS.iter().any(|api| path.ends_with(api));
        // The module adds the Content-Type of a body on its own.
        let implied = if ndjson {
            "application/x-ndjson"
        } else {
            "application/json"
        };
        let headers: Vec<String> = command
            .headers
            .iter()
            .filter(|(name, value)| {
                !(name.eq_ignore_ascii_case("content-type") && value.eq_ignore_ascii_case(implied))
            })
            .map(|(name, value)| format!("{name}: {value}"))
            .collect();
        if !headers.is_empty() {
            sections.push(format!("#metadata\n{}", headers.join("\n")));
        }
        if let Some(body) = command.body.as_deref().filter(|body| !body.is_empty()) {
            let body = body.trim_end_matches('\n');
            let body = if ndjson {
                body.into()
            } else {
                curl::pretty(body)
            };
            sections.push(format!("#payload\n{body}"));
        }
        Ok(sections.join("\n"))
    }

    fn render(&self, chunk: &Chunk) -> Result<Rendered, String> {
        rest::render(&chunk.response())
    }
}

services_sdk::export!(OpenSearch);
