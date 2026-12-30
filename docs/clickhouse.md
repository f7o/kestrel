# ClickHouse Connector

Kestrel connects to ClickHouse through its HTTP interface (`8123` plaintext, `8443` TLS), so it
reuses the shared `rustls` + `ring` HTTP stack and adds no native-protocol dependency. ClickHouse
connections expose the SQL console, explorer database/table/column browsing, read-only mode,
query cancellation, and Copilot SQL support.

## Connection fields

| Field | Behavior |
| --- | --- |
| **Host** | Host name, IPv4 address, bracketed IPv6 address (`[::1]`), or an explicit `http://` / `https://` URL. An explicit URL may include a port and a base path (for example `https://clickhouse.internal/clickhouse`). |
| **Port** | Defaults to `8123` for HTTP. TLS modes that require HTTPS use `8443` when no explicit host port is given. An explicit port in the host URL always wins. |
| **Username / Password** | Basic authentication. The password may be left empty for any username because ClickHouse's local `default` user commonly has no password. |
| **Database** | Optional default database for queries and explorer metadata. Defaults to `default`. |
| **TLS mode** | `Prefer` and `Disable` use `http://`; `Require` uses `https://` without certificate verification; `VerifyFull` uses `https://` with certificate and host name verification. `Disable` with an explicit `https://` host is rejected, as is `Require`/`VerifyFull` with an explicit `http://` host. |
| **Read-only** | Enforces the ClickHouse read-only guard in Kestrel and sends the server-side `readonly=2` HTTP setting for read-only requests. |

To use HTTPS on a non-8443 port, include the port in the host URL (for example
`https://clickhouse.internal:8123`).

### Endpoint rules

- A host with a scheme and port (`http://host:18123`, `https://host:9440`) is used as written.
- Without a host port, `https://` profiles use `8443`; a profile port left at the UI default
  `8123` is remapped to `8443` for HTTPS. Any other configured port is used directly.
- Credentials embedded in the host URL (`user:pass@host`) are rejected; use the username and
  password fields so the secret stays in the OS keyring.
- Redirects are not followed, so Basic credentials cannot leak to another host.

## Capabilities

- **Explorer**: lists databases from `system.databases`, tables and views from `system.tables`
  (view and materialized-view engines are reported as views), and describes columns from
  `system.columns`, including nullability derived from `Nullable(...)`.
- **SQL console**: runs one statement per request against the HTTP interface with
  `default_format=JSONCompact`, decodes structured columns and rows, supports row limits
  (`max_result_rows` + `result_overflow_mode=break`, reported as truncated results), and maps
  ClickHouse error codes and HTTP statuses to Kestrel errors.
- **Types**: decodes `Nullable`, `LowCardinality`, `SimpleAggregateFunction`, booleans, signed and
  unsigned integers (including 64/128/256-bit values), floats, decimals, strings, dates/times,
  UUID/IP/enum values, and JSON-rendered `Array`/`Tuple`/`Map`/`Nested` values without panicking
  on malformed data.
- **Cancellation and timeouts**: closing the HTTP request cancels read-only ClickHouse queries
  server-side (`cancel_http_readonly_queries_on_client_close=1`). `disconnect` cancels in-flight
  work and rejects further queries.
- **Read-only mode**: two layers. Kestrel's ClickHouse SQL guard rejects writes, DDL, admin
  statements, `EXPLAIN ANALYZE`, `INTO OUTFILE`, and multi-statement scripts before any network
  I/O; read-only requests also carry the ClickHouse `readonly=2` setting as a server-side
  backstop.

## Limitations and deferred items

- **SSH tunnels** are not supported yet for ClickHouse connections.
- **Importer mapping**: DataGrip and DBeaver importers do not yet map ClickHouse connections.
- **Server administration**: `as_sql_admin()` is not implemented; server-object explorer folders
  stay hidden.
- **Inline cell editing** and **execution plans** (`explain`) are not supported.
- **Routines, sequences, ER diagrams, and object diagrams** use the generic unsupported defaults.
- **Explicit `FORMAT` clauses** are rejected so responses remain structured.
- **Multi-statement scripts** must be run one statement at a time (the SQL console splits scripts
  and opens one result tab per statement).
- **Bound parameters** are not supported by the HTTP provider yet.
- **Cluster discovery** is limited to the configured endpoint; distributed and multi-node
  topologies are not enumerated, and Kafka/dictionary engines are shown as ordinary tables.
- Type decoding keeps wide integers that exceed `i64` as text to remain lossless.

## Demo mode

The demo workspace includes an in-process ClickHouse connection named `analytics-dev` with
`analytics.events`, `analytics.sessions`, and the `analytics.daily_metrics` view:

```sh
KESTREL_DEMO_VIEW=clickhouse cargo run -p kestrel -- --demo
```

## Testing against a live server

Unit tests need no server. Live tests are opt-in and use environment variables:

```sh
KESTREL_CLICKHOUSE_URL=http://127.0.0.1:18123 \
KESTREL_CLICKHOUSE_USER=default \
KESTREL_CLICKHOUSE_PASSWORD= \
KESTREL_CLICKHOUSE_DATABASE=default \
cargo test -p kestrel-provider-clickhouse --test live -- --ignored
```

Start an isolated server with Podman or Docker, for example:

```sh
podman run -d --rm --name kestrel-clickhouse-test \
  -e CLICKHOUSE_USER=default -e CLICKHOUSE_PASSWORD=secret -e CLICKHOUSE_DB=analytics \
  -p 127.0.0.1:18123:8123 docker.io/clickhouse/clickhouse-server:24.8
```

Remove the container when finished. Live tests create and drop their own temporary table.
