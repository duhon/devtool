use services_module_splunk::Splunk;
use services_sdk::{Check, Module, Section};

fn check(sections: &[(&str, &str)]) -> Check {
    Check {
        sections: sections
            .iter()
            .map(|(name, text)| Section {
                name: (*name).into(),
                text: (*text).into(),
                ..Section::default()
            })
            .collect(),
        ..Check::default()
    }
}

const SEARCH: &str = "index=items level=error\n| stats count by host";
const METADATA: &str =
    "Authorization: Bearer token\nSearch-App: search_app\nSearch-From: -15m\nSearch-To: now";

#[test]
fn a_search_exports_as_the_export_call_and_imports_back() {
    let module = Splunk::default();
    let curl = module
        .export(&check(&[
            ("target", "https://splunk.example:8089"),
            ("metadata", METADATA),
            ("options", "Count: 5\nOffset: 2"),
            ("payload", SEARCH),
        ]))
        .unwrap();
    assert_eq!(
        curl,
        "curl \\
  --request POST \\
  --url 'https://splunk.example:8089/servicesNS/-/search_app/search/v2/jobs/export' \\
  --header 'Authorization: Bearer token' \\
  --data-urlencode 'search=search index=items level=error
| stats count by host' \\
  --data-urlencode 'output_mode=json' \\
  --data-urlencode 'preview=false' \\
  --data-urlencode 'segmentation=none' \\
  --data-urlencode 'earliest_time=-15m' \\
  --data-urlencode 'latest_time=now'"
    );
    assert_eq!(
        module.import(&curl).unwrap(),
        format!("#target\nhttps://splunk.example:8089\n#metadata\n{METADATA}\n#payload\n{SEARCH}")
    );
}

#[test]
fn import_reads_one_line_forms_and_keeps_a_proxy_prefix() {
    let module = Splunk::default();
    assert_eq!(
        module
            .import(
                "curl -k https://splunk.example/proxy/services/search/jobs/export -d 'search=%7C+makeresults&preview=true'"
            )
            .unwrap(),
        "#target\nhttps://splunk.example/proxy\n#metadata\nSearch-Preview: true\n#payload\n| makeresults"
    );
    let curl = module
        .export(&check(&[
            ("target", "https://splunk.example/proxy/"),
            ("payload", "| makeresults"),
        ]))
        .unwrap();
    assert!(curl.contains("--url 'https://splunk.example/proxy/services/search/v2/jobs/export'"));
}

#[test]
fn invalid_checks_and_commands_are_errors() {
    let module = Splunk::default();
    assert!(
        module
            .export(&check(&[("target", "https://splunk.example")]))
            .is_err()
    );
    assert!(
        module
            .import("curl https://splunk.example/other -d search=x")
            .is_err()
    );
    assert!(
        module
            .import("curl https://splunk.example/services/search/v2/jobs/export")
            .is_err()
    );
    assert!(
        module
            .import("curl -u a:b https://splunk.example/services/search/v2/jobs/export -d search=x")
            .is_err()
    );
}
