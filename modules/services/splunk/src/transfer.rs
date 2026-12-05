//! Export and import of a search as the `curl` call of the export API. The search's
//! `Count`, `Offset`, `Format` and `Columns-*` options show the rows and are not exported.
use crate::search::{Plan, sections};
use services_sdk::Check;
use services_sdk::lang::curl::{self, quote};

pub fn export(check: &Check) -> Result<String, String> {
    let plan = Plan::parse(&sections(check))?;
    let mut lines = vec![
        "curl".to_owned(),
        "  --request POST".to_owned(),
        format!("  --url {}", quote(&plan.url)),
    ];
    for (name, value) in &plan.headers {
        if !name.eq_ignore_ascii_case("content-type") {
            lines.push(format!("  --header {}", quote(&format!("{name}: {value}"))));
        }
    }
    for (name, value) in url::form_urlencoded::parse(plan.body.as_bytes()) {
        lines.push(format!(
            "  --data-urlencode {}",
            quote(&format!("{name}={value}"))
        ));
    }
    Ok(lines.join(" \\\n"))
}

/// The form fields of `--data-urlencode` and `--data`.
fn fields(text: &str) -> Result<Vec<(String, String)>, String> {
    let tokens = curl::shell_words(text)?;
    let mut fields = vec![];
    let mut i = 1;
    while i < tokens.len() {
        let value = tokens.get(i + 1).map(String::as_str).unwrap_or_default();
        match tokens[i].to_ascii_lowercase().as_str() {
            "--data-urlencode" => {
                let (name, content) = value
                    .split_once('=')
                    .ok_or("--data-urlencode needs name=value")?;
                fields.push((name.to_owned(), content.to_owned()));
                i += 1;
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => {
                fields.extend(url::form_urlencoded::parse(value.as_bytes()).into_owned());
                i += 1;
            }
            "-u" | "--user" => {
                return Err("Replace --user with --header 'Authorization: Basic …'".into());
            }
            _ => {}
        }
        i += 1;
    }
    Ok(fields)
}

pub fn import(text: &str) -> Result<String, String> {
    let command = curl::parse(text)?;
    let mut fields = fields(text)?;
    let mut url = url::Url::parse(&command.url)
        .map_err(|_| format!("Invalid URL in the curl command: {}", command.url))?;
    fields.splice(0..0, url.query_pairs().into_owned());
    url.set_query(None);
    let path = url.path().trim_end_matches('/').to_owned();
    let route = path
        .strip_suffix("/search/v2/jobs/export")
        .or_else(|| path.strip_suffix("/search/jobs/export"))
        .ok_or("The curl URL must be a Splunk .../search/v2/jobs/export endpoint")?;
    let (prefix, app) = match route.rsplit_once("/servicesNS/-/") {
        Some((prefix, app)) => (prefix, Some(app)),
        None => (
            route.strip_suffix("/services").ok_or(
                "The curl URL must be a Splunk .../services/search/v2/jobs/export endpoint",
            )?,
            None,
        ),
    };
    let base = format!("{}{prefix}", url.origin().ascii_serialization());
    let field = |key: &str| {
        fields
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    };
    let search = field("search").ok_or("The curl command has no search field")?;
    let mut metadata: Vec<String> = command
        .headers
        .iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("content-type"))
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    if let Some(app) = app {
        let app = percent_decode(app);
        metadata.push(format!("Search-App: {app}"));
    }
    for (key, name) in [
        ("earliest_time", "Search-From"),
        ("latest_time", "Search-To"),
    ] {
        if let Some(value) = field(key).filter(|value| !value.is_empty()) {
            metadata.push(format!("{name}: {value}"));
        }
    }
    if field("preview").is_some_and(|value| value.eq_ignore_ascii_case("true")) {
        metadata.push("Search-Preview: true".into());
    }
    let search = search.strip_prefix("search ").unwrap_or(search);
    let mut sections = vec![format!("#target\n{base}")];
    if !metadata.is_empty() {
        sections.push(format!("#metadata\n{}", metadata.join("\n")));
    }
    sections.push(format!("#payload\n{search}"));
    Ok(sections.join("\n"))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
