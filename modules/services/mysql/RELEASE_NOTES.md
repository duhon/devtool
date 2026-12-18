# MySQL module release notes

## 4.3.2

- Discovering a connection stops its query on the server after 15 s.

## 4.3.1

- A `#target` given by a variable (`{{.var.…}}`) runs: the `mysql://` check waits for the variables to resolve.

## 4.3.0

- Export/Import as the `mysql` client in the Transfer panel, with long flags; the password goes in `MYSQL_PWD`.

## 4.2.0

- `Transform: {{$name(args)}}` in `#options`: the module hands its driver answer to the Transform and shows what comes back.
- Discovered names stay offered (and visible to the Agent) after they age; the next hint after 10 minutes refreshes them, and a failed refresh keeps the old ones.

## 4.1.0

- `Format: vertical` is removed: `Format` takes `table` or `json`. MySQL keeps `\G` after the query.
- New `#options` key `Columns-Size` (`name=20`): the width of a column in characters.
- `Format: table | json | vertical` is offered in `#options` hints.
- A `Format: json` reply is highlighted as JSON and folds by brackets.

## 4.0.0

- A WebAssembly module for Services DevTools 4.0; it needs that version or newer.
- `#endpoint` is `#target` and `#query` is `#payload`. Saved checks, templates and
  hints are not converted: rename their sections by hand.
- The Agent reads the schema the module discovered in full, not a short summary.

## 3.2.2

- The Agent can load the module's skill, `module-mysql`. Its description was not valid
  YAML, so Copilot skipped the skill and answered "Skill not found".

## 3.2.1

- Settings → Modules shows the MySQL module's name and description before it is
  installed.

## 3.2.0

- The MySQL module is released apart from Services DevTools: install and update it in
  Settings → Modules. It works with Services DevTools 3.2.0 or newer.
- The module brings its Agent skill, `module-mysql`, with its request syntax and examples.
