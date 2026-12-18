# Wave 7K: Queue / Stream Browser (Kafka, RabbitMQ) as a Plugin (short plan)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **Status: short plan, deliberately not expanded.** Listed as a follow-up for the reasons below; expand with `superpowers:writing-plans` once the open questions are decided.

**Goal:** Browse Kafka topics/partitions/consumer groups and RabbitMQ queues/exchanges, peek messages, and (with confirmation) publish a message, from a plugin connection.

**Why a plugin and why later:**
- Roadmap §4 row 9 says "sebagai plugin"; ADR 0002 (`docs/adr/0002-engine-driver-plugins.md`) decides that new engines are plugins, and names Kafka explicitly as a **sidecar** case (binary protocol, native library: JSON-RPC over stdio, desktop only, approval per SHA-256, `src/driver_api/sidecar.rs`).
- `EngineDriver` today is table-shaped (`list_databases`/`list_schemas`/`list_tables`/`list_columns`/`execute` → rows). Topics → tables and "peek N messages" → rows fit; but consumer-group lag, live tailing and publish do not, and would need either new optional capabilities in `EngineCapabilities` or a generic "custom panel" ABI. That ABI decision should not be made inside a feature wave.
- RabbitMQ has an HTTP management API, so it fits the **Wasm** host (HTTP through the host with an allowlist, `src/driver_api/http.rs`); Kafka needs `rdkafka`/`librdkafka` or a JVM/Go client, i.e. a sidecar. Two different plugin kinds for one "feature".

**Proposed shape (for the follow-up plan):**
1. RabbitMQ Wasm plugin first (smallest): vhosts → databases, queues/exchanges → tables, `peek` via management API `POST /api/queues/{vhost}/{q}/get` with `ackmode=ack_requeue_true` (non-destructive) → rows. Read-only; agents classify as `Unknown` → refused (ADR 0002 fail-closed).
2. Kafka sidecar plugin (Go with `franz-go` or Rust with `rdkafka` in the sidecar binary, not in Tabular): clusters → databases, topics → tables, columns `partition, offset, timestamp, key, value, headers`; `execute` accepts a small JSON query `{"topic":"orders","from":"latest-100","partition":null}`.
3. Host additions (separate ADR): `EngineCapabilities::streaming` + a `tail` method returning a subscription id polled by the host; a publish action behind `style::confirm_dialog_with` and never exposed to MCP.

**Open decisions for the owner:** sidecar language for Kafka; whether to extend `EngineDriver` with streaming (ADR) or ship v1 as peek-only tables; whether publishing is in scope at all.

**Review focus for the eventual plan:** peek must never consume (RabbitMQ requeue, Kafka no commit of consumer offsets: use a random group id without commits); large messages truncated; Avro/Protobuf payloads shown as hex with a schema-registry follow-up; SASL/TLS secrets stored like other plugin secrets (`plugin_options` + keychain).
