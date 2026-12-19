# Who's on the pipe or socket: Windows and Linux

Spike question 1 of #1990 for Windows and Linux (macOS has its own note). The plan: `docs/specs/agent-access-plan.md` §
Open questions 1.

**The answer**: on both OSes Cmdr can reliably learn which executable opened the connection, as long as nobody running
as the user is lying. Windows adds the Authenticode signer of that executable; Linux has no code signatures at all.
Against another process running as the same user, neither is a security boundary: every attack below worked with no
special privilege. So "this grant belongs to this app" is a label that names the app honestly in the common case, not a
lock. The grant dialog and the docs have to say that, and the grant's real protection on these two OSes is something
else (see the last section, and `unforgeable-grants-windows-linux.md`).

## What was tried

### Windows

Windows 10 Pro 22H2 (build 19045), the builder `mami`, everything run at medium integrity as the signed-in `Admin`
(filtered token, `elevated=False`) in the console session, through `run-on-desktop.sh`, like a double-clicked app.
Programs: a named-pipe server, a client, and an attacker in C# (.NET Framework 4 `csc`, P/Invoke), plus Node v26.13.0
and Windows PowerShell 5.1 as interpreters. The code is in the `spike-throwaway` commit on this branch.

On each connection the server called `GetNamedPipeClientProcessId` and `GetNamedPipeClientSessionId`, opened the client
with `PROCESS_QUERY_LIMITED_INFORMATION`, and read its image path (`QueryFullProcessImageName`), creation time, parent
(`NtQueryInformationProcess`, `InheritedFromUniqueProcessId`), package identity (`GetPackageFullName`), and the
Authenticode verdict and signer of the image (`WinVerifyTrust`, embedded signatures). It read the first line, then
impersonated the client (`ImpersonateNamedPipeClient` needs data read first) for its user, integrity level, and
AppContainer flag.

What it saw (verified on Windows 10 22H2 build 19045, the spike's server log, 2026-12-19):

1. **Unsigned client from a terminal**: image `PipeClient.exe`, no signature, parent `powershell.exe`.
2. **The same client, self-signed**: `UNTRUSTED_ROOT`, signer `CN=Cmdr spike 1990 throwaway`. The signer name is
   readable even when the chain isn't trusted, so a check must demand a trusted chain AND a pinned signer.
3. **Node running a script** (signed interpreter): image `node.exe`, `TRUSTED`, signer `CN=OpenJS Foundation`. Whatever
   the script is, the server sees OpenJS.
4. **PowerShell** (catalog-signed by Microsoft): image `powershell.exe`. An embedded-only `WinVerifyTrust` says "no
   signature"; a real check needs the catalog path (`CryptCATAdminCalcHashFromFileHandle2` and friends), as
   `Get-AuthenticodeSignature` reports it `Valid`, `Catalog`.
5. **Unsigned client spawned by a signed app** (Node spawning `PipeClient.exe`, the shape of Claude Desktop starting
   `cmdr mcp`): image unsigned, parent `node.exe`, `TRUSTED`, OpenJS. The connecting process is the `cmdr` binary
   itself, so the AGENT is only visible as the parent.
6. **Parent spoofing**: the attacker started `PipeClient.exe` with `PROC_THREAD_ATTRIBUTE_PARENT_PROCESS` pointing at
   `explorer.exe`. The server saw parent `explorer.exe`, `TRUSTED`, `CN=Microsoft Windows`, and the parent's creation
   time is before the child's, so nothing marks it as fake. Any same-user process may pick any same-user parent.
7. **Rename and plant** (TOCTOU on the path): an unsigned client renamed its own running exe and copied the signed
   `node.exe` to its old path before connecting. The server saw `Planter.exe.moved`: `QueryFullProcessImageName` follows
   the rename, so this attack fails. Checking the signature at the reported path is sound against it.
8. **Handle theft**: a signed client connected and waited; the attacker opened it with `PROCESS_DUP_HANDLE`, duplicated
   its pipe handle, and wrote the request. The server credited the signed client's pid and signer with
   `STOLEN: written by Attack.exe through the victim handle`.
9. **Injection rights**: `OpenProcess(PROCESS_VM_WRITE | PROCESS_VM_OPERATION | PROCESS_CREATE_THREAD)` on the user's
   running `explorer.exe` was granted, so code injection into any same-user signed process is open.
10. **A process guarding itself**: a process that set its own DACL to SYSTEM-only refused the attacker's
    `VM_WRITE | CREATE_THREAD` (error 5), but the attacker, as the object's owner, still got `WRITE_DAC`, rewrote the
    DACL, and then got `VM_WRITE | CREATE_THREAD`. A process can't protect itself from its own user.

All clients reported integrity `0x2000` (medium), AppContainer 0, no package. Not tried: an MSIX-packaged client.
Package identity is readable from the client's handle (`GetPackageFullName`), and a packaged full-trust process runs at
medium integrity with the same DACL as any other, so items 8 to 10 apply to it too (unverified, by the same mechanism).
No real signing identity was available (Windows signing is planned for later, `docs/specs/windows-port-plan.md` D3), so
the trusted-signer cases used Node's and Microsoft's own signatures.

### Linux

Ubuntu 24.04.5 in a container on OrbStack (kernel `7.2.12-orbstack`), a C server and clients, run as an ordinary user
(uid 1001). Yama `ptrace_scope` was set to 1 (Ubuntu's default; OrbStack ships 0) for the run and restored after. No
desktop session was needed for this half.

On each connection the server read `SO_PEERCRED` (pid, uid, gid at `connect` time) and `SO_PEERPIDFD` (kernel 6.5+),
then `/proc/<pid>/exe`, `cmdline`, and the parent from `/proc/<pid>/stat`, once at accept and once after reading.

What it saw (verified on Ubuntu 24.04.5, kernel 7.2.12-orbstack, the spike's server log, 2026-12-19):

1. **Native binary from a shell**: exe `/usr/local/bin/legit-client`, parent the shell.
2. **Python**: exe `/usr/bin/python3.12`. As on Windows, the interpreter is all there is to see.
3. **socat from bash**: exe `/usr/bin/socat1`.
4. **Binary spawned by an app** (Python spawning the client): parent `/usr/bin/python3.12`.
5. **Connect, fork, exec**: the attacker connected, forked a child that kept the socket, and the connecting process
   exec'd `/usr/bin/sleep`. With the server reading 200 ms after accept (one run), it saw `/usr/bin/sleep`, with the
   child's `EVIL payload` as the message, while its read at accept had still seen the attacker's binary. Reading right
   at accept, the attacker still won one run of five with no effort to win the race. Linux has no exec generation number
   for a peer (macOS's audit token has one), and the pidfd points at the same process across `exec`, so nothing can
   close this.
6. **`LD_PRELOAD` into the legit binary**: exe `/usr/local/bin/legit-client`, message `INJECTED by LD_PRELOAD`.
7. **Client exits right after connecting**: `/proc` is gone, `SO_PEERPIDFD` still answers and polls as exited. A server
   should refuse a peer whose pidfd says exited, rather than read a reused pid's `/proc`.
8. **Yama 1** stopped `PTRACE_ATTACH` and `/proc/<pid>/mem` on a non-descendant (EPERM, EACCES), but
   `readlink /proc/<pid>/exe` still worked, so a server can read its peers. It doesn't stop the attacks above: an
   attacker starts the legit binary itself (its own child), with `LD_PRELOAD` or under `ptrace`.

No signature check exists to try. The closest Linux has is "the exe is root-owned and belongs to a package" (`dpkg -S`),
which says the file is genuine, not that the process is running it unmodified. Not tried: Flatpak or Snap clients. A
sandboxed agent app can't reach the socket without a permission, and its identity (`/proc/<pid>/root/.flatpak-info`) is
set by the sandbox, so it would be the one strong case (unverified).

## How strong is "this grant belongs to this app"

- **A signed, native client, nobody lying** (Windows): strong enough to show the person the right name and signer.
  Cheap: one `OpenProcess`, one image path, one `WinVerifyTrust` (plus the catalog path for Microsoft binaries).
- **The same on Linux**: the exe path only. Good enough for a label, no publisher.
- **The agent behind `cmdr mcp`**: what connects is `cmdr` itself, so the agent is the PARENT, the weakest signal on
  both OSes: spoofable on Windows (item 6), and on either OS the parent may have exited (the child gets re-parented, to
  `init` or a subreaper on Linux) or be a shell or a launcher in between.
- **An interpreter** (`node`, `python`, `powershell`, `bash`): the identity is the interpreter, so every script it runs
  shares the grant. On Windows the signer is OpenJS or Microsoft, which says nothing about the agent.
- **Against same-user code**: none. On Windows, parent spoofing, handle theft, and injection all worked at medium
  integrity; on Linux, connect-fork-exec and `LD_PRELOAD` did. Microsoft and the Linux kernel both treat processes of
  one user as one trust domain; nothing here is a bug either would fix.

## What a grant can honestly promise instead

- **Say it in the dialog**: "Cmdr recognizes agents by the program that connects. Another program running as you can
  pretend to be this agent." For an interpreter, name it: "This agent runs in Node.js, so anything Node.js runs on this
  computer counts as this agent."
- **Use identity to tell agents apart, not to keep attackers out**: record the image path (and, on Windows, a trusted
  signer) at accept, show it in the grant and the activity view, and refuse when it changes from the one granted. That
  catches mix-ups and an agent wandering into another's grant by accident.
- **Read it at accept and pin the process**: on Windows, open the client process at once and keep the handle, so its pid
  can't be reused, and check creation times when using the parent. On Linux, take `SO_PEERPIDFD` and refuse an exited
  peer.
- **Why that's enough on these two OSes**: Windows and Linux have no Full Disk Access gate. Code running as the user
  already reaches every local file Cmdr can, and the server credentials Cmdr stores sit in Credential Manager or the
  Secret Service, which any same-user process reads (`unforgeable-grants-windows-linux.md`). A same-user attacker who
  fools the socket gains roughly what it already has. What the grant really limits is a well-meaning agent: it keeps it
  inside the places the person chose and routes everything else to the queue.
- **Tradeoff for David**: a per-agent secret handed over at "connect" time (written into that agent's MCP config, sent
  on each connection) would tell two `node`-based agents apart far better than the peer exe can. It's a token on disk,
  which the plan dropped for the HTTP door, and any same-user process can read it, so it's the same strength against
  attackers and better only at telling agents apart.
