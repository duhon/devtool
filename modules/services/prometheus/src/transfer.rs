//! Export and import of a query as `curl`: the HTTP API's GET form with `--data-urlencode`.
//! Relative times (`now-1h`) are resolved when exporting, as a run resolves them.
use crate::request::{Plan, sections};
use services_sdk::Check;
use services_sdk::lang::curl::{self, quote};

const ENDPOINTS: [&str; 2] = ["/api/v1/query_range", "/api/v1/query"];
/// Query parameters that become `Query-*` metadata, in the order they are written.
const PARAMS: [(&str, &str); 5] = [
    ("time", "Query-Time"),
    ("start", "Query-Start"),
    ("end", "Query-End"),
    ("step", "Query-Step"),
    ("timeout", "Query-Timeout"),
];

pub fn export(check: &Check, now_ms: f64) -> Result<String, String> {
    let plan = Plan::parse(&sections(check)?, now_ms)?;
    let request = plan.request;
    let mut lines = vec![
        "curl".to_owned(),
        "  --get".to_owned(),
        format!("  --url {}", quote(&request.url)),
    ];
    for (name, value) in &request.headers {
        if !name.eq_ignore_ascii_case("content-type") {
            lines.push(format!("  --header {}", quote(&format!("{name}: {value}"))));
        }
    }
    for (name, value) in
        url::form_urlencoded::parse(request.body.as_deref().unwrap_or("").as_bytes())
    {
        lines.push(format!(
            "  --data-urlencode {}",
            quote(&format!("{name}={value}"))
        ));
    }
    Ok(lines.join(" \\\n"))
}

/// The parameters of `--data-urlencode` and `--data`.
fn words(text: &str) -> Result<Vec<(String, String)>, String> {
    let tokens = curl::shell_words(text)?;
    let mut params = vec![];
    let mut i = 1;
    while i < tokens.len() {
        let value = tokens.get(i + 1).map(String::as_str).unwrap_or_default();
        match tokens[i].to_ascii_lowercase().as_str() {
            "--data-urlencode" => {
                let (name, content) = value
                    .split_once('=')
                    .ok_or("--data-urlencode needs name=value")?;
                params.push((name.to_owned(), content.to_owned()));
                i += 1;
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => {
                params.extend(url::form_urlencoded::parse(value.as_bytes()).into_owned());
                i += 1;
            }
            "-u" | "--user" => {
                return Err("Replace --user with --header 'Authorization: Basic …'".into());
            }
            _ => {}
        }
        i += 1;
    }
    Ok(params)
}

pub fn import(text: &str) -> Result<String, String> {
    let command = curl::parse(text)?;
    let mut params = words(text)?;
    let mut url = url::Url::parse(&command.url)
        .map_err(|_| format!("Invalid URL in the curl command: {}", command.url))?;
    params.splice(0..0, url.query_pairs().into_owned());
    url.set_query(None);
    let path = url.path().trim_end_matches('/').to_owned();
    let (base, range) = ENDPOINTS
        .iter()
        .find_map(|endpoint| {
            path.strip_suffix(endpoint)
                .map(|base| (base, *endpoint == ENDPOINTS[0]))
        })
        .ok_or("The curl URL must end with /api/v1/query or /api/v1/query_range")?;
    let base = format!("{}{base}", url.origin().ascii_serialization());
    let value = |key: &str| {
        params
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    };
    let query = value("query").ok_or("The curl command has no query parameter")?;
    let mut metadata: Vec<String> = command
        .headers
        .iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("content-type"))
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    if range {
        metadata.push("Query-Mode: range".into());
    }
    for (key, name) in PARAMS {
        if let Some(value) = value(key) {
            metadata.push(format!("{name}: {value}"));
        }
    }
    let mut sections = vec![format!("#target\n{base}")];
    if !metadata.is_empty() {
        sections.push(format!("#metadata\n{}", metadata.join("\n")));
    }
    sections.push(format!("#payload\n{query}"));
    Ok(sections.join("\n"))
}
