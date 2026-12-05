# Artemis module release notes

## 6.3.0

- STOMP: a `stomp://user:password@host:61613` target (`stomp+ssl://` with TLS) sends and receives over STOMP 1.2 instead of the web console. SEND, PUBLISH and RECEIVE work over it; the management commands and BROWSE still need `http://`.
- `SUBSCRIBE /address [WHERE selector]` (STOMP only) streams the messages published to an address as JSON lines until the run is stopped.

## 6.2.0

- Export/Import as curl in the Transfer panel: a `JOLOKIA` check exports as the one POST it sends; other commands make several dependent calls and are not exported. An imported curl becomes a `JOLOKIA` check.

## 6.1.0

- `Transform: {{$name(args)}}` in `#options` works here: `.` is `{columns, columnTypes, rows}` of the action; an array of objects or `{columns, rows}` shows as a table, anything else as JSON.
- Discovered names stay offered (and visible to the Agent) after they age; the next hint after 10 minutes refreshes them, and a failed refresh keeps the old ones.

## 6.0.0

- A `Format: json` reply is highlighted as JSON and folds by brackets.
- `Format: vertical` is removed: `Format` takes `table` or `json`.
- `#headers` is `#metadata` (`#headers` still works, unlisted). `Persistent` moved from `#options` to `#metadata` as `Message-Persistent`.

## 5.0.0

- A WebAssembly module for Services DevTools 4.0; it needs that version or newer.
- `#endpoint` is `#target` and `#body` is `#payload`. Saved checks, templates and
  hints are not converted: rename their sections by hand.
- The Agent reads the schema the module discovered in full, not a short summary.

## 4.0.1

- The Agent can load the module's skill, `module-artemis`. Its description was not valid
  YAML, so Copilot skipped the skill and answered "Skill not found".

## 4.0.0

- A new request format. `#endpoint` is only the broker: its web console URL
  (`http://localhost:8161`) or its Jolokia URL. `#action` holds the command, its `/queue`
  or `/address` and clauses, on one line or several:
  `BROWSE /DLQ WHERE _AMQ_ORIG_ADDRESS = 'orders' LIMIT 20`. A check in the old format
  stops with a message that says where each part moved.
- New commands: ADDRESSES and CONSUMERS list addresses and consumers, PUBLISH sends a
  message to an address, PURGE deletes messages, MOVE … TO /queue moves them, RETRY sends
  dead letters back to their queues, PAUSE and RESUME stop and restart delivery, and
  JOLOKIA sends `#body` to Jolokia as is.
- `LIMIT n` replaces the Count option. A list takes one condition, such as
  `QUEUES WHERE messages > 0`, or a name part: `QUEUES orders`. BROWSE, RECEIVE, PURGE and
  MOVE take a JMS selector in `WHERE`, which replaces the Filter and Selector options.
- SEND and PUBLISH take message properties as `SET name = 'value', …`. `#headers` are
  HTTP headers now, so you can log in with `Authorization: Basic …` instead of the URL.
  `Persistent: false` replaces `Durable: false`.
- Completion offers the commands at the start of `#action`, then the broker's queues or
  addresses, without the broker's own `$sys.` and `activemq.` ones; they are read again
  when `#endpoint` or `#headers` change. Then it offers the clauses and common message
  properties. The command, the queue, the clauses and the quoted values are colored.
- Works with Services DevTools 3.4.0 or newer.

## 3.2.1

- Settings → Modules shows the Artemis module's name and description before it is
  installed.

## 3.2.0

- The Artemis module is released apart from Services DevTools: install and update it in
  Settings → Modules. It works with Services DevTools 3.2.0 or newer.
- The module brings its Agent skill, `module-artemis`, with its request syntax and examples.
