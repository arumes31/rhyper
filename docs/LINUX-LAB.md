# Linux VMs from cloud images and the Docker lab

## `vm_install_linux`

Creates and starts a Linux VM from a cloud image (Ubuntu or Debian `.img`, any format qemu-img reads):

1. copies the image into the VM's folder as a raw `disk.img` and resizes it to `disk_gb` (default 20);
2. builds `seed.iso` (volume `cidata`), a cloud-init NoCloud seed:
   - `user-data`: hostname, a sudo user (`user`, default `rhyper`), its password as a SHA-512 crypt hash
     only (`password` is never written in clear to `vm.json`, the seed or logs) and/or `ssh_key`;
   - `network-config`: with `ip` (e.g. `192.168.123.11/24`), a static address on the switch adapter,
     matched by its MAC (rhyper pins one), gateway `.1` and DNS 1.1.1.1/8.8.8.8 unless given; without `ip`, DHCP;
   - the guest agent, the VM's agent public key, `install.sh` and the systemd unit; a `runcmd` mounts the seed
     and runs `install.sh`, so the agent runs on first boot with no SSH step;
3. creates the VM with `agent: true` (COM2 carries the agent channel) and starts it (with the usual host
   memory check unless `force`).

It returns at once; `vm_install_status` reports `installing` (copy, resize, seed, start), `failed`, `booting`
(agent not answering yet), `cloud-init`, then `ready` with hostname and IPs.

`network: true` adds a per-VM NAT adapter for `port_forwards`; with `ip`, it gets DHCP but no default route
or DNS, so traffic leaves through the switch.

Use static IPs when the host runs Tailscale (`sc query Tailscale`): its WFP rule drops the DHCP DISCOVERs
rhyperd's DHCP server would answer (see TROUBLESHOOTING.md).

When the host routes its internet through Tailscale (an exit node; MTU 1280), WinNAT forwards guest traffic
into that tunnel without fixing the MSS, so large TLS replies from some sites (CloudFront: download.docker.com,
AWS) never arrive while others work. Give `mtu: 1280`. The `docker` app then writes the uplink's MTU to
`/etc/docker/daemon.json`, and `nginx-proxy-manager` puts it on its compose network.

## `vm_linux_apps`

Runs idempotent install scripts through the agent, in the order given, and stops at the first failure:
`docker` (Docker Engine, buildx and compose plugins from Docker's apt repo), `hello-world`,
`portainer-server` (`portainer/portainer-ce:lts`, ports 9443 and 8000), `portainer-agent`
(`portainer/agent:lts`, 9001), `nginx-proxy-manager` (compose project in `/opt/nginx-proxy-manager`; 80, 81, 443),
`watchtower` (`nickfedor/watchtower`, the maintained fork: the original speaks an API version current Docker
engines refuse), `git`, `curl`, `htop`, `unattended-upgrades`, `node`, `python`. Each waits for cloud-init
and for the apt lock first.

## The Docker lab

| VM | IP | Runs |
|---|---|---|
| `lnx-docker1` | 192.168.123.11 | Portainer server, Nginx Proxy Manager, watchtower; forwards host 9443, 81, 80 |
| `lnx-docker2` | 192.168.123.12 | Portainer agent, watchtower, `whoami` test service on 8080 |
| `lnx-docker3` | 192.168.123.13 | Portainer agent, watchtower |

All three: 2 vCPUs, 4096 MB, 30 GB, on the `nat` switch `lab` (192.168.123.0/24, host at .1), Docker and
`hello-world` run once. Portainer has three environments: `lnx-docker1` (local socket) and the two agents.
NPM proxies `whoami.lab` to `192.168.123.12:8080`.

Build it from scratch over MCP only (uses host ports 80, 81, 9443 and the host's one nat switch, so it is
`#[ignore]`d):

```powershell
cd rhyperd
$env:RHYPER_LAB_KEEP = '1'   # leave the daemon and the VMs running
cargo test --test mcp_e2e docker_lab -- --ignored --nocapture
```

`RHYPER_LAB_IMAGE` (default `%TEMP%\rhyper-linux-guest\noble.img`; skipped when missing),
`RHYPER_LAB_HOME`, `RHYPER_LAB_RUNTIME`, `RHYPER_LAB_VM_DIR` choose where the daemon keeps things.
The Portainer and NPM admin password is `RHYPER_LAB_PASSWORD`, or a random one printed once; it is passed
to their APIs per call and not stored by rhyper. Re-running against a kept lab skips what exists.

Current Portainer wants the setup token from its log for the first admin (`X-Setup-Token`; the test reads it
with `docker logs portainer` through the agent). Current NPM starts with a setup wizard: the test creates the
first admin with `POST /api/users` (not `INITIAL_ADMIN_PASSWORD`, which NPM logs), then logs in.

rhyperd's start check counts `.wslconfig`'s memory limit as used while WSL runs; with a large limit it refuses
to start VMs although the host has room. Check free memory yourself and set `RHYPER_LAB_FORCE=1`.

Check it from the host:

```powershell
curl.exe -sk https://127.0.0.1:9443/api/endpoints -H "Authorization: Bearer <jwt from POST /api/auth>"
curl.exe -s -o NUL -w "%{http_code}" http://127.0.0.1:81/
curl.exe -s -H "Host: whoami.lab" http://127.0.0.1/
```
