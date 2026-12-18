# Wave 7J: Record Traffic into Tests (outline)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **Status: outline.** Expand each task with `superpowers:writing-plans` before execution. Depends on Wave 7C (`hyper` server features, `SavedExample`).

**Goal:** Put a local recording proxy in front of a backend, use the frontend or a script normally, then turn the recorded exchanges into collection requests (with examples) and an integration-test suite (ordered steps with status assertions and extracted variables), without AI.

**Architecture:** Reverse-proxy mode, not a MITM forward proxy: the user points the frontend at `http://127.0.0.1:<port>` and Tabular forwards to a chosen base URL (`http` or `https`, via the existing `reqwest` client stack), so no local CA or certificate trust is needed. Headless `src/traffic/`:
- `proxy.rs` reuses the Wave 7C listener pattern (`mock_server::server`) with a forwarding service;
- `record.rs` holds `Exchange { at, method, path, query, req_headers, req_body, status, resp_headers, resp_body, millis }`, ring buffer of 2 000;
- `to_collection.rs` dedupes by `repo_endpoints::route_key` (path parameters inferred where segments vary across exchanges: numeric, UUID, hex ids);
- `to_suite.rs` builds an `http_tests::HttpTestSuite` (:297) with `HttpTestStep`s (:160), `Assertion` on status, and `Extract` (:120) for ids that later requests reuse (value seen in a response body and then in a later URL/body → `{{var}}`).

UI `src/window_egui/traffic_ui.rs`: tab with target URL, Start/Stop, exchange list, select → "Add to collection" / "Create test suite".

**Tech Stack:** `hyper` server (from 7C), `reqwest` for upstream. No new crate.

**Spec:** roadmap §4 row 12: "**Rekam trafik menjadi test** (proxy lokal merekam request → koleksi dan suite) | Membuat suite dari pemakaian nyata tanpa AI | L".

## Decisions

- D1 Reverse proxy only (no HTTPS interception, no system proxy settings). Forward-proxy MITM is a later decision with its own security review.
- D2 Redaction before anything is saved: request `Authorization`/`Cookie` become `{{token}}`-style variables or are dropped per a checkbox; response `Set-Cookie` dropped (same rule as Wave 7C D6); bodies with secret keys masked (Wave 7D `redact::body`).
- D3 Production base URLs (project environment kind Production) are refused for recording.
- D4 Recording is in memory until the user saves; nothing is written to disk implicitly.

## Review Focus

1. Upstream errors (DNS, TLS, timeout) are returned to the client as 502 with a JSON explanation and recorded as failed exchanges.
2. Large and streaming bodies (file downloads, SSE) pass through without being buffered fully; recording keeps the first 1 MB and marks truncation.
3. `Host`, `Origin`, `Referer` and redirects (`Location` pointing at the upstream) are rewritten so the browser stays on the proxy.
4. Variable extraction only links values that are long enough to be ids (≥ 6 chars or numeric ≥ 3 digits), avoiding false links on `true`, `1`, `en`.
5. Secrets typed into a login form are not saved in the suite: login bodies become `{{login_password}}` per ADR 0012's rule.

## Tasks (outline)

1. **Forwarding service** (`proxy.rs`) with header/redirect rewriting; tests against a local upstream started with the 7C server.
2. **Recorder + ring buffer** with truncation; tests.
3. **Path parameter inference + collection export** (`to_collection.rs`): tests `infers_numeric_and_uuid_params`, `dedupes_by_route_key`.
4. **Suite builder** (`to_suite.rs`): order, status assertions, extract/insert variables; tests on a recorded fixture (login → create order → get order).
5. **Redaction pass** (shared helpers from 7C/7D).
6. **Traffic tab UI** and integration with the APIs sidebar (target workspace) and the integration-test tab (open the new suite).
7. **Menu/palette/docs** (`"HTTP: Record Traffic"`), `AGENTS.md` row, ADR note in `docs/adr/` for D1.

## Left for later

HAR import into the same pipeline (overlaps Wave 2 item 2), forward proxy with a local CA, WebSocket recording.
