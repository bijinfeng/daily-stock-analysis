# Feishu stream protocol subset

## Static authority and provenance

Protocol authority: official `larksuite/oapi-sdk-python`, commit
`7d8d83c85be60e6d315e416cdfe83bbcac371f39`. The upstream Python was inspected
as source only, not imported or executed. This is a pinned protocol supplement,
not a claim that the original application's unpinned `lark-oapi>=1.0.0`
dependency always installed this exact SDK revision.

Citations below are repository-relative paths and line numbers at that commit:

- `lark_oapi/ws/pb/pbbp2_pb2.py:27-138`: proto2 Header has required UTF-8
  `key=1`, `value=2`; Frame has required `SeqID=1`/`LogID=2` (uint64),
  `service=3`/`method=4` (int32), repeated Header `headers=5`, optional strings
  `payload_encoding=6`, `payload_type=7`, bytes `payload=8`, string `LogIDNew=9`.
- `lark_oapi/ws/enum.py:4-13`: CONTROL=0, DATA=1; event/card/ping/pong names.
  `lark_oapi/ws/const.py:4,16-21`: query `service_id` and exact header names.
- `lark_oapi/ws/client.py:49-60,211-221,228-238`: ping is a binary Frame with
  SeqID=LogID=0, endpoint URL's service_id, method CONTROL, type=ping;
  PingInterval is passed to `asyncio.sleep` in **seconds**.
- `lark_oapi/ws/client.py:346-358,490-494` and `model.py:6-16`: pong payload
  can update ClientConfig, including PingInterval. Endpoint ClientConfig is
  consumed before connecting (`client.py:327-329`).
- `lark_oapi/ws/client.py:360-405`: DATA needs message_id, trace_id, sum, seq,
  type. Event callback acceptance is followed by ACK on the **same Frame**,
  replacing payload with JSON Response(code=200), appending biz_rt in elapsed
  milliseconds. It does not require waiting for a detached business job.
- `lark_oapi/ws/client.py:472-488`: fragment indexes are zero-based; fragments
  are joined in seq order, keyed by message_id, with five-second cache TTL.
  Every valid incomplete fragment, including an identical replay, refreshes TTL
  via `ExpiringCache.set` (`lark_oapi/core/cache/expiring_cache.py:34-36`).

## Implemented subset and local safety policy

`codec.rs` implements this schema without an additional protobuf dependency.
Required fields/wire types, UTF-8, varint overflow, truncation and fragment
metadata are checked. Unknown protobuf fields of wire types 0/1/2/5 are skipped
and retained verbatim in ACKs. Groups (wire types 3/4), duplicate known scalar
fields, duplicate header keys, non-event DATA, unknown control types and any
nonempty payload_encoding are rejected explicitly. No compression/encryption
scheme is guessed. `payload_type` is retained rather than assigned a new meaning.

ACK preserves the completing fragment's correlation fields, headers, optional
fields and unknown fields; it replaces payload and biz_rt. A completed packet
replay gets another ACK without redispatch. Completion replay cache is scoped
to this live connection, expires at five minutes, and holds at most 1024 IDs.
Persistent business-message deduplication across reconnect/restart remains the
bot-core store's responsibility, not this volatile packet cache.

Local limits (defensive choices, **not asserted Feishu protocol maxima**):

- Decoded application frame: 2 MiB; assembled event: 1 MiB.
- At most 256 protobuf fields, 128 headers, 512 bytes per header key/value or
  optional metadata string, 64 KiB total non-payload wire metadata.
- At most 128 fragments/message, 64 pending messages, 4 MiB buffered payload.
- Pending fragments expire after five seconds without a valid incomplete
  fragment, including an identical duplicate; each refreshes TTL without adding
  buffered bytes or entries. Conflicting duplicates are rejected without
  refreshing TTL. Stale storage is pruned on the next incoming application frame.
  State is also dropped with the connection.
- PingInterval: positive integer seconds, maximum 86400; default 120.
- Accepted-event queue: 32 events; generic outgoing-control queue: 8 requests.
  Overflow terminates the socket without ACKing the unaccepted event. Existing
  outer reconnect/backoff is unchanged. WebSocket transport's existing native
  frame/message bounds remain in force before the smaller application bound.

A single owned transport task continues protocol heartbeats, RFC6455 Ping/Pong,
fragment assembly and quick ACKs while the outer dispatcher is busy. Dropping
FeishuConnection aborts that task. ACK means valid JSON was accepted into the
bounded in-memory queue (or the packet was already accepted), **not** durable
business completion or an exactly-once business guarantee. Abrupt process loss
can lose queued, acknowledged events; this matches the deliberately quick
callback acceptance boundary, not a transactional delivery guarantee.

## Fixtures and offline verification

`src/transport_tests.rs` independently hand-encodes wire tags from the descriptor;
it does not call the production encoder. Fixtures carry synthetic packet/trace
IDs and JSON, never recorded private messages or credentials. A small localhost
RFC6455 test peer provides binary roundtrips, out-of-order/duplicate fragments,
ACK replay correlation, queue overflow, transport drop and a pong-driven heartbeat
while no caller polls next_event. The production BotPlatform::connect path is
covered through a fixture HTTP endpoint response pointing only at localhost.
A synthetic `im.message.receive_v1` envelope passes through that connection as
out-of-order binary fragments (including an identical incomplete replay), then
through `BotPlatform::parse_event` and the shared `bot_session_id` consumer,
asserting sender/chat/message IDs, mention-stripped text and the identity key.

`src/codec.rs` unit fixtures cover malformed/truncated protobuf, unknown fields,
exact ACK bytes, fragment conflicts/count/seq/time/byte bounds, replay metadata
bounds, unsupported encoding and bad JSON. `bot-core/src/ws.rs` loopback tests
cover unchanged default JSON semantics and byte-preserving raw frames with
RFC6455 Ping/Pong. No real Feishu connection, credentials, live HTTP message
send, card handling, encrypted payload support or `/analyze` bridge is tested or
implemented here.
