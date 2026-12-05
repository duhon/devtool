---
name: module-graphql
description: "GraphQL checks in the Services DevTools Console: #target, #metadata, #payload and #variables. Load before writing, editing or explaining GraphQL requests."
---

# GraphQL service

```text
#check Items
#target
https://<host>/graphql
#metadata
Authorization: Bearer {{.env.TOKEN}}
#payload
query Items($limit: Int) {
  items(limit: $limit) { id name }
}
#variables
{"limit": 10}
```

- `#target` is the GraphQL endpoint URL, without spaces.
- `#metadata` holds HTTP headers, one `Name: value` per line. Put credentials in
  variable references (`{{.env.X}}`, `{{.var.x}}`), never as literals.
- `#payload` is the operation, required; text before the first section marker is
  taken as the query too. Keep fragments, operation definitions and `$variable`
  references intact. No `operationName` is sent, so keep one operation per check.
- `#variables` is one JSON object. Variable references inside it are escaped as
  JSON where they land.
- `#options` takes no module keys: only the console's `Repeat`, `Repeat-Until`,
  `Timeout` and `Transform: {{$fn(args)}}` (applied to the response JSON).

The check is POSTed through the host `http` driver as `{query, variables}`. The
response is pretty JSON (text if it is not JSON). HTTP 4xx is a warning and 5xx an
error. GraphQL `errors` in a 200 response are part of the answer: report them.

The schema comes from introspection when the user asks for hints. It is kept per
endpoint and headers, refreshed after ten minutes, and the old one is served until
the new one arrives. Read the discovered schema for field, argument and type names
instead of guessing. A failed introspection does not prove the endpoint rejects
queries; introspection may simply be disabled.
