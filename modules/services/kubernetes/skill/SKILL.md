---
name: module-kubernetes
description: "Kubernetes checks in the Services DevTools Console: the k8s://context/namespace #target, the #action verb, #metadata, #options and #payload sections and how results are shown. Load before writing, editing or explaining Kubernetes requests."
---

# Kubernetes service

Runs kubectl-style commands through the host `kubernetes` driver, which reads the
user's kubeconfig; no `kubectl` is needed. Never invent contexts, namespaces or
object names: discovery offers the real ones (contexts, namespaces, resources,
object names, labels, containers and OpenAPI fields).

```text
#check Web pods
#target
k8s://<context>/<namespace>
#action
get pods
#metadata
Selector: app=web
#options
Format: table
```

`#target` is `k8s://<context>/<namespace>`. The namespace is after the last `/`, so
a context may contain slashes (an EKS ARN). Cluster-scoped resources ignore it.

`#action` takes one command and one object, `<resource>/<name>` or `<resource> <name>`.
A resource is a plural, singular, short name or kind (`pods`, `po`, `deploy`,
`deployment.apps`):

- Reads: `get <resource>[/<name>]`, `watch <resource>[/<name>]`,
  `describe <resource>/<name>`, `logs <pod or workload>/<name>`,
  `events [<resource>/<name>]`, `top pods|nodes`, `api-resources`,
  `auth can-i <verb> <resource>[/<name>]`, `rollout status <resource>/<name>`,
  `rollout history deployment/<name>`.
- Writes change the cluster at once: `apply`, `create` (objects from `#payload`),
  `patch <resource>/<name>`, `scale <resource>/<name>`, `delete <resource>/<name>`,
  `rollout restart <resource>/<name>`, `rollout undo deployment/<name>`,
  `label` / `annotate <resource>/<name> key=value… key-`.
- `exec`, `cp`, `edit`, `port-forward` and `attach` are not supported.

`#metadata` holds request parameters; each is valid only for some commands:

- `Selector` (label selector): get, watch, logs, events, top, delete.
  `Field-Selector`: get, watch, events, delete. `Limit: n`: get, events.
  A name and a `Selector` cannot be combined in `get`.
- Logs: `Container`, `Tail: n`, `Since: 15m` or an RFC 3339 time,
  `Previous`, `Timestamps`, `Follow` (`true`/`false`). `logs` of a workload or
  with `Selector` reads all its pods; narrow down with `Container`.
- `Replicas: n` for scale; `Revision: n` for rollout undo/history;
  `Patch-Type: merge|json|strategic|apply` for patch;
  `Dry-Run: server` for every write; `Force: true` for apply (server-side apply
  takes the conflicting fields); `Grace-Period: s` for delete.

`#payload` holds YAML (several documents separated by `---`) or JSON for `apply`,
`create` and `patch`. Objects need `apiVersion` and `kind`; a `List` is flattened.
Their namespace is the target's.

`#options` are app-side only:

- `Format: raw` (default, kubectl-like text), `table` (adds the wide columns such
  as `IP` and `NODE`, like `-o wide`), `json` or `yaml` (the API object).
- `Columns`: server column names or paths (`metadata.name`,
  `.spec.containers[*].image`, `metadata.labels['app']`).
- `Table-Sort` (a leading `-` sorts descending), `Table-Count` (default 100,
  `0` for all), `Table-Offset`, `Columns-Type`, `Columns-Size`.
- `Logs: json` reads every log line as a JSON object; `Grep: <regex>` filters
  rows, lines or objects.
- `Transform: {{$fn(args)}}` gets the rows as objects keyed by column header (the
  whole API object under `object`), the log lines, or the API object with
  `Format: json|yaml`. `watch` and `logs` with `Follow` are transformed when they
  end; on Stop the output so far is transformed as text.
- The console's `Repeat`, `Repeat-Until` and `Timeout` also apply.

Prefer reads; before a write, say what it changes and suggest `Dry-Run: server`
first. Never copy secrets out of `get secrets` output into documents.

Export/Import (Transfer) converts a check to and from a `kubectl` command; `--context` is required on import and the namespace defaults to `default`.
