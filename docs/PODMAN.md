# InstanceForge: game server containers on Proxmox

As of 24 December 2026. Pure research: **none of this has been tried on a Proxmox system.**

Markers: **[B]** backed by a source (official docs, source code, package archive, statement by developers) · **[N]** reports by users · **[V]** our own assumption or conclusion

---

## 1. Recommendation

**A dedicated VM with Debian 13, running the panel and rootless Podman. Every game server gets the `pasta` network, not the bridge network.**

Reasons:

1. **Proxmox recommends it.** For the highest isolation and live migration, “nesting containers inside a Proxmox QEMU VM … a recommended practice” ([pct.adoc](https://github.com/proxmox/pve-docs/blob/master/pct.adoc)). A Proxmox employee writes that there is deliberately no guide for setups that are not recommended, and that you are then “on my own” ([forum, April 2025](https://forum.proxmox.com/posts/850111/)). [B]
2. **Nesting in LXC was broken by updates several times**, most recently with PVE 9.0 ([bug 6538](https://bugzilla.proxmox.com/show_bug.cgi?id=6538)) and in November 2025 ([bug 7006](https://bugzilla.proxmox.com/show_bug.cgi?id=7006)). Both are fixed. [B]
3. **We execute foreign code** (mods, plugins, installers). In LXC it shares the kernel with the Proxmox host. A kernel vulnerability such as “copy.fail” (CVE-2026-31431, April 2026) affects the host directly there ([PSA-2026-00018-1](https://forum.proxmox.com/threads/proxmox-virtual-environment-security-advisories.149331/page-3)). In a VM, the VM boundary would still be in between. [B/V]
4. **Setup is shorter.** No idmap, `/dev/net/tun`, nesting or changes to the host. [V]

**The price:** a guest kernel of its own. One user reports about 0.5 GB more RAM ([forum](https://forum.proxmox.com/threads/podman-in-rootless-mode-on-lxc-container.141790/)). [N]

**LXC remains possible, but documented as “at your own risk”.** Several users run rootless Podman in an unprivileged LXC, also on PVE 9 with Debian 13 (section 3).

### Two warnings about Debian 13

- **Podman 5.4.2 in Debian 13 contains known open vulnerabilities**, and trixie-backports has no newer Podman. Affected are among others [CVE-2026-94603](https://security-tracker.debian.org/tracker/CVE-2026-94603) (an image switches off the sandbox; according to Podman **not** when rootless), [CVE-2026-57231](https://security-tracker.debian.org/tracker/CVE-2026-57231) (an image reads environment variables) and [CVE-2026-55686](https://security-tracker.debian.org/tracker/CVE-2026-55686) (WORKDIR symlink). All three need a malicious image. Consequence: **only our own images, pinned by digest; users must not choose an image freely.** [B, consequence V]
- **Take `passt` from trixie-backports.** Debian 13 has the version of 2025-05-03, backports that of 2026-07-28. One user reported leaking file descriptors with 100 % CPU after a few days; the passt developer pointed to fixes from February 2026 ([#28644](https://github.com/podman-container-tools/podman/issues/28644)). This was measured with a bundled pasta from September 2025. Whether Debian's older version has the same bug is not clear. [B/N]

---

## 2. Short guide for the recommended way (untested)

**Proxmox:** create a VM, minimal Debian 13, ext4 disk, network on `vmbr0`, RAM = sum of the servers + about 1 GB. We would turn off RAM ballooning for Java servers. [V]

**In the VM as root:**

```bash
# 1. Packages; passt from backports
echo 'deb http://deb.debian.org/debian trixie-backports main' > /etc/apt/sources.list.d/backports.list
apt update
apt install -y podman uidmap dbus-user-session
apt install -y -t trixie-backports passt

# 2. Dedicated user without a password; gets subuid/subgid automatically
adduser --disabled-password --gecos "" instanceforge
grep instanceforge /etc/subuid /etc/subgid      # each must show one line with 65536

# 3. The user's services also run without a login
loginctl enable-linger instanceforge

# 4. Enable the Podman interface
U=$(id -u instanceforge)
runuser -u instanceforge -- env XDG_RUNTIME_DIR=/run/user/$U systemctl --user enable --now podman.socket

# 5. Test: the limits must arrive (268435456 / 100000 100000 / 100)
cd /home/instanceforge && runuser -u instanceforge -- env XDG_RUNTIME_DIR=/run/user/$U \
  podman run --rm --network pasta --memory 256m --cpus 1 --pids-limit 100 docker.io/library/debian:13-slim \
  sh -c 'cat /sys/fs/cgroup/memory.max /sys/fs/cgroup/cpu.max /sys/fs/cgroup/pids.max'
```

The panel runs as the user `instanceforge` and talks to `/run/user/<UID>/podman/podman.sock`. `slirp4netns` is not needed.

---

## 3. Rootless Podman in an unprivileged LXC

**In short: yes, it works, but Proxmox does not support it.** One user reports success on PVE 9 with Debian 13 ([forum, April 2026, last post](https://forum.proxmox.com/threads/podman-in-rootless-mode-on-lxc-container.141790/)); others failed in the same thread. [N]

| Option | Needed? | Source |
|---|---|---|
| `nesting=1` | Yes. systemd in Debian 13 needs it too | [Roadmap 9.1/9.2](https://pve.proxmox.com/wiki/Roadmap) [B] |
| `keyctl=1` | Probably not. Proxmox blocks `keyctl` with ENOSYS, crun 1.21 only turns that into a warning ([LXC.pm](https://github.com/proxmox/pve-container/blob/master/src/PVE/LXC.pm), [linux.c](https://github.com/containers/crun/blob/1.21/src/libcrun/linux.c)). Some users recommend it anyway | [B/N] |
| `fuse=1` | Normally not; native rootless overlay works from kernel 5.12 on ([rootless.md](https://github.com/containers/podman/blob/v5.4.2/rootless.md)). One user had it enabled | [B/N] |
| `/dev/net/tun` | Yes, for pasta | [guide, Feb. 2026](https://forum.proxmox.com/threads/181245) [N] |
| subuid/subgid | Yes, the most common source of errors (below) | [N] |
| AppArmor `unconfined` | **No, do not do this.** It was a stopgap for runc in 2025 | bug 7006 [B] |

**The subuid problem:** an unprivileged LXC only has the IDs 0–65535, but Debian gives a new user 100000–165535. Result: `newuidmap: write to uid_map failed: Operation not permitted`. Two solutions: [N]

- **In the LXC (without changing the host):** shrink the range, e.g. `instanceforge:20000:40000` in `/etc/subuid` and `/etc/subgid`. Drawback: images with files of high IDs (e.g. 65534) cannot be unpacked. [V]
- **On the host:** `root:100000:165536` in `/etc/subuid` and `/etc/subgid`, plus in the LXC configuration:

```
features: nesting=1
lxc.idmap: u 0 100000 165536
lxc.idmap: g 0 100000 165536
lxc.cgroup2.devices.allow: c 10:200 rwm
lxc.mount.entry: /dev/net dev/net none bind,create=dir
```

**Other known errors:**

- Template without the setuid bit on `newuidmap`: looks like the subuid problem ([forum, Aug. 2025](https://forum.proxmox.com/threads/podman-in-rootless-mode-on-lxc-container.141790/)). [N]
- `ping` from containers fails with pasta in LXC, open ([#28180](https://github.com/podman-container-tools/podman/issues/28180), PVE 9.1). Mostly irrelevant for game servers. [B]
- `--userns=auto` as root in LXC behaves incorrectly, open ([#27639](https://github.com/podman-container-tools/podman/issues/27639)). [B]
- runc from 1.2.8/1.3.3 on failed because of AppArmor. Fixed in lxc-pve **6.0.5-2** (PVE 9, 13 Nov 2025) and **6.0.0-2** (PVE 8, 25 Nov 2025) ([changelog](https://git.proxmox.com/?p=lxc.git;a=summary)). Debian 13 uses crun with Podman by default; the reports concerned runc. [B]

**PVE 8:** support ended in August 2026 ([FAQ](https://pve.proxmox.com/wiki/FAQ)). We would only support PVE 9. The current version is 9.3 of 25 Nov 2026 with LXC 7.0. [B]

---

## 4. Comparison of the options

| | (a) VM + rootless Podman | (b) LXC + rootless Podman | (c) LXC + Podman as root in the LXC | (d) Docker in LXC | (e) OCI image as LXC |
|---|---|---|---|---|---|
| **Security** | Best: VM + user + container | Two user levels, shared host kernel | Breaking out gives root in the LXC, i.e. access to the panel and all servers | As (c), plus a service with root rights | Every server its own LXC, shared kernel |
| **Effort** | Low | High | Medium | Low to medium | Very high for us |
| **Stability** | High, recommended by Proxmox | Not supported | Not supported, bugs of its own ([#28504](https://github.com/podman-container-tools/podman/issues/28504), #27639) | Broken by updates several times | “Technology preview” |
| **RAM** | + about 0.5 GB [N] | Least | Least | Little, plus the Docker service | Least |

Security and effort are our own assessment [V]; the statements on stability are backed by sources [B].

**On (e):** available since PVE 9.1 (19 Nov 2025); the current docs still call application containers a “technology preview”. Changing an image means creating a new LXC and moving the data volume over ([Proxmox developer in the forum](https://forum.proxmox.com/posts/817670/)). The panel would also need credentials for the Proxmox API and would no longer speak the Docker interface. 9.3 fixed two vulnerabilities through malicious images (PSA-2026-00094-1, PSA-2026-00046-1). Currently unsuitable for us; Compose support is on the roadmap. [B, judgement V]

---

## 5. Limits for RAM, CPU and processes

- **Rootless, they work with cgroup v2 and systemd.** systemd 257 (Debian 13) already delegates `pids memory cpu` to users ([user@.service](https://github.com/systemd/systemd/blob/v257/units/user%40.service.in)). That is enough for us. [B]
- **Not delegated:** `cpuset` and `io`. Pinning CPU cores or limiting disk load would need a `delegate.conf` ([guide, item 26](https://github.com/containers/podman/blob/v5.4.2/troubleshooting.md)). So use `NanoCpus`, not `CpusetCpus`. [B]
- **Linger is mandatory**, otherwise containers end with the session (item 17 there). [B]
- **Swap:** without `MemorySwap`, Podman allows as much swap again as RAM. For a hard limit set `MemorySwap = Memory`. [B]
- **Never set `OomKillDisable`.** With cgroup v2, crun then does not start ([Pelican docs](https://pelican.dev/docs/wings/optional-config), [Pterodactyl #4928](https://github.com/pterodactyl/panel/issues/4928)). [B/N]
- **In LXC** it depends on what the host passes through. In two bug reports from PVE hosts, `cpu` was present once (#28180) and missing once (#27639). The panel should check the controllers on start. [B, consequence V]
- Java needs more than `-Xmx`. Choose the container limit with a margin, otherwise the kernel ends the server. [V]

---

## 6. Network

**Default in Debian 13 (Podman 5.4.2, netavark 1.14):** pasta has been the default rootless tool since Podman 5.0. Podman 6 removed slirp4netns entirely ([release notes](https://github.com/containers/podman/blob/main/RELEASE_NOTES.md)). [B]

### Trap: the default is different through the Docker interface

Without `NetworkMode` (or with `default`), Podman chooses **`bridge`** there ([containers_create.go](https://github.com/containers/podman/blob/v5.4.2/pkg/api/handlers/compat/containers_create.go)). With bridge, `rootlessport` does the forwarding, and **all players appear with the same internal address**, for UDP too ([#29064](https://github.com/podman-container-tools/podman/issues/29064)). IP bans would then hit everyone. [B]

| | `pasta` | `bridge` in 5.x |
|---|---|---|
| Real player IP | Yes ([podman-run](https://github.com/containers/podman/blob/v5.4.2/docs/source/markdown/options/network.md)) | No |
| Separation | Own network namespace and own process per container | Shared network; needs one network with `isolate` per server |

Podman 6 can keep the IP with bridge too (`rootless_port_forwarder="pasta"`), but that is “experimental” and not the default ([Podman blog, 4 Sep 2026](https://blog.podman.io/?p=21954)). [B]

### Separating the containers

- By default pasta forwards **no** local host ports into the container and blocks the way through the gateway. [B]
- What remains open is the address `169.254.1.2` (`host.containers.internal`): it leads to the host address, and so also to the panel and to published ports of other servers. Turn it off with `NetworkMode: "pasta:--map-guest-addr,none"` ([pasta(1)](https://manpages.debian.org/trixie/passt/pasta.1.en.html)). How this interacts with Podman has to be tested. [B/V]
- **The rest of the home network stays reachable from the container**, including the Proxmox interface. The Proxmox firewall on the VM helps against that. [V]

### Performance

- pasta works with one thread. A test with many small TCP requests dropped from 53,000 to 18,000 transactions/s compared with host networking ([Quarkus blog](https://quarkus.io/blog/hidden-cost-rootless-container-networking/)). [B, a single measurement setup]
- **We found no reliable UDP measurements for latency or throughput.** passt itself calls UDP “hard to compare” ([passt.top](https://passt.top/passt/about/)).
- Game servers usually need a few Mbit/s, and each has its own pasta process. We therefore expect no noticeable drawbacks. [V]
- `--network=host` would be faster but gives up the separation. Do not use it.

### Ports below 1024 and IPv6

- Below 1024 only with `net.ipv4.ip_unprivileged_port_start` in the VM ([rootless.md](https://github.com/containers/podman/blob/v5.4.2/rootless.md)). Game servers do not need that; the panel should only offer ports from 1024 on. [B/V]
- pasta takes over the host's IPv4 and IPv6 addresses. Leave `HostIp` empty so that not only IPv4 is bound. [B/V]

---

## 7. Docker-compatible interface and bollard

Checked against the source of Podman 5.4.2 unless stated otherwise.

| Area | Finding |
|---|---|
| **HostConfig** | `CapDrop`, `SecurityOpt`, `ReadonlyRootfs`, `PidsLimit`, `Tmpfs`, `Memory`, `MemorySwap`, `NanoCpus`, `UsernsMode` are honoured [B] |
| **Ulimits** | **Silently ignored when rootless** (no longer in 6.2.1) [B] |
| **Tmpfs** | Default `noexec`. Java libraries often unpack to `/tmp` and need `exec` [B/V] |
| **ReadonlyRootfs** | Podman additionally puts writable tmpfs on `/tmp`, `/run`, `/var/tmp`; Docker does not [B] |
| **UsernsMode** | `keep-id:uid=1000,gid=1000` is passed through as text. **Docker does not know it**, the panel has to tell the two apart [B/V] |
| **Creating at the same time** | Can produce a broken ID mapping, the start then fails ([#29848](https://github.com/podman-container-tools/podman/issues/29848), fixed Oct. 2026, also reported for 5.8.4). Create one after another in the panel [B, consequence V] |
| **attach** | Attaching to a container that has **ended** resets it and deletes the exit code ([#29664](https://github.com/podman-container-tools/podman/issues/29664)). The code in 5.4.2 does so too [B] |
| **attach, keys** | Ctrl-P Ctrl-Q detaches. Filter control characters from input [B/V] |
| **logs** | With `tty=false`, frames as in Docker. There is no `local` driver; `json-file` works with both (Podman turns it into `k8s-file`). Set `max-size`, the default is unlimited [B] |
| **stats, CPU** | In Podman, `system_cpu_usage` is the sum of the usage, not the available time. **Docker's formula gives wrong values** ([Pterodactyl #5083](https://github.com/pterodactyl/panel/issues/5083)). Correct: CPU difference divided by time difference, as Pelican does it [B] |
| **stats, timing** | With `stream=false` the comparison value is missing, so take two samples yourself. The stream only delivers a value every 5 s. `one-shot` only with `stream=false` [B] |
| **stats, RAM** | Only counts `anon`; `stats.memory_stats.stats` is empty. Do not subtract any cache [B] |
| **wait** | Headers arrive immediately, so waiting for a long time is possible. With `AutoRemove` there were races with code −1 ([#25479](https://github.com/podman-container-tools/podman/issues/25479)). Do not use `AutoRemove`, delete it yourself [B] |
| **events** | `died` is translated to `die`, `exitCode` is added. Usable, but `wait` is enough for us [B/V] |
| **update** | Was “Not Found” for Wings with Podman (2023). Better change limits by creating the container again [N/V] |

**bollard 0.22.0:**

- Explicitly supports Podman, with `connect_with_podman_defaults()` ([README](https://github.com/fussybeaver/bollard)). Its own Podman tests only cover ping, version and listing, **not attach, stats or wait**. [B]
- The earlier crash on the state `stopped` ([#701](https://github.com/fussybeaver/bollard/issues/701)) is covered in 0.22.0. [B]
- bollard speaks API 1.57, Podman 5.4.2 reports 1.41. According to the docs, Podman does not reject other versions; `negotiate_version()` is cleaner anyway. [B]
- For exit codes above 0, `wait_container` returns an **error** `DockerContainerWaitError { code }`. Treat it as a normal end. [B]
- With older Podman, `entrypoint` came back as text instead of a list ([#238](https://github.com/fussybeaver/bollard/issues/238), open, 2022). Concerns `inspect`. [N]
- podman.socket has to be enabled, otherwise bollard finds nothing ([#790](https://github.com/fussybeaver/bollard/issues/790)). [B]

---

## 8. SteamCMD and 32-bit

- **SteamCMD now also exists as a 64-bit version**, selected with `STEAM_PLATFORM=linux64`. Two linked reports from the same environment name this as a remedy because the 32-bit version hangs on some CPUs ([steam-for-linux #13525](https://github.com/ValveSoftware/steam-for-linux/issues/13525), Aug. 2026). Test it first, and ship the 32-bit libraries anyway, because many game servers need them. [N/V]
- **Packages:** `lib32gcc-s1`, `lib32stdc++6`, `ca-certificates`, locale `en_US.UTF-8` ([CM2Walki's Dockerfile](https://github.com/CM2Walki/steamcmd/blob/master/trixie/Dockerfile)). [B]
- **Read-only root file system:** SteamCMD updates itself in its own folder and writes to `~/Steam` and `~/.steam`. So set `HOME=/server/.home` (or similar) and copy SteamCMD there on first run. [B/V]
- Servers look for `steamclient.so` in `~/.steam/sdk32` or `sdk64`; create links there. [B]
- **Seccomp:** in May 2026, because of “copy.fail”, Docker blocked a call used by 32-bit programs. The result was “Steamcmd needs to be online to update”; fixed with Docker 29.4.3 ([#78](https://github.com/CM2Walki/steamcmd/issues/78)). Podman 5.4.2 allows `socketcall`. Rather concerns our development machines with Docker. [N/B]
- **File system:** with 64-bit inodes (XFS, CephFS) the 32-bit version fails with `EOVERFLOW` ([#4824](https://github.com/ValveSoftware/steam-for-linux/issues/4824), open since 2017). Hence ext4. ZFS over SMB caused problems with preallocation ([#8745](https://github.com/ValveSoftware/steam-for-linux/issues/8745)). [N]
- We found no specific reports on “SteamCMD with rootless Podman and read-only”. Only an experiment can settle that.

---

## 9. How do others do it?

| Project | Structure |
|---|---|
| **Pterodactyl/Wings** | Service as root, Docker. For LXC, the docs say you will “most likely” be unable to run Wings, KVM is sure to work ([docs](https://docs.pterodactyl.io/docs/wings/installing)). Podman “experimental” [B] |
| **Pelican** | Fork of it, 1.0.0 since 9 Dec 2026. Documents Podman **with** root ([docs](https://pelican.dev/docs/wings/optional-config)) [B] |
| **AMP** | On Linux recommends Podman over Docker, containers are optional ([guide, 2022](https://discourse.cubecoders.com/t/configuring-amp-to-use-docker-podman-for-instances/1957)). It does not say whether rootless [B] |
| **Crafty** | Only checked for vulnerabilities, structure not examined |

**Adopt from Wings** ([container.go](https://github.com/pterodactyl/wings/blob/v1.13.4/environment/docker/container.go)): read-only root file system, `no-new-privileges`, `/tmp` as tmpfs with `exec,nosuid` and a size, limited log. **Stricter than Wings:** all capabilities dropped, installation not as root in the container.

### Vulnerabilities and consequences

| Vulnerability | Cause | Consequence for us |
|---|---|---|
| [CVE-2024-27102](https://github.com/pterodactyl/wings/security/advisories/GHSA-494h-9924-xww9), critical, 1.11.9 | Symlink race between check and access; file access completely rewritten, today `openat2` with `RESOLVE_BENEATH` | Never check a path and then open it by its text |
| [CVE-2023-25168](https://github.com/pterodactyl/wings/security/advisories/GHSA-66p8-j459-rq63), critical | Deletion followed symlinks | Recurse only through directory descriptors |
| [GHSA-rhq6-9rgh-v45c](https://github.com/pterodactyl/wings/security/advisories/GHSA-rhq6-9rgh-v45c), May 2026 | `chmod` followed symlinks | Secure chmod, rename and stat as well |
| [GHSA-7w9v-grpc-r2xw](https://github.com/pterodactyl/wings/security/advisories/GHSA-7w9v-grpc-r2xw), Nov. 2026 | A named pipe in the server folder blocks the service | Open with `O_NONBLOCK`, regular files only |
| [CVE-2023-32080](https://github.com/pterodactyl/wings/security/advisories/GHSA-p744-4q6p-hvc2), critical | Breaking out of the installation container | Confine the installation just like the server |
| [CVE-2026-104261](https://github.com/pterodactyl/wings/security/advisories/GHSA-77pg-7gfq-9hjr), critical | Backup name with `../` | Check names and IDs strictly |
| [CVE-2026-52855](https://github.com/pterodactyl/wings/security/advisories/GHSA-pfvc-3p5h-x7h6), critical | Placeholders revealed panel secrets | Templates never see the panel configuration |
| [GHSA-6pfj-2xp3-j4mm](https://github.com/pterodactyl/wings/security/advisories/GHSA-6pfj-2xp3-j4mm), critical | Console text faked the server state | State only from the runtime |
| [GHSA-wpxm-mwmr-j622](https://github.com/pterodactyl/wings/security/advisories/GHSA-wpxm-mwmr-j622) | A crafted ZIP blocks the CPU | Limits for count, size, time |
| Crafty [CVE-2026-0963](https://nvd.nist.gov/vuln/detail/CVE-2026-0963) (9.9), [CVE-2026-0805](https://nvd.nist.gov/vuln/detail/CVE-2026-0805), [CVE-2026-13716](https://nvd.nist.gov/vuln/detail/CVE-2026-13716) (9.1) | Path traversal in files, backup, import | As above, for uploads too |
| crun [CVE-2026-133553](https://security-tracker.debian.org/tracker/CVE-2026-133553), Dec. 2026, **open in Debian 13** | Two containers with a shared writable folder; `tmpcopyup` | Never two containers on one server folder at the same time; tmpfs with `notmpcopyup` |

For Pelican Wings we found no published advisories on GitHub. That does not mean there were no vulnerabilities.

---

## 10. Consequences for our code

### The five most important

1. **Always set the network explicitly:** for Podman `NetworkMode: "pasta:--map-guest-addr,none"`, never leave it empty. For Docker (development) a bridge network of its own. For this, `runtime/docker.rs` has to detect on start what it is talking to (`/version` names “Podman Engine”).
2. **User mapping:** for Podman `UsernsMode: "keep-id:uid=1000,gid=1000"` and `User: "1000:1000"`, so that the panel can manage the files. **The catch:** the process in the container then has the same UID on the system as the panel. If something broke out of the container, `panel.db` would be open. That is another reason for the VM, and it is noted in [ARCHITECTURE.md](ARCHITECTURE.md).
3. **Life cycle:** create, attach, start, wait; no `AutoRemove`; never attach to a container that has ended; create one after another; treat `DockerContainerWaitError` as an exit code. `usage` measures CPU by time difference and subtracts nothing from the RAM.
4. **File access only through descriptors:** `openat2` with `RESOLVE_BENEATH` and without magic links, plus `O_NONBLOCK`. Because `unsafe` is forbidden, through the crate `rustix` or `cap-std`. Applies to reading, writing, deleting, chmod, renaming, unpacking and backups.
5. **Installation and operation equally strict, never at the same time:** one lock per server, `CapDrop: ALL`, `no-new-privileges`, read-only, `/tmp` as `rw,exec,nosuid,nodev,notmpcopyup,size=…` (for Docker without `notmpcopyup`), `HOME` under `/server`, `MemorySwap = Memory`, `PidsLimit`, log `json-file` with `max-size`. Only our own images by digest.

For this, `ContainerSpec` will probably need a field for the tmpfs size and process limit, or fixed values in the runtime. On `ports`: every port is opened as TCP and UDP; naming the protocol per port would be more economical. [V]

### Can only be settled by trying

1. attach with stdin through bollard against Podman 5.4.2: does the input stay usable after a restart of the panel?
2. UDP latency and CPU load of pasta under real game load, and long runs over days (count the descriptors).
3. Does the player IP arrive correctly for Minecraft and a Source server, also over IPv6?
4. Does `--map-guest-addr,none` work with Podman, and does DNS still work afterwards?
5. SteamCMD in 32 and 64 bit with a read-only root file system, `CapDrop: ALL` and `keep-id`.
6. Additional RAM usage of the VM compared with LXC on a real host.
7. The LXC way on PVE 9.3: are `cpu`, `memory` and `pids` delegated in the LXC, and is the small subuid range enough?
8. Do running servers survive a restart of the panel and of the Podman service? According to the unit file (`KillMode=process`) they should.
