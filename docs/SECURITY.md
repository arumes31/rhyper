# Security model

rhyper controls VMs on the host it runs on, so anyone who can call its tools can run code in those VMs, read
their disks and use the host files the tools accept. The model below says who can call them.

## Local clients (127.0.0.1)

- `rhyperd serve` listens on a random 127.0.0.1 port. Clients prove themselves with the token in
  `%ProgramData%\rhyper\runtime\daemon.json` (ACL: SYSTEM, Administrators, the installing user; token sealed with
  machine-scope DPAPI so the user's app can read it). Local clients are trusted with every tool, including host
  paths and UNC paths.
- Before the token is checked, a connection has 10 s and one 512-byte line; at most 64 connections may wait. Remote
  connections wait in a queue of their own (64 too), so clients on the `--listen` port cannot keep local ones out.
  After it, a request line is capped at 8 MiB.
- One daemon per store: `rhyperd serve` holds `.rhyperd.lock` in the store; a second daemon on the same store exits.
- VM consoles (VNC) and the guest agent channel (COM2) listen on 127.0.0.1 ports. The VNC console has no password:
  rhyper is a single-user host tool, and any local process of any user can connect to a running VM's `vnc_port`.
  Do not run rhyper on a shared multi-user host if that matters. The app's WebSocket console bridge needs a random
  one-shot path and the app's own Origin. The agent channel is taken by the daemon at VM start and every command
  on it is signed (Ed25519), counted and bound to the agent's session, so a replayed command is refused.

## Remote clients (`--listen`)

- TLS 1.3 only, with a self-signed certificate that clients pin by SHA-256 fingerprint, and a 256-bit token
  (both from `node_info` on that host). There is no client certificate: the token is the credential. Keep it secret
  and rotate it by deleting `remote_token` in the runtime folder and restarting the daemon (paired nodes then need the new token).
- Failed logins are written to the Windows Application log with the peer address and delayed by 1 s; at most 256
  remote sessions; idle sessions close after 10 minutes. Every remote tool call is logged.
- Remote clients get the VM, disk and switch tools with full control of the VMs, but no node, WSL, Explorer or
  shutdown tools, and no forwarding to further nodes. File paths they pass must be absolute, without `..`, not UNC,
  and inside the store, `vm_dir`, `disk_dir` or a folder in the `remote_roots` host setting (set locally with
  `host_settings`). `ssh_port` must be one of the VM's own port forwards.
  The same goes for every file a disk image refers to (the parents of a differencing disk, a qcow2 data file, VMDK extents).
- Only a VM disk with a valid fixed VHD footer (`conectix` and `DiskType == 2`) is passed to `qemu-img` as `vpc`;
  every other VM disk is always read as `raw`, never format-probed regardless of extension, so a guest that writes
  another format's header (one that names a host file as its parent) onto its disk gets nothing read or written
  outside that disk.
- Exposing `--listen` beyond a trusted network is not recommended; put it behind a VPN or firewall rule.

## Secrets at rest

- The daemon's secrets (TLS key, remote token, `nodes.json` with other nodes' tokens, VM agent keys, per-VM
  database keys `db-*.key`) are sealed with DPAPI for the daemon's own account (LocalSystem for the service). Older
  machine-scope or plaintext files are re-sealed on first read; plaintext migration is logged.
- Install media and cloud-init seeds (they hold a password hash or an answer file) are ACL'd to the daemon's
  account. SSH host keys of guests are pinned per VM (`ssh_known_hosts` in the VM folder, accept-new).

## Downloads in guests

- Windows app installs from the winget-pkgs manifest check the manifest's SHA-256; the OpenSSH MSI and the
  FortiClient installers need a valid Authenticode signature from Microsoft or Fortinet.
