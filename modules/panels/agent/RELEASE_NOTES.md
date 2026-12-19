# Agent panel release notes

## 4.3.0

- DOM inspection masks password field values; the Agent reads them only after you allow it
  ("Allow once"), each time.
- A source skill the Agent reads shows as "Skill: …" in the chat.

## 4.2.1

- Chats of a session another window just made stay open (an empty "Chat 1" no longer
  appears with two windows).

## 4.2.0

- Keeps working when you switch to another panel: the Agent button's light blinks green
  while a turn runs, turns yellow when it waits for your approval and red on an error.
- The status reads `Agent · model · Context 42% · …`: the model that answers, how full the
  chat's context window is, then what the Agent is doing (`Compacting…` while Copilot
  compacts it) or, once it has answered, the result (`OK`, `ERROR · …`).
  Needs Services DevTools 6.3.

## 4.1.0

- Asks in the chat before the Agent's web, file, shell or MCP actions (Settings → Agent access).

## 4.0.0

- The Agent panel as a WebAssembly module for Services DevTools 4.0.
- Reads the schema a service discovered in full, page by page.
