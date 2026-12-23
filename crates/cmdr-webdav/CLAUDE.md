# cmdr-webdav

The WebDAV backend: a `Volume` over one `reqwest` client and one account, shaped like `crates/cmdr-sftp`. Fixtures:
`apps/desktop/test/webdav-servers/start.sh`.

## Module map

- `params.rs`: `WebdavConnectionParams` and the store key (`scheme://host:port`, scoped by username). `https_first.rs`:
  `http` tries `https` first.
- `errors.rs`: `WebdavConnectError`, the status table (`map_refusal` by `Attempted`). `tls_trust.rs`: certificate pins.
- `transport.rs`: `WebdavClient`, PROPFIND, connect probe; `transport/sign_in.rs`: signing and sending. `digest.rs`:
  Digest's arithmetic. `propfind.rs`: `multistatus` parsing. `urls.rs`: remote paths as URLs. `chunking.rs`: Nextcloud's
  chunked-upload URLs and plan.
- `volume/`: `mod.rs` (the volume, `connect_webdav_volume`, `send`), `paths.rs`, `query.rs`, `streams.rs` (GET),
  `writes.rs` (the PUT), `read_ahead.rs`, `unknown_length.rs`, `chunked_upload.rs`, `mutation.rs`, `delete_aside.rs`,
  `copy.rs`, `scan.rs`, `reconnect.rs` (`http_session` hooks), `volume_impl.rs`, `testing.rs` (fixtures, `testing`
  feature).

## Must-knows

- ❗ **`reqwest` stays in `transport.rs` and its `sign_in.rs`, `errors.rs`, `streams.rs`, `writes.rs`,
  `chunked_upload.rs`, and `volume/mod.rs`'s `send`.** Everything else works in `Url`s, `StatusCode`s, and
  `PropfindEntry`s. Its features: a subset of the app's, or reqwest enters the graph twice.
- ❌ **Never classify by message.** A status by number plus `Attempted`; a `reqwest::Error` by `is_timeout` /
  `is_connect` / `is_request`; a TLS refusal by its `rustls::Error`, in `tls_trust.rs` only.
- ❗ **A pin trusts one certificate macOS refused**, ❌ never a broken handshake (`tls_trust.rs`).
- ❗ **Every wire-touching delegator wraps itself in `noting`**: it races each operation against the client's `lost`
  token, so a SILENT server (30 s) cuts them with `DeviceDisconnected`. `DETAILS.md` § "Silent or slow".
- ❗ **Every request goes out through `WebdavClient::send` or `propfind`**, which sign it; body reads count as `heard`.
- ❗ **A buffered body goes through `read_body` with a cap**, ❌ never `.text()` / `.bytes()`.
- ❌ **No `read_timeout`, no `.timeout()` on the streaming PUT or GET, no timeout read as a lost server**
  (`transport.rs`).
- ❌ **One unattended auth attempt**: a 401 on the re-probe moves to `NeedsCredentials` and stops.
- ❌ **Never Basic to a Digest-only server** (over `http` the probe asks unsigned first), ❌ never `PermissionDenied`
  for a stale nonce. DETAILS § "Digest".
- ❗ **A cookie jar AND Basic every time** otherwise, or Nextcloud hashes the password per request. DETAILS § "Session
  cookies".
- ❗ **Redirects are off**: a followed MOVE or COPY would resend `Destination` elsewhere.
- ❗ **The engine owns staging**: ❌ don't stage a `CreateOrReplace` again; only `CreateNew` stages here. DETAILS §
  "Write staging".
- ❗ **A PUT whose byte count disagrees with its `Content-Length` fails and removes its target**: hyper truncates a
  longer body. The body reads one piece AHEAD: `fetched` guards the size, `handed` drives progress; ❌ never collapse
  them.
- ❗ **A PUT of unknown length: its 2xx proves nothing** (ask the stored length back), and a failing source CUTS the
  body, ❌ never ends it. DETAILS § "An upload of unknown length".
- ❗ **On a Nextcloud, a file past 64 MiB, or past 1 MiB and of unknown length, goes up in chunks**; the target sees
  nothing until the assembling MOVE. DETAILS § "Chunked uploads (Nextcloud)".
- ❗ **`Range` may be ignored**: a 200 to a ranged GET is skipped locally (fixture `webdav-fixture-norange`).
- ❗ **Unbounded space reads `oc:size`, ❌ never `quota-used-bytes`** (an unlimited Nextcloud answers `0`). DETAILS §
  "What a real server answers".
- ❗ **Dates beyond the mtime only where the connect probe saw `nc:creation_time`**; ❌ no date PROPPATCH on `mod_dav`.
  DETAILS § "Dates".
- ❗ **DELETE and a forced MOVE are recursive; the trait's verbs aren't.** Both refuse a held collection, then move it
  aside. DETAILS § "A folder's DELETE".
- ❌ Never `root_anchored`, never a stat per child in a scan, never `authoritative_listing` (coverage is `None`).
- ❗ **A row's path text stays `RemoteRoot::to_app_path`'s**, ❌ not `to_app`'s canonical one. DETAILS § "Path
  handling".

Decisions and full tables: `DETAILS.md`; read it before non-trivial work here.
