# Threat model

What Cmdr protects, from whom, where the trust boundaries run, what stops each threat today, and what risk we knowingly
carry. Each mitigation points to the code or doc that implements it, so you can check the claim.

- **Checked against the code** on 2026-10-05 (commits `6b4bd4a2c` and `218426862`).
- **Not in this file**: gaps an attacker could use before they're fixed. Those are tracked privately and reviewed before
  every release; each boundary below says where its gaps go.
- **Related**: the summary for security and IT teams is [getcmdr.com/trust](https://getcmdr.com/trust), and how to
  report a vulnerability is `SECURITY.md`.

## Security posture in one paragraph

Cmdr is a native macOS app (Tauri 2: a Rust core plus a WKWebView UI) that runs as the logged-in user. It isn't App
Sandboxed, because a file manager's job is to reach every file the user can, and most users grant it Full Disk Access.
Release builds are Developer ID signed, notarized, and run under the hardened runtime with an empty entitlements file
(`docs/security.md` § Entitlements). So the realistic attacker is someone who controls input Cmdr reads (a file, an
archive, a server, a device, a web response, an AI reply) or a link in the delivery chain (dependencies, CI, the update
channel, the maintainer's accounts). An attacker already running code as the user is out of scope: they can already do
whatever the user can (the Scope section of the repo-root `SECURITY.md`).

## Assets

Ranked by what losing them costs a user.

1. **The user's files**, local and remote: integrity (no silent loss or corruption, no writes outside where the user
   aimed) and confidentiality (nothing leaves the Mac unless the user sends it). With Full Disk Access this is the whole
   home folder.
2. **Credentials**: SMB, SFTP, WebDAV, and S3 passwords and keys, the user's cloud AI API key, and the license key. All
   live in the macOS Keychain (`crates/cmdr-secrets/CLAUDE.md`); SFTP can also use the user's SSH agent and key files.
3. **The code that runs**: the signed app bundle, the update chain that replaces it (minisign key, Apple Developer ID
   certificate, notarization credentials, the release workflow, `latest.json`), and helper binaries the app starts
   (`llama-server`, `adb`).
4. **Derived data on disk**: the drive index, media index (OCR text and image tags), folder-importance visits, the
   operation log (a map of the user's file activity), Ask Cmdr chats and memory, and logs. All local, none encrypted by
   Cmdr on purpose (FileVault is the layer; § 11 says why).
5. **Data that leaves the Mac**: crash reports, error-report bundles, usage stats, feedback, and what cloud AI sends to
   the user's provider. Every outbound connection is listed on `/trust` (`networkConnections` in `trust.ts`).
6. **The license system**: the production Ed25519 license-signing key and the license ledger (`docs/security.md` §
   License signing keys).
7. **The backend and its data**: `api.getcmdr.com` (Cloudflare Worker, D1, R2, KV), its secrets, and the subprocessors
   it forwards to (`trust.ts`'s `dataLocations`).

## Actors

- **The local user.** Trusted. Cmdr protects their data from mistakes (confirmations, temp+rename writes, rollback) and
  never from themselves.
- **Other processes as the same user.** Out of scope as an attacker (they already hold the user's power), but we still
  avoid handing them anything for free: no unauthenticated control channels, no plaintext secrets on disk.
- **Other local users and processes on the same Mac.** Can reach loopback ports. In scope for loopback servers.
- **A malicious file, archive, git repo, or filename.** Arrives by download, USB drive, email, or a shared folder. In
  scope: Cmdr lists, previews, indexes, OCRs, and extracts these, often in the background.
- **A hostile server or device**: an SMB, SFTP, WebDAV, or S3 endpoint, an Android phone over ADB or MTP, or a spoofed
  Bonjour (mDNS) answer on the LAN. In scope: everything such a peer sends is untrusted.
- **A network attacker**: coffee-shop Wi-Fi, a hostile LAN, or a corporate TLS-inspecting proxy (trusted by the
  organization, but still a party that sees traffic).
- **A cloud AI provider, or text that steers it.** The provider is chosen and trusted by the user for what they send;
  prompt injection through filenames and contents is in scope.
- **A compromised update channel or maintainer account**: the GitHub account, the release workflow, the website host
  serving `latest.json`, or a signing key.
- **The backend and its subprocessors** (Cloudflare, PostHog, GitHub, SMTP2Go, Google, Paddle, Hetzner): hold report and
  telemetry data, never file contents.
- **A malicious dependency or contributor.** One maintainer, AI-assisted development, outside PRs accepted
  (`docs/guides/handling-prs.md`).

## Trust boundaries

Each section: entry points, threats (STRIDE as a lens where it helps), current mitigations with pointers, and residual
risk.

### 1. The webview and the Rust core (IPC)

- **Entry points**: every Tauri command in `generate_handler![]`, callable from every window; the `cmdr-media:` URI
  scheme; the window's CSP.
- **Threats**: script injection into a webview (a filename, an error message, or an AI reply rendered as HTML) that then
  calls privileged commands (elevation of privilege); a command that leaks a secret into the webview (information
  disclosure).
- **Mitigations**:
  - The CSP allows scripts only from the app bundle (`script-src 'self'`, no `unsafe-inline`), allows no frames, and
    lets the page fetch only itself and `getcmdr.com` (`apps/desktop/src-tauri/tauri.conf.json`). No window loads a
    remote URL.
  - `withGlobalTauri` is off in release, and the dev-only MCP bridge plugin is compiled out (`docs/security.md` §
    withGlobalTauri).
  - Svelte escapes text by default. The few `{@html}` sinks escape their inputs first, and the escaper is the named XSS
    boundary (`apps/desktop/src/lib/error-messages/CLAUDE.md`, `apps/desktop/src/lib/ask-cmdr/CLAUDE.md`).
  - `cmdr-media:` serves only files the viewer or thumbnail code registered, behind a random token. No path appears in
    the URL (`apps/desktop/src-tauri/src/file_viewer/CLAUDE.md`).
  - No command returns a stored API key or password (`docs/security.md` § AI API keys).
  - Why there's no per-window command allowlist, and what would overturn that: `docs/security.md` § Why there's no
    caller-window authorization guard.
- **Residual risk**: a missed escape at a new `{@html}` site in the main window would hand script full IPC. Low
  likelihood (a small, named set of sinks), high impact.

### 2. Other local processes

- **Entry points**:
  - **The Cmdr MCP server** (for AI agents driving the app): the agent socket, a Unix domain socket in an owner-only
    folder of the data dir, or of the OS's own folder for this user when that path is too long (a named pipe on Windows)
    that the bundled `cmdr mcp` forwards to. Debug and `playwright-e2e` builds also serve HTTP on `127.0.0.1`; release
    builds have no TCP listener.
  - **`llama-server`** (local AI): a child process on a loopback port.
  - **Apple Events**: "open documents" and "Reveal in Cmdr" (`NSFileViewer`).
  - **The Services menu, drag and drop in, and the Dock menu.**
  - **The helper binaries Cmdr starts**: `adb` when no ADB server runs, `llama-server`, `open`, and `osascript`.
- **Threats**: another process (or a web page through DNS rebinding) driving Cmdr to copy, delete, or exfiltrate files;
  command injection through a crafted path; a planted helper binary.
- **Mitigations**:
  - **MCP server**: off by default and turned on by a setting. In a release build it's the agent socket alone: no port,
    no token on disk, no DNS-rebinding surface. The socket's folder is `0700` and the socket `0600`, so another user
    can't connect. Where the data dir's path is too long, that folder is in one the OS makes for each user, used only
    while nobody else can write in it, so nobody can plant the socket or a link there first
    (`crates/cmdr-cli/DETAILS.md` § A path that's too long). The pipe has an owner-only DACL, refuses remote clients,
    and won't start if someone else holds its name, and `cmdr` checks the pipe's server runs as its user. Each
    connection's peer is read from the kernel at accept (macOS: the audit token, pinned and rechecked after every read,
    so a peer that `exec`s something else is dropped before its bytes count) and recorded with an identity level, a
    label for grants (getcmdr/cmdr#1994), never a lock: same-user code can pose as any agent. The debug-only HTTP door
    binds loopback only, requires a per-start random bearer token on every request (compared in constant time), stores
    that token in an owner-only file, and refuses a non-localhost `Origin`. A refused `Origin` is also shown to the
    person, and every refusal lands in the security event log. Mechanism: `apps/desktop/src-tauri/src/mcp/DETAILS.md` §
    The agent socket; the HTTP door's is `apps/desktop/src-tauri/src/mcp/DETAILS.md` § Authentication; and
    `docs/security.md` § The agent socket.
  - **Apple Events and the "Open in Cmdr" service** only navigate: an incoming path raises the window, opens at most one
    pane's worth of tabs, and moves the cursor, nothing more (`apps/desktop/src-tauri/src/reveal/CLAUDE.md`). Any app
    can call the service. Cmdr registers no URL scheme.
  - **The optional Finder extension** (`apps/desktop/finder-extension/CLAUDE.md`) is sandboxed, with no entitlement
    beyond that, holds no logic, and is off until the person switches it on. Admins can block it by id or extension
    point.
  - **Drag and drop in** opens the normal transfer confirmation.
  - **Process launches pass paths as argv**, never through a shell string. AppleScript takes paths through `on run argv`
    or `quoted form of`.
  - **A helper Cmdr finds comes only from folders the user or an administrator controls** (`docs/security.md` § Helper
    tools).
- **Residual risk**:
  - With MCP turned on, any process running as the user can connect to the socket (and, in a debug build, a holder of
    the token to the HTTP door), work the app, read Cmdr's own views and what it shows, and open dialogs a person
    confirms. It can't read file contents or confirm a dialog itself. Direct mode, which can, exists only in debug and
    `playwright-e2e` builds (`docs/security.md` § MCP direct mode).
  - Agent grants (getcmdr/cmdr#1994) will narrow that per agent. The part that judges a call against a grant is in
    (`crates/cmdr-tools/DETAILS.md` § Scopes), and no build can make a grant yet. What it will leave open: a same-user
    program that swaps a folder for a link between Cmdr's check and the read can make one listing show names from
    elsewhere, and can move a create the same way (what's inside a file can't follow: `inspect_file`, `image_facts`, and
    `multi_rename`'s media fields open it in the folder that was judged); a pane action is judged by where the window
    says it is when it's asked, so a person navigating in that moment can put one step in another folder (a write there
    refuses); and how long a refusal takes isn't hidden beyond never looking outside, nor that an answer read from
    Cmdr's own memory (a search of the index) takes a few milliseconds longer the more the index holds. Any of these
    needs code already running as the person, or the person's own hand.
  - `llama-server` has no API key, so any local process or user can run inference on it. It holds no user data beyond
    the current request. Low.
  - Another program running as the user can swap `llama-server`'s files between Cmdr's check and the launch. It could
    run the same code itself, so nothing is gained. Accepted (same-user scope).
  - Keychain items use the default access control, so the user's other processes are trusted the way macOS trusts them.
    Accepted (same-user scope).

### 3. Untrusted file content

- **Entry points**: listings (filenames), the file viewer, Quick Look, `inspect_file` (text, PDF, archive listings,
  EXIF), archive browse and extract (zip, tar, 7z), image dimension and EXIF reads, the media index (ImageIO decode,
  Vision OCR and tags), the git status columns and the `.git` portal, the drive indexer walking everything, and the
  "Tell me about this" card's reads: the download-record xattrs (`com.apple.quarantine`, the `kMDItemWhereFroms` binary
  plist, Linux's `user.xdg.*`), a file's first and last bytes for its real type, a bundle's `Info.plist`, and a code
  signature's blob. Anyone can write the first three: a zip's `__MACOSX` entries and a USB disk carry them.
- **Threats**: memory-safety bugs in parsers (tampering, elevation); path traversal or symlink tricks writing outside
  the target folder on extract or copy; decompression bombs and pathological inputs (denial of service); terminal or log
  injection through control characters in names; repository content that makes a git tool run code.
- **Mitigations**:
  - **Memory safety by language**: parsers in Cmdr's process are Rust (`rc-zip`, `zip`, `tar`, `sevenz-rust2`,
    `pdf-extract`/`lopdf`, `image` headers only, `kamadak-exif`, `gix`). Heavy decoding of images and previews runs in
    Apple frameworks, and Quick Look and Vision run out of process.
  - **Archive paths**: one choke point sanitizes every entry name when the archive is indexed (no `..`, absolute paths
    clamped, depth capped), entry counts are capped, setuid bits are stripped, and decompression streams in small chunks
    (`crates/cmdr-archive/CLAUDE.md`).
  - **Links in an archive** come out as links, exactly as stored, wherever they point: a link does harm only when
    something goes through it. So Cmdr makes an archive's links after every file and folder of the operation, never in
    place of a folder and never in place of anything the same extract wrote, asks again that every folder on the way is
    a real one before a link is made in it or its date is set, sets no date, mode, or quarantine mark on a link, treats
    one already at the destination as a leaf, looks at the folders again before each further part of a synchronize run
    or a drag, and takes links away by themselves on a stop or an undo. One that can't be made is left out and named,
    never replaced by a stand-in file. A tar's hard link lands as a file of its own, never as a second name. The rules,
    each route, and their tests: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "An archive's links land
    last". An agent's copy, extract, or move makes no links at all.
  - **PDF parsing** in `inspect_file` runs under panic containment with size and time caps (`docs/security.md` § Cloud
    AI egress, the `inspect_file` item).
  - **Copy and delete** don't descend into symlinks, copy a link as a link, and write through temp+rename
    (`crates/cmdr-operations/DETAILS.md`).
  - **Git**: read-only by construction. Cmdr never fetches, pushes, or runs hooks, and strips a repo's `filter` config
    before reading status, so a repo's own commands never run (`crates/cmdr-git/CLAUDE.md`).
  - **Size caps before allocating**: the xz dictionary an archive asks for is capped, and a PDF page whose `Parent`
    chain loops reads as unparseable instead of recursing (`crates/cmdr-archive/src/read/DETAILS.md` § Resource caps,
    `crates/cmdr-tools/DETAILS.md`).
  - **The card's decoders** cap their input before parsing (an xattr over 64 KB, more than 16 sources, an `Info.plist`
    over 1 MB are refused), parse in Rust (`plist`, `url`, `infer`), and treat every string they yield as the item's
    claim: sanitized (no control or bidi characters, length-capped), shown as text, worded as recorded, and never
    "verified" (`crates/cmdr-about/DETAILS.md`). The signature is read through the Security framework on a bounded pool
    thread, and its one check covers the main executable only (`apps/desktop/src-tauri/src/about/DETAILS.md` § The code
    signature).
  - **Fuzzing**: fuzz targets cover archive names, indexes, and links, PDF, image headers, the card's quarantine and
    WhereFroms decoders, and the S3, WebDAV, NFS, and ADB wire parsers, on demand (`pnpm check fuzz`) and in the slow CI
    lane nightly (`fuzz/DETAILS.md`, which also lists the findings and the one open upstream issue).
- **Residual risk**:
  - **Parsers run in Cmdr's process, unsandboxed, with Full Disk Access.** A memory-safety bug in a native dependency or
    Apple framework (ImageIO is a classic target) reached through a downloaded file would run with the user's full file
    access. Low likelihood, high impact; the main mitigation is staying current on macOS and dependencies. Accepted for
    the CRA (2026-10-16): only ImageIO (in the image index, off by default) and the zstd decoder for zip entries parse
    untrusted bytes natively, the rest is Rust, and the viewer renders images and PDFs in WebKit's sandboxed process.
  - **A link from an archive stays on the disk after the extract**, as with every other tool. It can point anywhere, so
    a program that later writes to a path under it (an extractor that follows links, a script) writes where it leads.
    Cmdr's own later copies and extracts don't. Accepted: it's what the archive says, and an app doesn't open without
    its links.
  - **A local process that swaps a folder for a link in the instant between Cmdr's look and its write** isn't seen: the
    write opens by path. It already runs as the user. Another extract of Cmdr's can't do it, since no link takes a
    folder's place. Low.
  - **Decompression bombs** are bounded by disk space and cancelation, not by a ratio cap. Low impact.
  - **Filenames aren't stripped of control and bidi characters**, so a name can look like something else in a log line
    or a confirmation. Low.
  - Gaps found in hostile-content handling are tracked privately and reviewed before every release.

### 4. Remote servers and devices

- **Entry points**: SMB (the in-house `smb2` crate, plus the OS mount), SFTP (`russh`), WebDAV (`reqwest`, `quick-xml`),
  S3 (in-house SigV4 over `reqwest`), ADB (the ADB server on loopback, which relays the phone), MTP (the in-house
  `mtp-rs` over USB), and Bonjour discovery of SMB servers.
- **Threats**: credential theft (a spoofed server or a plaintext protocol); malformed protocol messages (memory
  exhaustion, parser bugs); remote filenames that escape the destination folder on copy; a server that lies about sizes
  or contents; a hostile device on a USB port.
- **Mitigations**:
  - **SMB**: NTLMv2 auth, signing whenever the session is authenticated or the server asks, unsigned replies on a signed
    session rejected, SMB 3.1.1 pre-auth integrity and a signed final session setup against downgrade, a guest session
    refused when a named login was asked for, and a frame size cap. A refused reply drops the session and tells the
    person (a toast per server, plus the transfer's own stopped reason); a refused guest session is its own pane state.
    Credentials in the Keychain, keyed by server (`crates/cmdr-smb/CLAUDE.md`, `crates/cmdr-network/CLAUDE.md`).
  - **SFTP**: trust on first use with a prompt, a changed host key stops the connection, a revoked key is a hard stop,
    and `~/.ssh/known_hosts` is read but never written. No agent forwarding (`crates/cmdr-sftp/DETAILS.md` § Host-key
    trust, § The auth ladder).
  - **WebDAV and S3**: TLS against the system trust store, redirects off so credentials never follow a cross-origin hop,
    and S3 requests SigV4-signed (`crates/cmdr-webdav/CLAUDE.md`, `crates/cmdr-s3/CLAUDE.md`).
  - **ADB and MTP**: each can be turned off in Settings > File systems; ADB talks only to a loopback server.
  - **Peer-chosen lengths are capped before allocating**: ADB sync payloads and shell frames, WebDAV PROPFIND bodies,
    and S3 answer bodies (`crates/cmdr-adb/DETAILS.md`, `crates/cmdr-webdav/DETAILS.md` § Bounded bodies,
    `crates/cmdr-s3/DETAILS.md` § Responses).
  - **A listed name can't escape the destination**: every cross-volume copy, move, and drag-out joins a name only as a
    `ChildName` (one plain path component), whatever the backend
    (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Listed names are untrusted").
  - **Typed error policy per backend**, so a server's error text never decides control flow (`AGENTS.md` § Hard rules).
- **Residual risk**:
  - **Plaintext is the user's call**: WebDAV and custom S3 endpoints accept `http://`. Over it, WebDAV signs in with
    Digest where the server offers one that works, so the password stays off the wire; a server without one gets Basic,
    in the clear, and someone who can change the traffic can force that (`crates/cmdr-webdav/DETAILS.md` § "Both
    offered"). The files are readable either way. SMB encryption is used when the server or share asks, and not demanded
    otherwise; SMB 2.0.2 and 2.1 are still offered for old NAS boxes. On a hostile LAN this exposes credentials or file
    traffic. Medium.
  - **A spoofed Bonjour answer** can impersonate a saved SMB server name and receive an NTLMv2 response that can be
    cracked offline. Medium likelihood on untrusted networks, impact bounded by password strength.
  - **No Kerberos**, so domain-joined shares use NTLMv2 with stored passwords.
  - Gaps found in hostile-server and hostile-device input handling are tracked privately and reviewed before every
    release.

### 5. The network path

- **Entry points**: every HTTPS call (`trust.ts`'s `networkConnections`), plus the protocols in boundary 4.
- **Threats**: interception or tampering on the wire; a TLS-inspecting proxy seeing traffic; a proxy-only network
  blocking updates.
- **Mitigations**:
  - Every HTTP client is `reqwest` on `rustls` with `rustls-platform-verifier`, so certificates are checked against the
    macOS trust store, including a CA an organization deploys by MDM. Nothing disables certificate checks.
  - Update archives and licenses are signed, so a network attacker who breaks TLS still can't forge them (boundaries 6
    and 7).
- **Residual risk**:
  - **A TLS-inspecting proxy sees everything** that crosses it, by design of the organization: report bundles, usage
    stats, and cloud AI requests including filenames and requested file contents. Organizations that inspect TLS should
    treat cloud AI as visible to the proxy.
  - **Proxy sign-in is limited to a user name and password in the proxy's address** (`HTTPS_PROXY` / `ALL_PROXY`).
    Routing itself follows macOS: the system proxy settings, PAC files, auto-discovery (WPAD), the bypass list, and
    `NO_PROXY`, with loopback always direct (`crates/cmdr-http/CLAUDE.md`). A proxy that wants another kind of sign-in
    makes Cmdr's own calls fail rather than leak. Availability, not confidentiality. Already listed on `/trust`.

### 6. The update channel and the release pipeline

The local AI runtime is the other program Cmdr downloads, once `llama-runtime.json` pins one (until then it's in the
app): `apps/desktop/src-tauri/src/ai/DETAILS.md` § The downloaded runtime. The app accepts only the archive whose
SHA-256 is compiled into it, unpacks only the files it expects, and checks them again before every launch, so the
mirror, the Cloudflare account, and the network can withhold it but not change it. A runtime from an older Cmdr has to
carry our Developer ID. What's left: whoever can land a commit can change the pin, like any other code.

- **Entry points**: `api.getcmdr.com/update-check` redirecting to `getcmdr.com/latest.json`; the archive download from
  `download.getcmdr.com` (an EU R2 bucket on the Cloudflare account, written by the release workflow with the repo's
  Cloudflare token; GitHub Releases for 0.59.0 and older); the in-place bundle sync on macOS; the release workflow on
  GitHub Actions; the maintainer's GitHub account and laptop.
- **Threats**: a forged or replayed update (tampering, elevation to every install); a stolen signing key; a compromised
  CI run or third-party action; a compromised maintainer account.
- **Mitigations**:
  - **Every update archive is verified against the minisign public keys compiled into the app** (the main key and an
    offline backup), on the downloaded bytes, before anything is written into the bundle. The manifest must name a newer
    version, the verified archive's own `Info.plist` must too (so an older signed release can't be replayed as an
    update), and the release workflow refuses to move the published manifest backwards
    (`apps/desktop/src-tauri/src/updater/CLAUDE.md`, `apps/desktop/src/lib/updates/DETAILS.md`).
  - **An update must also carry Cmdr's Apple code signature.** On macOS, before anything is written into the bundle, the
    updater checks the extracted bundle's code signature: valid (strict, all architectures, nested code), and satisfying
    a requirement pinned to Cmdr's Developer ID team (`83H6YAQMNP`). Nothing the manifest, the archive, or the
    environment controls can turn the check off. So a leaked updater key alone can't ship anything: an archive it signs
    must still hold a bundle signed with the Developer ID identity, which is a separate key that Apple can revoke
    (`apps/desktop/src-tauri/src/updater/DETAILS.md` § Code signature).
  - **A refused update is said out loud**: a toast saying it isn't a genuine Cmdr release, with an optional report, and
    that version isn't downloaded again this session (`docs/security.md` § Telling the person about a refused access
    attempt).
  - **Release builds are Developer ID signed and notarized** (`docs/guides/apple-signing-and-notarization.md`).
  - **A release's app carries exactly three entitlements and the "Cmdr Developer ID" provisioning profile**, so it alone
    owns the agent grant store's keychain group; none of the three is a hardened-runtime hole (`docs/security.md` §
    Entitlements). The `sign` job refuses a release whose app holds anything else, whose `Contents/Helpers/cmdr` holds
    any entitlement, or whose profile doesn't list the signing certificate or expires within 180 days
    (`docs/guides/releasing.md` § The provisioning profile).
  - **The release pipeline**: release tags are SSH-signed and verified against `.github/release-signers` before a build
    starts; only admins can create `v*` tags (a repository ruleset); the only jobs that sign run in a `release`
    environment that only `v*` tags can deploy to, and no signing secret exists at repo level, so a branch workflow
    can't read them (`docs/guides/releasing.md` § Signing secrets); the third-party build code (npm install scripts,
    Vite plugins, crate build scripts) runs in a job with none of those secrets, and signing happens on a fresh runner
    that compiles nothing (§ How a release build is split, same guide); a release waits for a full, green CI run of its
    commit; every third-party action is pinned to a commit SHA; each release publishes SHA-256 checksums, SLSA build
    provenance, and signed SBOMs (`docs/guides/releasing.md`).
  - **The updater key signs on the maintainer's laptop, not in CI**, since v0.53.0 (`docs/guides/releasing.md` § Who
    signs the update archives). CI builds, notarizes, and attests into a draft release; the laptop verifies each update
    archive's build provenance (the release workflow, at the signed tag's commit, on a GitHub-hosted runner), refuses
    anything that doesn't verify, signs with the key from its encrypted store, checks each signature against the app's
    trusted keys, and only then lets CI publish. The key has no copy on GitHub, so a GitHub or CI compromise can't read
    it.
  - **Account and key custody**: hardware-key 2FA on the GitHub account, and encrypted copies of every signing key
    outside GitHub and Cloudflare.
- **Residual risk**:
  - **One maintainer account can ship to every install**, and updates install automatically (unless an organization
    turns updates off or sets a version ceiling through managed preferences). The controls above raise the bar, but
    there's no second-person approval. High impact, low likelihood. Already listed on `/trust`.
  - **The tag-signature check catches mistakes, not someone who already holds tag rights.** A tag push runs the workflow
    and reads `.github/release-signers` from the tagged commit itself, so whoever can push a `v*` tag controls both.
    What stops an attacker is who holds that right (admins only, behind hardware-key 2FA). The `release` environment
    requires David's approval with admin bypass off, so a pushed tag alone can't reach the signing keys: someone also
    needs David's account to approve `sign` (`docs/guides/releasing.md` § Signing secrets). A deployment-protection rule
    that verifies the tag signature outside the tagged commit would close the rest; it isn't in place yet.
  - **No reproducible builds**, so a reviewer can't rebuild and compare a release.
  - **Every macOS launch depends on the provisioning profile.** AMFI refuses to launch an app whose profile has expired
    or doesn't cover its entitlements, installed copies included. The profile runs to 2044-12-14 and the pipeline stops
    releasing 180 days before that or on a certificate it doesn't list, so users don't get a build that won't open. The
    Apple Developer account was already a hard dependency (the Developer ID certificate); the profile adds a second date
    to watch.
  - **A malicious build from inside the release pipeline still gets signed.** Signing locally checks where an archive
    was built, not what went into it, so a compromised third-party action or dependency in the compile job still ships
    to every install. What local signing removes is the key itself leaking from GitHub, and an archive swapped on the
    release; what the compile/sign split removes is that dependency reading the signing keys.
  - **Rotating the updater key takes a release that installs accept.** Every build after 0.52.0 also trusts an offline
    backup key (private half only in Bitwarden), so a leaked or lost main key is rotated out by one release signed with
    the backup (`docs/guides/releasing.md` § Rotating to the backup updater key). Installs that never take that release
    keep trusting the old key, and 0.52.0 and earlier trust only the main key, so losing it strands those on manual
    reinstall. With local signing the main key lives on one laptop (encrypted, with Bitwarden copies). On macOS, that
    key alone can only re-sign genuine Cmdr releases, and an older one is refused by the version check; it can't ship a
    build of its own.
  - **The updater key plus the Developer ID signing identity together can ship to every macOS install.** If both leak
    (for example both reachable from one compromised laptop or CI run), the code-signature check passes. Apple can
    revoke the Developer ID certificate, but the updater doesn't force a revocation check (enforcing one would fail
    every install whose network blocks Apple's OCSP responder), so it relies on macOS's default revocation handling.
  - **Outside macOS the updater trusts minisign alone** (both keys, plus the version the signature names, so an older
    release can't be replayed as a newer one): Windows has no Authenticode check yet, and Linux has no platform code
    signature. The managed policy and the signed advisory list run there too; the Tauri plugin only runs the verified
    installer (`apps/desktop/src-tauri/src/updater/DETAILS.md` § Windows and Linux).
  - Gaps found in the release chain are tracked privately and reviewed before every release.

### 7. Licensing

- **Entry points**: the license key the user enters, or an organization's managed `LicenseKey`;
  `api.getcmdr.com/activate` and `/validate`; the cached license status on disk.
- **Threats**: forged licenses (the production signing key leaking), a forged or replayed "revoked" answer (a
  TLS-intercepting proxy, or whoever holds a lapsed domain), and tampering with local status.
- **Mitigations**: Ed25519 signatures checked offline against a list of public keys per build mode; the production
  private key exists only as a Cloudflare Worker secret (`docs/security.md` § License signing keys,
  `apps/desktop/src-tauri/src/licensing/DETAILS.md`). `/validate` answers are signed with the same key over the app's
  fresh nonce and the transaction id, and the app ignores anything else, so only our server can revoke a license
  (`apps/desktop/src-tauri/src/licensing/DETAILS.md` § Signed validation answers). `/activate` and `/validate` are
  rate-limited per IP, so short codes can't be guessed at speed (`apps/api-server/src/licensing/DETAILS.md`). The
  managed key counts only from the layer a user's own programs can't write
  (`apps/desktop/src-tauri/src/managed_policy/DETAILS.md` § The license key), never reaches a log, a report, a window,
  or an agent, and is refused as a file to the AI tools.
- **Residual risk**: a managed `LicenseKey` sits where the OS keeps it, and any program on the computer can read it
  there. Also: a leaked production key mints licenses every shipped build accepts, and dropping it needs a new binary,
  which also drops every license it signed. Signing can move to an offline backup key, but only installs that shipped
  with the backup's public half accept it (`docs/guides/rotating-license-keys.md`). Because unreachability never
  downgrades a license, a revoked or refunded key stays Commercial on any Mac that can't (or is blocked from) reaching
  `api.getcmdr.com`. The license gates no feature (it decides which reminder a user sees), so both that and local
  tampering are accepted as having no security impact.

### 8. Cloud AI providers and prompt injection

- **Entry points**: the user's configured provider and base URL; every untrusted string that reaches the model
  (filenames, `inspect_file` text, PDF pages, archive entry names, EXIF, OCR text, and a "Tell me about this" card's
  facts: a download host and the downloading app's name, an `Info.plist`'s name, id, and version, a signer's name and
  team id, a branch name, a folder's child names, a picture's image index tags and recognized text; when the user
  continues from that card, the AI take a model wrote about the item too); the model's replies, tool calls, and memory
  writes.
- **Threats**: data sent to a third party (disclosure); a key harvested by a malicious base URL; injected instructions
  steering the agent to start or propose harmful operations, to read and send sensitive content, or to plant persistent
  instructions in its memory.
- **Mitigations**: one fail-closed, versioned consent gate in the backend before any cloud request; the key never
  returns to a webview; plaintext `http://` refused for a non-loopback base URL; the agent can start anything on a turn
  the user started, but a person finishes anything sensitive through a dialog that arms before a keystroke counts, a
  typed question, or a proposal, and no tool answers for them; a turn Cmdr started only reads and proposes; one gate
  refuses sensitive paths and private keys; the memory folder is jailed, capped, and fenced in the prompt; no tool
  returns raw file bytes; a card's facts leave through one projection that keeps a download site's main address only
  (`github.io`, never `jane.github.io`), drops every raw path, sanitizes every string the item wrote, and for a
  protected path keeps name-level facts only; the card's AI take calls with no tools, reads the projection and its look
  inside from ONE fence the content can't close, renders as plain text, and drives no action, so a hostile item can at
  most make it say something false; a write by path is a read by another name when its source is protected, so the same
  rules gate every source (links followed), every place a write lands (each entry at its landing path, so a folder
  merging into a repo can't land its hooks), and a folder's contents (left out and counted by a copy or a move that
  copies; a move that renames walks the folder first and refuses, since it can't leave a child behind); the engine never
  dereferences a link inside an agent's tree, deciding per entry from the entry's own type on every backend; protected
  ground a move would carry, or a place a folder merges into, needs the person's yes to a question that names each item
  and each kind of ground, and the yes covers exactly those (every other protected entry still stays out, or refuses a
  rename); Cmdr's own data never moves and nothing lands in it, whoever agrees; and the destination is held to its
  physical identity from the question to the start, so a link swapped in while a person decides refuses instead of
  redirecting the write (`crates/cmdr-tools/DETAILS.md` § The sensitive-content gate; `docs/security.md` § Cloud AI
  egress, § AI API keys).
- **Residual risk**:
  - **Prompt injection is mitigated, not solved.** Injected text can make the agent read more than the user meant (and
    so send it to the provider), start or propose a harmful operation (which a person still has to confirm), or save a
    note that rides along on every later turn. On a turn the user started it can also tag files or create a named folder
    with no question, the one written exception; a tag write is journaled, so the operation log can roll it back. Medium
    likelihood, medium impact. A person's confirmation is the hard boundary.
  - **What an agent's write by path can't see** (accepted, each documented where it lives):
    - **The last instant before the engine acts**: the start re-reads the destination's identity and the engine opens it
      milliseconds later, so a local process swapping a link in between those two reads redirects the write.
    - **The local copy opens by path**: its scan lists the tree, then the copy opens each file by that path, so a local
      process that swaps an intermediate folder for a link after the scan has `open` follow it.
    - **A server's place carries no identity** (`PlaceIdentity::Named`): a server-side swap on SFTP or SMB between the
      question and the start isn't seen; the place's text is pinned, and the volume's own refusals hold.
    - **A link a server won't name**: a link to a FILE on Samba before 4.20, or on any Samba share with `wide links`
      (which can lead outside the share), and one to a folder beside it, read as what they point at, so an agent's copy
      off such a share reads that. Every other link is told apart (`crates/cmdr-smb/DETAILS.md` § "Which servers name a
      link").
    - **A selected remote link**: a top-level source on a server is judged by its name, and the copy materializes what
      it points at, as for a person; only links INSIDE a tree are left out.
    - **A person's Retry of an agent's failed copy**: the queue window's Retry re-runs the operation with its original
      start config (`crates/cmdr-operations/src/routing/retry.rs`), so it keeps the clash answer and the ground a person
      agreed to, but runs no gate again, binds no expected sources, and credits the person. The click is a person's, and
      the engine's leave-out rules still hold; accepted.
    - **A hard link** to a protected file elsewhere passes every name rule, for the read gate and the write gate alike;
      an agent can't create one, so it's a residual of what's already on disk.
    - **A repo's own hooks**: a repo an agent copies or moves to a fresh place keeps its `.git/hooks` (they run only
      when someone runs git in that copy, the same trust as its `Makefile`); only a repository's hooks get that
      fresh-folder exemption, never an OS autostart place. A fresh `.git` landing inside a subfolder of a person's repo
      becomes a nested repo whose hooks the person's git commands there would run: narrow (the agent has to merge a
      folder carrying `.git` into an existing non-repo subfolder of a repo), accepted.
    - **A short name**: NTFS 8.3 names (`GIT~1` for `.git`) open the same folder, and the per-entry landing check is by
      name, unresolved, so a source that ships one could land in a repo's hooks on such a volume. The fold handles case,
      the long s, and the code points HFS+ ignores, not short names.
    - **Code that runs on the person's own commands outside the rules' names** (a custom `core.hooksPath` other than
      Husky's `.husky/`, which is covered), and a place an autostart link points INTO (Mackup's `~/Library/LaunchAgents`
      link into Dropbox), aren't recognized as autostart ground. Direnv's `.envrc` runs only after a `direnv allow` of
      that exact content.
  - **What reaches the provider is governed by the provider's terms**, not Cmdr's. An organization can turn AI off,
    allow only on-device AI, or allow only listed cloud hosts through managed preferences, enforced in the backend at
    every request and redirect hop (`apps/desktop/src-tauri/src/managed_policy/DETAILS.md`).

### 9. The backend, report data, and subprocessors

- **Entry points**: public endpoints on `api.getcmdr.com` (heartbeat, crash, error report, feedback, beta signup, update
  check, license activate and validate, S3 prices, downloads); the Paddle and GitHub webhooks; the admin endpoints the
  private dashboard reads.
- **Threats**: personal data in reports (disclosure); abuse of public endpoints (spam, storage exhaustion); webhook
  forgery; admin endpoint compromise; a subprocessor breach.
- **Mitigations**:
  - **On the Mac**: report bundles are redacted before they leave, and usage stats carry a random install id that can't
    be joined to diagnostics (`docs/security.md` § Error reports, `apps/desktop/src-tauri/src/analytics/CLAUDE.md`).
  - **On the server**: per-IP rate limits and body caps on the report endpoints; webhooks are HMAC-verified, and a
    Paddle webhook signed more than five minutes off is refused, so a captured one can't be replayed later; admin
    endpoints need a bearer token compared in constant time; error-report storage is size-capped; retention sweeps run
    daily (`apps/api-server/DETAILS.md`).
  - **Toward subprocessors**: no report data goes to Discord, and error-report links expire after 24 hours
    (`docs/security.md` § Bundle download links).
- **Residual risk**:
  - **The redactor is path-shaped**: it covers every path and a name repeated on its path's line, but a name logged with
    no path on its line can pass (`apps/desktop/src-tauri/src/redact/DETAILS.md` § "Names in prose"). Listed on
    `/trust`.
  - **Usage stats are opt-out during the beta**, and their settings list is kept clean by review, not a filter.
  - **Data leaves the EU** for several subprocessors (`trust.ts`'s `dataLocations`).
  - Gaps found on the server side are tracked privately and reviewed before every release.

### 10. Dependencies and contributors

- **Entry points**: crates.io, npm, Go modules, GitHub Actions, and outside pull requests.
- **Threats**: a typosquatted or hijacked package; a malicious update to a real one; a malicious PR.
- **Mitigations**: Renovate and pnpm hold every new release for three days; `cargo deny` allows only crates.io as a
  source and fails on new advisories; actions are pinned by SHA; GitGuardian scans for secrets (`docs/security.md` §
  Secret scanning); the check suite runs on every change (`docs/guides/update-dependencies.md`,
  `docs/guides/add-rust-dependency.md`).
- **Residual risk**:
  - **No second-person review**: a malicious change has to get past the maintainer and the automated checks only.
  - **The maintainer's own crates** (`smb2`, `mtp-rs`) skip the three-day hold, so they're as safe as the maintainer's
    crates.io account.
  - **A dependency that's malicious from its first release** gets past the age window; review on adding is the guard
    (`AGENTS.md` § Dependencies).

### 11. Local data at rest

- **What's there**: the drive index (in `~/Library/Caches/`), media index (OCR text can be a passport number), the
  operation log, search and selection histories, Ask Cmdr chats and notes, logs, and settings, all under the user's
  `~/Library` (Application Support, Caches, Logs).
- **Threats**: disclosure on a stolen or lost Mac, to another local user account, to another process running as the
  user, or through backups.
- **Decision** (David, 2026-10-16): Cmdr doesn't encrypt its local data, on purpose. FileVault, macOS's per-user
  `~/Library` protection, and the Keychain for secrets are the stance for the EU Cyber Resilience Act's at-rest
  requirement (Annex I Part I (2)(e), "such as by encrypting relevant data at rest"). **Why**, per threat:
  - **Another process running as the user**: app-level encryption doesn't help. Cmdr must hold the key to use the data,
    so the key sits in the Keychain item or file that same process could read, or in Cmdr's memory, which it can also
    read. It would add CPU and disk cost and a lost-key failure mode, and buy no confidentiality. Same-user code is out
    of scope anyway (§ Security posture).
  - **Stolen or lost Mac**: FileVault encrypts the whole disk at rest, Cmdr's data included. Setup Assistant offers it
    on every new Mac, and IT can enforce it on managed Macs through MDM.
  - **Another local user**: `~/Library` and its `Application Support` and `Caches` are mode `700` (owner-only), so other
    accounts can't list or read anything Cmdr keeps there (verified on macOS 27.0.1 with `stat -f "%Sp %Lp"`,
    2026-10-16).
  - **Secrets** are kept apart from all this: SMB, SFTP, WebDAV, and S3 passwords, cloud AI API keys, and the license
    key are in the Keychain (`crates/cmdr-secrets/CLAUDE.md`, `apps/desktop/src-tauri/src/licensing/DETAILS.md` § Key
    storage), and the MCP token is an owner-only file (`0600`, or a user-only DACL on Windows: `docs/security.md` §
    Files only the user can open).
  - **A macOS release build owns one keychain access group, `83H6YAQMNP.com.veszelovszki.cmdr.grants`**, in the data
    protection keychain, for the agent grant store (the one item it holds: `docs/specs/agent-grants-plan.md` § 7).
    Another process running as the user can't read, write, or delete an item there: macOS kills at launch any binary
    that claims the group without our team's profile, and one that doesn't claim it gets "a required entitlement is not
    present" (`docs/notes/agent-access/unforgeable-grants-macos.md` § Closing the untested half). It's the one place
    same-user code can't touch; elsewhere the grant promise says less (`docs/security.md` § The agent socket).
- **Mitigations**: as above, and none of this is transmitted, apart from what the user turns on cloud AI for: one
  folder's visit count with "Tell me about this", and what Ask Cmdr sends (`docs/security.md` § Folder-importance visit
  signal, § Cloud AI egress). Time Machine skips `~/Library/Caches`, so the drive index never reaches a backup (verified
  with `tmutil isexcluded`, macOS 27.0.1, 2026-10-16).
- **Residual risk**:
  - **A Mac without FileVault**: anyone with the disk reads everything in plain text. The user's choice, and the same
    for every file they own.
  - **Unencrypted Time Machine backups**: the rest of `~/Library/Application Support/com.veszelovszki.cmdr/` (operation
    log, media index, histories, chats) is backed up, and a backup disk without encryption exposes it. Older backups can
    also still hold a `license.json` from before the key moved to the Keychain.
  - Both are described on `/trust` § What is stored where.

## Residual risks, ranked

Impact × likelihood, highest first. Gaps tracked privately aren't ranked here.

1. **Maintainer account or release chain compromise ships code to every install** (boundary 6). Impact: critical.
   Likelihood: low, after hardware keys, the release environment, signed and protected tags, the CI gate, and an updater
   key that doesn't live on GitHub.
2. **A parser bug in a dependency or Apple framework, reached by a downloaded file or a hostile server, runs with Full
   Disk Access** (boundaries 3 and 4). Impact: high. Likelihood: low. Cmdr isn't sandboxed and parses in process.
3. **Prompt injection through filenames or contents steers Ask Cmdr** into reading and sending more than intended,
   starting or proposing a harmful operation, or saving a persistent note (boundary 8). Impact: medium (writes still
   need a person, apart from a tag or a named folder). Likelihood: medium, and rising as the agent does more.
4. **Credentials or traffic exposed on a hostile LAN**: user-chosen plaintext WebDAV or S3, optional SMB encryption,
   NTLMv2 to a spoofed Bonjour name (boundary 4). Impact: medium. Likelihood: medium on untrusted networks.
5. **Personal data in reports**: free-text filenames in error reports, opt-out usage stats, data leaving the EU
   (boundary 9). Impact: medium (privacy, compliance). Likelihood: medium.
6. **A proxy that needs more than a user name and password in its address**: Cmdr follows macOS's proxy settings and PAC
   files, but can't sign in to such a proxy, so its calls fail there (boundary 5). Impact: medium (availability). IT can
   turn off cloud AI, telemetry, and updates through managed preferences
   (`apps/desktop/src-tauri/src/managed_policy/DETAILS.md`).
7. **A malicious dependency** past the age window and review (boundary 10). Impact: high. Likelihood: low.
8. **Local data at rest is readable on a Mac without FileVault, or from an unencrypted backup** (boundary 11; Cmdr
   doesn't add its own encryption, by decision). Impact: medium. Likelihood: low with FileVault on.
9. **A missed escape at a new `{@html}` site** gives script full IPC (boundary 1). Impact: high. Likelihood: low.
10. **Loopback services are reachable by other local users**: `llama-server` with no key, and MCP when a developer turns
    it on, behind its token (boundary 2). Impact: low. Likelihood: low.
