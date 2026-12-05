use services_module_artemis::Artemis;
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

const REQUEST: &str = "{\n  \"type\": \"read\",\n  \"mbean\": \"java.lang:type=Memory\",\n  \"attribute\": \"HeapMemoryUsage\"\n}";

#[test]
fn a_jolokia_command_exports_its_post_and_imports_back() {
    let module = Artemis::default();
    let curl = module
        .export(&check(&[
            ("target", "http://artemis.example:8161"),
            ("action", "JOLOKIA"),
            ("metadata", "Authorization: Basic fixture"),
            ("payload", REQUEST),
        ]))
        .unwrap();
    assert_eq!(
        curl,
        "curl \\
  --request POST \\
  --url 'http://artemis.example:8161/console/jolokia' \\
  --header 'Content-Type: application/json' \\
  --header 'Accept: application/json' \\
  --header 'Origin: http://artemis.example:8161' \\
  --header 'Authorization: Basic fixture' \\
  --data '{
  \"type\": \"read\",
  \"mbean\": \"java.lang:type=Memory\",
  \"attribute\": \"HeapMemoryUsage\"
}'"
    );
    assert_eq!(
        module.import(&curl).unwrap(),
        format!(
            "#target\nhttp://artemis.example:8161\n#action\nJOLOKIA\n#metadata\nAuthorization: Basic fixture\n#payload\n{REQUEST}"
        )
    );
}

#[test]
fn import_keeps_other_jolokia_paths_and_one_line_forms() {
    let imported = Artemis::default()
        .import("curl -X POST http://artemis.example:8080/jolokia -H 'Content-Type: text/plain' -d '[{\"type\":\"version\"}]'")
        .unwrap();
    assert_eq!(
        imported,
        "#target\nhttp://artemis.example:8080/jolokia\n#action\nJOLOKIA\n#metadata\nContent-Type: text/plain\n#payload\n[\n  {\n    \"type\": \"version\"\n  }\n]"
    );
}

#[test]
fn only_jolokia_exports_and_only_json_bodies_import() {
    let module = Artemis::default();
    let error = module
        .export(&check(&[
            ("target", "http://artemis.example:8161"),
            ("action", "PURGE /orders"),
        ]))
        .unwrap_err();
    assert!(
        error.starts_with("PURGE makes several Jolokia calls"),
        "{error}"
    );
    assert!(
        module
            .export(&check(&[
                ("target", "http://artemis.example:8161"),
                ("action", "JOLOKIA"),
                ("payload", "not json"),
            ]))
            .is_err()
    );
    assert!(module.import("curl http://artemis.example:8161").is_err());
    assert!(
        module
            .import("curl http://artemis.example:8161 -d 'plain'")
            .is_err()
    );
}
