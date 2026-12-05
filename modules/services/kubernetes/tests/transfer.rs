#![allow(dead_code)]
mod common;

use common::check;
use services_module_kubernetes::Kubernetes;
use services_sdk::Module;

#[test]
fn export_writes_one_long_option_per_line() {
    let text = "#target\nk8s://dev/shop\n#action\nlogs deployment/web\n#metadata\nContainer: app\nTail: 50\nSince: 15m\nPrevious: true\nTimestamps: true\n#options\nGrep: error";
    assert_eq!(
        Kubernetes::default().export(&check(text)).unwrap(),
        "kubectl \\\n  --context 'dev' \\\n  --namespace 'shop' \\\n  logs deployment/web \\\n  --container 'app' \\\n  --tail '50' \\\n  --since '900s' \\\n  --previous \\\n  --timestamps"
    );
}

#[test]
fn export_maps_reads_and_writes() {
    let export = |text: &str| Kubernetes::default().export(&check(text)).unwrap();
    assert_eq!(
        export(
            "#target\nk8s://dev/shop\n#action\nwatch pods\n#metadata\nSelector: app=web\n#options\nFormat: table"
        ),
        "kubectl \\\n  --context 'dev' \\\n  --namespace 'shop' \\\n  get pods \\\n  --selector 'app=web' \\\n  --watch \\\n  --output 'wide'"
    );
    assert_eq!(
        export(
            "#target\nk8s://dev/shop\n#action\nrollout undo deployment/web\n#metadata\nRevision: 2\nDry-Run: server"
        ),
        "kubectl \\\n  --context 'dev' \\\n  --namespace 'shop' \\\n  rollout undo deployment/web \\\n  --dry-run=server \\\n  --to-revision '2'"
    );
    assert_eq!(
        export("#target\nk8s://dev/shop\n#action\nlabel pods/web tier=front old-"),
        "kubectl \\\n  --context 'dev' \\\n  --namespace 'shop' \\\n  label pods/web \\\n  tier=front \\\n  old-"
    );
    assert_eq!(
        export(
            "#target\nk8s://dev/shop\n#action\npatch deployment/web\n#metadata\nPatch-Type: merge\n#payload\n{\"spec\": {\"replicas\": 2}}"
        ),
        "kubectl \\\n  --context 'dev' \\\n  --namespace 'shop' \\\n  patch deployment/web \\\n  --type 'merge' \\\n  --patch '{\"spec\": {\"replicas\": 2}}'"
    );
}

const APPLY: &str = "#target\nk8s://dev/shop\n#action\napply\n#metadata\nForce: true\n#payload\napiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: web";

#[test]
fn export_puts_objects_in_a_quoted_heredoc_and_import_reads_it_back() {
    let module = Kubernetes::default();
    let command = module.export(&check(APPLY)).unwrap();
    assert_eq!(
        command,
        "kubectl \\\n  --context 'dev' \\\n  --namespace 'shop' \\\n  apply \\\n  --server-side \\\n  --force-conflicts \\\n  --filename - <<'EOF'\napiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: web\nEOF"
    );
    assert_eq!(module.import(&command).unwrap(), APPLY);
}

#[test]
fn import_reads_the_multi_line_and_the_one_line_form() {
    let module = Kubernetes::default();
    let text = "#target\nk8s://dev/shop\n#action\nlogs deployment/web\n#metadata\nContainer: app\nTail: 50\nPrevious: true";
    let one = "kubectl --context=dev -n shop logs deployment/web -c app --tail=50 -p";
    assert_eq!(module.import(one).unwrap(), text);
    let exported = module.export(&check(text)).unwrap();
    assert_eq!(module.import(&exported).unwrap(), text);
    assert_eq!(
        module
            .import("kubectl --context dev get pods web -w")
            .unwrap(),
        "#target\nk8s://dev/default\n#action\nwatch pods web"
    );
    assert_eq!(
        module
            .import("kubectl --context dev --namespace shop get deploy -l 'app in (a,b)' -o wide")
            .unwrap(),
        "#target\nk8s://dev/shop\n#action\nget deploy\n#metadata\nSelector: app in (a,b)\n#options\nFormat: table"
    );
    assert_eq!(
        module
            .import("kubectl --context dev -n shop patch deploy/web -p '{\"a\":1}' --type merge")
            .unwrap(),
        "#target\nk8s://dev/shop\n#action\npatch deploy/web\n#metadata\nPatch-Type: merge\n#payload\n{\"a\":1}"
    );
}

#[test]
fn import_and_export_refuse_what_they_cannot_map() {
    let module = Kubernetes::default();
    for command in [
        "kubectl -n shop get pods",
        "kubectl --context dev exec web -- ls",
        "kubectl --context dev get pods --all-namespaces",
        "kubectl --context dev get pods -o name",
        "kubectl --context dev apply -f deploy.yaml",
        "kubectl --context dev apply -f - <<'EOF'\nkind: A",
        "kubectl --context dev describe pods/web -l app=web",
        "kubectl --context dev get pods | wc -l",
        "helm list",
    ] {
        assert!(module.import(command).is_err(), "{command}");
    }
    let patch = "#target\nk8s://dev/shop\n#action\npatch deployment/web\n#metadata\nPatch-Type: apply\n#payload\n{}";
    assert!(module.export(&check(patch)).is_err());
    assert!(
        module
            .export(&check("#target\nk8s://dev/shop\n#action\nexec web"))
            .is_err()
    );
}
