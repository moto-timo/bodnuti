# Deploying bodnuti on a VM

How to run bodnuti as an unprivileged service on a small Debian trixie VM
(Hetzner Cloud or similar), with rootless Podman. The public site
(bodnuti.dev) stays on its own host; the worker only pushes reports to it.

Patches are untrusted input. The setup below keeps them in a rootless,
read-only container with no network while they are checked, and gives the
worker no inbound ports except SSH.

## Sizing

Measured in the container, capped at 2 CPUs:

| Workload | Time | Memory |
|---|---|---|
| OE-Core recipe patch | about 15 s | fits in 256 MB |
| yocto-docs patch (two Sphinx builds) | about 46 s | fits in 1 GB; hung at 512 MB |
| Layer clones (oe-core, meta-oe, bitbake, yocto-docs, meta-virt, meta-yocto) | | about 0.85 GB of `.git` |
| Image | | about 420 MB |

The lists carry about 170 patches a day, which one worker handles easily.

| Use | vCPU | RAM | Disk |
|---|---|---|---|
| Watch lists, run checks, publish static reports | 2 | 4 GB | 40 GB |
| Two parallel workers, documentation builds included | 4 | 8 GB | 40 GB |

Shared vCPU is enough. Arm (Hetzner CAX) should work, because the base
images and `koalaman/shellcheck:v0.11.0` publish arm64, but check that
`pygit2` and the Sphinx extensions install from wheels on aarch64.

## Firewall

Hetzner Cloud Firewall filters by IP and port, not by hostname.

Inbound:

| Port | Proto | Source |
|---|---|---|
| 2222 | TCP | your IP, if stable |

Outbound. Adding any outbound rule makes the firewall deny all other
outbound traffic; replies to allowed inbound traffic pass automatically.
Check both behaviours against Hetzner's documentation.

| Port | Proto | Destination | Why |
|---|---|---|---|
| 443 | TCP | any | lore.kernel.org (b4), git over https, container registry, Debian, and with `[review]`, the model endpoint (`api.friendli.ai`) |
| 80 | TCP | any | Debian mirrors, if apt sources use `http://`; drop it if they use https |
| 53 | UDP, TCP | Hetzner's recursive resolvers (see the console) | DNS |
| 123 | UDP | any, or Hetzner's NTP servers | time |
| 2222 | TCP | the bodnuti.dev host only, ideally its private-network IP | rsync of reports (§8) |

Port-level rules still allow any host on 443. The checks need no network at
all, so they run with `--network none` (step 8); only the fetch step talks to
lore.kernel.org.

## 1. SSH on port 2222

Keep your current SSH session open until the new port works.

1. Add the inbound TCP 2222 rule in the Hetzner firewall. Leave port 22
   open for now.
2. Make sure you have a non-root sudo user whose `~/.ssh/authorized_keys`
   holds your key, and that you can log in as it. The next step disables
   root login.
3. Create `/etc/ssh/sshd_config.d/10-hardening.conf`:

   ```
   Port 2222
   PermitRootLogin no
   PasswordAuthentication no
   KbdInteractiveAuthentication no
   PubkeyAuthentication yes
   AllowUsers <your-admin-user>
   ```

4. Validate and restart:

   ```
   sudo sshd -t && sudo systemctl restart ssh
   ```

   If `systemctl is-active ssh.socket` reports `active`, sshd is socket
   activated and ignores `Port`. Set the port with `systemctl edit ssh.socket`
   instead: an empty `ListenStream=` line, then `ListenStream=2222`.

5. From a second terminal: `ssh -p 2222 <your-admin-user>@<host>`.
6. Once that works, remove the port 22 rule from the firewall.

## 2. The bodnuti user

```
sudo adduser --disabled-password --gecos "" bodnuti
```

No password, no sudo and no SSH login. Administer it from your own user with
`sudo machinectl shell bodnuti@`.

Do not add `bodnuti` to the `docker` group: that group is root-equivalent, so
a patch that escaped its container would own the VM. Rootless Podman avoids
this.

## 3. Rootless Podman

```
sudo apt install podman uidmap passt dbus-user-session systemd-container
```

Check that `bodnuti` has subordinate IDs:

```
grep bodnuti /etc/subuid /etc/subgid
```

If either file has no line for it:

```
sudo usermod --add-subuids 100000-165535 --add-subgids 100000-165535 bodnuti
```

Let its user services run without a login session:

```
sudo loginctl enable-linger bodnuti
```

Open a shell as `bodnuti`. Use `sudo`: without polkit only root may open
another user's session, and plain `sudo -iu` does not set the
`XDG_RUNTIME_DIR` that rootless Podman needs.

```
sudo machinectl shell bodnuti@
```

If machinectl is not available:

```
sudo -iu bodnuti
export XDG_RUNTIME_DIR=/run/user/$(id -u)
export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
```

Check, as `bodnuti`:

```
podman info --format '{{.Host.Security.Rootless}}'   # true
podman run --rm docker.io/library/debian:trixie-slim id
```

## 4. The image

Build it on another machine, so the VM needs no Rust toolchain or PyPI
access. Match `--platform` to the VM: `linux/amd64` for CX and CPX,
`linux/arm64` for CAX. Building for another architecture needs QEMU
emulation, and the Rust stage is slow under it.

```
podman build --platform linux/arm64 -t bodnuti -f Containerfile .
make audit-image          # HIGH or CRITICAL findings that have a fix
podman save bodnuti | gzip > bodnuti.tar.gz
scp -P 2222 bodnuti.tar.gz <your-admin-user>@<host>:/tmp/
```

Load it on the VM in an interactive session, so sudo can ask for your
password:

```
chmod 644 /tmp/bodnuti.tar.gz
sudo -iu bodnuti env XDG_RUNTIME_DIR=/run/user/$(id -u bodnuti) podman load -i /tmp/bodnuti.tar.gz
rm /tmp/bodnuti.tar.gz
```

`podman images`, as `bodnuti`, then lists `localhost/bodnuti`.

## 5. Layer clones

As `bodnuti`. Use plain clones, not `git clone --shared`: a shared clone's
object alternates point at paths the container cannot see.

```
mkdir -p ~/cache ~/inbox
git clone https://git.openembedded.org/openembedded-core ~/cache/openembedded-core
git clone https://git.openembedded.org/meta-openembedded ~/cache/meta-openembedded
git clone https://git.yoctoproject.org/yocto-docs ~/cache/yocto-docs
git clone https://git.openembedded.org/bitbake ~/cache/bitbake
git clone https://git.yoctoproject.org/meta-virtualization ~/cache/meta-virtualization
git clone https://git.yoctoproject.org/meta-yocto ~/cache/meta-yocto
git clone https://git.yoctoproject.org/layerindex-web ~/cache/layerindex-web
git clone https://git.yoctoproject.org/error-report-web ~/cache/error-report-web
git clone https://git.yoctoproject.org/meta-security ~/cache/meta-security
git clone https://git.yoctoproject.org/pseudo ~/cache/pseudo
git clone https://git.yoctoproject.org/yocto-autobuilder-helper ~/cache/yocto-autobuilder-helper
git clone https://git.yoctoproject.org/yocto-autobuilder2 ~/cache/yocto-autobuilder2
git clone https://git.yoctoproject.org/meta-lts-mixins ~/cache/meta-lts-mixins
git clone https://git.yoctoproject.org/meta-darwin ~/cache/meta-darwin
git clone https://git.yoctoproject.org/meta-rockchip ~/cache/meta-rockchip
git clone https://git.yoctoproject.org/auto-upgrade-helper ~/cache/auto-upgrade-helper
git clone https://git.yoctoproject.org/yocto-metrics ~/cache/yocto-metrics
git clone https://git.yoctoproject.org/yocto-metrics-meta-oe ~/cache/yocto-metrics-meta-oe
git clone https://git.yoctoproject.org/meta-selinux ~/cache/meta-selinux
git clone https://git.yoctoproject.org/meta-tensorflow ~/cache/meta-tensorflow
git clone https://git.yoctoproject.org/meta-zephyr ~/cache/meta-zephyr
git clone https://git.yoctoproject.org/wic ~/cache/wic
```

bodnuti writes temporary worktrees into these clones' `.git` and removes
them when a check ends. Nobody should work in them by hand. With model
review on, the check container also mounts `~/cache/bitbake` read-only and
parses the recipes a patch touches with it (designs/PHASE4.md §10); its
checkout must follow master, as step 7 does.

## 6. Running a check

As `bodnuti`. Fetching the series needs the network; checking it does not.

```
B="podman run --rm --userns=keep-id:uid=1000,gid=1000 \
   --read-only --tmpfs /tmp:rw,size=2g \
   --cap-drop=ALL --security-opt no-new-privileges \
   --pids-limit 512 --memory 2g --cpus 2"

ID='<Message-ID>'

# fetch: network on, only the inbox mounted; writes ~/inbox/$ID.mbx
$B -v ~/inbox:/out --entrypoint b4 bodnuti mbox -o /out "$ID"

# check: no network
$B --network none -v ~/cache/openembedded-core:/repo -v ~/inbox:/in:ro \
   bodnuti check --repo /repo "/in/$ID.mbx"
```

`b4 mbox -o DIR` saves the whole thread as `DIR/<Message-ID>.mbx`, keeping
the original subjects (and so tags such as `[scarthgap]`); bodnuti drops the
replies. Any Message-ID of a patch in the thread works, and picks its
revision: the Message-ID of a `[PATCH v2]` sent as a reply in a v1 thread
checks the v2, any other the v1 series.

Expand file name globs against the host path (`~/inbox/...`) and pass only
the name. A glob written as `/in/...` is expanded by the host shell, where
`/in` does not exist, and reaches bodnuti as a literal `*`.

To check that a worker catches known defects, run it on two commits from the
benchmark corpus, with no network:

```
for c in 388cd4770e04 c12e013453689697a8680f1c7de3e625a0ff28ec; do
  rm -rf ~/inbox/test && mkdir -p ~/inbox/test
  git -C ~/cache/openembedded-core format-patch -q -1 $c -o ~/inbox/test
  P=$(basename ~/inbox/test/0001-*.patch)
  $B --network none -v ~/cache/openembedded-core:/repo -v ~/inbox:/in:ro \
     bodnuti check --repo /repo --base $c~1 /in/test/$P
done
```

The first reports two `oelint.vars.inconspaces` errors in
`ptest-packagelists.inc`; the second reports `SC3037` (`echo -e`) in
`uboot-sign.bbclass`. Both exit 1.

- `--userns=keep-id:uid=1000,gid=1000` maps the host `bodnuti` user to the
  image's `bodnuti` user (uid 1000), so files in `~/cache` stay owned by the
  host user.
- `--read-only` works because bodnuti writes only to `/tmp` (worktrees,
  documentation builds and, through `XDG_CACHE_HOME`, b4's cache) and to the
  mounted repository's `.git`. Images built before commit c5910de need
  `-e XDG_CACHE_HOME=/tmp/.cache` added to `$B`.
- `--memory 2g` leaves room for documentation builds, which hung at 512 MB.
- For a meta-openembedded or yocto-docs target, mount its clone as `/repo`,
  and also mount `~/cache/openembedded-core:/oecore:ro` with
  `-e BODNUTI_OECORE=/oecore`, because patchtest comes from OE-Core.
- Debian uses AppArmor, not SELinux, so the mounts need no `:Z` labels.

## 7. Keeping the clones fresh

As `bodnuti`, create `~/.config/systemd/user/bodnuti-fetch.service`:

```
[Unit]
Description=Update bodnuti layer clones

[Service]
Type=oneshot
ExecStart=/bin/sh -c 'for r in %h/cache/*; do git -C "$r" fetch --quiet --prune --all; done; git -C %h/cache/bitbake merge --ff-only --quiet origin/master'
```

and `~/.config/systemd/user/bodnuti-fetch.timer`:

```
[Unit]
Description=Update bodnuti layer clones hourly

[Timer]
OnCalendar=hourly
Persistent=true

[Install]
WantedBy=timers.target
```

Then:

```
systemctl --user daemon-reload
systemctl --user enable --now bodnuti-fetch.timer
```

## 8. Publishing reports

Reports go to the bodnuti.dev host with rsync over SSH, as a dedicated
account whose key can only write one directory. The commands below assume
both hosts are on one Hetzner private network (the worker `10.1.0.2`, the web
host `10.1.0.3`) and that the web host's sshd listens on 2222, as in step 1.

### On the web host

1. Create the deploy account and the reports directory Caddy serves:

   ```sh
   sudo apt install rsync          # provides /usr/bin/rrsync
   sudo useradd --system --create-home --shell /bin/sh bodnuti-deploy
   sudo install -d -o bodnuti-deploy -g bodnuti-deploy -m 755 /var/www/bodnuti.dev/reports
   sudo install -d -o bodnuti-deploy -g bodnuti-deploy -m 700 /home/bodnuti-deploy/.ssh
   ```

   `.ssh` must be owned by `bodnuti-deploy`: sshd reads `authorized_keys` as
   that user, and a root-owned `700` directory makes every login fail with
   only `Connection closed by authenticating user bodnuti-deploy [preauth]`
   in the log.

2. If `sshd_config` has an `AllowUsers` line, add `bodnuti-deploy` and run
   `sudo systemctl reload ssh`.

3. Note the host key fingerprint, to check on the worker:

   ```sh
   ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
   ```

4. Report pages carry subjects and messages from mail. They are escaped and
   have no scripts; a Content-Security-Policy in the `bodnuti.dev` block of
   the Caddyfile makes sure nothing slipped through can run:

   ```
   header /reports/* Content-Security-Policy "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'"
   ```

   then `sudo systemctl reload caddy`.

### On the worker, as `bodnuti`

5. Create the key, without a passphrase since a timer uses it:

   ```sh
   ssh-keygen -t ed25519 -N "" -C bodnuti-worker -f ~/.ssh/bodnuti-deploy
   ```

6. Name the web host in `~/.ssh/config` (mode `600`):

   ```
   Host bodnuti-web
       HostName 10.1.0.3
       Port 2222
       User bodnuti-deploy
       IdentityFile ~/.ssh/bodnuti-deploy
       IdentitiesOnly yes
   ```

7. Record the host key, and compare the fingerprint with step 3 before
   appending it:

   ```sh
   ssh-keyscan -p 2222 -t ed25519 10.1.0.3 > /tmp/k && ssh-keygen -lf /tmp/k
   cat /tmp/k >> ~/.ssh/known_hosts && rm /tmp/k
   ```

8. Print the `authorized_keys` line, built from the key file so a terminal
   paste cannot break it:

   ```sh
   printf 'command="/usr/bin/rrsync -wo /var/www/bodnuti.dev/reports",restrict %s\n' \
     "$(cat ~/.ssh/bodnuti-deploy.pub)"
   ```

### Back on the web host

9. Install that line as the account's only key:

   ```sh
   echo '<the line from step 8>' | sudo tee /home/bodnuti-deploy/.ssh/authorized_keys
   sudo chown bodnuti-deploy: /home/bodnuti-deploy/.ssh/authorized_keys
   sudo chmod 600 /home/bodnuti-deploy/.ssh/authorized_keys
   ```

   `rrsync` confines the key to the reports directory, and `-wo` makes it
   write-only: a compromised worker can replace the reports but not read
   anything back or run a shell.

10. Allow TCP 2222 from the worker in the web host's firewall, and the
    outbound rule in the worker's (table at the top). Keep the web host's
    2222 closed to everything else; scanners find it within minutes.

### Test from the worker

```sh
mkdir -p /tmp/t && echo ok > /tmp/t/test.html
rsync -a --delete /tmp/t/ bodnuti-web:./
curl -s https://bodnuti.dev/reports/test.html   # ok
ssh bodnuti-web ls                              # refused by rrsync
rm /tmp/t/test.html && rsync -a --delete /tmp/t/ bodnuti-web:./
```

### Configure bodnuti

Set the destination in `~/.config/bodnuti/watch.toml`. `rrsync` roots every
path at the directory in its forced command, so `./` is the reports
directory itself:

```toml
publish_to = "bodnuti-web:./"
retain_months = 6
```

`bodnuti publish` renders the reports into `~/state/site/` and copies them
with `rsync -a --delete`. Render once with `bodnuti publish --local` and look
at `~/state/site/index.html` before the first copy.

### The front page

bodnuti.dev's front page (`index.html` and `Caddyfile` in the bodnuti.dev
repository) inserts `reports/summary.html`, which `bodnuti publish` writes,
through Caddy's `templates` directive and its `readFile` function
(designs/PHASE2.md §6.2). `readFile` is newer than the Caddy that Debian
packages (2.6.2 in trixie): with it, the page fails with HTTP 500 and the log says
`function "readFile" not defined`. Install Caddy from its own Debian
repository instead (tested with 2.11.7), as
<https://caddyserver.com/docs/install#debian-ubuntu-raspbian> describes:

```
sudo apt install debian-keyring debian-archive-keyring apt-transport-https curl
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/gpg.key' \
  | sudo gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
curl -1sLf 'https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt' \
  | sudo tee /etc/apt/sources.list.d/caddy-stable.list
sudo apt update && sudo apt install caddy
caddy version
```

Then put the two files in place and reload:

```
sudo cp index.html /var/www/bodnuti.dev/index.html
sudo cp Caddyfile /etc/caddy/Caddyfile
sudo caddy validate --config /etc/caddy/Caddyfile && sudo systemctl reload caddy
curl -s https://bodnuti.dev/ | grep -c bodnuti-summary   # 1 once a summary is published
```

Do not replace `readFile` with `include` for an older Caddy: `include`
runs the file as a template, and the summary holds mail subjects.

## 9. The watcher

`bodnuti poll` finds new series on lore, fetches and checks each one in the
image, and records the results under `~/state`; `bodnuti publish` renders and
copies them (§8). Both run on the host as `bodnuti`, which needs `git` (for
patch-ids) and `rsync`; `jq` is for reading the state files by hand:

```
sudo apt install git rsync jq
```

The image must be current: the watcher runs `bodnuti check --json` inside it.
After loading a new image (§4), copy its binary to the host, as `bodnuti`:

```
mkdir -p ~/.local/bin
podman create --name bx localhost/bodnuti
podman cp bx:/usr/local/bin/bodnuti ~/.local/bin/bodnuti
podman rm bx
```

The image and the VM are both Debian trixie, so the binary runs on the host.

`~/.config/bodnuti/watch.toml` (designs/PHASE2.md §2). Start with
openembedded-core alone and add the other lists once its reports look
right:

```toml
image = "localhost/bodnuti"   # or ghcr.io/moto-timo/bodnuti:main, see below
state = "~/state"
cache = "~/cache"
settle_minutes = 15
initial_hours = 24
retain_months = 6
publish_to = "bodnuti-web:./"

[[list]]
name = "openembedded-core"
repo = "openembedded-core"

[[list]]
name = "openembedded-devel"
repo = "meta-openembedded"

[[list]]
name = "bitbake-devel"
repo = "bitbake"

[[list]]
name = "yocto-docs"
repo = "yocto-docs"

[[list]]
name = "yocto-meta-virtualization"
repo = "meta-virtualization"

[[list]]
name = "yocto-patches"
route = "subject-tag"

[[list]]
name = "yocto-meta-arm"
repo = "meta-arm"

[[list]]
name = "yocto-meta-ti"
repo = "meta-ti"

[[list]]
name = "yocto-meta-arago"
repo = "meta-arago"

[autobuilder]
builders = ["a-full", "meta-oe"]

[repos]
openembedded-core = { url = "https://git.openembedded.org/openembedded-core", tags = ["AUH"], staging = [{ url = "https://git.openembedded.org/openembedded-core-contrib", branches = { master = "mathieu/master-next", whinlatter = "stable/whinlatter-nut", wrynose = "stable/wrynose-nut", blacksail = "stable/blacksail-nut", scarthgap = "stable/scarthgap-nut", kirkstone = "stable/kirkstone-nut" } }, "{branch}-next"] }
meta-openembedded = { url = "https://git.openembedded.org/meta-openembedded", staging = { url = "https://git.openembedded.org/meta-openembedded-contrib", branches = { master = "yoe/mut", scarthgap = "anujm/scarthgap", wrynose = "anujm/wrynose" } } }
bitbake = { url = "https://git.openembedded.org/bitbake", staging = [{ url = "https://git.openembedded.org/bitbake-contrib", branches = { master = "mathieu/master-next" } }, "{branch}-next"] }
yocto-docs = "https://git.yoctoproject.org/yocto-docs"
meta-virtualization = "https://git.yoctoproject.org/meta-virtualization"
meta-yocto = "https://git.yoctoproject.org/meta-yocto"
layerindex-web = { url = "https://git.yoctoproject.org/layerindex-web", kind = "django-app", staging = "{branch}-next", github = ["yoctoproject/layerindex-web", "moto-timo/layerindex-web"] }
error-report-web = { url = "https://git.yoctoproject.org/error-report-web", kind = "django-app", staging = "{branch}-next", github = ["moto-timo/error-report-web"] }
meta-security = "https://git.yoctoproject.org/meta-security"
pseudo = { url = "https://git.yoctoproject.org/pseudo", kind = "c" }
yocto-autobuilder-helper = { url = "https://git.yoctoproject.org/yocto-autobuilder-helper", kind = "python" }
yocto-autobuilder2 = { url = "https://git.yoctoproject.org/yocto-autobuilder2", kind = "python" }
meta-lts-mixins = "https://git.yoctoproject.org/meta-lts-mixins"
meta-darwin = "https://git.yoctoproject.org/meta-darwin"
meta-rockchip = "https://git.yoctoproject.org/meta-rockchip"
auto-upgrade-helper = { url = "https://git.yoctoproject.org/auto-upgrade-helper", kind = "python", tags = ["AUH"] }
yocto-metrics = { url = "https://git.yoctoproject.org/yocto-metrics", kind = "python" }
yocto-metrics-meta-oe = { url = "https://git.yoctoproject.org/yocto-metrics-meta-oe", kind = "python" }
meta-selinux = "https://git.yoctoproject.org/meta-selinux"
meta-arm = "https://git.yoctoproject.org/meta-arm"
meta-ti = "https://git.yoctoproject.org/meta-ti"
meta-arago = "https://git.yoctoproject.org/meta-arago"
meta-tensorflow = "https://git.yoctoproject.org/meta-tensorflow"
meta-zephyr = "https://git.yoctoproject.org/meta-zephyr"
wic = { url = "https://git.yoctoproject.org/wic", kind = "python" }
```

`image` can name the published image of `main` instead of a local build:
`ghcr.io/moto-timo/bodnuti:main`, rebuilt for amd64 and arm64 on every push
that changes what goes into it, attested and signed (README, "Verifying a
release"). Pull it, and check its signature, before each update:

```sh
podman pull ghcr.io/moto-timo/bodnuti:main
cosign verify ghcr.io/moto-timo/bodnuti:main \
  --certificate-identity https://github.com/moto-timo/bodnuti/.github/workflows/main-image.yml@refs/heads/main \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

The host binary in `~/.local/bin` must come from the same commit, since
the poll and the check share the series' state: `:main-<commit>` names it.

`github` names the GitHub repositories whose CI and Safety runs on
`master-next` test the application's patches under review
(`designs/PHASE2.md` §5.8). Each poll looks at most every 20 minutes,
without a token (GitHub allows 60 requests an hour), fetches each new
run's commit into the clone, and records the run on the series it carried.

CodeQL alerts need a token even for public repositories: a fine-grained
personal access token with only **Code scanning alerts: Read-only** on the
GitHub repositories named, in `~/.config/bodnuti/env` (mode 600) as
`BODNUTI_GITHUB_TOKEN=…`, read by the poll service through
`EnvironmentFile=%h/.config/bodnuti/env`. Without it, alerts are skipped.

`[autobuilder]` names the AutoBuilder's top-level builders whose builds
are traced to series (`designs/PHASE2.md` §5.7): each poll, at most every
30 minutes, reads their last ten finished builds, takes each build's
OE-Core, BitBake and meta-openembedded trees, matches their commits on top
of their branch to checked series, and records the build and its failed
steps on each. Without it, nothing is read. `a-full` builds OE-Core's
staging branches, whose trees poky-ci-archive keeps; `meta-oe` builds
meta-openembedded's (`yoe/mut`, `anujm/<release>`), which nothing archives,
so each poll pins the staging branch tips the clones have fetched under
`refs/bodnuti/seen/` to keep them through rebases and `git gc`.

`[review]` turns on model review (`designs/PHASE3.md`): each check also
gathers each patch's context, inside the same no-network container, and
the poll then sends patches to an OpenAI-compatible endpoint, newest
first, for at most `review_minutes`; a patch queued longer than
`max_age_days` (default 3) is skipped. Only the poll process talks to the
endpoint. Model findings appear in a collapsed "Model review" section of
the report and never count in its result.

```toml
[review]
endpoint = "https://api.friendli.ai/serverless/v1"
api_key_file = "~/.config/bodnuti/review.key"
model = "zai-org/GLM-5.3-Flash"
guides = "/home/bodnuti/sashiko/projects/yoctoproject/prompts"
review_minutes = 30
```

The key file holds the endpoint's token and nothing else; bodnuti refuses
it unless only its owner can read it:

```sh
install -m 600 /dev/null ~/.config/bodnuti/review.key
$EDITOR ~/.config/bodnuti/review.key
```

The worker needs outbound 443 to `api.friendli.ai` (table at the top).
With `upstream_grep` or `upstream_show` in `tools` the check pass may
also read a recipe's upstream source: the poll process, not the container, then fetches the tarball or
git commit the recipe names, from hosts the layer already uses, over
http or https, and keeps it in the clone under `refs/bodnuti/upstream/`.
Patches wait in `state/review/queue/`; results go to
`state/review/<list>/<root>/<patch>.json`. An HTTP 429 leaves the rest
queued for the next run; a patch that waits more than three days is
marked skipped.

`staging` names where the maintainers stage the patches they take before
each branch (`designs/PHASE2.md` §5.6): OE-Core's `master` on
`mathieu/master-next` and its stable branches on `stable/<release>-nut`, in
openembedded-core-contrib, and `master` also on its own `master-next`; meta-openembedded's
`master` on `yoe/mut` (the YOE distro's master under test) and its stable
branches on their maintainer's branch in meta-openembedded-contrib. A
series that does not apply to its branch is checked on that branch's
staging branch, just before the series if the staging branch already
carries it. A staging branch that is missing, or already part of its
branch, stages nothing. A pattern such as `staging = "{branch}-next"`
names staging branches in the repository itself instead. A list tries
each in turn, until the series applies on one: OE-Core and BitBake stage
`master` on `mathieu/master-next` in their contrib repositories, where
Mathieu Dubois-Briand stages, and on their own `master-next`, where
Richard Purdie does.

Staging branches are rebased at any time; each check records the commit
of the target branch the staging branch was forked from, which stays.

The clone fetches the staging branches as remote `staging`, only the
branches named, since the contrib repositories have hundreds:

```sh
git -C ~/cache/openembedded-core remote add -t mathieu/master-next \
    -t stable/whinlatter-nut -t stable/wrynose-nut -t stable/blacksail-nut \
    -t stable/scarthgap-nut -t stable/kirkstone-nut \
    staging https://git.openembedded.org/openembedded-core-contrib
git -C ~/cache/bitbake remote add -t mathieu/master-next \
    staging https://git.openembedded.org/bitbake-contrib
git -C ~/cache/meta-openembedded remote add -t yoe/mut -t anujm/scarthgap \
    -t anujm/wrynose staging https://git.openembedded.org/meta-openembedded-contrib
```

A branch added to `branches` later is added to the remote too, with
`git remote set-branches --add staging <branch>`. `bodnuti-fetch.timer`
fetches every remote (`--all`) and force-updates rebased branches, so the
staging branches are as current as their targets.

Every `repo` needs a `[repos]` entry, or the configuration is rejected, and
a clone under `~/cache/` (§5), or its series fail to check. lore has no meta-yocto inbox: its patches
come to yocto-patches tagged `[meta-yocto]`, which routes them to the
`meta-yocto` repository by subject tag. A yocto-patches series whose tags
name no repository here is recorded as unrouted, which is not an error.

layerindex-web and error-report-web are Django applications, not layers,
and come to yocto-patches tagged by name too. `kind = "django-app"` checks
them with patchtest's mail checks, ruff, djLint and shellcheck instead of
the layer checks (designs/PHASE2.md §5.2). They need an image built after
these checkers were added; an older image rejects `--kind`.

pseudo (`kind = "c"`) and the two autobuilder repositories (`kind =
"python"`) come to yocto-patches the same way. The c kind runs patchtest's
mail checks, shellcheck and cppcheck; the python kind patchtest's mail
checks, ruff, shellcheck and a JSON parse check (designs/PHASE2.md §5.4).
meta-security is a layer.

meta-lts-mixins, meta-darwin, meta-rockchip, meta-selinux, meta-tensorflow
and meta-zephyr are layers too; wic, the image tool split out of OE-Core,
is `kind = "python"`; meta-lts-mixins' branches
carry a topic (`[meta-lts-mixins][scarthgap/go]` checks against
`scarthgap/go`). yocto-metrics and yocto-metrics-meta-oe hold JSON data,
which `kind = "python"` checks for valid JSON. `[AUH]` names two
repositories through `tags`: auto-upgrade-helper and openembedded-core.
A patch to the tool and an upgrade patch from its bot both carry it; the
paths each changes decide which repository it is checked in
(designs/PHASE2.md §3.1.1).

A repository listed here without its clone is reported in the journal as
`clone missing: git clone <url> <path>`; its series wait until the clone
exists.

With a django-app repository configured, each poll also keeps trivy's
vulnerability database in `~/cache/trivy/` current, downloading it again
once it is a day old (about 1.6 GB, some 20 seconds, over the outbound 443
rule). Checks of the applications mount it read-only to scan the
requirements pins a series changes.

Run it once by hand:

```
~/.local/bin/bodnuti poll --dry-run openembedded-core   # lore is reachable
~/.local/bin/bodnuti poll
~/.local/bin/bodnuti publish --local                    # look at ~/state/site/
~/.local/bin/bodnuti publish
```

Then run both from a timer. `~/.config/systemd/user/bodnuti-poll.service`:

```
[Unit]
Description=Poll lore, check new series, publish reports

[Service]
Type=oneshot
# "-": a failed list must not stop publishing the others.
EnvironmentFile=-%h/.config/bodnuti/env
ExecStart=-%h/.local/bin/bodnuti poll
ExecStart=%h/.local/bin/bodnuti publish
```

`~/.config/systemd/user/bodnuti-poll.timer`:

```
[Unit]
Description=Poll lore every 5 minutes after the previous run ends

[Timer]
OnBootSec=2min
OnUnitInactiveSec=5min

[Install]
WantedBy=timers.target
```

```
systemctl --user daemon-reload
systemctl --user enable --now bodnuti-poll.timer
journalctl --user -u bodnuti-poll -f
```

`OnUnitInactiveSec` counts from the end of the previous run, so a long run
of checks never overlaps the next.

To check series from before the watcher started, run one poll by hand with
the timer stopped, for example over the last week:

```
systemctl --user stop bodnuti-poll.timer
~/.local/bin/bodnuti poll --backfill-hours 168
~/.local/bin/bodnuti publish
systemctl --user start bodnuti-poll.timer
```

Series already known are not checked again. A week of all six lists is
about 200 series and takes an hour or more, one check at a time.

To see why series were not checked, for example on yocto-patches:

```
jq -r '.series[] | select(.status=="unrouted" or .status=="failed")
       | "\(.status)  \(.subject)  ->  \(.reason)"' \
   ~/state/lists/yocto-patches.json
``` Keep `bodnuti-fetch.timer` (§7) enabled:
matching applied patches reads `origin/<branch>` in the clones.

## Not yet verified

- The image on x86. On arm64 the two benchmark checks above pass on a
  Hetzner worker in rootless Podman, read-only and with `--network none`.
