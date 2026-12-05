---
name: module-artemis
description: "ActiveMQ Artemis checks in the Services DevTools Console: #target, #action commands (QUEUES, ADDRESSES, CONSUMERS, BROWSE, RECEIVE, SEND, PUBLISH, PURGE, MOVE, RETRY, PAUSE, RESUME, JOLOKIA, SUBSCRIBE) with WHERE, LIMIT, SET and TO, #metadata, #options and #payload, through the broker's Jolokia console API or its STOMP acceptor. Load before writing, editing or explaining Artemis requests."
---

# Artemis service

Apache ActiveMQ Artemis through its Jolokia management API, the broker's web
console (port 8161), or through STOMP 1.2 (port 61613) for messaging only.

- `#target` is only the broker: the web console URL, `http://user:password@host:8161`
  (`https://` with TLS), or its Jolokia URL when that is not at
  `/console/jolokia`. Log in in the URL or with an `Authorization: Basic …`
  header in `#metadata`, not both; the user needs a management role.
  `stomp://user:password@host:61613` (`stomp+ssl://` or `stomps://` with TLS)
  talks STOMP instead: see STOMP below.
- `#metadata` are HTTP headers of every Jolokia call, plus `Message-Persistent: false`
  (SEND, PUBLISH) for a non-persistent message.
- `#action` is a command, its `/queue` or `/address`, then clauses, on one
  line or several. It defaults to QUEUES. A name with spaces or `=<>!,()` is
  quoted: `'my queue'`; a quote inside doubles: `'it''s'`.
- `#options`: Format, Columns-Type, Columns-Size.
- `#payload` is the message of SEND and PUBLISH, or the request of JOLOKIA.

Commands:

- QUEUES, ADDRESSES and CONSUMERS list what the broker has, 100 rows by
  default. They take one condition, `WHERE column op value` with `=`, `!=`,
  `<`, `>`, `CONTAINS` or `NOT CONTAINS` (`QUEUES WHERE messages > 0`), or a
  name part (`QUEUES orders`: names containing it; `CONSUMERS /orders`: that
  queue's consumers). An unknown column fails with the list of columns.
- BROWSE `/queue` shows messages without consuming them, 10 by default:
  message-id, timestamp, body, properties and headers (priority, durable,
  redelivered, expiration, …). Messages out with consumers are not browsable.
  A DLQ or ExpiryQueue message shows where it came from in its `_AMQ_ORIG_*`
  properties.
- RECEIVE `/queue` removes messages and returns them, 1 by default.
  Management has no consumer: it browses, then removes the messages it could
  show; one that another consumer got first is skipped.
- SEND `/queue` and PUBLISH `/address` put a text message with `#payload` there.
  `SET name = 'value', …` adds string properties; values are always quoted.
  Returns the message ID.
- PURGE `/queue` deletes messages; MOVE `/queue` TO `/queue` moves them; both
  take an optional WHERE. RETRY `/DLQ` sends dead letters back to their
  queues. PAUSE and RESUME `/queue` stop and restart delivery. Each returns
  the count or the paused state.
- JOLOKIA sends `#payload`, one Jolokia request object or an array, as is and
  shows each reply's status, value and error.
- Export curl / Import curl (Transfer panel) work for JOLOKIA only: the one POST it sends.
  Other commands make several dependent calls and fail to export; an imported curl always
  becomes a JOLOKIA check.

- SUBSCRIBE `/address` needs a STOMP target: it streams each message published
  to the address as a JSON line until the run is stopped (1 MiB at most).

STOMP (`stomp://` target) runs SEND, PUBLISH, RECEIVE and SUBSCRIBE as a
consumer or producer; the management commands and BROWSE need the web console
(STOMP cannot browse without consuming). SEND goes ANYCAST to a queue, PUBLISH
and SUBSCRIBE MULTICAST to an address; SET properties become message headers;
the broker confirms the send, but returns no message ID. RECEIVE acknowledges
up to LIMIT messages and stops 1 s after the last one (or the subscription);
messages the broker sent beyond LIMIT go back to the queue. `#metadata` takes
only `Message-Persistent`. No curl export. Debug lists the frames, the
passcode masked.

WHERE of BROWSE, RECEIVE, PURGE, MOVE and SUBSCRIBE is a JMS selector
(`tenant = 't1' AND AMQPriority > 4`). `LIMIT n` goes last, 1-1000; a list
warns when the broker has more.

      #check failed orders
      #target
      http://user:password@localhost:8161
      #action
      BROWSE /DLQ
      WHERE _AMQ_ORIG_ADDRESS = 'orders'
      LIMIT 20

      #check new order
      #target
      http://localhost:8161
      #metadata
      Authorization: Basic YWRtaW46YWRtaW4=
      #action
      SEND /orders SET tenant = 't1', _AMQ_GROUP_ID = 'g1'
      #payload
      {"id":7}

      #check order events
      #target
      stomp://user:password@localhost:61613
      #action
      SUBSCRIBE /order.events WHERE tenant = 't1'

Properties are sent as strings, so `_AMQ_SCHED_DELIVERY` can't schedule a
message. The broker returns at most `management-message-attribute-size-limit`
characters of a body (256 by default, set in broker.xml): BROWSE warns about
cut bodies, and RECEIVE leaves such messages in the queue rather than lose the
rest. Bytes bodies are shown as UTF-8 text or hex. Debug lists the Jolokia
operations, with passwords and the Authorization header masked.
