use services_module_prometheus::{Prometheus, transfer};
use services_sdk::{Check, Module, Section};

const NOW_MS: f64 = 1_700_000_000_000.0;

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

const RANGE: &str = "curl \\
  --get \\
  --url 'https://prometheus.example/api/datasources/proxy/uid/X/api/v1/query_range' \\
  --header 'Authorization: Bearer token' \\
  --data-urlencode 'query=rate(http_requests_total{job=\"api\"}[5m])' \\
  --data-urlencode 'start=1699996400' \\
  --data-urlencode 'end=1700000000' \\
  --data-urlencode 'step=30'";

const RANGE_CHECK: &str = "#target
https://prometheus.example/api/datasources/proxy/uid/X
#metadata
Authorization: Bearer token
Query-Mode: range
Query-Start: 1699996400
Query-End: 1700000000
Query-Step: 30
#payload
rate(http_requests_total{job=\"api\"}[5m])";

#[test]
fn a_range_query_exports_resolved_times_and_imports_back() {
    let relative = check(&[
        (
            "target",
            "https://prometheus.example/api/datasources/proxy/uid/X",
        ),
        (
            "metadata",
            "Authorization: Bearer token\nQuery-Mode: range\nQuery-Start: now-1h\nQuery-End: now\nQuery-Step: 30s",
        ),
        ("payload", "rate(http_requests_total{job=\"api\"}[5m])"),
    ]);
    assert_eq!(transfer::export(&relative, NOW_MS).unwrap(), RANGE);
    assert_eq!(transfer::import(RANGE).unwrap(), RANGE_CHECK);
}

#[test]
fn an_instant_query_exports_its_time_and_timeout() {
    let instant = check(&[
        ("target", "https://prometheus.example"),
        ("metadata", "Query-Time: 1700000000\nQuery-Timeout: 10s"),
        ("payload", "sum by (job) (up)\n  / 2"),
    ]);
    let curl = Prometheus::default().export(&instant).unwrap();
    assert_eq!(
        transfer::export(&instant, NOW_MS).unwrap(),
        "curl \\
  --get \\
  --url 'https://prometheus.example/api/v1/query' \\
  --data-urlencode 'query=sum by (job) (up)
  / 2' \\
  --data-urlencode 'time=1700000000' \\
  --data-urlencode 'timeout=10'"
    );
    assert!(curl.contains("--data-urlencode 'time="));
    assert_eq!(
        Prometheus::default().import(&curl).unwrap(),
        "#target\nhttps://prometheus.example\n#metadata\nQuery-Time: 1700000000\nQuery-Timeout: 10\n#payload\nsum by (job) (up)\n  / 2"
    );
}

#[test]
fn import_reads_one_line_and_post_forms() {
    let module = Prometheus::default();
    assert_eq!(
        module
            .import("curl 'https://prometheus.example/api/v1/query?query=up&time=5'")
            .unwrap(),
        "#target\nhttps://prometheus.example\n#metadata\nQuery-Time: 5\n#payload\nup"
    );
    assert_eq!(
        module
            .import(
                "curl -X POST https://prometheus.example/p/api/v1/query_range -H 'X-Scope: a' -d 'query=up%7Bjob%3D%22a%22%7D&start=1&end=2&step=15'"
            )
            .unwrap(),
        "#target\nhttps://prometheus.example/p\n#metadata\nX-Scope: a\nQuery-Mode: range\nQuery-Start: 1\nQuery-End: 2\nQuery-Step: 15\n#payload\nup{job=\"a\"}"
    );
}

#[test]
fn bad_checks_and_commands_are_errors() {
    let module = Prometheus::default();
    assert!(
        module
            .export(&check(&[("target", "https://prometheus.example")]))
            .is_err()
    );
    assert!(
        module
            .import("curl https://prometheus.example/other")
            .is_err()
    );
    assert!(
        module
            .import("curl https://prometheus.example/api/v1/query --data-urlencode 'time=1'")
            .is_err()
    );
    assert!(
        module
            .import("curl -u a:b https://prometheus.example/api/v1/query?query=up")
            .is_err()
    );
    assert!(module.import("wget x").is_err());
}
