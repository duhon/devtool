# gRPC module release notes

## 5.1.1

- A run whose descriptors are not loaded yet (a check that was never edited, like one the Agent runs) asks server reflection for them and goes on when it answers, instead of failing with "not loaded; add #proto or run Discover".

## 5.1.0

- `Transform: {{$name(args)}}` in `#options`: the module hands its driver answer to the Transform and shows what comes back.
- Discovered names stay offered (and visible to the Agent) after they age; the next hint after 10 minutes refreshes them, and a failed refresh keeps the old ones.

## 5.0.0

- `#headers` is `#metadata`. Saved checks are not converted: rename the section by hand.

## 4.0.0

- A WebAssembly module for Services DevTools 4.0; it needs that version or newer.
- `#endpoint` is `#target` and `#message` is `#payload`. Saved checks, templates and
  hints are not converted: rename their sections by hand.
- The Agent reads the schema the module discovered in full, not a short summary.

## 3.2.2

- The Agent can load the module's skill, `module-grpc`. Its description was not valid
  YAML, so Copilot skipped the skill and answered "Skill not found".

## 3.2.1

- Settings → Modules shows the gRPC module's name and description before it is
  installed.

## 3.2.0

- The gRPC module is released apart from Services DevTools: install and update it in
  Settings → Modules. It works with Services DevTools 3.2.0 or newer.
- The module brings its Agent skill, `module-grpc`, with its request syntax and examples.
