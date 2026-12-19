# Grants nobody can forge: Windows and Linux

Spike question 2 of #1990 for Windows and Linux (macOS, with the Keychain proposal, has its own note). The plan:
`docs/specs/agent-access-plan.md` § Grants and § Open questions 2.

**The answer**: neither OS gives an unpackaged desktop app a place, a key, or an API that its own user's other processes
can't also reach. DPAPI, Credential Manager, the Secret Service, the kernel's user keyring, and file ACLs all fell to a
second same-user process in the tests below. The only real boundary is a different security principal: a service running
as another account (or root), plus a way for a person to approve that same-user code can't fake. That's buildable, but
costly, and even then same-user code can drive or inject into Cmdr itself. And on these two OSes it protects little:
there's no Full Disk Access gate, so a same-user process already reaches every local file Cmdr does, and the server
credentials Cmdr stores. So: **not strong enough, and not worth forcing**. A grant here should promise "limits what an
agent does through Cmdr", not "can't be forged by other programs you run".

## What was tried

### Windows

Windows 10 Pro 22H2 (build 19045), the builder `mami`, at medium integrity as the signed-in user, through
`run-on-desktop.sh`. The programs are the C# ones from `socket-peer-identity-windows-linux.md`.

Verified (Windows 10 22H2 build 19045, the spike's scenario log, 2026-12-19):

- **DPAPI, even with entropy**: PowerShell protected `grant-signing-key` with
  `ProtectedData.Protect(..., entropy, CurrentUser)`; a different exe (`Attack.exe`) unprotected it. DPAPI's key is the
  user's, and the entropy is one more secret Cmdr would have to store somewhere same-user code reads.
- **Credential Manager**: `cmdkey` wrote a generic credential; `Attack.exe` read the password with `CredRead`. Cmdr
  keeps saved-server passwords here (`windows-native-keyring-store`), so a same-user process already has them.
- **A process DACL**: a process can deny its own user access to itself, but the user owns the object, takes `WRITE_DAC`,
  and undoes it (details in the peer-identity note, item 10).
- **Injection**: `OpenProcess` with `VM_WRITE | CREATE_THREAD` on a running same-user process was granted. So a key that
  only Cmdr's process holds in memory is readable by injecting into Cmdr.
- **A file owned by SYSTEM with a SYSTEM-only DACL**: unreadable at medium integrity (`UnauthorizedAccessException`). A
  different principal IS a boundary.

Not verified (web or reasoning only):

- **App containers and package identity**: an AppContainer can be granted objects its user can't reach, but Cmdr can't
  run inside one (it needs the whole disk). The Store build is a full-trust MSIX: it has package identity (readable from
  its process, `GetPackageFullName`) but runs at medium integrity, injectable like any other process. Windows Hello's
  `KeyCredentialManager` scopes keys to user plus package family name for packaged apps, and to the user only for
  unpackaged ones, and a Microsoft moderator's answer calls a same-user process opening another's credential
  "anticipated behavior" (Microsoft Q&A 5912130, 2026-06). Using such a key also needs a Windows Hello gesture, which is
  a human-presence signal (see below), but a packaged full-trust Cmdr can still be puppeted.
- **A per-app ACL on a key**: Win32 has no ACL entry for "this executable". ACLs name users, groups, services
  (`NT SERVICE\x`), and package SIDs; the last only constrains processes inside an AppContainer.
- **Credential Guard**: isolates the LSA's own secrets (NTLM hashes, Kerberos tickets) in VBS. It holds no app keys, and
  on Windows 10 it's an Enterprise and Education feature. VBS-isolated CNG keys (Windows 11 24H2+) can't be exported,
  but any same-user process that names the key can use it, so a signature would be forged by asking.
- **A service running as another account**: the key lives where only the service can read it (verified above for
  SYSTEM), and the service signs grant records. The catch is what it signs FOR: if Cmdr's process asks, same-user code
  injects into Cmdr (verified) or synthesizes clicks in its window (UIPI only blocks input from lower to higher
  integrity, so medium to medium passes; `run-on-desktop.sh --keys` works that way) and asks the same. It only holds if
  the service itself shows the approval, in a process same-user code can't reach: launched by the service as SYSTEM into
  the user's session, it gets System integrity, so UIPI blocks fake input and `OpenProcess` fails. A packaged service in
  an MSIX needs a restricted capability and Store review. Clickjacking (covering the dialog's text with a misleading
  window) stays.
- **Elevation instead of a service**: store grants where only administrators write (`HKLM`, or a `ProgramData` file),
  and write them through a UAC prompt on the secure desktop. For a standard user that's a real boundary. For an admin in
  Admin Approval Mode (most home PCs), Microsoft's servicing criteria list UAC as a defense-in-depth feature it doesn't
  service as a boundary (MSRC "Security Servicing Criteria for Windows"), and auto-elevation bypasses are common.
  Windows 11's opt-in Administrator protection raises that bar, with bypasses already published (Project Zero, 2026).
  And a UAC prompt for every grant is a heavy cost for people.

### Linux

Ubuntu 24.04.5 in a container on OrbStack (kernel `7.2.12-orbstack`), as an ordinary user, with `keyutils`, `acl`, and
gnome-keyring 46.1 on a private session bus (`dbus-run-session`). The login collection was created with gnome-keyring's
internal no-prompt call, since a container has no prompter.

Verified (Ubuntu 24.04.5, kernel 7.2.12-orbstack, the spike's run logs, 2026-12-19):

- **Secret Service (gnome-keyring)**: one `secret-tool` process stored `grant-signing-key-bytes`; another read it,
  another overwrote it with `forged`, and `secret-tool search --all` listed it with its secret. The protocol carries no
  per-app access rule, and gnome-keyring enforces none on an unlocked collection. Cmdr keeps saved-server passwords here
  (`zbus-secret-service-keyring-store`), so same-user code already has them too.
- **Kernel keyring, user keyring (`@u`)**: process A, in its own session, added a key. Process B, in a different
  session, couldn't read it until it ran `keyctl link @u @s`, then read `s3cr3t`. Any process of the uid can join its
  user keyring.
- **Kernel keyring, process keyring (`@p`)**: another process can't reach it, but it lives and dies with one process, so
  it can't hold a key across restarts. The persistent keyring is per uid (and wasn't built into this kernel).
- **File ACLs**: the owner set its own entry to `---` and lost read access, then `chmod u+rw` gave it back. An owner
  can't lock itself out, and every same-user process is the owner.

Not verified (no desktop session; the UTM VM's `utmctl` didn't answer):

- **KWallet** asks per application, but by the name the app gives about itself, so another process can claim it.
- **A system service or a setuid helper running as a dedicated user** (systemd `DynamicUser=`, or a `cmdr-grants`
  account) is the Linux boundary, with the same catch as Windows: whom it signs for. `SO_PEERCRED` plus
  `/proc/<pid>/exe` is forgeable (`LD_PRELOAD`, connect-fork-exec: the peer-identity note). Human presence would come
  from polkit with `auth_self`, a password prompt drawn by the desktop's polkit agent. On Wayland, other clients can't
  inject input into it; on X11, any client can (XTest), so it's no boundary there. And it needs a system-wide install (a
  deb or rpm with a unit and a polkit policy), which an AppImage or a per-user install can't do.

## What a grant can honestly promise instead

- **The promise**: "A grant limits what this agent does through Cmdr. It doesn't stop other programs running as you,
  which can already reach your files." True on Windows and Linux, and it's the threat model Cmdr already accepts for the
  Keychain and Credential Manager (`docs/threat-model.md` § 2, residual risk).
- **Store grants with the rest of Cmdr's state**, owner-only like `mcp.token` (`docs/security.md` § "Files only the user
  can open"), with a MAC under a key from DPAPI or the Secret Service. That catches corruption and casual editing, and
  says nothing more. Don't call it tamper-proof in UI or docs.
- **Keep the plan's other rules, they hold on every OS**: only the window makes a grant (no tool, flag, setting, or
  environment variable does), and everything a granted agent does is journaled with which agent did it. Those stop a
  well-meaning or prompt-injected agent from widening its own reach through Cmdr, which is the risk that's real here.
- **Organization policy is the exception that IS enforceable**: a restriction read from `HKLM` policy keys (Windows) or
  a root-owned file under `/etc` (Linux) can't be loosened by same-user code, because only an administrator writes
  there. Policies that narrow or switch off grants can be strong; grants themselves can't.
- **If an enterprise customer needs unforgeable grants on Windows**: a service plus a System-integrity approval window
  (or a UAC-gated admin store for standard-user fleets) is the design to cost. On Linux, the system service plus polkit
  on Wayland. Neither belongs in stage 1.
