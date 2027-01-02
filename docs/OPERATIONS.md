# Operations manual

Running a Saltcorn Feldspar installation: getting a binary onto a host, keeping it
current, telling it which database to use, reloading it without a restart, and
letting a coding agent administer it.

This is the operator's document. [`README.md`](../README.md) is the reference for
every flag and every setting and stays authoritative where the two overlap; this
one is the order things are done in.

Contents:

1. [Getting the executable](#1-getting-the-executable)
2. [Installing](#2-installing)
3. [Updating](#3-updating)
4. [The configuration file](#4-the-configuration-file)
5. [Environment variables](#5-environment-variables)
6. [Reloading without a restart](#6-reloading-without-a-restart)
7. [Claude Code over the MCP server](#7-claude-code-over-the-mcp-server)
8. [Day-to-day operations](#8-day-to-day-operations)
9. [Bayesian models with Stan](#9-bayesian-models-with-stan)
10. [Geometry with PostGIS](#10-geometry-with-postgis)
11. [Vectors with pgvector](#11-vectors-with-pgvector)
12. [The Docker image](#12-the-docker-image)
13. [Making a release](#13-making-a-release)
14. [Source control: moving structure between instances](#14-source-control-moving-structure-between-instances)
15. [Security monitoring](#15-security-monitoring)

---

## 1. Getting the executable

There is one program, `feldspar`, and three ways to get it:

| | **The curl installer** | **The tarball, by hand** | **Compiled from source** |
|---|---|---|---|
| How | `curl … \| sh` (§2.1) | download, check, unpack, `sudo ./install.sh` (§2.2) | `cargo build --release -p sc-cli` in a checkout (§2.3) |
| What you get | the release tarball, installed at `/opt/feldspar` and linked as `/usr/local/bin/feldspar` | the same | a binary for this machine, which keeps reading its UI bundles from the checkout |
| Runs on | every distribution in §1.1, Alpine included | the same | the machine that compiled it |
| Toolchain on the host | none | none | Rust, a C toolchain, `libclang`, Node, a few GB of RAM |
| Python triggers and modules | yes, with its own CPython: nothing Python-related on the host | the same | only when built with `--features python`, against the host's `libpython` |
| Upgraded by | the same command again | the newer tarball's `install.sh` | `git pull` and the build again |

The first two are the same release; the curl installer is the second done for you.
Either way the tarball is dynamically linked, built on Debian 12 (glibc 2.36), and
carries its own CPython 3.13 in `/opt/feldspar/python` and, for musl hosts, its own
glibc (§1.2). V8 and every Rust crate are linked in.

Then, whichever way the binary came, **`feldspar setup`** makes the machine an
instance (§2.4): PostgreSQL or a SQLite file, Node.js, a headless browser, a service
account, `/etc/feldspar/feldspar.toml` and a service — or, for a development
instance, just the configuration file. README §2.1–§2.6 is the same thing done by
hand.

Things worth knowing whichever you choose:

- **The machine-learning built-ins are a default-on cargo feature.** `sc-model`'s
  `smartcore` feature carries `linear_regression`, `logistic_regression`,
  `random_forest`, `kmeans` and `pca`; a build with `--no-default-features` leaves
  only `t_test` and `anova`, which need a distribution function and nothing else. That
  is a supported build, not a broken one — the Analytics UI's model list says on the screen that the
  machine-learning built-ins were compiled out, and a module can still supply
  providers. Like `--features python`, it is decided at build time and no run-time flag
  substitutes for it. The release has it.
- **`/etc/nsswitch.conf` does not apply.** The binary resolves names itself
  (`sc-dns`), reading `/etc/resolv.conf` and `/etc/hosts` and nothing else. mDNS
  (`.local`), `myhostname`'s synthesis of the local hostname, and LDAP/sssd hosts
  are invisible to it. A name it must reach — your database host, your SMTP
  relay, the ACME CA — has to be in DNS or in `/etc/hosts`.
- **A Python trigger on a server without Python** (a source build without the
  feature) fails at fire time with a message saying so, rather than at configuration
  time, so a trigger's configuration keeps its meaning across deployments.

The release carries the admin SPA, the file-store IDE, **Saltcorn UI's view
runtime** (`ui/saltcorn-ui/dist`: Saltcorn 1's view code, bundled, and the browser
assets its HTML loads), **its layout builder** (`ui/builder/dist`: Saltcorn 1's
drag-and-drop builder, CKEditor 4 and Monaco) and the Analytics UI — five bundles,
built together or not at all (§5.3). A Saltcorn UI application needs nothing on the
host beyond that directory: no build, no npm, no `node`. The server needs `npm` on
the host *at run time* if applications will be built or modules installed there: it
shells out to npm for those, from the admin UI's **Build** button as much as from
`feldspar build-app`. It never runs `node` — a module runs on a JavaScript worker
inside the `feldspar` process, on the V8 the server already links.

That npm has to be **9.3.0 or newer** to install a module. Debian 12, Debian 13
and Ubuntu 24.04 all package npm 9.2.0, which cannot: the modules directory
depends on the v1 API stub packages at a `file:` path and overrides the same
names, and npm before 9.3.0 (arborist 6.1.6) hands the path to semver, so every
install fails with `Invalid comparator: file:/…/v1-api-stub/saltcorn-data`
whatever is being installed. The server checks before it runs npm and says so;
`feldspar setup` installs Node from NodeSource on Debian and Ubuntu for this
reason, and `sudo npm install -g npm@latest` fixes a host that already has the old
one.

### 1.1 Where it runs

On **x86_64**:

| Family | Distributions | The release | `feldspar setup --server` |
|---|---|---|---|
| Debian | Debian 12 and 13, Ubuntu 24.04 and later, and what derives from them (Mint, MX Linux, …) | yes | apt, systemd |
| Fedora / RHEL | recent Fedora, RHEL 10 and its rebuilds (AlmaLinux, Rocky) | yes | dnf, systemd |
| SUSE | openSUSE Leap 16, Tumbleweed | yes | zypper, systemd |
| Arch | Arch, CachyOS, Manjaro, EndeavourOS | yes | pacman, systemd |
| Alpine | Alpine 3 | yes, on its bundled glibc | apk, OpenRC |

A derivative is recognised by the `ID_LIKE` of its `/etc/os-release`, not by
name — by the curl installer and by `feldspar setup` alike.

Other platforms, and what the curl installer tells each one:

| Platform | Release | What to do |
|---|---|---|
| Linux, x86_64 | yes: `feldspar-linux-x86_64.tar.gz` | the table above |
| Windows | the Linux release, under WSL2 | `wsl --install -d Debian`, then the same `curl … \| sh` inside it |
| Linux, aarch64 (Graviton, Ampere, Raspberry Pi 4/5 on a 64-bit OS) | not yet published | compile from source on it (§2.3) |
| macOS, Apple silicon | not yet published | compile from source (README §4.2) |
| macOS, Intel | no | compile from source (README §4.2) |
| 32-bit ARM (armv6, armv7) | no: V8 has no prebuilt build for it, and its memory limits are tight for V8, CPython and Chromium | install the 64-bit OS |
| FreeBSD, OpenBSD, NetBSD | no: V8 has no prebuilt build for them | a Linux VM (bhyve, vmm) |

The installer checks this first, before it needs root or reads
`/etc/os-release`, and exits with that advice. It never falls back to a build
from source: where V8 has no prebuilt build a source build fails too, and where
it has one there is a binary. `--force` gets past an unrecognised Linux
distribution, not past a platform with no release, since there is nothing to
download. aarch64 Linux and macOS releases are planned (TODO-portable-release
R5).

How far each family has been tried: every `--docker` build installs the
tarball with the curl installer in a container image of each (Debian 12 and 13,
Ubuntu 24.04 and the latest, Fedora, AlmaLinux 10, Arch, Leap 16, Tumbleweed,
Alpine 3) and runs `feldspar python check` there, HTTPS request included; on
Debian 13 and Alpine it also makes a venv, pip-installs a manylinux wheel, and
upgrades a running install. All ten pass, and none needs `SSL_CERT_FILE`. The host
setup was run for real on Debian 13 and on Fedora 44 by `setup-host.sh`, the script
`feldspar setup` replaced, which installed the same packages. `feldspar setup`'s
plans for Fedora, RHEL, openSUSE and Arch are checked by its tests, and its Alpine
service has not yet been run end to end (TODO D1.4). Report what fails.

**SELinux.** On Fedora 44 with SELinux enforcing (the `targeted` policy), the
service works, Python triggers included (TODO-portable-release R2.5): no AVC
denials, no policy changes needed. The installed tree is labelled `usr_t`, and
systemd starts the service in `unconfined_service_t`, which allows the writable and
executable memory V8 and CPython need. RHEL 10 and its rebuilds ship the same
policy.

### 1.2 Which libc an install uses

The release carries two copies of each of its two executables:

```
/opt/feldspar/bin/feldspar              loader: the host's /lib64/ld-linux-x86-64.so.2
/opt/feldspar/bin/feldspar.glibc        the same program, loader in /opt/feldspar/glibc
/opt/feldspar/python/bin/python3        likewise, for the interpreter pip and venv run
/opt/feldspar/python/bin/python3.glibc
/opt/feldspar/glibc/                    Debian 12's ld.so, libc, libm, libgcc_s and
                                        glibc's own NSS modules
```

The tarball's `install.sh` picks one when it installs:

- **On a glibc host whose glibc is 2.36 or newer** (every family above but Alpine),
  the normal executables stay. The server runs on the **host's** glibc, which the
  distribution keeps patched: unattended upgrades still reach it. The only thing
  it brings of its own is CPython.
- **On a musl host (Alpine), or a glibc older than 2.36**, it moves
  `feldspar.glibc` over `feldspar` and `python3.glibc` over `python3`, so every
  path that names them (the unit's `ExecStart`, `--python-bin`) stays the same.
  The `.glibc` copies find their libraries through a `DT_RPATH` into
  `/opt/feldspar/glibc`, NSS modules included, so nothing of the host's is loaded
  by mistake. musl is detected from the loader (`/lib/ld-musl-*`) before the
  normal binary is tried, because on Alpine with `gcompat` installed the normal
  binary might start and then run on the shim.

`/opt/feldspar/LIBC` records the choice and why, and `feldspar python check`
prints the `libc.so.6` the process actually mapped. The `.glibc` copies and
`glibc/` stay on a glibc host too (about 5 MB), so the installed tree is the
tarball, and running its `install.sh` again after moving the disk to another
host can still choose either.

The bundled glibc is used only where it has to be: a process running it on a
glibc distribution would miss that distribution's glibc security fixes, and would
load host libraries (`ctypes`, NSS modules from `/etc/nsswitch.conf`) built
against a newer glibc than itself.

### 1.3 The bundled CPython

`/opt/feldspar/python` is [python-build-standalone](https://github.com/astral-sh/python-build-standalone)'s
CPython **3.13**, unpacked from its `install_only_stripped` tarball. The binary
links its `libpython3.13.so.1.0` through `$ORIGIN/../python/lib`, starts the
interpreter with that directory as its home (no `PYTHONHOME` in the environment,
which every child would inherit), and `--python-bin` defaults to
`/opt/feldspar/python/bin/python3`, so pip and the embedded interpreter are
always the same version. The host needs no `python3`, `libpython` or
`python3-venv`.

`feldspar python check` starts the interpreter without a database, imports `ssl`,
`sqlite3`, `ctypes` and `zoneinfo`, makes a verified HTTPS request (`--url` for
another one, `--offline` for none) and prints the interpreter's version and home
and the mapped libc. `feldspar setup --server` runs it as the service account;
where the HTTPS request fails with CPython's compiled-in certificate path and
passes with the distribution's bundle, it sets `SSL_CERT_FILE` for the service
(§2.4).

CPython security fixes reach a host with feldspar releases, not with distribution
updates. How the version is pinned and bumped is §13.2.

A host installed from the Debian 13 only release that came before (its
`/opt/feldspar/VARIANT` says `debian13-python`) keeps its Python environment and
modules across the upgrade: the environment was made by Debian's `python3.13`, the
same minor version as the bundled one, so at the next module install the server
repoints it at the bundled interpreter (`python3 -m venv --upgrade`, keeping
`site-packages`). After that, Debian's `python3`, `python3-venv` and
`libpython3.13` are no longer used by feldspar.

---

## 2. Installing

Every way ends at the same place: a `feldspar` binary, a PostgreSQL role and
database (or a SQLite file), `/etc/feldspar/feldspar.toml`, a `feldspar` service
account and a service. Getting the binary is §2.1–§2.3; `feldspar setup` (§2.4) does
the rest.

The examples below use a `sudo`-capable login and `example.com` as the domain
applications will be served under.

### 2.1 The curl installer

```bash
curl -fsSL https://feldspar-latest-static.saltcorn.com/install.sh | sh
sudo feldspar setup --server --domain example.com   # PostgreSQL, Node, a browser, the service
```

`curl -fsSL` fetches the script quietly (`-sS`: no progress bar, but errors), fails
on an HTTP error instead of piping an error page into `sh` (`-f`), and follows
redirects (`-L`). `| sh` runs it. It needs no options; to pass one, `sh -s --`
tells `sh` to read the script from its standard input and hand it the words after
`--` as arguments:

```bash
curl -fsSL https://feldspar-latest-static.saltcorn.com/install.sh | sh -s -- --dry-run
```

Piping a script off the internet into a shell deserves that one look first:
`--dry-run` prints every command without running any, and the libc it expects to
use (§1.2). `--help` lists the rest.

`--version X.Y.Z` installs that release instead of the latest (`versions.txt` beside the
installer lists them), for pinning a host or going back to a known release. A version
older than the one installed is refused unless `--allow-downgrade` is given too: the newer
release may already have migrated the database, so take a dump first (§3).

```bash
curl -fsSL https://feldspar-latest-static.saltcorn.com/install.sh | sh -s -- --version 0.1.1
```

The installer (`scripts/install.sh`) installs what it needs to download and unpack
(ca-certificates, curl or wget, tar, gzip, find, awk) with the distribution's package
manager, downloads the tarball for this platform and its checksum, checks it, and
runs the tarball's own `install.sh` (§2.2), which puts the tree at `/opt/feldspar`
and links `feldspar` onto `PATH`. It asks for `sudo` when it is not run as root.

### 2.2 The tarball, by hand

The same, without the installer, and with nothing piped into a shell:

```bash
curl -fLO https://feldspar-latest-static.saltcorn.com/feldspar-linux-x86_64.tar.gz
curl -fLO https://feldspar-latest-static.saltcorn.com/feldspar-linux-x86_64.tar.gz.sha256
sha256sum -c feldspar-linux-x86_64.tar.gz.sha256
tar -xzf feldspar-linux-x86_64.tar.gz
sudo feldspar-*/install.sh                          # the tree at /opt/feldspar, feldspar on PATH
```

Then either `sudo feldspar setup --server --domain example.com` (§2.4), or install
the dependencies and write the configuration and unit yourself: README §2.1–§2.6
is each step by hand, with the reason for it.

Those URLs **carry no version**. The objects behind them are always the latest
release, which is also what makes them the upgrade path (§3.2); there is no
version to look up. Each release also stays downloadable by its version, as
`feldspar-<version>-linux-x86_64.tar.gz` (and its `.sha256`), and
`https://feldspar-latest-static.saltcorn.com/versions.txt` lists the versions; the curl
installer takes one with `--version` (§2.1). The published `.sha256` names the file you downloaded rather
than the versioned file it was computed over, so `sha256sum -c` works on it as it
is.

`install.sh` puts the tree at `/opt/feldspar` (§3.2 says how: it never writes over
an installed tree), chooses the libc (§1.2), and links
`/usr/local/bin/feldspar` to `/opt/feldspar/bin/feldspar`. What lands where:

```
/opt/feldspar/bin/feldspar        the binary (linked as /usr/local/bin/feldspar)
/opt/feldspar/bin/feldspar.glibc  the same, set to run on glibc/ (§1.2)
/opt/feldspar/python/             CPython 3.13: what the binary embeds and pip runs
/opt/feldspar/glibc/              Debian 12's glibc, used only by the .glibc copies
/opt/feldspar/ui/*/dist           the admin SPA, the IDE, Saltcorn UI, its builder and the Analytics UI
/opt/feldspar/plugins/            the modules it ships with, one click to install
/opt/feldspar/install.sh          installs the tree by swapping it in
/opt/feldspar/VARIANT, LIBC, MANIFEST   which release, which libc, what was installed
/opt/feldspar/RELEASE.json        the release as data (below)
```

**What a release is, as data.** `RELEASE.json` says, as JSON, which version this is,
its commit, the database migrations it brings (`migrations`; `migrates_from` says,
for each earlier release, whether upgrading from it migrates), the oldest release it
upgrades from in one step, and whether it is a security release. `feldspar version
--json` prints the same from the binary. docs/RELEASING.md §2 lists the fields;
they are stable, for tools to read.

**Checking a download.** Each release has a signed manifest,
`feldspar-<version>-linux-<arch>.release.json` with its `.sig`, which holds the
tarball's SHA-256, and a signed `releases.txt` lists every release and every
withdrawn one. The curl installer checks both once release keys are embedded in it
(docs/RELEASING.md §4), and `scripts/release-key.sh verify FILE` checks one by hand.
A CycloneDX SBOM, `feldspar-<version>-linux-<arch>.cdx.json`, lists what the
release is built from.

**Another prefix.** The binary finds its bundles beside its own `bin/`, so a tree
can be installed beside the running one, as a staged upgrade wants:

```bash
sudo feldspar-*/install.sh --prefix /opt/feldspar-0.3.0
```

That leaves `/opt/feldspar`, its running units and the `feldspar` on `PATH` alone
(`--restart` and `--link` say otherwise). The exception is a host that needs the
bundled glibc (§1.2). Its loader is named by absolute path under `/opt/feldspar`,
so such a host installs there. Releases before 0.2.9 had their bundle paths
compiled in, and served a blank page from any other prefix.

The interpreter is not started until the first Python body or module needs it, and
`--python off` keeps it off. Settings → Development shows which state the server
is in (README §3).

### 2.3 Compiled from source

The host does the building, and the binary is for that host: it is linked against
its glibc and reads its UI bundles from the checkout it was built in. It wants a C
toolchain, `libclang`, Node and a few GB of RAM; README §3 and §4 have the packages
and the build:

```bash
git clone https://github.com/saltcorn/feldspar /opt/feldspar-src
cd /opt/feldspar-src
cargo build --release -p sc-cli --features python    # leave out the feature for no Python
sudo install -m 0755 target/release/feldspar /usr/local/bin/feldspar
sudo feldspar setup --server --domain example.com
```

Two things follow from the binary reading the checkout:

- **The checkout has to stay where it was built**: the release build runs
  `npm ci && npm run build` in each `ui/*` and records their absolute paths in the
  binary (README §6).
- **For a service, it has to be outside `/home`.** The unit runs with
  `ProtectHome=true`, so a checkout in a home directory is invisible to the
  server, which then serves a blank page; `feldspar setup` refuses to point a
  service at a binary in a home directory for the same reason. A checkout in your
  home is fine for a development instance (`feldspar setup --dev`, and `feldspar
  serve` by hand).

`--features python` links the host's `libpython` (`python3-dev` on Debian), so that
library has to stay installed; it is a build-time decision and the only one (README
§3). Without it, the `run_python_code` action fails at fire time saying so.

### 2.4 What `feldspar setup` does

`sudo feldspar setup --server` settles every choice without asking: a production
instance, PostgreSQL on this machine. `feldspar setup --dev` is a development one:
a SQLite file and `~/.config/feldspar/feldspar.toml`, and you start `feldspar serve`
yourself. Plain `feldspar setup` asks — which kind, and which database (SQLite,
PostgreSQL here, or PostgreSQL elsewhere). `--dry-run` prints every command and
every file without doing anything, and `--help` lists the options: a remote
database (`--database-url`, or `--db-host` and the rest), the listen address, the
service account, `--no-node`, `--no-browser`, `--no-start`. It is safe to run
again: what exists is left alone, and a configuration file or service file that
says something else is refused unless `--force`.

For a production instance it does, in order:

1. Node.js with an npm of 9.3 or newer, unless one is here: from NodeSource on
   Debian and Ubuntu (pinned, so a distribution `nodejs` cannot replace it), from
   the distribution elsewhere.
2. A headless browser for the coding agent (§2.5), unless one is here.
3. PostgreSQL, unless one is already listening on `/var/run/postgresql`, with the
   first-run step the family needs: `postgresql-setup --initdb` on Fedora and RHEL,
   `initdb` with peer authentication on Arch, `rc-service postgresql setup` on
   Alpine. Each is skipped where the data directory exists.
4. The `feldspar` system account, whose home is `/var/lib/feldspar`.
5. The role and the database it owns, created over the socket as `postgres`.
6. `/etc/feldspar/feldspar.toml`.
7. The browser started once as the service account, and `feldspar python check`
   run as it (§1.3).
8. The service: a systemd unit, or an OpenRC script on Alpine. Enabled and
   (re)started unless `--no-start`.

Worth reading once, because these are the files you will edit later.

`/etc/feldspar/feldspar.toml`, owned `root:feldspar`, mode `0640` — the service
reads it and never writes it, so root keeps ownership and a compromised server
cannot rewrite what the next start connects to:

```toml
default_environment = "production"

[environments.production]
host = "/var/run/postgresql"   # a leading `/` is a Unix socket directory
user = "feldspar"
database = "feldspar"
base_domain = "example.com"
bind = "0.0.0.0:80"
```

The local database uses **peer authentication over the Unix socket** — the role
has the name of the system account, so the service connects as itself and no
database password is written to disk anywhere. `--database-url` instead points at
an existing PostgreSQL elsewhere, and then nothing is installed or created here.

`/etc/systemd/system/feldspar.service` is README §2.6's unit, line for line, with
the binary that ran setup in `ExecStart` (`--binary` for another). The lines worth
knowing:

```ini
[Service]
Type=notify
WatchdogSec=30s
User=feldspar
ExecStart=/opt/feldspar/bin/feldspar serve --environment production
Environment=FELDSPAR_CONFIG=/etc/feldspar/feldspar.toml
Environment=HOME=/var/lib/feldspar
Environment=SC_DATA_DIR=/var/lib/feldspar
StateDirectory=feldspar
WorkingDirectory=/var/lib/feldspar
AmbientCapabilities=CAP_NET_BIND_SERVICE
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/feldspar
```

- **`Type=notify`**, so `systemctl start` returns when the port is accepting
  rather than when the process exists. A unit ordered `After=feldspar.service`
  then does not race the listener, and a boot that dies while connecting to the
  database does not look like a successful start. The process also sends
  `EXTEND_TIMEOUT_USEC` while a boot step that can legitimately take minutes runs
  — building an application runs `npm install` — so `TimeoutStartSec` does not
  have to be sized for the worst case.
- **`--environment production` is named outright**, even though it is the file's
  default, so an ambient `DATABASE_URL` cannot redirect the service (§4.3).
- **`AmbientCapabilities=CAP_NET_BIND_SERVICE`** binds 80 and 443 without root.
- **`SC_DATA_DIR=/var/lib/feldspar`** is the one writable path under
  `ProtectSystem=strict`, and naming it outright is what lets the admin UI
  *suggest* a directory for a new file store. Without it the server would derive
  one from `HOME` — writable, but a place no operator would think to look.

Where the bundled Python needs `SSL_CERT_FILE` to make a verified HTTPS request
(§1.3), setup writes it to `/etc/systemd/system/feldspar.service.d/ssl-cert-file.conf`
rather than into the unit, so the unit stays README §2.6's. Under OpenRC it goes in
`/etc/conf.d/feldspar`. None of the distributions the release is tested on has
needed it.

### 2.5 The headless browser

The in-server coding agent looks at the application it has just built with its
`view_app` tool: a headless Chromium that the **server starts itself, as the
service account**, and drives over the DevTools protocol (TODO §7b). So setup
installs one that works there:

| Distribution | What is installed |
|---|---|
| Debian 12, 13 | apt's `chromium` |
| Ubuntu 24.04+ (amd64) | `google-chrome-stable`, from Google's apt repository |
| Ubuntu on another architecture | nothing: the step says so, and `view_app` is unavailable |
| Fedora, openSUSE, Arch, Alpine | the distribution's `chromium` |
| RHEL, AlmaLinux, Rocky | `chromium` from EPEL (`epel-release` first) |

**Not Ubuntu's `chromium-browser`.** That apt package is a transitional one: its
`/usr/bin/chromium-browser` is a shell script that execs the Chromium *snap*, and
a snap does not start under a systemd service user with `ProtectHome` and
`PrivateTmp`. The server skips a snap shim when it searches `PATH` for the same
reason, so having one installed does no harm, but it does not count.

A browser already on `PATH` that is not a snap shim is kept. Setup then starts it
once as the service account, the way the server will:

```sh
su -s /bin/sh feldspar -c 'chromium --headless --disable-gpu --user-data-dir=… --dump-dom about:blank'
```

and reports the browser's own error if that fails. If it only works with
`--no-sandbox` (a kernel that refuses unprivileged user namespaces), setup says so,
and `browser_sandbox = false` in the environment (§4.2) lets the server do the
same. `--no-browser` skips the whole step.

The server finds the browser by the `browser` key in the configuration file, or
on `PATH` as `chromium`, `chromium-browser` or `google-chrome`, and says at
startup which one it found — or that `view_app` is unavailable and why:

```
feldspar: view_app will use the browser at /usr/bin/google-chrome
feldspar: view_app is unavailable: no browser found (…); install Chromium or set `browser` in feldspar.toml
```

The same browser prints PDFs (`pdf.render`, `docs/tutorial-pdf.md`), at most
`pdf_renders` at once (default 2, §4.2), and a server with no browser refuses a render
with a message that says to install one. A PDF embeds whatever fonts the browser
found, so setup also installs fonts beside the browser, whether or not the browser
was already there. These are Liberation, which has the same metrics as Arial, Times
New Roman and Courier New, so a page written for those keeps its line breaks. They
are also Noto with its CJK faces, so a name in any script prints as letters, not
boxes:

| Distribution | Fonts installed |
|---|---|
| Debian, Ubuntu | `fonts-liberation fonts-noto-core fonts-noto-cjk` |
| Fedora | `liberation-fonts google-noto-sans-fonts google-noto-serif-fonts google-noto-sans-cjk-fonts` |
| RHEL, AlmaLinux, Rocky | the same, with `google-noto-sans-cjk-ttc-fonts` for CJK |
| openSUSE | `liberation-fonts noto-sans-fonts noto-serif-fonts noto-sans-cjk-fonts` |
| Arch | `ttf-liberation noto-fonts noto-fonts-cjk` |
| Alpine | `font-liberation font-noto font-noto-cjk` |

The install is skipped when fontconfig already finds Liberation Serif and a Chinese
face (`fc-list 'Liberation Serif'`, `fc-list :lang=zh`). Noto is large, about 135 MB
installed on Debian, most of it CJK. A server that will never print in those scripts
can remove `fonts-noto-cjk` afterwards; setup does not put it back while another
Chinese face is installed. Only the server reads fonts: a PDF looks the same wherever
it is opened.

**Uploaded PDFs are read in a child process.** `pdf.build`, `pdf.inspect`, `pdf.text` and
`pdf.thumbnail` read files that strangers sent, so they run `feldspar pdf-worker`, a hidden subcommand of the server's own
binary, once per call. It needs nothing installed and no browser. The child gets a cleared
environment, no database settings or secrets, a private temporary directory holding only its
inputs, at most 1 GB of address space (`RLIMIT_AS`) and the code body's remaining time. A file
that exhausts the memory, runs past the time or crashes the parser is an error naming the file,
and the server carries on. Two consequences for an operator:

- The service's own memory limit (systemd's `MemoryMax`, a container's limit) must leave room
  for a worker per concurrent build beside the server, up to 1 GB each, though a typical merge
  uses well under 100 MB.
- The temporary directory is under `$TMPDIR` (systemd's `PrivateTmp` is fine), and holds a
  build's files until it ends. A large pack needs about twice its size free there.

### 2.6 What setup does not do

Four things, and three of them happen in a browser (README §2.7):

1. **DNS.** Point `example.com` at the host, and a wildcard `*.example.com`
   beside it — each application is a subdomain of the base domain.
2. **The first admin user.** Open `http://example.com` and the SPA offers a
   create-first-user screen. **That screen is open to whoever reaches it first**,
   so do it before the host is reachable from the internet, or do it over an ssh
   tunnel. Or set a **first-user token** before the server first starts. Then
   only someone who has the token can create the first user:

   ```
   token=$(openssl rand -hex 24)
   feldspar set-cfg first_user_token "$token"   # needs only the database; run it before `serve`
   echo "https://example.com/?first_user_token=$token"
   ```

   The screen reads the token from the link and sends it with the form. Without
   the token, the screen shows no form, and `POST /api/first-user` returns `403`.
   A script that creates the user itself sends the token as `"token"` in the
   JSON body. The token only matters while there are no users. It is a secret:
   `get-cfg` hides it in the full listing and prints it only when you name the
   key. Backups leave it out. **Clear all** keeps it, so an emptied
   installation still needs the same token. `feldspar set-cfg --unset
   first_user_token` removes it.

   The token can also come from the environment variable
   `FELDSPAR_FIRST_USER_TOKEN` of the `serve` process. This is the better
   place for it: it is never in the database, so it survives Clear all and is
   never in a backup. When both are set and differ, either one is accepted.
3. **TLS**, in the admin UI under **Settings → SSL / TLS certificates** — not a
   command-line flag. Choose `letsencrypt`, give a contact address, and restart.
   Validation is TLS-ALPN-01, so port 443 must be reachable from the internet,
   and the certificate covers the base domain plus every mounted application's
   subdomain — **adding an application adds a name at the next restart**. Try the
   staging directory (`https://acme-staging-v02.api.letsencrypt.org/directory`)
   while you iterate: its certificates are untrusted, its rate limits are not.
4. **The firewall.** Only 80 and 443 need to be open. Postgres stays on its
   socket, and nothing else listens.

---

## 3. Updating

### 3.1 The database migrates itself, so back it up first

A release that needs the database in a different shape brings it there on its
first start, before it serves anything: missing tables and columns are added, and
anything else — a rename, a type change, rewriting stored data — is a **migration**
that runs once and is recorded in `_fd_migrations` (TECHNICAL_DESIGN §5.3). Every
command that opens the database migrates it, `serve` included. Each migration runs
in its own transaction, so one that fails is rolled back and stops the start with
its id and the database's message; the next start resumes from it.

What a migration cannot be is undone by going back to the old release. An older
binary refuses a database that a newer one has migrated (it finds an id it does not
know) rather than running old code against it. So the rollback of §3.2 is only
complete with the database as it was before the upgrade. Take a dump first, and
check that it is not empty:

```bash
sudo -u feldspar pg_dump -h /var/run/postgresql feldspar > ~/feldspar-$(date +%F).sql
ls -l ~/feldspar-$(date +%F).sql
```

(A SQLite instance: stop it and copy the file.) `migrate status` lists what is
applied and what is pending, and changes nothing; run with `--no-restart` (§3.2),
it shows what the new release will run before the service restarts into it:

```bash
sudo -u feldspar feldspar migrate status --environment production
```

### 3.2 An installed release — run the installer again

Whichever of §2.1 and §2.2 installed it, the same command upgrades it. Only the
release tree changes: `feldspar setup` is **not** run again, and the database,
`feldspar.toml` and the unit are left alone.

```bash
curl -fsSL https://feldspar-latest-static.saltcorn.com/install.sh | sh
```

or by hand, with the tarball's own `install.sh`, which is what the curl installer
runs:

```bash
curl -fLO https://feldspar-latest-static.saltcorn.com/feldspar-linux-x86_64.tar.gz
curl -fLO https://feldspar-latest-static.saltcorn.com/feldspar-linux-x86_64.tar.gz.sha256
sha256sum -c feldspar-linux-x86_64.tar.gz.sha256
tar -xzf feldspar-linux-x86_64.tar.gz
sudo feldspar-*/install.sh
```

That `install.sh` never writes over the installed tree
(`scripts/lib/install-tree.sh`):

1. It copies the new tree to `/opt/feldspar.new` and starts the new binary once,
   choosing its libc there: the host's glibc where the normal binary starts on
   it, else the bundled one in `glibc/`, which a musl host (Alpine) always gets.
   `/opt/feldspar/LIBC` records the choice and why.
2. Anything under `/opt/feldspar` that no install put there is copied into the new
   tree, with a warning naming it (`/opt/feldspar/MANIFEST` lists what the install
   put there). Caches and build output (`__pycache__`, `*.pyc`, and `node_modules`,
   `build/` and `*.egg-info` under `plugins/`) are dropped instead.
3. It stops running `feldspar.service` and `feldspar@*.service` units, renames
   `/opt/feldspar` to `/opt/feldspar.old` and the new tree into its place, and
   starts the same units again: the downtime is two renames. `--no-restart` leaves
   them running on the old tree until they are restarted, which the rename makes
   safe. A machine with no systemd, no feldspar unit, or a service deliberately
   left down is left as it was — nothing is started behind your back.
4. It prints the version before and after, and the command that goes back:

   ```bash
   sudo mv /opt/feldspar /opt/feldspar.bad && sudo mv /opt/feldspar.old /opt/feldspar
   sudo systemctl restart feldspar     # or the feldspar@… instances
   ```

   If the new release migrated the database, restore the dump of §3.1 before
   starting the old one.

An interrupted install leaves the old tree whole; the next run removes the
`/opt/feldspar.new` it left.

**A host on an older release** — the static build, which had no Python, or the
Debian 13 only `debian13-python` build (`cat /opt/feldspar/VARIANT` says which) — is
upgraded the same way and gets the one release. A static host gains Python and
needs nothing installed for it; a `debian13-python` host keeps its Python modules
(§1.3).

### 3.3 A source install — recompile

```bash
cd /opt/feldspar-src
git pull
cargo build --release -p sc-cli --features python   # the same features as last time
sudo install -m 0755 target/release/feldspar /usr/local/bin/feldspar
sudo systemctl restart feldspar
```

`install` writes a new file rather than into the running one, so the running
server is undisturbed until the restart. Keep `--features python` on the rebuild
if the previous binary had it: a server that quietly loses Python fails at the
next Python trigger rather than at boot. The build rewrites the UI bundles in the
checkout while the old server is still serving them, so a page loaded between the
build and the restart may need a reload.

### 3.4 What a restart costs

The restart rebuilds and remounts every stored application. One that fails to
build is logged and skipped rather than taking the server with it. To rebuild a
single application on its own — and to see the bundler's own diagnostics when it
fails:

```bash
feldspar build-app blog --environment production
```

That command **mounts nothing**, so it is safe to run against the live
deployment's database: no application is served by that process and it cannot
disturb what the server is serving.

Two things a restart also does, and a reload does not (§6): it **invalidates every
session**, because sessions are held in the server's memory, and it is when the
ACME order is built, so a newly added application gets its certificate name at
the next restart and not before.

**A model fit in flight does not survive it.** Fitting is a spawned job whose only
record is its `_fd_model_instances` row, so a process that stops mid-fit would leave a
row saying `fitting` for ever. Boot therefore **reaps** them: every instance still
`fitting` at startup is marked `failed` with *"the server restarted while this fit was
running"*. Nothing is lost but the compute — the model is untouched, and pressing
**Fit** again starts a new instance. An instance that was already `fitted` is
unaffected, including the **active** one that `predict("…")` in a formula reads, so
predictions resume with the restart.

---

## 4. The configuration file

### 4.1 Where it lives

`--config PATH` names it outright; `FELDSPAR_CONFIG` does the same from the
environment (which is what the systemd unit uses). Without either, it is searched
for, **user directory first**:

| | user | system |
|---|---|---|
| Linux/BSD | `$XDG_CONFIG_HOME/feldspar/feldspar.toml`, else `~/.config/feldspar/feldspar.toml` | `/etc/feldspar/feldspar.toml` |
| macOS | `~/Library/Application Support/feldspar/feldspar.toml` | `/etc/feldspar/feldspar.toml` |
| Windows | `%APPDATA%\feldspar\feldspar.toml` | `%PROGRAMDATA%\feldspar\feldspar.toml` |

The system path matters as much as the user one: a server started by systemd runs
as a service account that may have no home directory at all. `feldspar` with no
arguments prints the paths it would search on this machine.

**No file at all is fine** — that is the environment-variable deployment. But a
file that does not parse, a key that is not recognised, a `--config` path that
does not exist, and an `--environment` the file does not define are all startup
errors rather than things stepped over. A misspelled `databse` that was quietly
ignored would connect to the wrong database, which is worse than not starting.

Keep it to the server: `root:feldspar 0640` for the systemd deployment — the server
reads this file and never writes it, so leaving root the owner means a compromised
server cannot rewrite what the next restart connects to — or `chmod 600` when the file
is yours. It holds passwords, and the server warns on stderr when other users can read
it, counting a group that is not its own as other users.

### 4.2 The format

Two top-level keys, and one table of environments:

```toml
# Which environment to use when the command line selects none.
# Without this key and without --environment, the name used is "production".
default_environment = "production"

[environments.production]
# The database: either a URL, or the individual parts. A url wins over parts.
url = "postgres://feldspar:secret@db.internal:5432/feldspar"
# ...or:
#   host     = "db.internal"          # a leading `/` is a Unix socket directory
#   port     = 5432
#   user     = "feldspar"
#   password = "secret"
#   database = "feldspar"

# The serving half — these mirror `serve` flags exactly.
base_domain    = "example.com"        # apps are served at <subdomain>.example.com
bind           = "0.0.0.0:80"
https_port     = 8443                 # only when TLS is not on the default 443
secure_cookies = true
browser        = "/usr/bin/chromium"  # view_app's browser; unset searches PATH
bus            = "auto"               # how servers on one database hear of each other's changes (§8.7)
# redis_url    = "redis://:secret@10.0.0.5:6379"   # only with bus = "redis" (§8.7); a secret, never logged

# This host's CmdStan and the Stan ceilings (§9) — each mirrors a `serve` flag.
cmdstan            = "/var/lib/feldspar/.cmdstan/cmdstan-2.40.0"
stan_max_processes = 4

[environments.staging]
url = "postgres://feldspar:secret@staging.internal:5432/feldspar"
base_domain = "staging.example.com"

[environments.laptop]
# The other kind of database: a file, with no host, no role and nothing to start.
sqlite = "/home/me/feldspar/app.sqlite"

[environments.test]
database      = "feldspar_test"       # read by `cargo test`, not by the server
test_template = "sc_template"
```

Every key an environment may hold:

| Key | Type | Meaning |
|---|---|---|
| `url` | string | full PostgreSQL connection string. Wins over the individual parts |
| `host` | string | database host; a leading `/` is a Unix socket **directory** |
| `port` | integer | database port |
| `user` | string | role to connect as |
| `password` | string | its password. This is why the file is `0600` |
| `database` | string | database name |
| `sqlite` | string | a SQLite file instead of a Postgres server. Created if absent |
| `base_domain` | string | applications are served at `<subdomain>.<base_domain>` |
| `bind` | string | `address:port` to listen on |
| `secure_cookies` | boolean | set `Secure` on session and CSRF cookies |
| `browser` | string | the headless Chromium the coding agent's `view_app` drives. Unset: `chromium`, `chromium-browser` or `google-chrome` on `PATH`, skipping a snap (§2.5) |
| `browser_sandbox` | boolean | `false` starts that browser with `--no-sandbox`, for a kernel that refuses its sandbox. Default `true` |
| `pdf_renders` | integer | how many PDFs that browser renders at once — `--pdf-renders`. Default 2; more wait their turn (§2.5) |
| `cmdstan` | string | the CmdStan Stan models use — `--cmdstan` (§9.1) |
| `stan_cache_dir` | string | where compiled Stan programs are kept — `--stan-cache-dir` (§9.3) |
| `stan_max_processes` | integer | chain processes at once, across every fit — `--stan-max-processes` (§9.2) |
| `stan_max_data_values` | integer | `--stan-max-data-values` (§9.4) |
| `stan_max_draws_bytes` | integer | `--stan-max-draws-bytes` (§9.4) |
| `stan_max_draws_response` | integer | `--stan-max-draws-response` (§9.4) |
| `stan_summary_max_elements` | integer | `--stan-summary-max-elements` (§9.4) |
| `test_template` | string | the template per-test databases are cloned from. Read by the integration-test harness, **not** by the server |
| `llm_provider` | table | an LLM provider this host supplies, read-only in the admin UI (§4.4) |

`environments` is an ordinary TOML table: define as many as you have databases,
named whatever you like. `--environment NAME` (or `--env NAME`, or `FELDSPAR_ENV`)
picks one.

Three rules that are easy to get wrong:

- **`sqlite` is exclusive with the Postgres parameters.** A section naming both is
  refused rather than quietly preferring one. SQLite is a full backend — composite
  keys, foreign keys, `RETURNING`, transactions, the schema editor — with two
  genuine absences: row-level security (authorization is enforced above the
  database, and the tables list says `rls_available: false`) and `LISTEN`/`NOTIFY`
  (so the message bus does not use the database).
- **The serving keys are here so that a command-line build agrees with the
  server.** `feldspar build-app` run against the same environment writes the
  application's real URL into the documentation it generates, instead of a
  placeholder. An environment with connection parameters and no `base_domain`
  stops `feldspar auth token` with `no base domain`.
- **Unknown keys are errors** (`deny_unknown_fields`), at both levels.
- **A flag beats the file.** The serving and Stan keys are read as if they had been
  typed before the command line's own flags, so `--stan-max-processes 8` on one run
  overrides `stan_max_processes = 4`, and a `0` in the file is refused with the same
  sentence as a `0` on the command line.

### 4.3 Precedence

For each database setting, in order:

```
--db-* / --database-url / --sqlite flag
  → DATABASE_URL / PG* / FELDSPAR_SQLITE environment
    → the selected environment's section in feldspar.toml
      → the default (libpq's, or localhost:5432)
```

**With one deliberate inversion.** Naming an environment — `--environment
staging` or `FELDSPAR_ENV=staging` — is an *instruction*, so for that run the
section is authoritative and the ambient `DATABASE_URL` and `PG*` are ignored
entirely. An operator who asks for staging on a box where `DATABASE_URL` points at
production gets staging. Explicit `--db-*` flags still win over everything.

That inversion is why the systemd unit names `--environment production` even
though it is the file's default.

`feldspar serve` prints which environment it connected with, and from which file,
on every start. If the database is unreachable or misconfigured it exits
immediately with an error naming the target — the password is never printed — and
will not boot in a half-working state.

### 4.4 An LLM provider from the file

An environment can supply an **LLM provider**: an API key and the models it may be used
with. Use this when the operator of the host pays for the model and the admin of the
instance should be able to use it, but not see the key or change it. Managed hosting is
the usual case.

```toml
[environments.production.llm_provider]
name          = "hosted"             # what agents call it
backend       = "anthropic"          # anthropic, openai_responses or openai_chat
api_key       = "sk-ant-…"
# base_url    = "https://gateway.internal/v1"   # when it is not the backend's own endpoint
# description = "Paid for by the hosting provider"
default_model = "claude-sonnet-5"

[[environments.production.llm_provider.models]]
name         = "claude-sonnet-5"
price_input  = 3.0                   # per million tokens, as on the admin form
price_output = 15.0

[[environments.production.llm_provider.models]]
name = "claude-haiku-4-5"
```

| Key | Type | Meaning |
|---|---|---|
| `name` | string | the provider's name, which agents use to refer to it. No provider the admin adds may use the same name |
| `backend` | string | `anthropic`, `openai_responses` or `openai_chat` |
| `api_key` | string | required, except for `openai_chat` against a local host that takes none |
| `base_url` | string | the endpoint. Defaults to the backend's own; required for `openai_chat` |
| `description` | string | shown under the name in the admin UI |
| `default_model` | string | the model used by an agent that names this provider but no model. Can be left out when exactly one model is listed; when any models are listed, it must be one of them |
| `models` | array of tables | the models agents may use. Each has a `name` plus any of the backend's model settings, the same ones the admin form's model dialog shows. With no list, `default_model` is the only model, with built-in settings |

A model's settings, and the values they take:

| Setting | Value |
|---|---|
| `price_input`, `price_cached_input`, `price_cache_write`, `price_output` | number, per million tokens |
| `context_window`, `working_budget` | integer, in tokens |
| `edit_format` | `"str_replace"`, `"apply_patch"` or `"whole_file"` |
| `parallel_tool_calls`, `vision`, `supports_temperature`, `reasoning_replay`, `native_apply_patch` | `"yes"` or `"no"` |
| `parallel_tool_calls_default` | `"on"` or `"off"` |
| `prompt_caching` | one of the choices the model dialog offers for that backend |

Not every backend has every setting. For example, `native_apply_patch` exists only
for `openai_responses`. A setting the backend does not have is refused at startup,
and the message lists the ones it does have.

A setting left out means the built-in default, as a blank does on the form. A missing
price means the price is unknown, not zero. The yes/no and on/off values are strings,
not TOML booleans, because blank is a third value meaning "built-in".

What the admin sees and can do:

- **Agents → LLM providers** lists it with a *configuration file* badge. It opens as
  *View*: the form is disabled, the key shows as `••••••••`, and there is no Save or
  Remove. Its models can be **tested** but not added, edited, deleted or fetched from
  the host.
- **It is the default provider until the admin picks another.** The default is used
  wherever nothing names a provider: a new application's builder agent, the first
  choice in a new agent's form, translation, and `feldspar eval`. The admin can add
  providers of their own and press **Make default** on any of them, including this
  one. Without a pick, the default is this provider, and with no file provider it is
  the first provider by name.
- **Test sends the file's settings exactly as they are.** It ignores any base URL or
  key typed into the form, and it only tests the models the file lists. So the admin
  cannot send the key anywhere else.

What the server does with it:

- **It never writes it to the database.** The provider and its models are held in
  memory and added to every provider lookup. As a result:
  - the key is not in `_fd_llm_providers`, a database dump, or a backup;
  - Clear all does not remove it;
  - a restore cannot overwrite it.

  The file is the only copy, so keep it `0640`/`0600` as §4.1 says.
- **Its ids are derived from its name.** Agents, runs and the admin UI's links keep
  working across restarts. Renaming the provider in the file changes its id, so
  agents that name the old name stop working until they are pointed at the new one.
- **It is checked at startup, like a save in the admin UI.** Each of these stops the
  server with a message naming the problem:
  - an unknown backend;
  - a missing key;
  - a model setting the backend does not have (a typo such as `price_inptu` is listed
    against the valid names);
  - a model listed twice;
  - no clear default model;
  - a provider the admin already added under the same `name`.

  The server does not replace the admin's provider with the file's, because that
  would silently change which key the admin's agents are billed to. Rename one of
  them.
- **Changes need a restart.** The section is read at boot, like the TLS settings.
  `SIGHUP` does not re-read it (§6.2). The startup log has the line
  ``feldspar: LLM provider `hosted` set by the configuration file``.

To stop supplying it, delete the section and restart. Agents that named it then
report the provider as missing until the admin points them at another one.

---

## 5. Environment variables

### 5.1 Read at run time

| Variable | Read by | Meaning |
|---|---|---|
| `DATABASE_URL` | every command | full connection string. Overridden by `--database-url`, ignored when an environment is named (§4.3) |
| `PGHOST` `PGPORT` `PGUSER` `PGPASSWORD` `PGDATABASE` | every command | the individual connection parts, matching libpq's own names |
| `FELDSPAR_SQLITE` | every command | use this SQLite file as the primary database |
| `FELDSPAR_CONFIG` | every command | read this configuration file instead of searching. The file must exist |
| `FELDSPAR_ENV` | every command | which `[environments.NAME]` section to use. As explicit as `--environment` |
| `SC_DATA_DIR` | the server | base directory for data the server owns: git clones for git-backed file stores, suggested local-store directories, the Python virtual environment, installed modules, and `secrets.key`, the key Secret fields are encrypted with (§8.2). Overrides the platform default |
| `HOME` | the server | used to derive the data directory when `SC_DATA_DIR` is unset. On Linux: `$XDG_DATA_HOME/feldspar`, else `~/.local/share/feldspar` |
| `XDG_CONFIG_HOME` | every command | where the user configuration directory is, for the `feldspar.toml` search |
| `XDG_DATA_HOME` | the server | where the user data directory is, when `SC_DATA_DIR` is unset |
| `APPDATA` `PROGRAMDATA` `LOCALAPPDATA` | every command | the Windows equivalents of the two above |
| `PATH` | the server | where `npm`, `python3` and `node` are found (and `typescript-language-server`, when the release's own copy is absent) — and `make` and the C++ compiler a Stan compile runs (§9.1) |
| `CMDSTAN` | the server, `feldspar cmdstan status` | the CmdStan directory, when `--cmdstan` (or `cmdstan` in the file) is not given (§9.1) |
| `CXX` | the server | the C++ compiler CmdStan's makefiles use. Passed through to the compile |
| `STAN_*` | the server | CmdStan's own variables, passed through to its processes. Nothing else of the server's environment is (§9.6) |
| `FELDSPAR_ALLOW_UNSAFE_MODULES` | the server, `feldspar module` | set to `1` to allow **unsafe modules**, ones that can run any program on the server, such as the bundled bash module (§8.2, *Unsafe modules*). Any other value, and leaving it unset, refuses them. There is no flag and no key in the configuration file for it |

A daemon started with a **scrubbed environment** — no `SC_DATA_DIR`, no `HOME`,
no `XDG_DATA_HOME` — is an error rather than a fallback to the current directory,
which would scatter clones wherever the process happened to be started. That is
why the unit sets both `HOME` and `SC_DATA_DIR`.

### 5.2 Set by systemd, read by the server

Not yours to set; listed so that a `Type=notify` unit that misbehaves is
diagnosable. The whole protocol is a `sendto` on an `AF_UNIX` datagram socket —
there is no `libsystemd` dependency and no feature flag.

| Variable | Meaning |
|---|---|
| `NOTIFY_SOCKET` | where `READY=1`, `STATUS=…`, `EXTEND_TIMEOUT_USEC=…` and `STOPPING=1` are sent. Unset off systemd, and then every one of those is a no-op |
| `WATCHDOG_USEC` | the interval `WatchdogSec` configured. The server sends `WATCHDOG=1` at half of it |
| `WATCHDOG_PID` | which process the watchdog is for |

Nothing here ever fails the server: a socket that has gone away or a malformed
`WATCHDOG_USEC` is reported on stderr — where the journal is already reading —
and otherwise ignored.

### 5.3 Read at build time only

These are read by `cargo build`. **Putting them on the run command has no
effect.**

| Variable | Effect |
|---|---|
| `SC_BUILD_ADMIN` | set to `0`, `false`, `False` or `FALSE` to skip building the five front-end bundles, leaving a Rust-only build that needs no JS toolchain. Any other value, and leaving it unset, builds them |
| `SC_BUNDLE_PREFIX` | absolute path the artifact will be *installed* at. The recorded bundle paths become `$SC_BUNDLE_PREFIX/ui/admin/dist`, `.../ui/ide/dist`, `.../ui/saltcorn-ui/dist`, `.../ui/builder/dist`, `.../ui/analytics/dist` and `.../plugins`, so they describe the target machine rather than the build machine. This is what `build-static.sh --prefix` sets |
| `SC_ADMIN_BUNDLE_DIR`, `SC_IDE_BUNDLE_DIR`, `SC_SALTCORN_UI_BUNDLE_DIR`, `SC_BUILDER_BUNDLE_DIR`, `SC_ANALYTICS_BUNDLE_DIR`, `SC_PLUGINS_DIR` | the compile-time paths the five bundles and the bundled-module catalog are recorded at, set by the build script |

**What `SC_BUILD_ADMIN=0` (and `--no-ui`) costs, bundle by bundle.** The admin UI can
be supplied at run time with `--static-dir`. The IDE and Saltcorn UI cannot: their
paths have no flag. For Saltcorn UI that means every application whose framework is
`saltcorn-ui` fails to **mount** — once, at boot or on save, with an error naming the
application, the missing bundle and `SC_BUILD_ADMIN` — and is not served, while every
other application is. The restore of a Saltcorn 1 backup still imports its views and
pages (they are rows), and they render as soon as a binary with the bundle serves the
same database. **The builder** degrades rather than failing: layouts can no longer be
edited, `/builder/…` answers a page saying the server was built without it, and the admin
UI shows each layout as JSON with the same sentence.

If the browser shows *"The Saltcorn admin UI is not built"*, the binary was built
with `SC_BUILD_ADMIN=0`. Either restart with `--static-dir ui/admin/dist` (after
`npm run build` in `ui/admin`), or rebuild with the variable unset. `--static-dir`
overrides the admin bundle at run time; **the IDE's path has no flag.**

### 5.4 Read by the test harness

Only relevant on a development machine (README §11).

| Variable | Meaning |
|---|---|
| `DATABASE_URL` | the maintenance connection per-test databases are created and dropped from. Overrides the `test` environment in `feldspar.toml` |
| `SC_TEST_TEMPLATE` | the template each per-test database is cloned from; it must be **empty**, since every test inherits whatever is in it. Overrides `test_template` in the file. Leave it unset to use Postgres's `template1`; set it on a machine whose `template1` has a stale collation version |
| `SC_TEST_POSTGIS_TEMPLATE` | the database a **PostGIS** test database is cloned from (default `feldspar_postgis_template`, §10.3). A test that needs PostGIS skips with a message when it does not exist |
| `SC_TEST_PGVECTOR_TEMPLATE` | the database a **pgvector** test database is cloned from (default `feldspar_pgvector_template`, §11.4). A test that needs pgvector skips with a message when it does not exist |
| `SC_TSC` | path to a TypeScript compiler for the generated-client type-check tests |
| `SC_TEST_NPM`, `SC_TEST_MQTT_BROKER` | opt in to the tests that need a real npm registry and a real MQTT broker |
| `SC_PRINT_SKILL` | print the generated `SKILL.md` during its test, for reading it |

---

## 6. Reloading without a restart

### 6.1 What `SIGHUP` does

What a mounted application serves is a **snapshot**: the bytes the server read out
of the build's output directory, answered from memory on every later request. So a
developer — or a coding agent — who runs `npm run build` changes the disk and
changes nothing a browser can see.

`SIGHUP` is the cheap third way, between "press Build in the admin UI" and
"restart the service":

```bash
npm run build && pkill -HUP feldspar
```

It **vacates the serving cache** — every mounted app's bundle is re-read from its
output directory — and reloads the definitions around it: the catalog
(re-introspected, overlays and all) and every stored application row, which is
what rebuilds the API providers. A table added, a column added or a custom SQL
query saved by another process is being served by the time the signal returns.
Applications whose row has gone are unmounted.

It **reloads the modules** too, but only when `_fd_modules` changed since they
were loaded — a module installed, upgraded, granted something, configured or
removed by `feldspar module …` in another process (§8.2). A signal after a mere
build reloads no module and restarts no module's background services.

It **runs no bundler and no installer.** That is the point: the caller has just
built, and re-running `npm install && npm run build` would duplicate the work that
prompted the signal. An application that has never been built has nothing to load
and says so.

It is **best-effort on a server that is already serving**. An app whose bundle has
gone missing is reported and **keeps serving its previous version** — the remount
happens only after the new bundle has loaded — and a catalog that will not
re-introspect is reported and is not a reason to stop answering requests. The
server logs what it reloaded, what failed, and how long each half took, which is
usually a few milliseconds.

**Sessions survive a reload.** They live in the server's memory and a restart
invalidates every one of them; `SIGHUP` leaves them alone, which is exactly what
makes a build → reload → screenshot loop worth having (§7.5).

**It is also "resync everything" for the message bus (§8.7).** The same code
path a lost bus message triggers runs after the reload: sessions are dropped
from the cache and re-read, the settings and the application switches re-read,
the trigger set and the workflow wakeups re-read. A signal therefore makes
good anything this server missed from another one, whichever bus it runs.

### 6.2 What it does not reload

These are assembled once at boot and shared into the scheduler and the catalog's
write path, so swapping them is a larger change than a reload. Each already has an
admin API that updates the live set in place, so the restart is rarely what you
want:

- the **agents** (the trigger set *is* re-read, since the message bus needs it
  to be: §8.7),
- the **LLM providers** — and the one in `feldspar.toml` (§4.4) is not re-read at
  all: change it with a restart,
- **file-store connections** — a store's *contents* are read live, but a store
  definition added since boot is not connected here,
- **database connections** — a connected database is re-introspected with the
  catalog, but one defined since boot is not dialled here,
- everything read at boot: TLS settings, the ACME order's list of names, and every
  `serve` flag.

`SIGHUP` is Unix only. On Windows the admin UI's Build button is the whole story.

### 6.3 Sending it

From the machine, when the server runs under its own name:

```bash
pkill -HUP feldspar
```

If `pkill` finds nothing, the server is running under another name or another
user. By PID:

```bash
sudo kill -HUP "$(systemctl show -p MainPID --value feldspar)"
```

Through systemd, to the **main process only** — which matters, because the unit's
cgroup may also hold an `npm install` the server started, and that child should
not get the signal:

```bash
sudo systemctl kill -s HUP --kill-whom=main feldspar     # --kill-who on systemd < 252
```

The cleanest arrangement is to teach the unit about it once, so `systemctl reload`
means the right thing:

```bash
sudo systemctl edit feldspar
```

```ini
[Service]
ExecReload=/bin/kill -HUP $MAINPID
```

```bash
sudo systemctl daemon-reload
sudo systemctl reload feldspar
journalctl -u feldspar -n 20 --no-pager        # what it reloaded, and how long it took
```

`SIGHUP`'s default disposition is to **terminate**, so a build of the server that
predates the reload handler dies on that signal instead of reloading. The handler
is installed synchronously, before the listeners are bound, and says so once at
boot:

```
feldspar: SIGHUP reloads the catalog, the applications and changed modules in place — `pkill -HUP feldspar` after a build, no restart needed
```

If that line is not in the journal, do not send the signal to production — either
this build predates the handler, or registering it failed, which is reported on
the line above as `SIGHUP reloading is unavailable`.

---

## 7. Claude Code over the MCP server

An application built here is **two halves**. One is code in a git repository:
pages, routes, styling, the calls the browser makes. The other is configuration in
the server's database: the tables and their fields, who may read and write them,
the triggers, the workflows, the agents, the applications themselves.

A coding agent working in your repository has the first half through the
filesystem and, by default, no access at all to the second. Asked to *"add a
`priority` field to `tasks` and escalate a task when it goes high"*, it can write
every line of the front end and do neither of the two things that make the feature
work.

The **administration MCP server** is how it reaches the second half: served by the
same process, on one route, behind a bearer token an admin mints and can revoke.
[`tutorial-mcp.md`](tutorial-mcp.md) walks it end to end; this section is the
operational shape of it.

### 7.1 Turning it on

Off by default, and **off means absent**: the route answers `404` and does not so
much as read the token table. Two settings, in **Settings → Development**, both
effective on the next request with **no restart** — the moment you want the server
on is the moment the server is already running.

| Setting | Key | Default |
|---|---|---|
| Administration MCP server | `mcp_enabled` | off |
| MCP from this machine only | `mcp_loopback_only` | **on** |

From the admin UI, or from a terminal that holds the database — `set-cfg` writes
the same stored setting the checkbox does (§8.2), so it needs no running server and
no session, and a running server picks it up on its next request:

```bash
feldspar set-cfg mcp_enabled true          # serve POST /mcp
feldspar get-cfg mcp_enabled               # → true
feldspar set-cfg mcp_loopback_only false   # only if the agent is not on this host
feldspar set-cfg mcp_enabled false         # and off again: the route is a 404
```

Both take `true`/`false` (or `yes`/`no`, `on`/`off`, `1`/`0`); anything else is
refused before it is written. Add the usual database flags (`--environment NAME`,
`--database-url …`) when the shell does not already select the right database.

Leave `mcp_loopback_only` on. The usual arrangement is an agent running beside the
server or reaching it down an ssh tunnel the developer made:

```bash
ssh -N -L 3032:127.0.0.1:3032 you@app1     # the agent then talks to localhost:3032
```

Turn it off only when the agent genuinely is elsewhere, and read the help text
about proxies first — behind a reverse proxy every peer looks local.

### 7.2 Minting a token

The panel below those switches. A label, an expiry in days, an **All grants** switch
and eight grants — all eight ticked on a fresh form, so untick what this agent should
not have:

| Grant | What it allows |
|---|---|
| `allow_create` | create tables, fields, triggers and custom SQL queries |
| `allow_edit` | change existing ones |
| `allow_drop` | drop tables and fields, delete triggers and queries |
| `allow_access_changes` | change role floors, ownership formulae and row-level security |
| `allow_triggers` | work on triggers at all |
| `allow_applications` | work on applications' custom SQL queries |
| `allow_modules` | list and install modules: npm packages and Python distributions (§7.7) |
| `allow_history` | read row history (a row's old values, deleted rows, and who changed what), and, with `allow_edit` (and `allow_drop` for an undo), restore rows and undo changesets |

`allow_access_changes` is the one to think hardest about: it changes what *every*
user of the deployment can reach. `allow_drop` at least announces itself.
`allow_modules` is the other one: an installed package runs its own code with the
server's privileges, and a Python one has no sandbox at all. `allow_history` hands an
agent your rows' data, past and present, which the schema tools never show it.

**All grants** (off on a fresh form) is stored on the token as `allow_all`. A token
with it also holds every grant a later version of Feldspar adds, without being minted
again: the token already acts as the administrator who minted it, so a long-lived
personal token or an agent launcher's token keeps working when a grant appears.
Without it, a grant added after the mint is not held. A box left unticked beside
**All grants** stays denied — "everything except dropping" is the switch on and
`allow_drop` off.

The token is shown **once**, prefixed `fspk_` — which is what makes it
recognisable in a paste and greppable by a secret scanner — with the registration
line built around it. The server keeps only a SHA-256 hash, so a lost token is
revoked and replaced rather than recovered.

**Two sentences to read before minting one.** *This token is an administrator*: it
runs with the full authority of the admin who minted it, bounded only by those seven
boxes, and every call is authorized exactly as that person's own session would be.
*Revoking it is the only way to take it back*: there is no session to expire and
no browser to close.

#### From a terminal

`feldspar mcp-token` does the same three things as the panel, against the same
table, with the same defaults — a token minted here is listed and revoked on the
screen like any other, and the other way round. Like `get-cfg`, it needs the
database and nothing else.

```bash
feldspar mcp-token create --label "claude-code on my laptop" --admin \
    --expires-in-days 90 --no-allow-triggers
```

| Option | Meaning |
|---|---|
| `--label TEXT` | **required.** What the token is called in the list and in every `MCP [label] …` log line |
| `--email EMAIL` | the administrator the token runs as |
| `--admin` | …or the first administrator. One of the two is required |
| `--expires-in-days N` | lapse after N days; leave it out for a token that does not expire |
| `--allow-all` | every grant this binary knows **and every grant a later version adds**, stored on the token as `allow_all` (the panel's **All grants**). Combine with `--no-allow-…` to leave single grants out |
| `--allow-create` / `--no-allow-create` | create tables, fields, triggers and queries (default **on**) |
| `--allow-edit` / `--no-allow-edit` | change existing ones (default **on**) |
| `--allow-drop` / `--no-allow-drop` | drop and delete (default **on**) |
| `--allow-access-changes` / `--no-allow-access-changes` | role floors, ownership, row-level security (default **on**) |
| `--allow-triggers` / `--no-allow-triggers` | the trigger tools at all (default **on**) |
| `--allow-applications` / `--no-allow-applications` | applications' custom SQL (default **on**) |
| `--allow-modules` / `--no-allow-modules` | list and install modules (default **on**) |
| `--url ORIGIN` | the origin the printed `claude mcp add` line points at (default `http://localhost:<bind port>`) |
| `--name NAME` | what the server is called in that line (default `feldspar`) |

plus the usual database flags. A grant left out is **granted** — the same as an
untouched panel, where every box starts ticked; say `--no-allow-…` for each one
the token should not have. A script or launcher that mints tokens for an agent
should pass `--allow-all` (and `--no-allow-…` for what it withholds) rather than
naming grants one by one, so it neither breaks nor silently under-grants when a
release adds one:

```bash
token=$(feldspar mcp-token create --label agent --admin --allow-all --no-allow-drop)
```

 The user must be an administrator; any other user
is refused, since the server would refuse every call the token made.

The **secret is the only thing on stdout**, so it can be captured:

```bash
token=$(feldspar mcp-token create --label ci --admin --expires-in-days 1)
```

Everything else — the token's id, its grants, its expiry, the ready-made
`claude mcp add` line, and a reminder if `mcp_enabled` is still off — goes to
stderr. As on the screen, it is shown once.

```bash
feldspar mcp-token list            # id, state (live/expired/revoked), label, grants, last use
feldspar mcp-token list --json     # the same, as a JSON array; never the secret
feldspar mcp-token revoke 3f2c…    # by the id from the list
```

### 7.3 Registering it

One line, in the project directory of the application's repository. To find
that directory on this machine, ask the database:

```bash
feldspar app list                  # subdomain, framework, name, project directory
feldspar app list --json
```

```json
[
  {
    "id": "6b0e…",
    "name": "Todo",
    "subdomain": "todo",
    "framework": "react",
    "file_store": "apps",
    "source_dir": "todo",
    "project_dir": "/srv/feldspar/apps/todo"
  }
]
```

`project_dir` is derived exactly as a build derives it — the framework's store and
directory settings, resolved through the store's location on disk — so it is the
directory `build-app` runs in. An application with no such directory (a store that
is not connected or not on this machine's disk, a framework with no source tree) is
still listed, with `project_dir: null` and the reason in `error`. Only the JSON is
on stdout, so `jq -r '.[] | select(.subdomain=="todo") | .project_dir'` works
directly on it. When an application is on a framework a module supplies (Astro,
Vue), the command loads the installed modules first, as the server does, so it
takes a few seconds longer and prints the modules' boot lines on stderr.

The triggers an application exposes (the admin form's **Triggers** tick boxes) are
changed from the terminal the same way:

```bash
feldspar app triggers add    --app shop mail_test_account mail_send
feldspar app triggers remove --app shop mail_send
feldspar app triggers list   --app shop [--json]
```

Each exposed trigger is `POST <api mount>/actions/<name>` and `api.run<Name>()` in
the generated client, which `add` and `remove` rewrite. Only a trigger with no event
(`none`) can be added; who may call it is the trigger's own minimum role, and the
listing notes one left unset (admin-only). A server already running on the database
serves the change from its next start; an agent's `update_application` with a
`triggers` section changes a running server at once.

Then:

```bash
claude mcp add --transport http feldspar http://localhost:3032/mcp \
  --header "Authorization: Bearer fspk_…"
```

Start `claude` there and type `/mcp`; `feldspar` should be listed as connected,
offering about twenty-five tools.

Two things in that line are decisions rather than defaults:

- **`--transport http`.** The server speaks streamable HTTP on one route and opens
  no server-initiated stream — every tool is request/response, so an SSE channel
  would be a connection held open for no traffic. There is no stdio transport.
- **The header, and only the header.** `Authorization: Bearer` is the *only*
  credential the route accepts. A session cookie on it is **ignored, not
  honoured** — which is the whole confused-deputy story: a page you happen to
  visit cannot set an `Authorization` header cross-origin without a preflight this
  server will not answer, so no site can reach the administrative surface through
  the admin session you happen to be signed into.

### 7.4 Creating tables

These composite tools sit over the administrative surface, plus the ones generated
from tagged endpoints:

| Tool | For |
|---|---|
| `describe_schema` | every table, its fields and types, its access rules, foreign keys both ways |
| `edit_schema` | an **ordered list** of schema operations, applied as one transaction |
| `describe_triggers`, `describe_action`, `save_trigger`, `delete_trigger` | the trigger half |
| `describe_code_api` | the JavaScript API a `run_js_code` body or a `javascript` API query can call — `db`, `fetch`, `fs`, `trigger` |
| `run_code` | run a code body once, without saving a trigger: committed when it succeeds (a one-off data migration, needs `allow_edit`), or with `rollback: true` rolled back either way (trying code out). A body that throws is always rolled back; a `fetch`, a file write or an email a cascaded trigger sent is not. With `application`, `lib()` imports that application's code libraries. With `user` or `role` (and `rollback: true`) it runs as that caller, to try a query's access rules. Logged with its code. MCP only, not the in-app copilot |
| `describe_applications`, `save_api_query`, `delete_api_query` | applications and their custom SQL |
| `create_application`, `create_file_store` | a new application (React and a new local store by default; a git store on request) |
| `update_application` | an application's connected tables, the store folders it serves as files, its CSP (the `csp` section needs `allow_access_changes`), its locales and the streams it exposes |
| `edit_streams` | list, create, change and delete the instance's streams (live row changes, collaborative documents with presence, toasts); `min_role` needs `allow_access_changes` |

Or start from nothing — the tools create the application and hand back its scaffolded
`project_dir`, and the agent builds it there:

> Build me a to-do list app.

Ask for the whole data model at once:

> Create four tables for a small CRM: `companies`, `contacts` (belonging to a
> company), `deals` (belonging to a company, with a stage and an amount) and
> `notes` (belonging to a deal). Contacts and deals should be readable by any
> signed-in user.

**`edit_schema` is called once**, not once per table. It takes an ordered list
applied as a single transaction, because a schema is a set of connected tables and
a per-operation tool turns a twelve-table domain into forty round trips. A foreign
key in the list may point at a table created earlier in the same list. **If any
operation is refused, none of them happened.**

The result names what moved. A schema change re-projects every mounted application
that serves an affected table and rewrites its generated TypeScript client on
disk, at once and with no restart — but it runs **no bundler**, so the result says
which applications are now serving a bundle compiled against the old schema:

```json
{
  "applied": true,
  "fields_added": 1,
  "applications": [{ "id": "…", "subdomain": "todo", "wants_build": true }],
  "notes": ["Re-projected, with the generated client rewritten: `todo`. No bundler was run … call `buildApplication` with the `id` above."]
}
```

**Refusals are readable, and they are whole.** A `drop_table` slipped into a batch
a token was not granted refuses the entire batch:

```
operation 1 (drop_table on `task_audit`): not permitted to drop a table; the whole
batch was refused and nothing was applied. Turn on `allow_drop` to allow it.
```

Named by index as well as by name, saying what was *not* done, and naming the
checkbox that would allow it — so you get "the token isn't granted drop, do you
want to mint one that is?" instead of a retry loop against `Forbidden`. An area
that is off behaves differently again: `allow_triggers` unticked does not refuse
the trigger tools, it **removes them from the listing**, because a tool a model can
see is a tool it will try.

Two things are not offered whatever you tick: **your source files** — the agent has
the repository and an editor — and **row data**. There is no `list_rows` tool and
there will not be one; this surface describes the shape of a database, never its
contents. (The IDE's own terminal, which is not a token, is the exception: §7.5.)

### 7.5 Coding a React application

The two halves together. Create the application in the admin UI once —
**Applications → New application**, framework **React**, a file store, a project
directory, the tables it serves, and an API provider mount — and the server
scaffolds a complete Vite + React + TypeScript project generated against those
tables. Press **Build** and it installs dependencies, type-checks, bundles, and
serves the result at `<subdomain>.<base-domain>` with no restart.

From there the agent works in the project directory:

```
todo/
  package.json  vite.config.ts  tsconfig.json  index.html
  src/
    main.tsx  App.tsx  routes.tsx  auth.tsx  Login.tsx  app.css
    pages/Tasks.tsx
    feldspar/            ← generated, rewritten on every build, DO NOT EDIT
      client.ts  helper.ts  hooks.ts  store.ts  schema.sql
      README.md  SKILL.md
```

**`src/feldspar/SKILL.md` is written for the agent**, on the same schedule as the
client and for the same reason: it describes the same application. It says which
half is in the repository and which is in the server, lists the tools that reach
the second half with the grant each needs, and — as loudly — the ones that
deliberately do not exist. Its tool list is derived from the same place the server
projects the tools from, so it cannot drift. Copy it where Claude Code will load
it automatically:

```bash
mkdir -p .claude/skills/feldspar
cp src/feldspar/SKILL.md .claude/skills/feldspar/SKILL.md
```

The listing in it is generated with **every** grant, because a repository is not a
token — the same project may be worked on with two tokens granted different
things. What a given token actually has is its `tools/list`, and the file says so.

**Everything outside `src/feldspar/` is yours** from the moment it exists: the
scaffold writes those files once and never touches them again. Adding a column
updates the *types*; putting it on the page is the agent's job.

**Claude Code in the IDE's terminal can already look at what it built.** It has an
MCP tool that no token is offered, `view_app`: the application as it is being
served, in the server's headless browser, signed in as the admin who opened the
terminal. To let it see what another role sees, make a user of that role and choose
**Make check user** in the "⋯" menu of its row on the Users screen; `view_app` can then
look as that user, and as no other account. It shows live rows, and a click on a form writes them. It needs Chromium
on the server (`browser` in §4.3); without one the tool says so. The terminal has no
database credentials, so `feldspar auth token`, below, does not work in it.

Give any other agent a session so it can check its own work, since most screens require
a signed-in user and a browser driven by a script otherwise photographs the
sign-in page:

```bash
feldspar auth token --app todo --role Reviewer
```

It asks for no password — the command already holds the database, which is more
authority than any password buys — so what it needs is a *user*: `--admin` (the
first admin), `--role NAME` (the first user holding it), or `--email` (that person
exactly). **Give the agent its own account** at the lowest role that can see the
screens it is looking at. The session is the row a sign-in would have written, and
can do exactly what that account can. The command never migrates the database: a
`feldspar` of another release than the server's is refused instead. The default output is `.feldspar-session.json` in Playwright's
`storageState` shape, written `0600` and already in the project's `.gitignore`;
`--format netscape` writes a `cookies.txt` for `curl --cookie` instead.

**A session file is a password.** It is a logged-in browser for whoever has it.

The loop the agent then runs is the one §6 exists for:

```bash
npm run build && pkill -HUP feldspar
# then screenshot http://todo.localhost:3032/
```

and, when the schema changed under it, `buildApplication` over MCP instead —
which regenerates the client, runs `npm run build`, and serves the result on the
subdomain. A project that does not compile comes back as a **result** (`built:
false`, with the tools' output and the diagnostics parsed out of it), not as a
refusal: a model told only "the build failed" cannot fix anything.

### 7.6 Watching it, and taking it back

A credential that lives ninety days is defensible when its use is visible in the
log stream you are already watching. Every tool call writes one line at `info`,
naming the **label** — never the token, never its hash:

```
MCP [claude-code on my laptop] describe_schema ok in 7ms
MCP [claude-code on my laptop] edit_schema ok in 41ms
MCP [claude-code on my laptop] edit_schema refused in 3ms: operation 1 (drop_table on `task_audit`)…
```

```bash
journalctl -u feldspar -f | grep '^MCP'
```

Set **Log verbosity** to `verbose` in the same Settings → Development section and
the call arguments are logged too.

**Revoke** on the token's row — or `feldspar mcp-token revoke ID` — ends it: the row stays, marked, because a revocation
is a thing that happened and that list is where it is seen to have happened. The
next call the agent makes fails. The same is true if the token expires, if the
user who minted it is deleted, or if they stop being an administrator — the
credential names a **user**, and it is checked against that user on every call.

### 7.7 Installing modules over MCP

A token minted with `allow_modules` (on by default for a token: ticked on the panel, and granted
unless `--no-allow-modules` is given; `--allow-all` includes it) is
offered two more tools:

| Tool | What it does |
|---|---|
| `listModules` | what is installed and what each module supplies; whether npm, `python3` and pip are there; where the Python environment is; the bundled catalog |
| `installModule` | `pip install` / `npm install` one package and reload, exactly as **Settings → Modules → Install** does. Needs `allow_create` as well |

The usual reason is Python: a code body imports what is in the server's environment and nothing
else, so an agent writing a `run_python_code` trigger or a Python API query that needs `requests`
asks for it with

```json
{ "language": "python", "source": "pypi", "location": "requests" }
```

Any distribution can be installed, not only Saltcorn plugins; a plain library shows on the Modules
tab as a module that supplies nothing, and is removed there like any other. On a static
artifact (no Python, §1) the install itself works but nothing can import it.

**What you are granting.** An installed package runs its own code with the server's privileges —
npm's install scripts, a Python distribution's import, and no sandbox for Python afterwards (README
§3). That is why the area is off unless ticked and why it is separate from `allow_create`. The
`MCP [label] installModule …` log line (§7.6) names every install; the Modules tab lists the
result.

The built-in coding agent has the same two tools behind its own checkbox, *May list and install
modules* on its `coding` trait, offered only when the run's caller is an administrator.

---

## 8. Day-to-day operations

### 8.1 Health

```bash
curl -s http://127.0.0.1:3032/health      # {"status":"ok"}
curl -s http://127.0.0.1:80/health        # a `feldspar setup --server` install binds 0.0.0.0:80
```

An unauthenticated, fixed route, on whatever `bind` is. A `200` means the process
booted and is accepting requests.

```bash
systemctl status feldspar
journalctl -u feldspar -n 100 --no-pager
journalctl -u feldspar -f
```

### 8.2 Settings from a terminal

The settings an admin edits under **Settings** are rows in the primary database,
not a file. These two commands need the database and nothing else — no running
server, no session, no browser:

```bash
feldspar get-cfg                                   # every setting, key=value
port=$(feldspar get-cfg smtp_port)                 # one value, ready to capture
feldspar set-cfg smtp_host smtp.example.com
feldspar set-cfg ssl_certificate < fullchain.pem   # multi-line values on stdin
```

The value's type comes from the key and is checked before anything is written, so
`set-cfg smtp_port yes` is a message and not a stored string. Secrets are redacted
in the listing (`smtp_password=••••••••`) because a listing ends up in scrollback
and in CI logs; naming the key prints it in full.

A script that owns a whole section writes it in one go, and reads it back as JSON:

```bash
echo '{"smtp_host": "smtp.example.com", "smtp_port": 587, "smtp_security": "starttls",
       "smtp_username": "alerts", "smtp_password": "…", "email_from": "alerts@example.com"}' \
  | feldspar set-cfg --json
feldspar set-cfg --unset smtp_certificate_name     # back to its default
feldspar get-cfg --json                            # every key; secrets redacted, unset keys null
feldspar get-cfg smtp_port --json                  # one value, as JSON
```

`set-cfg --json` checks **every** value before writing any, and writes them in one
transaction, so a refused port leaves the old settings as they were. A string is
accepted for a number or a yes/no key (`"587"`, `"yes"`), and `null` unsets a key.

`send-email` sends one message through the stored SMTP settings, with the code the
server sends mail with — so it tests exactly what a trigger's `send_email` would
do. It needs the database and outbound SMTP and nothing else:

```bash
echo "All backups ran." | feldspar send-email --to ops@example.com --subject "Backup check"
```

#### Modules from a terminal

The **Settings → Modules** tab's install, permissions, settings and delete, without
a session. Each command runs the tab's own code in this process — `npm install`
into the modules root, the `_fd_modules` row, a load to check it — so pass the
same `--modules-dir` the server was started with (or none, if it uses the
default), and run it as the user the server runs as. A running server picks the
change up on `SIGHUP` (§6.1); no restart, no sessions lost:

```bash
feldspar module install --local /usr/local/lib/feldspar-hosted/modules/hosted-health \
    --grant-read /run/feldspar-health --setting min_role=staff \
  && pkill -HUP feldspar
feldspar module grant hosted-health --net api.example.com       # or --read/--write/--env
feldspar module grant hosted-health --net api.example.com --revoke
feldspar module configure hosted-health min_role=admin
feldspar module list [--json]
feldspar module remove hosted-health
```

Every command is **idempotent**: installing the version already installed from
that directory changes nothing (`--force` reinstalls anyway), a newer version is
installed over it keeping its settings and grants, and granting what is granted
or removing what is not installed is no error. A command fails if the module does
not load afterwards, naming why.

#### Unsafe modules

A module can declare itself **unsafe**: it does things no permission grant can limit, because it
runs programs on the server as the server's own user. The bundled bash module
(`@feldspar/bash`) is one. Its `run_bash_script` action runs the script an administrator typed
into a trigger, and its `run_bash` agent trait runs a command the model wrote, either on this
machine or over `ssh` on another. A package declares it in its `package.json` as
`"feldspar": { "unsafe": "<why>" }`, and a bundled module also says so in the catalog.

Whether such a module may run on this server is **the operator's decision, not an
administrator's**. An admin account is one password away from the web. The operator is the person
who decides what runs on the machine. So the only switch is an environment variable on the
server process:

```bash
FELDSPAR_ALLOW_UNSAFE_MODULES=1
```

Without it (or with any value other than `1`):

- **Installing** an unsafe module is refused, with a sentence naming the variable. A bundled one
  is refused before anything is downloaded. Any other is refused once npm has unpacked it and its
  `package.json` can be read. On a first install the package is then uninstalled again.
- **An unsafe module that is already installed does not load.** Its card on the Modules tab says
  why, and its actions and agent traits are not available.
- **Each script** checks the variable again before it runs.
- The Modules tab shows a red *Unsafe* badge and the module's reason on the catalog entry, and
  disables its **Install**, naming the variable.

Because the variable is checked at install, at load and on every call, restarting without it takes
an unsafe module's powers away without uninstalling anything. Starting the server with it again
brings them back. It is part of the process environment, so **`SIGHUP` (§6.1) does not change
it: setting or removing it needs a restart.**

To turn it on under systemd, use a drop-in, which keeps the unit identical to README §2.6's:

```bash
sudo mkdir -p /etc/systemd/system/feldspar.service.d
printf '[Service]\nEnvironment=FELDSPAR_ALLOW_UNSAFE_MODULES=1\n' \
  | sudo tee /etc/systemd/system/feldspar.service.d/unsafe-modules.conf
sudo systemctl daemon-reload && sudo systemctl restart feldspar
```

Under OpenRC, add `export FELDSPAR_ALLOW_UNSAFE_MODULES="1"` to `/etc/conf.d/feldspar` and
restart the service. For the Docker image, add `-e FELDSPAR_ALLOW_UNSAFE_MODULES=1` to the
`docker run` command and recreate the container (§12.1), or add it to the `feldspar`
service's `environment:` in `compose.yml` (§12.2). To turn it off, delete the drop-in (or the line) and restart.

`feldspar module install` and the rest of the module commands (above) run the Modules tab's code
in their own process, so they read the variable from **their own** environment. To install an
unsafe module from a terminal, pass the variable on that command line too, for example
`sudo -u feldspar FELDSPAR_ALLOW_UNSAFE_MODULES=1 feldspar module install --local …`.

**What turning it on grants.** Even with the variable set, a module's worker still cannot start a
process itself. It asks the server, and the server runs the script with these limits:

- a cleared environment: the base set plus the variables the module passes, and none of the
  server's secrets;
- a timeout of 60 seconds unless the call asks for another, and never more than an hour;
- its own process group;
- stdout and stderr each cut at 1 MiB;
- a log line naming `UNSAFE_MODULE_SHELL`.

None of these limits stops the script from reading or changing whatever the server's user can.
Under the systemd unit that is `/var/lib/feldspar`, which holds the file stores, the installed
modules and `secrets.key`. The rest of the file system is read-only because of
`ProtectSystem=strict`. A trigger's script is the configuration of an administrator who could
install the module, so only turn the variable on for a server whose administrators you would
trust with a shell as the `feldspar` user.

An unsafe module's **agent tools**, such as the bash module's `run_bash`, run what a model wrote,
and so have a further rule. They are offered and run only in a run whose caller is an
administrator at the admin console, in act mode, and on that administrator's authority. A chat
through an application's exposed agent, a run started by a trigger, and a chat turn nobody
vouched was at the console get no such tools, and are told why. `run_bash` with an `ssh_host`
runs `ssh -o BatchMode=yes …` as the server's user. It uses that user's keys and
`~/.ssh/known_hosts` (`/var/lib/feldspar/.ssh` under the unit) and the `SSH_AUTH_SOCK` the server
was started with, and never prompts for a password.

#### Marketing links

Settings → Visitors lets another instance ask for pages and read totals (tutorial-visits.md, section 13).

- A link's token is like a password with few rights. If it leaks, revoke the link there. It stops at once.
- Drafts are copies of a project, in the file store `page-drafts`, which is made the first time. Leave room on the disk: each has two
  copies of the project's own files. A project of more than 500 MB or 20,000 files is not copied.
- Allowing a link to publish without approval lets its holder run code on this server.

#### Visitor addresses and locations

The visits module needs to know each visitor's address and, if possible, country and region. Nothing
here needs a restart except `--trusted-proxies`.

**Behind a proxy or CDN**, every request seems to come from the proxy. Tell the server which addresses
to believe, in the environment's section of `feldspar.toml`:

```toml
trusted_proxies = ["127.0.0.1", "10.0.0.0/8"]
```

- List addresses and CIDR blocks (ranges). The client's address is then read from
  `X-Forwarded-For` when the request comes from one of them.
- `feldspar serve --trusted-proxies "127.0.0.1, 10.0.0.0/8"` does the same, and wins over the key.
- **A proxy that passes TLS through** (HAProxy in `mode tcp`, an AWS Network Load Balancer) cannot add
  `X-Forwarded-For`, because it never sees the HTTP. Have it send the PROXY protocol header (HAProxy:
  `send-proxy-v2` on the `server` line; an NLB: *proxy protocol v2* on the target group), and set
  `proxy_protocol = "required"` beside `trusted_proxies`. The header is read before TLS, on both the
  HTTPS and the HTTP port, and only from a trusted proxy. With `required`, a connection from any other
  address, or one without a valid header, is closed. A proxy's `LOCAL` health check keeps the proxy's
  own address.
- `proxy_protocol = "optional"` reads a header from a trusted proxy when there is one and serves the
  connection without one otherwise. It is for switching a proxy over without every instance changing
  at the same moment. Move to `required` when the switch is done: with `optional`, a trusted proxy that
  stops sending the header makes every visitor look like the proxy again, with nothing refused.
- Restart Feldspar after changing either key.
- Behind a CDN that connects to you directly, list the CDN's own published ranges, and update them when
  they change.
- **List only proxies you control or trust.** Anyone at a listed address can claim to be any visitor,
  in any country.
- Without it, all visitors share the proxy's address. Cookieless counting then merges people who use the
  same browser version, and excluded addresses do not work.

**The location** is chosen in **Settings → Visitors**:

| Source | What to set |
|---|---|
| Cloudflare | *From a proxy or CDN header*. The defaults fit. Turn on Cloudflare's *Add visitor location headers* for the region |
| CloudFront | *From a proxy or CDN header*, with `cloudfront-viewer-country` and `cloudfront-viewer-country-region`. The distribution must forward both |
| GeoIP file | *From a GeoIP database file*, and the path of a `.mmdb` file (GeoLite2 or DB-IP Lite) that the server's user can read. A City file is needed for US states; a Country file has only countries |
| Nothing | the module guesses the country from the browser's time zone, and never knows the region |

- Headers are believed only from a trusted proxy. From any other address they are ignored.
- A GeoIP file is read again when it changes, so a scheduled download is enough. Replace it by renaming
  a finished download over it. The server downloads nothing itself.
- A file that cannot be read when you save is refused. If it breaks later, the last good one stays in
  use and the log says so once.

#### Ad platform API versions

The visits module sends conversions to ad platforms. The platforms retire old versions of their
APIs, and then refuse what is sent. The version is set in one place for each platform:

| Platform | Version | Set in | Move to a newer one by |
|---|---|---|---|
| Meta (Conversions API) | `v27.0`, introduced 4 November 2026 | `API_VERSION` in `plugins/visits/meta.js` | about November 2028; check Meta's changelog |
| Google (Data Manager API) | `v1` | `API_VERSION` in `plugins/visits/google.js` | no end date published as of December 2026; check Google's release notes |

Updating Feldspar updates the version.
To move to a newer one when developing Feldspar:

1. Read the platform's changelog between the two versions.
2. Change `API_VERSION` in the adapter, the date in the comment beside it, and the table above. A test
   checks that the table has the version.
3. Run the adapter's tests (`plugins/visits/test/`). They use a fake platform, so they cannot see what
   the real one changed.
4. On a real account, tick *Send a test conversion* on a destination.

The destinations page (linked from the module's card) shows what a
platform says when it refuses.

#### A token for module routes only

An ordinary API token is an administrator's credential: the MCP server accepts it
with that administrator's authority. A monitor that polls a module's route needs
less. `--routes-only` mints a token that module routes (`/_feldspar/routes/…`)
accept and the MCP server refuses, for a user of **any** role — so the module's
own minimum-role setting decides, as it does for a signed-in user:

```bash
feldspar add-user monitor@example.com --role 80
feldspar mcp-token create --label monitors --email monitor@example.com --routes-only
```

Only the MCP server and module routes accept these tokens; the admin HTTP API
authenticates by session only. An application's API takes the other kind, below.

#### API tokens for an application's users

An application's users can call its API (REST, GraphQL, code queries, uploads, exposed
agents) from a script with an **API token** of their own, as Saltcorn 1 users could. The
token runs as the user who holds it: the application's access settings, each table's rules
and ownership formulas decide what it may do, exactly as for that user signed in. Tokens begin
`fsat_`. The MCP server and module routes refuse them, and an application refuses the `fspk_`
kind.

They are **off** until an admin turns them on for an application: **Applications → (the
app) → Security → API tokens**. The same place sets who may create one (any signed-in user,
or a minimum role) and lists every user's tokens with a **Revoke** button. Turning the switch
off makes every token of that application stop working at once; users can still see and
revoke theirs.

A user creates their own while signed in to the application, at
`https://<app host>/_feldspar/api-tokens/page`, or from the application's code with the
generated client's `apiTokenCreate`. A request carrying a token cannot create tokens, and
neither can a session that a shared sign-in cookie brought from the admin host or another
application. The secret is shown once.

A script sends it in a header (never in the URL, where it would end up in logs):

```bash
curl -H "Authorization: Bearer fsat_…" https://crm.example.com/api/customers
```

A bearer request needs no CSRF token. A session cookie sent with it is ignored. A token
that is wrong, revoked, expired, another application's, or whose user is disabled or
deleted gets a `401` saying which. A bearer token that is not Feldspar's (one a reverse
proxy such as oauth2-proxy forwards) is ignored, and the request is served by its cookie,
as before. The live socket does not take tokens.

The operator can mint one **for** a user, for a service account or for a script set up
before its owner has signed in. Any role will do:

```bash
feldspar add-user export-bot@example.com --role 80
token=$(feldspar api-token create --app crm --label "nightly export" \
  --email export-bot@example.com --expires-in-days 365)
feldspar api-token list                 # every application's: id, state, app, user, label, last use
feldspar api-token list --app crm --json
feldspar api-token revoke 3f2c…
```

As with `mcp-token create`, only the secret goes to stdout. The command warns if the
application has not turned tokens on yet. `mcp-token revoke` refuses an application's token,
and `api-token revoke` refuses an MCP token, each naming the other command.

Every request under a token writes one `info` line naming the token's **label** and id, the
user, the application, the method and the path. A refusal writes one too:

```
API token [nightly export] (3f2c…) of user 9a1b… on crm: GET /api/customers
API token refused on crm: GET /api/customers: the API token `nightly export` was revoked at …
```

```bash
journalctl -u feldspar -f | grep '^API token'
```

#### Tables of an application

```bash
feldspar app tables add --app managed user_settings backup_status
feldspar app tables remove --app managed backup_status
feldspar app tables list --app managed [--json]
```

The rule `update_application`'s `tables` section uses: a table that does not exist
is refused, and adding a connected table changes nothing. A running server serves
the change after `SIGHUP`. **Nothing is restarted** — when a
setting takes effect is the setting's own business: the logging switches are
immediate, the SMTP transport is read per message, and the TLS settings are read
at boot.

#### Users from a terminal

A forgotten admin password on a server with no SMTP has no reset email to send.
These two commands write the users table directly, through the same create and
update code the admin UI uses, so the password is hashed and the role checked
the same way:

```bash
feldspar modify-user admin@example.com --password          # asks, twice, without echo
feldspar modify-user admin@example.com --role admin        # a role name or number
feldspar add-user ops@example.com --role admin             # asks for the password
feldspar add-user ops@example.com --role 1 --password VALUE
echo "$PW" | feldspar modify-user admin@example.com --password   # not a terminal: one line of stdin
feldspar add-user ops@example.com --role 1 --random-password     # prints the generated password
```

Without a terminal, `add-user` with no `--password` is refused: stdin is read
only when `--password` (with no value) asks for it. Inside a
`while read …; do … done < users.txt` loop, stdin is the loop's file, so a
command that read it would take the file's next line as the password. To create
accounts from a file, use `--random-password`, which prints each generated
password once on stdout:

```bash
while read -r email role; do
  printf '%s %s\n' "$email" "$(feldspar add-user "$email" --role "$role" --random-password </dev/null)"
done < users.txt
```

Leave the password off the command line when you can, because it ends up in the
shell history and in `ps`. A password that starts with `--` is written
`--password=VALUE`. Sessions the user already holds are not ended.

An admin who lost the phone with their authenticator app and their recovery codes
has nobody to reset their two-factor authentication if they are the only admin.
This turns it off and ends their sessions; the next sign-in takes the password
alone (or, if their role requires a second factor, sets a new one up):

```bash
feldspar modify-user admin@example.com --reset-second-factor
```

#### Backup and restore from a terminal

The zip **Settings → Backup** downloads can be written and restored from a terminal:

```bash
sudo -u feldspar feldspar backup /var/backups/feldspar/site.zip --environment production
sudo -u feldspar feldspar restore /var/backups/feldspar/site.zip --environment staging
```

`backup` includes everything — tables and their rows, applications with their views
and pages, file stores and their files, users, modules, database connections,
streams, analytics, LLM providers, agents, triggers and settings — **except the SSL /
TLS settings** and **the LLM provider `feldspar.toml` supplies** (§4.4). The
certificate, its key and the names it covers belong to the machine, not to the
installation, and so does the operator's API key. An agent that names the file's
provider is restored only where the target's file supplies a provider of that name. The dialog still offers them if you want to move
them. The file is written beside its final name and renamed into place, so an
interrupted backup leaves the previous file whole.

A file name of `-` writes the zip to **stdout** instead, with no temporary file, so
it can be streamed straight to object storage:

```bash
sudo -u feldspar feldspar backup - --environment production \
  | aws s3 cp - s3://my-bucket/feldspar/site-$(date +%F).zip
```

Memory stays bounded the same way in this mode (a few rows plus a 256 KB buffer),
however large the installation. What sets it is the largest single row: a backup
holds a few copies of the row it is writing. Messages go to stderr, so stdout holds
only the zip, and the command refuses to run when stdout is a terminal. A failed
or interrupted backup exits non-zero. The reader has already received part of the
zip by then, so check the exit status (`set -o pipefail`) before you keep the upload.

`restore` restores everything the file holds. The file can come from `feldspar
backup`, from the dialog, or from Saltcorn 1. It behaves like the Restore dialog with
nothing unticked: it adds to what is there and does not drop, delete or replace.
Each thing it restored is printed on stdout, and each thing it left alone is printed
on stderr with the reason. Modules are reinstalled and applications are built, so
give it the same server flags or `--environment` the server runs with. That matters
most for `--modules-dir`. **Restart a server that is already running on that
database** afterwards, because it loaded its tables, applications and triggers when
it started.

A module installed from a **local directory** (one built on the server, say) has that
directory's files in the backup — without `node_modules`, `.git`, `__pycache__` or a
virtual environment, which the install puts back or does not need. The restore unpacks
them into `<modules dir>/sources/<package name>` and installs the module from there, so
the module comes back on a machine that never had the original directory; its row then
names the new location. A directory that was gone when the backup was taken is not in
it, and the restore tries the recorded path as before.

Neither kind of backup holds **database objects made by hand** in `psql` — views, functions,
triggers, expression indexes — and neither reports them as missing. Keep the SQL that makes them,
or use `pg_dump` (§3.1), if you have any.

A newer release reads the backups of older ones. A backup from a newer release may be refused:
upgrade first.

#### Backing up and restoring a whole instance

An ordinary backup is for adding things to an instance. To move an instance to another machine,
or to get it back after losing one, use `--everything`:

```bash
FELDSPAR_BACKUP_PASSWORD="$(cat /etc/feldspar/backup.pass)" \
  sudo -E -u feldspar feldspar backup --everything /var/backups/feldspar/whole.zip \
  --environment production
```

It holds all that an ordinary backup does and also the TLS settings and certificates, the access
records, every stored setting, two-factor devices, recovery codes, API tokens, sign-in links with
other services, the full change log and run history, checklist screenshots, the deploy and sync
keys (`keys/` in the data directory) and the instance key (`secrets.key`). `-` for the file name
streams it to stdout, as above. What it leaves out:

- sessions, codes and links that expire by themselves, and unfinished uploads;
- the first-user token and notes about this server's own starts;
- the API key and provider in `feldspar.toml`, and the file itself: copy that separately;
- `node_modules` and npm's download cache in file stores;
- database objects made by hand, and data in connected databases, which has its own backup.

**Protect it with a password**, and keep the password somewhere else. Whoever can read the file
can sign in as anyone with a token in it and open every Secret field. Without a password the
command says so on stderr and carries on; the exit status does not change.

**Check the exit status.** If a file could not be read or a store could not be reached, the rest
is still written, each thing missing is named on stderr and in the file's `manifest.json`
(`skipped`), and the command exits non-zero. An ordinary backup names them too, but exits 0.

To restore it, make a **new, empty instance**: an empty database and its own data directory
(`SC_DATA_DIR`), with no server running on it. An instance that has been started but has no
users and no tables is still empty.

```bash
sudo -u feldspar feldspar restore --everything whole.zip --password --environment production
```

- Everything keeps its ID, and people sign in with the password, two-factor device, recovery
  codes and API tokens they had. They do have to sign in again.
- The instance takes the backup's `secrets.key`. A different key already in the data directory is
  kept beside it as `secrets.key.before-restore-<time>`. A key set in `feldspar.toml` still wins.
- The old host's TLS settings, certificates and admin subdomain are **left out**, so that a copy
  does not answer for the original's names. Add `--with-host-settings` when the new host takes the
  old one's place.
- An instance that has users, tables or other data is refused, and nothing is changed.
- What was not restored is named on stderr, and the command then exits non-zero. Data from an
  older release that this one no longer has a place for is named as `left out`, and does not
  by itself change the exit status.
- If a restore stops half way, the instance is no longer empty: drop and recreate the database
  before you try again.

A restored copy is a full instance, with its triggers and schedules. If the original is still
running, both will send the scheduled emails and run the automated backups.

#### Password-protected backups

A backup can be protected by a password. Every entry in the zip is then
encrypted with **AES-256 (WinZip AES)**, the standard zip encryption: 7-Zip,
WinZip, Keka, `7z x` and other standard tools open the file with the same
password. (The old "ZipCrypto" scheme is broken and is never written. macOS's
Archive Utility and Windows Explorer's built-in unzip do not open AES zips;
use one of the tools above.) The entry **names** are not encrypted, as in any
zip, so someone without the password can list the tables and stores a backup
holds but read none of them. A lost password cannot be recovered.

- **Settings → Backup → Backup now**: the dialog has an optional password,
  typed twice. It applies to that download only; the next backup is
  unprotected unless a password is given again.
- **Automated backups**: each schedule has an optional password, stored with
  the schedule's other credentials (`_fd_config`, `backup_schedules`) and shown
  as the mask. Leave the mask to keep it, type to replace it, or use **Remove
  password**.
- **Restore**: when the uploaded file is protected, a dialog asks for the
  password before the dialog that asks what to restore. A wrong password is
  refused there and can be tried again.
- **Terminal**: `--password VALUE`, `--password` with no value (asked for
  without echo: twice for `backup`, once for `restore`), or the
  `FELDSPAR_BACKUP_PASSWORD` environment variable. `restore` of a protected
  file given none of these asks at the terminal, and fails, naming both, when
  there is no terminal.

```bash
FELDSPAR_BACKUP_PASSWORD="$(cat /etc/feldspar/backup.pass)" \
  sudo -E -u feldspar feldspar backup - --environment production \
  | aws s3 cp - s3://my-bucket/feldspar/site-$(date +%F).zip
sudo -u feldspar feldspar restore site.zip --password --environment staging   # asks
7z x -p site.zip -o site/                                                    # inspect by hand
```

A password on the command line is visible to other users of the machine in
`ps`. Prefer the prompt or the environment variable.

#### Automated backups off the server

**Settings → Backup → Automated backups** takes a backup every day or every week and
sends it to one of three destinations:

- **Local files**: a directory on the server. This is only as safe as the disk it
  is on, so copy it elsewhere or use one of the two below.
- **SFTP**: a host, a port (22 by default), a user name, a password and a
  directory. A relative directory is relative to where the login starts.
- **S3**: any S3-compatible service. Give the endpoint URL (empty for Amazon S3),
  the bucket, the region (empty for `us-east-1`; Cloudflare R2 uses `auto`), an
  access key and a secret key. Requests use path-style addresses
  (`https://endpoint/bucket/key`), and backups are written at the top of the bucket.

Saving a schedule tests the destination by doing what a run does: it logs in,
creates the directory if it is missing, writes a test file, lists, and deletes the
test file. A wrong password or a read-only bucket is reported in the dialog. The
server must be able to reach the destination: outbound TCP to the SFTP port, or
HTTPS to the endpoint.

- **SFTP host keys are trusted on first use.** Saving records the server's key
  fingerprint (`SHA256:…`, shown under the destination). Every run refuses a server
  presenting a different key, so the password is never sent to whatever answers on
  that address. Compare the fingerprint with `ssh-keygen -lf
  /etc/ssh/ssh_host_ed25519_key.pub` on the SFTP server. If the server's key was
  changed on purpose, open the schedule and save it to accept the new one.
- **Credentials** are stored in the database (`_fd_config`, key
  `backup_schedules`), like the SMTP password. They are never sent back to the
  browser, and a backup that includes the settings includes them. Give the
  schedule credentials that can do only this:
  - for S3, a key limited to the one bucket, with `s3:PutObject`, `s3:ListBucket`
    and `s3:DeleteObject`;
  - for SFTP, a chrooted account.
- **What is included** is chosen per schedule. **All tables, definitions and data**,
  **All applications** and **All files** (ticked for a new schedule) include every
  table, application or file store there is when the backup runs, so one created
  after the schedule was set up is in the next backup. Untick one to choose from
  the list instead; a table created later is then still included unless it is
  unticked.
- **Retention** deletes only files named `feldspar-backup-YYYY-MM-DD-HHMMSS.zip`,
  and judges their age by the time in the name. Two schedules may not share a
  directory or a bucket, because each would prune the other's backups.
- **Never delete backups at the destination** (a tick under Retention) stops
  Feldspar listing or deleting anything there. Saving then only writes a test file,
  `.feldspar-backup-probe`, which stays and is overwritten by the next save. The
  schedule's credentials can then be write-only, so somebody who takes over the
  server can add files to the bucket but cannot delete or read the backups already
  there. Keep the backups for a set time with the bucket's own rules instead:
  - an Amazon S3 key with only this policy (other services' policies take the same
    shape):

    ```json
    {
      "Version": "2012-10-17",
      "Statement": [{
        "Effect": "Allow",
        "Action": "s3:PutObject",
        "Resource": "arn:aws:s3:::BUCKET/*"
      }]
    }
    ```

  - a lifecycle rule on the bucket that expires objects with the prefix
    `feldspar-backup-` after the number of days you want;
  - to stop even the bucket's own account deleting them early, **object lock** in
    compliance mode with a default retention (it must be turned on when the bucket
    is created on Amazon S3; Backblaze B2, MinIO and Wasabi have the same). Some
    services refuse an upload into a locked bucket that lacks a checksum header
    they want; saving the schedule uploads its test file the way a run uploads,
    so such a refusal shows in the dialog, not at the first run.

  Over SFTP the same means an account that may create files but not remove them,
  which most SFTP servers can only approximate; prefer S3 for this.
- Each backup is written to a temporary file in the data directory first, then sent
  from there. Over SFTP it is written under a temporary `.partial` name and renamed
  into place. An S3 upload is a single `PUT`, which limits one backup to 5 GB on
  Amazon S3.

#### Secret fields, their key, and backups

A **Secret** field (an IMAP password, an API token) is stored encrypted with
AES-256-GCM under one key per instance: 32 random bytes in
`<data dir>/secrets.key`, mode 0600, created the first time a value is written.
The key is not in the database, so a database dump alone opens nothing.

- **Keep the key with the data directory.** A server that holds Secret values
  and finds no `secrets.key` **refuses to start**, naming the file and the tables
  that need it. Put the file back (from the old data directory, or from a
  backup's `keys/secrets.key`) rather than deleting the values: a new key opens
  none of them. A server with no Secret values starts without one.
- **A backup that holds Secret fields can decrypt them.** When a backed-up
  table's rows include a Secret field, the zip carries the key as
  `keys/secrets.key` (the manifest says so under `secrets_key`), so a restore
  after a disaster needs no password typed in again. Treat such a backup as
  being as sensitive as the passwords themselves, or protect it with a
  password (see "Password-protected backups" above). That holds for automated
  backups to SFTP and S3 too, and on the hosted service for a customer's own S3
  backups.
- **A restore re-seals.** Each value is decrypted with the backup's key and
  encrypted again with *this* server's key, which is never replaced; restoring
  into a different instance works the same way. A backup with no key entry, or
  with the wrong one, restores the rows with those values left empty, and the
  restore report says so per table.
- **Hosted:** the key lives in `/srv/feldspar/<instance>/data/` with the rest of
  `SC_DATA_DIR`, so `backup-instance.sh`'s archive of the instance's home
  already includes it.

### 8.3 The bound on a model dataset

A model's dataset is a `SELECT` an administrator wrote, and a fit holds the whole
answer in memory. `--model-max-rows` (default **200 000**) is the ceiling:

```bash
feldspar serve --model-max-rows 500000
```

The count is asked for **before** the rows, so a dataset over the bound is refused for
the cost of one `COUNT(*)` — *"the dataset selects more than 200 000 rows; add a filter
or raise `--model-max-rows`"* — rather than by the OOM killer after a partial read. The
message goes onto the failed instance, where the admin will look for it.

It is the only bound a smartcore or Python fit has. **Those fits have no cancel**:
stopping one means stopping a smartcore call or a CPython call mid-flight, and neither
can be interrupted safely (the technical design's §15.2 says why for Python). Size the
flag for the memory the process has, and remember that each column is materialised as a
boxed vector before the numeric matrix is built. A Stan fit reads its datasets under the
same bound and has more of its own, and it **can** be cancelled, because it is a set of
processes (§9).

### 8.4 Stopping

`SIGTERM` — what `systemctl stop` and an orchestrator send — shuts down
gracefully, and the unit is `deactivating` for the length of the drain rather than
looking hung. Ctrl-C does the same interactively.

### 8.5 Common failures

| Symptom | Cause and fix |
|---|---|
| `error: connecting to database …` at startup | unreachable or wrong credentials. The message names the target without the password. Confirm `psql` reaches the same URL, and that the database exists — the server does not create it |
| startup error about the `users` table or permissions | the connecting role cannot create tables. Make it the **owner** of the database |
| "The Saltcorn admin UI is not built" | the binary was built with `SC_BUILD_ADMIN=0`. It is a build-time variable (§5.3): restart with `--static-dir ui/admin/dist`, or rebuild with it unset |
| An application logs "this server was built without the Saltcorn UI bundle" at boot, and its subdomain serves nothing | its framework is Saltcorn UI and the binary was built with `SC_BUILD_ADMIN=0` or `--no-ui` (§5.3). No flag supplies the bundle at run time: rebuild with the variable unset. Other applications are served meanwhile |
| `/builder/…` says "This server was built without the builder (ui/builder)", and a view's layout step or a page shows JSON instead of **Open in builder** / **Edit** | the binary was built with `SC_BUILD_ADMIN=0` or `--no-ui` (§5.3). Everything else about Saltcorn UI works. Rebuild with the variable unset |
| the builder's canvas stays empty, or its console reports a Content-Security-Policy violation | the builder document's policy is fixed: the admin UI's, plus its application's origin in `img-src` (README §6, *The builder*). A violation means the bundle loaded something the policy does not name, which is a bug to report with the console line, not a setting to change. An image that will not show usually means the application's public origin is wrong: the canvas's `/files/serve/…` images are redirected there |
| "the Saltcorn UI bundle is missing its view runtime" | the recorded `ui/saltcorn-ui/dist` exists but has no `view-runtime.js` — an interrupted build or a partly copied release tree. Run `npm ci && npm run build` in `ui/saltcorn-ui`, or reinstall the tree, then `SIGHUP` |
| `ETXTBSY` / `Text file busy` during an update | the `install.sh` of a release from before the tree swap (§3.2), which copied over the running binary. `systemctl stop feldspar` first, or install a newer tarball, whose `install.sh` renames the tree instead and cannot hit this |
| an install warns "carrying over /opt/feldspar/…: no install put it there" | a file under the prefix that no install put there (`MANIFEST` lists what one did). It is copied into the new tree, and will be named again at every upgrade: the prefix is the release's, so such a file belongs somewhere else (`/etc/feldspar`, the state directory) |
| `/opt/feldspar/LIBC` says `bundled` on a glibc distribution | the normal binary did not start on this host's glibc — older than 2.36 — so the install uses the glibc in `/opt/feldspar/glibc`, which misses the distribution's glibc security updates. The line says what the binary printed. Upgrade the distribution, then reinstall |
| a Python trigger says the server was built without Python | it was. `--features python` is build-time and no flag substitutes for it. Settings → Development names which of the four states this process is in |
| `error while loading shared libraries: libpython3.x.so` | a Python-feature binary on a host with no matching `libpython`. Install it, or run a binary built without the feature. The *soname* is version-specific: it must be the CPython the build linked against |
| login does not stick behind HTTPS | add `--secure-cookies` (or `secure_cookies = true`). Conversely, do **not** set it for plain-HTTP local development, or the browser drops the cookies |
| an application 404s after an update | it failed to build at boot and was skipped rather than taking the server down. `feldspar build-app <subdomain> --environment production` prints the bundler's own diagnostics |
| after setting **Admin subdomain** (Settings → Development) the dialog stays on "Obtaining a certificate" | the CA cannot reach the new name: point a DNS record for `<subdomain>.<base domain>` (or a wildcard) at this server. The CA's last error is shown under the step. The old address keeps serving the admin UI meanwhile |
| the dialog's certificate step says "No certificate covers …" | the certificate pasted in Settings → SSL / TLS does not name the admin host. Paste one that does — a wildcard for the base domain covers it — or move the admin UI back by emptying the box |
| the admin UI is unreachable after moving it, and the old address redirects | the redirect is sent only once the new host's certificate is ready, but the browser may still not resolve the name. Reach the server on any other host that names no application (an IP address works) and empty **Admin subdomain**, or delete the `admin_subdomain` row from `_fd_config` and restart |
| people are signed out whenever they close the browser, although **Session lifetime** is long | **Keep people signed in when the browser closes** (Settings → Authentication, on by default) gives the session cookie an expiry of the session lifetime. Check it is ticked; a sign-in made with "Remember me" unticked (`remember: false`) still ends with the browser. A sign-in made before an upgrade to a version with this setting keeps the cookie it was given: signing in once more fixes it. On a shared or kiosk computer, untick the setting so closing the browser does sign people out |
| with **Share sign-in between applications** ticked (Settings → Authentication), a sign-in on one application does not reach another | the cookie is scoped to the base domain the sign-in happened under, so both hosts must be under the same one: an application reached through an extra base domain, or the server reached by IP address, gets a cookie of its own. Changing the setting signs everybody out, which is expected |
| startup stops with "reading the LLM provider in the configuration file" | the `llm_provider` section (§4.4) is not accepted. The next line says why: an unknown backend, a missing `api_key`, an unknown model setting (the valid names are listed), a model listed twice, or a `default_model` that is not one of the listed models |
| startup stops with "the admin has already added one by that name" | a provider stored in the database has the `name` the file gives its provider. Rename the one in the file, or have the admin rename or remove theirs |
| an admin cannot edit or remove an LLM provider ("set by the server's configuration file") | it comes from `feldspar.toml` (§4.4). Change it there and restart. The admin can add another provider and make that the default |
| installing a module says it "declares itself unsafe … and this server does not allow unsafe modules", or a module's card says it was not loaded for that reason | the module can run programs on the server, and the server process was not started with `FELDSPAR_ALLOW_UNSAFE_MODULES=1` (§8.2, *Unsafe modules*). Set it (a systemd drop-in) and restart: `SIGHUP` does not read it. For `feldspar module install`, set it on that command too |
| `POST /mcp` answers 404 with a valid token | `mcp_enabled` is off, and off means absent (§7.1) |
| MCP calls refused from another machine | `mcp_loopback_only` is on, which is its default |
| a model fit says "the server restarted while this fit was running" | it did. A fit is a spawned job whose only record is its instance row, so boot marks a `fitting` row failed rather than leaving it running for ever (§3.4). Press **Fit** again |
| every read of a table fails with "`estimated_price` of `houses` could not be computed … has no active fit" | a calculated field calls `predict("…")` and its model has no active fit, perhaps because the active one was deleted. Activate a fit on the model's Fits list. A read fails rather than answering null, so a model a field depends on must always have an active fit. A nightly `fit_model` with `activate: if_clean` never deactivates one |
| a fit fails with "the dataset selects more than … rows" | the dataset is over `--model-max-rows` (§8.3). Add a filter to the dataset, or raise the flag |
| the model editor offers only `t_test` and `anova` | the binary was built `--no-default-features`, so the smartcore providers were compiled out (§1). It is a build, not a setting |
| the `stan` provider says "CmdStan was not found" | the server looked where §9.1 says and found none, or found one it refused (too old, not built, a named directory that is not there). The startup log has the same sentence. Under systemd, `~` is `/var/lib/feldspar`, not your home |
| a Stan fit says `queued` for a long time | every chain process the node allows is taken by other fits (§9.2). It starts when one finishes; raise `--stan-max-processes` if the machine has the cores |
| a Stan fit fails with "more than the … allowed (`--stan-max-data-values`)" | the bound data is too large for the ceiling (§9.4). Filter the datasets or raise the flag |
| a Stan fit finishes with "the draws … were not kept" | they were over `--stan-max-draws-bytes` (§9.4). The summary and diagnostics are there; to keep the draws, `thin`, `exclude_variables`, or raise the flag |
| `getModelDraws` refuses with "… numbers" and suggests `thin` | the answer would be over `--stan-max-draws-response` (§9.4). Ask for fewer elements, chains or draws |
| `/analytics/` says "the Analytics UI bundle is not built" | the binary was built with `SC_BUILD_ADMIN=0` or `--no-ui` (§5.3), or `ui/analytics/dist` is missing under the install prefix — a release tarball from before the packaging staged it did not include it; rebuild and reinstall. Rebuild with the variable unset, or run `npm ci && npm run build` in `ui/analytics` for a source tree |
| `feldspar demo analytics` says "the database already has `houses` …" | the demo never touches a table that is there. Use `--replace` to drop and remake its tables, or run it against another database (§8.6) |

### 8.6 Demo data for the Analytics UI

```bash
feldspar demo analytics [--replace] [database flags]
```

makes tables for trying the Analytics UI (`/analytics/`, linked from the admin sidebar):
`neighbourhoods` (5 rows), `houses` (200, a key to `neighbourhoods`, some unsold with no
`price`), `viewings` (a key to `houses`, with dates), `patients` (90) and `measurements` (a key
to `patients`, a blood pressure `before` and `after` a treatment), and `events` (a million rows,
generated by the database in one statement: a few seconds, and about 90 MB on Postgres). The
data is synthetic and generated from a fixed seed, so every run on every machine makes the same
rows, on Postgres or SQLite. It also makes three datasets for the Data explorer — `Houses`,
`Measurements` and `Events` — unless a dataset of that name is already there. It takes the same
database flags as `feldspar serve` and writes where the server would read.

Where the database has PostGIS (§10), it also makes the map demo's `districts` (12 polygons of an
invented city laid over Lyon) and `incidents` (2,400 points with a category and a date), with the
datasets `Districts` and `Incidents`. Like `feldspar serve`, it first tries to install the
extension where its role may. Where PostGIS is not there it makes everything else and says
why:

```
the map demo's tables (`districts`, `incidents`) were not made: geometry needs the PostGIS
extension, … (docs/OPERATIONS.md §10 says how to install PostGIS)
```

Install PostGIS as §10.1 says, then run the demo again with `--replace`.

It refuses to touch a table that is already there, naming it. `--replace` drops and remakes
the demo's six tables — and only those, so anything else in the database, including datasets
and models that read them, is left alone (a dataset over a dropped table reports its error until
the table is back), and the demo's datasets are kept as they are. Run it on a scratch database,
not on one whose `houses` table is yours.

---

### 8.7 Several servers on one database: the message bus

Two or more `feldspar serve` processes against the same database — several
machines behind a load balancer, or a second process on one — each keep caches:
sessions, settings, the catalog, the triggers. The **database holds the state**;
the message bus only tells the others *that* something changed, after commit, so
they re-read it. A message lost is never a wrong answer for long: every server
also re-reads on a backstop timer, and on `SIGHUP` (§6.1).

Choose it per environment with `bus` in `feldspar.toml`:

| `bus` | What it does |
|---|---|
| `auto` (the default) | `notify+poll` on PostgreSQL, `poll` on SQLite |
| `notify` | PostgreSQL `LISTEN`/`NOTIFY` on channel `feldspar_bus` — delivery in milliseconds; one extra connection per server, named `feldspar-bus` in `pg_stat_activity` |
| `poll` | the `_fd_bus` table, read once a second — for a pooler in transaction mode (PgBouncer) that cannot `LISTEN` |
| `redis` | Redis publish/subscribe at `redis_url`, with the `_fd_bus` table behind it (`redis+poll`) — delivery in milliseconds, and no `LISTEN` connection to the database. Never picked by `auto` |
| `off` | nothing between servers: each sees another's change on its backstop timer, as a single server always did |

A single server behaves the same with any setting. The startup log names the
driver (`feldspar: message bus: notify+poll (bus = "auto")`), and the admin
details of `/health/ready` give the driver, whether it is connected and the last
message seen, and under `bus.others` every other live server with its driver and
whether the two hear each other `at_once`, only `through_the_table` (within a
second) or `not` at all. Each time a server had to resync — a reconnect, a gap — is a
`bus_resync` security event (docs/SECURITY_EVENTS.md).

**Give every server and the command line the same `bus`.** The CLI publishes
through the driver its environment names, so a `feldspar user end-sessions` run
from a laptop reaches the servers only if the laptop's `bus` matches theirs. A
server that sees another on a different driver says so once in its log, naming
the other server, and `/health/ready` shows it. `poll` and `notify` do not hear
each other; `redis` and `auto` hear each other through the table, a second late.

#### When Redis is worth having

The default, `notify+poll`, needs nothing besides PostgreSQL, and is enough for
most installations. Use `bus = "redis"` when:

- **the servers reach PostgreSQL through a pooler in transaction mode**
  (PgBouncer), which cannot hold a `LISTEN`. There `auto` would fall back to
  `poll`: a second's delay on every logout and setting. Redis gives milliseconds
  again;
- **there are many servers**, or many writes, and `NOTIFY`'s cost starts to show:
  PostgreSQL takes a lock at commit for each transaction that notifies, and keeps
  one listening connection per server;
- **you already run Redis** and would rather the database did less.

It is not worth adding Redis for two or three servers that connect to PostgreSQL
directly.

```toml
[environments.production]
url       = "postgres://feldspar:secret@db.internal:5432/feldspar"
bus       = "redis"
redis_url = "redis://:redis-password@10.0.0.5:6379"   # or redis://user:password@host:port/db
```

- `redis_url` is read as a secret: it is not logged, not shown in `/health/ready`,
  and an error about it does not repeat it. A missing or malformed `redis_url`
  with `bus = "redis"` stops the process at start with a message.
- Only plain `redis://` over TCP. `rediss://` (TLS) and Unix sockets are refused
  with a message: keep Redis on a private network, or reach it through a TLS
  tunnel (stunnel, a service mesh) listening on a local port.
- Redis holds nothing that must survive: every hint is written to `_fd_bus`
  too, and the servers read the table once a second. Losing Redis costs speed,
  never a change: the servers log it once and reconnect (100 ms, growing to 5 s).
  Persistence and replication of the Redis server do not matter to Feldspar.
- The channel is `feldspar_bus:<id>`, with an id made once for each database (in
  the table `_fd_database_id`), so several installations can share one Redis.
  A copy of a database restored elsewhere keeps the id; the two then hear each
  other's hints, which only makes each re-read a little more often.

What travels: a logout or ended sessions (refused on every server within a
second), a setting written by the admin UI, the CLI or MCP, a table, trigger or
application changed, a workflow run started, and the switches below.

**Switching an application off during an incident.** Stored in the database,
applied by every server within seconds, kept across a restart, and shown above
every admin screen with its reason and an **Undo** button:

```bash
feldspar app disable shop --reason "incident 42"   # every request: 503, Retry-After
feldspar app read-only shop --on                    # reads served, writes refused
feldspar route disable shop /api/export             # one route
feldspar app enable shop                            # and back; --json shows the state
feldspar user end-sessions alice@example.com --revoke-tokens
```

The reason is an internal note: administrators see it, on the command line and in
the security log too, but the 503 a visitor gets only says that the application is
switched off or read-only, or which route is switched off.

Each is idempotent and emits a security event (`app_switch_changed`,
`sessions_revoked`). None of them reaches the admin interface, so an operator
cannot lock themselves out with one.

### 8.8 Running several servers

Several `feldspar serve` processes on one database, behind a load balancer,
serve the same applications and the same admin interface. Each request can go to
any of them; **sessions need no stickiness**, because a session is a row in the
database and a logout reaches every server within a second (§8.7).

**Each server needs:**

- the same `feldspar.toml` environment: the database, `base_domain`, `bus` (and
  `redis_url`), `secure_cookies`;
- **the same `secrets.key`.** Secret fields are encrypted with the key in the
  data directory (§8.2, "Secret fields"), and it is not in the database. Start
  the first server, write a Secret value (or restore a backup), then copy its
  `secrets.key` to the data directory of each other server before starting it.
  Two servers that each made their own key cannot read each other's values;
- the same release. Upgrade them together: the first to start migrates the
  database (§3.1), and an older server must not keep writing to it.

**The load balancer** sends `/health/ready` checks to each server (from the
balancer's address it answers only `200` or `503`), and must pass WebSockets
through (the `Upgrade` and `Connection` headers, and an idle timeout long
enough for a socket that is quiet for minutes), since live updates, presence,
Observe and the admin chat use them. A socket stays on the server it opened on;
when it reconnects elsewhere the page resubscribes there. The balancer should
pass the visitor's address on as the server expects (§8.2, "Visitor addresses
and locations"). TLS can end at the balancer or on each server.

**What is shared**, because it is in the database:

- sessions, users, settings, tables, views, triggers and applications — a change
  on one server is heard by the others and re-read (§8.7);
- jobs that must run once — scheduled triggers, automated backups, scheduled
  pages — take a lease in the database, so one server runs each, and another
  takes over within a minute when that server stops;
- the workflow queue: a run started on one server may be run by another;
- live updates: a row written or a value published on one server reaches the
  pages open on every server;
- an admin chat turn can be rejoined, or stopped, from any server; a target
  build can be cancelled from any server.

**What is not shared**, because it is on one server's disk:

- **file stores on the local disk** (and the git clones of git-backed stores).
  A file uploaded through one server is only on that server. Until stores on
  object storage exist, put the store directories (and `SC_DATA_DIR`'s
  clones) on a shared file system that every server mounts at the same path, or
  send the traffic that touches them to one server;
- **installed modules**: install a module on every server, with the same
  `--modules-dir`, and restart them;
- **the IDE's terminal, its language server, and local target builds** run as
  processes on the server that started them, and work on that server's copy of
  the application's files;
- CmdStan and the Stan compile cache, the Python virtual environment and the
  headless browser are per server; install them on each that needs them.

**Sticky sessions are needed only for those.** Where you use the IDE or local
builds, send the admin host (the admin subdomain, or whatever host serves the
IDE) to one server, or make the balancer sticky for it. An application whose
files are in a local-disk store needs the same for its own host, unless the
store is on a shared file system. Every other application can go to any server.

## 9. Bayesian models with Stan

A model whose provider is **Stan** is a Stan program the administrator wrote, compiled and
sampled by [CmdStan](https://mc-stan.org/docs/cmdstan-guide/) on the server. Nothing of
CmdStan is linked into `feldspar`: it is a directory, a `make` and a C++ compiler, found at
run time, so both artifacts of §1 can fit Stan models and whether *this host* can is decided
by what is installed on it. A host with no CmdStan runs everything else; the `stan` provider
is listed saying why it is unavailable.

### 9.1 Installing CmdStan

What the host needs, beside the server:

| | Needed for | Size |
|---|---|---|
| CmdStan **2.33 or newer** | every Stan model | about **1.2 GB** built (2.40.0) |
| `make` and `g++` (or `clang++`) | compiling each program | Debian's `build-essential` |
| memory | the build, and each compile | **1–2 GB per job** |

`feldspar cmdstan` does the install, from a shell, on purpose — the server never downloads
or builds anything on its own:

```bash
sudo apt install build-essential                 # make and g++
feldspar cmdstan install                         # the latest release, into ~/.cmdstan, make -j1
feldspar cmdstan install --version 2.40.0 --dir /srv/cmdstan --jobs 2
feldspar cmdstan status                          # what the server will find, and whether it can compile
```

`install` downloads the release tarball from GitHub, unpacks it into `<dir>/cmdstan-<version>`
and runs `make build`. That takes several minutes, and **`--jobs` defaults to 1** because
each job takes 1–2 GB: on a host with `systemd-oomd`, a parallel build can have the whole
session killed rather than fail. An install that fails or is interrupted removes what it had
unpacked. `status` exits non-zero when Stan cannot be used, so a provisioning script can test
for it.

**Where the server looks**, first match wins:

1. `--cmdstan DIR` (or `cmdstan = "DIR"` in the environment, §4.2);
2. `$CMDSTAN`;
3. the newest `~/.cmdstan/cmdstan-*` — where `feldspar cmdstan install` and cmdstanpy's
   `install_cmdstan` both put one, so an existing install is picked up.

A directory named by 1 or 2 that is missing, not a CmdStan, not built or older than 2.33 is
**refused by name**, not stepped over for the one in `~/.cmdstan`: a fit on a version nobody
chose is worse than a provider that says what is wrong. The server says at startup what it
found:

```
feldspar: Stan models will use CmdStan 2.40.0 at /var/lib/feldspar/.cmdstan/cmdstan-2.40.0 (the newest under ~/.cmdstan), up to 4 chain process(es) at once, compiling into /var/lib/feldspar/stan-cache
feldspar: Stan models are unavailable: CmdStan was not found — …
```

**Under the systemd unit of §2.4**, `~` is the service account's home, `/var/lib/feldspar`,
and that is the only directory the server may write. So install CmdStan *as* the service
account, where the server looks by default and where it can write:

```bash
sudo -u feldspar -H feldspar cmdstan install
sudo -u feldspar -H feldspar cmdstan status
```

A CmdStan installed under your own home is invisible to the unit (`ProtectHome=true`). One
installed elsewhere as root (`--dir /opt/cmdstan`) works if it is complete — it is only read
at run time — but must be named with `cmdstan` in the file, and upgrading it is then yours to
do. Upgrading CmdStan is an install of the new version beside the old one; the server takes
the newest at its next start, and every program is recompiled on its next fit, because the
CmdStan version is part of the compile cache's key.

### 9.2 The process budget

Every chain of every fit is **one CmdStan process**, and every chain process on the node
draws from one budget: `--stan-max-processes` (default: half the available CPUs, at least
one). A fit's own `parallel_chains` setting caps it further. A chain waiting for the budget
leaves its fit saying `queued` in the model editor; nothing is refused.

A chain is single-threaded (the server compiles without `STAN_THREADS`), so the budget is
roughly the cores Stan may keep busy. The default leaves half of them for the server, the
database and whatever else is on the host; a host that does little but fit models can raise
it.

Fits are jobs, as every model fit is (§8.3): a fit survives the browser, not a restart. The
chains are killed with the server (they are its children, in their own process group, with a
parent-death signal on Linux), the instance is marked failed at the next boot, and the next
boot removes their scratch directories. A running Stan fit **can** be cancelled from its
instance screen, from any node, and `max_runtime_minutes` in its configuration stops one that
runs too long.

### 9.3 The compile cache

A Stan program is compiled to a native executable — a C++ compile, **about a minute and
1–2 GB of memory** — once per node, and kept in `--stan-cache-dir` (default
`stan-cache` in the platform's data directory, `/var/lib/feldspar/stan-cache` under the unit).
An entry is keyed by the SHA-256 of the program and every file it includes, the CmdStan
version and the compile options, so editing any of them, or upgrading CmdStan, is a new entry,
and two models running the same program share one. An entry is a few megabytes (2.5 MB for the
radon model).

**One compile at a time per node**: a second fit of the same program waits for the first
compile and then finds it cached; a fit of another program waits its turn. The **Compile**
button in the model editor warms the cache without fitting.

Nothing prunes the cache — old entries are only disk. Deleting the directory, or any entry in
it, is always safe while no compile is running: the next fit recompiles. A compile interrupted
by a restart leaves a `*.building-*` directory that the next boot removes.

**Formula models** (the `bayesian_regression` provider, `y ~ x + (1 | g)`) generate their
program, and the program depends only on the model's **structure**: the family and links,
which linear predictors there are, whether each has an intercept and an offset, how many
group-level blocks and whether each is correlated, the response's addition terms. Column
names, the number of predictors, groups and levels, and every prior's numbers are data. So
`price ~ area + (1 | county)` and `log_radon ~ floor + region + (1 + floor | county)` are one
executable, and a node compiles each structure once, whoever writes it and whatever their
columns are called. On a typical installation that is a handful of entries in total. The
generated program's header names the generator version and the structure, so an entry read
off disk says what it is. A feldspar upgrade that changes the generator (its version is in
that header) makes a new set of entries, compiled again on each structure's first fit after
the upgrade. To keep the first fits from waiting their minute in **Compiling**, warm the cache
on each node after an install or an upgrade:

```sh
feldspar stan warm                      # every R1 family, three common shapes each
feldspar stan warm --family poisson     # only some families (repeat --family)
feldspar stan warm --list               # what it would compile
feldspar stan warm --stan-cache-dir DIR # a server started with --stan-cache-dir
```

It compiles one program at a time (39 in all, half a minute or so each), into the cache
directory the server uses by default, and says of each whether it was already there. A second
run compiles nothing. Run it with the same `--cmdstan` the server uses, because the cache is
keyed by the CmdStan version. The
formula editor has no Compile button and shows no cache state, on purpose: whether a structure
happens to be compiled must not steer which model an admin writes.

### 9.4 How big a fit can get

Four ceilings, each a server flag because each is about this host's memory, and each refused
**by name** — the message names the flag:

| Flag | Default | What it bounds | Over it |
|---|---|---|---|
| `--model-max-rows` | 200 000 | rows one dataset (the main one, or a related one) may select | the fit fails before anything is read (§8.3) |
| `--stan-max-data-values` | 20 000 000 | numbers in the bound data file, all variables together | the fit fails before compiling, naming the largest variables; **Preview data** says so too |
| `--stan-max-draws-bytes` | 1 GB | draws a fit may store in `_fd_model_draws` | refused before sampling when the size can be computed from the program; otherwise the fit finishes, **keeps its summary and diagnostics**, and discards the draws with a warning |
| `--stan-max-draws-response` | 2 000 000 | numbers in one `getModelDraws` answer | the request is refused with the arithmetic, suggesting `thin` or fewer elements |

And one that is a trade rather than a ceiling: **`--stan-summary-max-elements`** (default
1 000). A generated quantity with more elements than this — a `y_rep` over every row — is not
summarised when the fit finishes; the model editor summarises it on demand from the stored
draws. `0` summarises every generated quantity on demand. On demand needs the draws: a
generated quantity over the ceiling whose draws are not kept (§9.5) is not read back from
CmdStan at all.

### 9.5 Where the draws live, and what they cost

A posterior is its draws, and they are rows: **`_fd_model_draws`**, one row per element per
chain, the iterations as a JSON array, in the primary database. They are written in the same
transaction that marks the instance fitted and deleted with it, so every node reads them, and
a fitted instance always has all of them.

That makes them the largest thing a Stan user adds to the database. **About 12 bytes per
number** is the rule of thumb: the radon model (4 chains × 1 000 draws × ~1 100 elements) is
about 50 MB per fit, and a program that saves a 50 000-element `y_rep` is 100 times that.
Three ways to keep it down, all in the model's configuration:

- `thin`, or fewer `iter_sampling`;
- `exclude_variables`: variables whose draws are not kept (their summary is);
- `keep_draws: false`: keep the summary and the diagnostics, computed from every draw, and
  discard the draws. The traces and histograms are then unavailable, and write-back works
  from the summary.

And one habit: **delete old instances.** Every fit is an instance, and an instance keeps its
draws until it is deleted. `SELECT pg_size_pretty(pg_total_relation_size('_fd_model_draws'))`
is the number to watch.

While a fit runs, CmdStan writes its CSVs to a **scratch directory** under the system
temporary directory (`feldspar-stan/`; the unit's private `/tmp`). It is about the size of
the draws as text, is removed when the fit ends, and a boot removes any a crash left behind.

### 9.6 The raw run, and backups

A model may also name a **runs store** — a file store — in its configuration. Then each fit
publishes CmdStan's own output there, under `<runs_dir>/<model>/<instance id>/`: the program
as fitted, `data.json`, the coordinates, the sampler's configuration, and each chain's CSV,
gzipped, with its log. That is what **Download run** zips for `cmdstanpy.from_csv` and the
exact reproduction of the run. It is optional, and without it Download run builds per-chain
CSVs from `_fd_model_draws` instead.

In a git-backed store, a `.gitignore` of `*` is written into `runs_dir` on first use, so
megabytes of CSV never become a commit. Deleting an instance deletes its run directory.

**Backups** include models, instances and **all** of their draws, which is right — an
instance without its draws is half an instance — and is where the size of `_fd_model_draws`
shows up (§9.5). Raw run directories are in a file store, and a file store's backup is the
store's own: a local directory's is your filesystem backup, a git store's is its remote. An
instance whose run directory has gone (a store restored without it, a directory deleted by
hand) still reads its draws and summary; its Download run falls back to the table, with a
`README.txt` saying why.

### 9.7 Security

A Stan program is admin-authored and **compiles to native code that the server runs**. So
writing to the file store a model's program lives in is a way to change what a fit computes —
the same trust as editing a code trigger's body, and the same people should have it. What the
program cannot do is reach past Stan:

- it cannot bring C++ of its own: programs are compiled without `--allow-undefined`, with no
  administrator-supplied `CXXFLAGS`, and `make` is given only the server's own target and
  include path;
- its `#include`s resolve only inside its own file store, laid out in the compile's own
  directory;
- every CmdStan process runs with a **scrubbed environment** — `PATH`, `HOME`, `TMPDIR`,
  `CMDSTAN`, `CXX` and CmdStan's `STAN_*` variables, nothing else — so it inherits no database
  URL, no password and no API key from the server;
- it reads its data from a file the server wrote and writes CSVs the server reads; it has no
  database connection.

Fits, compiles, draws, write-back and **Download run** are admin-only, as every model
endpoint is.

---

## 10. Geometry with PostGIS

Geometry fields (a point, a line, a polygon or their multi variants, in WGS84 longitude and
latitude), importing GeoJSON, Shapefiles and GeoPackages, and the `Geo.…` formula functions all
need **PostgreSQL with the PostGIS extension** in Feldspar's database. Everything else works
without it: a geometry field is then refused with a sentence saying why, and so is a dataset
formula that calls a `Geo` function. SQLite has no geometry (SpatiaLite is out of scope).

### 10.1 Installing it

PostGIS is a package for the PostgreSQL server, matching its major version:

```sh
sudo apt install postgresql-17-postgis-3      # Debian 13; postgresql-16-postgis-3 on Ubuntu 24.04
```

Installing an extension **into a database** needs a superuser, which Feldspar's role should not
be. So add it once, as `postgres`:

```sh
sudo -u postgres psql -d feldspar -c 'CREATE EXTENSION IF NOT EXISTS postgis'
```

On every start the server looks for it, and tries `CREATE EXTENSION postgis` itself when its role
may (a superuser, or an installation that marked the extension trusted). It says which it found:

```
feldspar: PostGIS 3.5.2; geometry fields are available
feldspar: geometry fields are unavailable: geometry needs the PostGIS extension, which this
          PostgreSQL server has but this database does not; a superuser can add it with
          CREATE EXTENSION postgis
```

Beside the extension the server creates three SQL functions of its own, `_fd_utm_srid`,
`_fd_square_cell` and `_fd_hex_cell`, which `Geo.squareCell` and `Geo.hexCell` call. PostGIS's
own table `spatial_ref_sys` is not listed among the tables.

A database **connection** (§5.0 of the design) can hold geometry too when its database has
PostGIS; the server only looks, and never installs anything in a database that is not its own.

### 10.2 Coordinate systems and datum grids

Geometry is stored in WGS84. An imported file in another coordinate system — a Shapefile's
`.prj`, a GeoPackage's EPSG code, an old GeoJSON `crs` member — is reprojected by PostGIS, so no
projection library is needed beside it. How accurately depends on the transformation data PROJ
has: without a datum grid, British National Grid is converted with no datum shift and lands
about 100 m from where it should. For metre accuracy install the grids (`apt install proj-data`
has some; `projsync --all` downloads the rest) or let PROJ fetch them (`PROJ_NETWORK=ON` in the
PostgreSQL server's environment).

### 10.3 For the test suite

The tests that need PostGIS clone their database from a template that already has it, since the
test role is not a superuser either. Make it once:

```sh
sudo -u postgres createdb -O <test role> feldspar_postgis_template
sudo -u postgres psql -d feldspar_postgis_template -c 'CREATE EXTENSION postgis'
```

Without it those tests print `skipped: this test needs PostGIS…` and pass. Among them are
the map demo's test in `sc-cli` and milestone A5's definition of done in `sc-server`.
`SC_TEST_POSTGIS_TEMPLATE` names another template (§5.4).

### 10.4 The base map

The Analytics UI draws map layers over a base map: a [MapLibre style](https://maplibre.org/maplibre-style-spec/)
fetched by the browser. It is set on the Analytics UI's own **Settings** page (the **Settings**
button in its header, `/analytics/#/settings`), under **Base maps** — not on the admin UI's
settings screen. Only an admin on the admin host sees the page:

| setting | default | |
|---|---|---|
| Base map style | `https://tiles.openfreemap.org/styles/positron` | for a light page |
| Base map style (dark) | `https://tiles.openfreemap.org/styles/dark` | for a dark page; empty uses the light one |
| Other map hosts | empty | comma-separated origins the style's tiles, fonts or icons come from, when not the style's own host |

[OpenFreeMap](https://openfreemap.org) needs no account or key. The browser fetches the style,
tiles, fonts and icons straight from the host, never through Feldspar. The Analytics UI's
Content-Security-Policy allows the hosts these settings name and no others. So a style whose
tiles are on a second host draws an empty base map until that host is added under *Other map
hosts*. A value that is not an `http` or `https` URL is refused when it is saved.

**Reference layers.** A Map workspace can draw a tile or map service (satellite imagery, a
cadastral map) under its layers. Its host must be allowed in the same way: the workspace says
when it is not, and **Allow it** adds the host to *Other map hosts* — what an admin would type
there — after which the page is reloaded so the browser applies the new policy. Remove the host
from *Other map hosts* to stop it again.

**Without internet access**, or to keep map views off a third party, leave both styles empty.
The layers are then drawn on a plain background, and labels are left off, because the fonts
come from the base map. Or serve a style and its tiles yourself (for example with
[Martin](https://martin.maplibre.org) or a PMTiles file behind a web server) and name its URL.

## 11. Vectors with pgvector

A **vector field** holds an embedding: a fixed number of floats (`vector(1536)`), which a read can
order its rows by the cosine distance to — `?nearest=embedding.[0.1,…]` or
`?nearest=embedding.some text` in REST, `nearest: { field, to }` in GraphQL. On **SQLite** this
needs nothing: a vector is stored as a blob of 32-bit floats and the distance is computed by a
function the driver registers, for every row of the table — so a nearest read of a SQLite table
of more than 50,000 rows is refused. On **PostgreSQL** it needs the **pgvector** extension in
Feldspar's database, and an HNSW **vector index** (a constraint on the table's Constraints tab)
answers a nearest read without reading every row.

### 11.1 Installing it

pgvector is a package for the PostgreSQL server, matching its major version:

```sh
sudo apt install postgresql-17-pgvector      # Debian 13; postgresql-16-pgvector on Ubuntu 24.04
```

It is not a *trusted* extension, so adding it to the database needs a superuser, once:

```sh
sudo -u postgres psql -d feldspar -c 'CREATE EXTENSION IF NOT EXISTS vector'
```

On every start the server looks for it, and tries `CREATE EXTENSION vector` itself when its role
may. It says what it found:

```
feldspar: pgvector 0.8.0; vector fields are available
feldspar: vector fields are unavailable: vector fields need the pgvector extension, which is not
          installed on this PostgreSQL server; install the `postgresql-17-pgvector` package …
```

Without it, everything else works and a vector field is refused with that sentence.

### 11.2 Embeddings

A vector field can be **computed**: its `embed_from` attribute is a formula over the row (such as
`title + " " + body`), and its text is embedded on every insert, and on every update that
changes a field the formula reads, by the field's `embed_model` of its `embed_provider` (blank
for the default LLM provider). The provider must be OpenAI or OpenAI-compatible (Ollama, vLLM,
llama.cpp, OpenRouter): Anthropic has no embedding endpoint. A write whose embedding cannot be
computed fails, naming the field. The rows a table had before the field was added are filled in
by the **`embed_rows`** action — run it once from a trigger after adding the field, or on a
schedule. The field's dimensions must be the model's output size (1536 for
`text-embedding-3-small`).

### 11.3 Columns an app made itself: `halfvec`, `sparsevec`

An app may make its own pgvector columns with SQL. Feldspar reads them as fields:

- **`halfvec(n)`** (16-bit elements, half the storage of `vector(n)`) is a vector field like any
  other: an array of numbers through REST and GraphQL, ordered by `nearest`, embedded from
  `embed_from` when it has one, and indexed with `halfvec_cosine_ops`. Values are rounded to
  the nearest half-precision number when they are stored, and a number past ±65504 is refused.
  It is not offered in the type picker: a field made in feldspar is a `vector`.
- **`sparsevec(n)`** is read and written as the text Postgres prints (`{1:1.5,4:2}/5`).
- Any other type feldspar has no codec for (`interval`, `inet`, arrays, …) is read and written
  as its text too.

A backup writes vector, `halfvec` and `sparsevec` values compactly, as base64 of their binary
form tagged with what it is (`f32le:…`, `f16le:…`, `sparse:5:…`): about a fifth of the size of
their decimal text, half of it after compression. A restore reads that and the older spellings
(an array of numbers, the `sparsevec` text) and recreates the columns with their types. A
backup with vector values cannot be restored by a feldspar older than 0.1.1.

### 11.4 For the test suite

The tests that need pgvector clone their database from a template that already has it:

```sh
sudo -u postgres createdb -O <test role> feldspar_pgvector_template
sudo -u postgres psql -d feldspar_pgvector_template -c 'CREATE EXTENSION vector'
```

Without it those tests print `skipped: this test needs pgvector…` and pass.
`SC_TEST_PGVECTOR_TEMPLATE` names another template (§5.4).

---

## 12. The Docker image

`deploy/docker` holds a production image, a compose file and the seccomp profile it
runs under. It is for a host that runs containers rather than services; it is not a
fourth way to get the executable onto a host, and nothing in §2–§3 needs it.

- **Where it is.** From 0.1.9, each release is on Docker Hub as
  `saltcorn/feldspar:X.Y.Z`, and the newest as `saltcorn/feldspar:latest` (§13.1).
  §12.1 runs it; nothing else is needed. Building it yourself from `deploy/docker`
  (§12.2) gives the same image.
- **x86_64 only.** The image is `linux/amd64`. On an ARM host (Graviton, Apple
  silicon) it runs under emulation at best; install with §2 there instead.
- **What is in it.** One released x86_64 tarball from the bucket, the one the
  Dockerfile's `RELEASE_VERSION=` names (`feldspar-X.Y.Z-linux-x86_64.tar.gz`), checked
  against its `.sha256` and unpacked at `/opt/feldspar`. It is not built from source.
  Each release writes its own version there, so the Dockerfile at tag `vX.Y.Z` builds
  `X.Y.Z` and the one on `main` builds the newest release. Chromium for
  `view_app` and PDFs, Node and npm from NodeSource, git and `tini` are installed with it.
  So are Liberation and Noto with CJK (§2.5), which add about 140 MB: Debian 13's
  `Installed-Size` for `fonts-noto-core`, `fonts-noto-mono` and `fonts-noto-cjk` is
  135 MB, beside 4 MB for `fonts-liberation`.
- **The base** is Docker Hardened Images' Debian 13 (`dhi.io/debian-base`, the `-dev`
  variant, which has apt). Only building the image needs it, and pulling it needs a
  free Docker account: run `docker login dhi.io` once before the first build. Running
  the published image does not.
- **How it runs.** As uid 10001, never root, on plain HTTP port 8080. The only writable
  path is the `/var/lib/feldspar` volume (file stores, npm's cache, the secrets key).
  Everything else can be read-only.
- **TLS is the proxy's.** The image sets `FELDSPAR_SSL_MODE=proxy` (README §7, HTTPS):
  the public URLs are `https://`, the session cookie is `Secure`, no certificate is
  ordered, and the admin UI has no SSL / TLS tab. Put a TLS-terminating proxy in front
  that sends the base domain **and** `*.<base domain>` to port 8080.

### 12.1 Running the published image

All you need is Docker and an x86_64 host. You don't need a checkout of this repository or
a Docker login. The commands below use `:latest`. To stay on one release until you choose
to upgrade, use its version (`saltcorn/feldspar:0.1.9`) everywhere instead.

**1. A database.** PostgreSQL 13 or newer. To use one you already run, create a user and
a database for Feldspar (§3.1) and skip to step 2. To run one in a container instead, on
a network of its own that the Feldspar container will join:

```bash
docker network create feldspar
docker run -d --name feldspar-db --network feldspar --restart unless-stopped \
  -e POSTGRES_USER=feldspar -e POSTGRES_DB=feldspar -e POSTGRES_PASSWORD=change-me \
  -v feldspar-db:/var/lib/postgresql/data \
  postgres:17
```

Replace `change-me` with a password of your own, here and in step 3.

**2. The image, and the seccomp profile it runs under.** The profile lets Chromium keep its
sandbox (§12.3). It comes from the image itself, so it always matches the release:

```bash
docker pull saltcorn/feldspar:latest
docker run --rm --entrypoint feldspar saltcorn/feldspar:latest seccomp-profile > feldspar-seccomp.json
```

**3. Feldspar.** Arguments after the image name are `feldspar serve` flags. Set
`--base-domain` to your domain: applications are served at `<subdomain>.<base domain>`,
and the admin UI at the base domain itself.

```bash
docker run -d --name feldspar --network feldspar --restart unless-stopped \
  -p 8080:8080 -v feldspar-data:/var/lib/feldspar \
  --security-opt seccomp=feldspar-seccomp.json --security-opt no-new-privileges:true \
  --cap-drop ALL --read-only --tmpfs /tmp --shm-size 512m \
  -e PGHOST=feldspar-db -e PGUSER=feldspar -e PGDATABASE=feldspar -e PGPASSWORD=change-me \
  saltcorn/feldspar:latest --base-domain example.com
```

If the database container is still starting, the log first shows `error: migrating
database … error connecting to server` once or twice. Feldspar exits, and
`--restart unless-stopped` starts it again until the database answers.

With a database outside Docker, leave out `--network feldspar` and the `PG*` variables,
and pass `-e DATABASE_URL=postgres://feldspar:…@db.internal/feldspar` instead.

**4. A TLS proxy in front.** Feldspar serves plain HTTP on port 8080 and expects HTTPS to
be terminated in front of it. Send the base domain **and** `*.<base domain>` to that port
(README §7). Then open the base domain and create the first user. Whoever gets there
first becomes the admin (§2.6), so do this straight away.

To check on it:

```bash
docker logs -f feldspar                        # the server's log
curl -fsS http://127.0.0.1:8080/health         # what the image's healthcheck asks
docker exec feldspar feldspar --version        # which release is running
```

**Updating.** A container keeps the image it was started from, so `:latest` changes only
when you pull it. On the first start after an update, the server upgrades the database.
There is no way back to the old image after that except restoring a dump, so take one
first. Then pull, write the profile again, and recreate the container with the same
command as step 3. The `feldspar-data` volume and the database are kept:

```bash
docker exec feldspar-db pg_dump -U feldspar feldspar > feldspar-$(date +%F).sql
docker pull saltcorn/feldspar:latest
docker run --rm --entrypoint feldspar saltcorn/feldspar:latest seccomp-profile > feldspar-seccomp.json
docker rm -f feldspar
docker run -d --name feldspar … saltcorn/feldspar:latest --base-domain example.com   # as in step 3
```

### 12.2 Building it yourself, with compose

`deploy/docker/compose.yml` builds the image from this repository and runs it beside its
own PostgreSQL:

```bash
docker login dhi.io
cp deploy/docker/env.example deploy/docker/.env      # set FELDSPAR_BASE_DOMAIN, POSTGRES_PASSWORD
docker compose -f deploy/docker/compose.yml up -d --build
```

Then open the base domain and create the first user (§2.6: whoever gets there first
becomes the admin).

To update, take a `pg_dump` first (§3.1), then pull the repository and rebuild. A new
release changes the Dockerfile's `RELEASE_VERSION=` line, so the build downloads that
release. `--pull` also picks up the base image's security updates. The volume and the
database are kept:

```bash
git pull
docker compose -f deploy/docker/compose.yml build --pull
docker compose -f deploy/docker/compose.yml up -d
```

### 12.3 Configuration

**The database** comes from the environment: `DATABASE_URL`, or `PGHOST`, `PGPORT`,
`PGUSER`, `PGPASSWORD`, `PGDATABASE`. The compose file uses the `PG*` variables and its
own `postgres:17`. To keep the password out of `docker inspect`, mount a `feldspar.toml`
instead (for example as a Docker secret) and point `FELDSPAR_CONFIG` at it. Do not add
`--environment` to the command line: naming an environment makes the file outrank the
variables (§4.3).

**Server flags** go after the image name, because the entrypoint is `feldspar serve
--bind 0.0.0.0:8080`. The compose file passes `--base-domain` this way.

**The seccomp profile.** Chromium keeps its sandbox, and the server never starts it
without one. The sandbox needs to create a user namespace, which Docker's default
seccomp profile forbids. `deploy/docker/seccomp.json` is Docker's default profile with
one entry added that allows `clone`, `unshare` and `chroot`. It needs no change on the
host, only a run flag. The compose file already uses it, and §12.1 gets it from the
image (`feldspar seccomp-profile`).

Without the profile the server still starts and serves everything else. It logs
`view_app is unavailable`, with the flag to add, and the coding agent cannot look at
the applications it builds. On an Ubuntu 23.10+ host with AppArmor's restriction on
unprivileged user namespaces switched on, `--security-opt apparmor=unconfined` may also
be needed. This has not been tested.

**Claude Code in the IDE** (Settings → Development, or the onboarding's Generative AI →
Claude Code) runs a `claude` program on the server, which the image does not ship. Install it into
the running container with Claude Code's native installer:

```bash
docker exec -it feldspar sh -c 'curl -fsSL https://claude.ai/install.sh | bash'
docker exec feldspar /var/lib/feldspar/.local/bin/claude --version   # check it runs
```

The image's home directory is the `/var/lib/feldspar` volume, so the installer puts `claude` in
`/var/lib/feldspar/.local/bin`. The installer warns that this directory is not on `PATH`; that
does not matter. The server looks there without any setting, so Settings →
Development → Claude Code should show it as Ready. Because it is on the volume, it survives pulling
a new image and recreating the container, and its own updater can replace it. Sign-ins made with
`/login` in the IDE are kept on the volume too. `npm install -g` does not work here: it writes to
`/usr`, and the server does not run as root.

**Sessions run in the server's process.** The image keeps `runner` at its default,
`"in-process"`: IDE terminals, the coding agent's commands and unsafe modules' scripts are
children of the server, with no separation from it beyond the container's own limits (§15.4
describes the separate runner a `feldspar setup` server has).

**The other flags** in §12.1 are the hardening the image is built for:
`--cap-drop ALL`, `no-new-privileges`, and `--read-only` with `--tmpfs /tmp` (the volume
is the only writable path). `--shm-size 512m` is there because Chromium keeps its shared
memory in `/dev/shm`, and Docker's 64 MB default is too small for a page of any size.

---

## 13. Making a release

For whoever publishes feldspar, not for an operator installing it.

### 13.1 Building and publishing

`scripts/build-static.sh` builds the release tarball in a checkout, checks it, and with
`--release X.Y.Z` publishes it as that version:

```bash
scripts/build-static.sh                     # dist/feldspar-<version>-<target>.tar.gz and its .sha256
scripts/build-static.sh --release 0.1.1     # ...as release 0.1.1: commit, tag, build, push, upload
```

(The name is older than what it builds: the first release was a statically linked
binary. It is now the one dynamically linked artifact with its own CPython and glibc.)

| Flag | Effect |
|---|---|
| `--docker` | build in a container with a pinned Rust and Node (`scripts/static-build.Dockerfile`), on Debian 12 (`rust:<version>-bookworm`). The default when docker with buildx is present, because it does not depend on what this machine has installed. The pinned CPython (§13.2) is downloaded into the container and linked there |
| `--native` | build with this machine's toolchain. Needs the target added to rustup, clang/libclang, cmake, a C compiler, `curl`, `patchelf`, `ldd` and, unless `--no-ui`, node and npm. It links and bundles this machine's glibc, so its hosts need at least that glibc (the script warns when it is not 2.36). It builds in `target/linux-python` |
| `--target aarch64-unknown-linux-gnu` | the other supported target, built on an aarch64 machine: the module runtime's V8 snapshot is made on the build machine. The **musl** targets are refused by name: V8 reaches this build as `rusty_v8`'s prebuilt static archive, which upstream publishes for gnu, darwin and Windows only |
| `--prefix PATH` | the absolute directory the release will be installed to, compiled into the binary. The published release is `/opt/feldspar`, which `scripts/install.sh` assumes |
| `--no-ui` | skip the five front-end bundles (`SC_BUILD_ADMIN=0`), so no Node toolchain is needed — and the artifact has no admin UI, no IDE, **no Saltcorn UI**, no builder and no Analytics UI (§5.3) |
| `-j N` | how many cores to use: `N` cargo jobs (`--docker` or `--native`) and `N` smoke test containers at a time (§13.3). `-j1` uses the least memory, for when something else is running. Without it, a `--docker` build runs one job per core, or fewer where there is not 1 GiB of available memory for each (never fewer than 4 for that reason); a `--native` one runs the 4 of `.cargo/config.toml`, and the smoke test one container per performance core |
| `--no-verify` | skip the post-build checks: the binary links `libpython3.13.so.1.0` from `$ORIGIN/../python/lib`, the `.glibc` copies have the bundled loader and `DT_RPATH`, and the smoke test of §13.3 |
| `--no-docker-image` | publish without building or pushing the Docker image (below) |

**The version between releases.** After releasing `X.Y.Z`, the workspace version is
`X.Y.(Z+1)-dev`: after 0.1.1, `Cargo.toml` says `0.1.2-dev`. That is a SemVer pre-release
of the next patch release, ordered between the two (`0.1.1 < 0.1.2-dev < 0.1.2`), and it is
what a build from a checkout reports (`feldspar --version`, Settings → System). The next
release may be 0.1.2, or a minor or major one such as 0.2.0.

**Which versions may be released.** `X.Y.Z` (digits, no `v`, no `-rc1`) is either new or
already tagged. A **new** version (no `vX.Y.Z` tag) must be the same as or newer than the
version in `Cargo.toml` (`[workspace.package]`) without its `-dev` suffix, the newest
`vX.Y.Z` git tag and the newest version in the bucket's `versions.txt`. A **tagged**
version may always be published at its tag, unless this architecture of it is
*finished*: its `feldspar-X.Y.Z-linux-<arch>.tar.gz.sha256` is in the bucket and
`versions.txt` lists it. A finished version is never replaced (`scripts/revoke-release.sh`,
§13.1.1, takes one back out). The checkout must have no uncommitted changes. All of this
is checked, after a `git fetch --tags`, before anything is built.

**A release that failed** — in the build, the push, or an upload that R2 still refused
after its retries — is finished by **running the same command again**, wherever the
checkout now is. Nothing needs a new version number. Every bucket call is tried 4 times,
10 s, 20 s and 30 s apart (`RELEASE_ATTEMPTS`, `RELEASE_RETRY_DELAY`), since R2 now and
then answers with a 500 that a second try does not get, and a run that still fails prints
the command to run. From the branch the release moved on to `X.Y.(Z+1)-dev`, the run
*resumes* the release at its tag: it commits nothing and leaves the branch where it is,
pushes the tag if it is not on the remote, and publishes. If `dist/` still has the
tarball that run built (its name carries the commit), and the tarball still matches its
`.sha256` and was built with the same options (`<tarball>.options`), it is uploaded as it
is. Otherwise the tag is checked out in `target/release-src-vX.Y.Z` and built there with
**its own** `scripts/build-static.sh`, so that a version is built with the pins its tag
has, not with the branch's. That checkout is removed afterwards. When a newer version is
already listed, the resumed one goes up under its versioned name only: the latest names,
`latest.txt` and `install.sh` stay the newer one's.

**A new version** is released from a branch (normally `main`) that is level with or ahead
of its upstream. Before the build, the script sets `X.Y.Z` in `Cargo.toml` and in
`Cargo.lock`'s workspace packages, sets `X.Y.Z` as the release `deploy/docker/Dockerfile` installs (its
`RELEASE_VERSION=` line), commits the three files as `Release X.Y.Z`, and tags that
commit `vX.Y.Z` (an annotated tag). When all three already say `X.Y.Z`, there is nothing
to commit and the tag goes on `HEAD`. The `-dev` commit leaves the Dockerfile at `X.Y.Z`:
it must name a published release. After the build and its checks pass, the script commits the next development
version as `Start X.Y.(Z+1)-dev`, and pushes the branch (now at that commit) and the tag
(at the release commit) in one atomic `git push`, **before** any upload: a tag whose
tarball is not up yet is put right by running the command again, while a published
tarball whose commit is not on the remote would not be. A refused push takes the `-dev`
commit back off and uploads nothing. A build or push that fails leaves the release commit
and tag local with `HEAD` at the tag; run the same command again, which builds there and
finishes the release, or drop them (`git tag -d vX.Y.Z && git reset --hard HEAD~1`, as the
script prints).

**Another architecture of the same version** is built on its own machine, at the tag:

```bash
git fetch --tags && git checkout v0.1.1
scripts/build-static.sh --target aarch64-unknown-linux-gnu --release 0.1.1
```

At a commit already tagged `vX.Y.Z` (and already on the remote) the script commits and
tags nothing; it builds, makes sure the tag is on the remote, and publishes this
architecture. (Run from a branch instead of the tag, it resumes the release at the tag,
as above.)

**What is uploaded**, to the Cloudflare R2 bucket `feldspar-latest-static`, served as
`https://feldspar-latest-static.saltcorn.com`, in this order:

| Object | What it is |
|---|---|
| `feldspar-X.Y.Z-linux-x86_64.tar.gz` | this version, kept: what `install.sh --version X.Y.Z` fetches |
| `feldspar-linux-x86_64.tar.gz`, `.sha256` | the latest release, under its version-less name; each release overwrites it |
| `feldspar.tar.gz`, `.sha256` | the same tarball, under the name the first releases had, which scripts outside this repository still fetch (`~/feldspar-hosted`) |
| `versions.txt` | every published version, one per line, oldest first |
| `latest.txt` | the newest version, alone |
| `feldspar-X.Y.Z-linux-x86_64.tar.gz.sha256` | the versioned tarball's checksum, **last but one**: it marks this architecture of `X.Y.Z` as finished. Until it is there, `install.sh` cannot install that version (it checks every download), and running the release again replaces whatever came before it |
| `install.sh` | the curl installer, uploaded last (only when `X.Y.Z` is the latest release) |

The version-less names are the latest release, so the download URLs of §2 never change.
All names carry the platform, and a build publishes only its own: an aarch64 build
publishes `feldspar-X.Y.Z-linux-aarch64.tar.gz` and `feldspar-linux-aarch64.tar.gz`, but
not `feldspar.tar.gz`, which has always been the x86_64 tarball. Each `.sha256` names its
own object. The versioned tarball goes first, so that the latest names never point at
something that cannot also be fetched by its version; `versions.txt` is read again just
before it is written (another architecture may have added the version meanwhile), sorted
and de-duplicated, so it lists a version once, as soon as one architecture has it. The
installer goes last because it fetches the version-less name: between the two uploads, a
new installer fetching an old tarball is the less surprising half-way state.

It runs `npx wrangler r2 object get` and `put --remote`, so it needs `npx` on `PATH`
(which is checked before the build starts) and a wrangler login with access to the
bucket; a read that fails for any reason but a missing object stops the run rather than
being taken for "not published". `--bucket NAME` uploads somewhere else; such a bucket is not served at
that hostname and is deliberately given no public URL in the output. The upload
itself is `scripts/lib/release.sh`, which a macOS build script will source too
(TODO-portable-release R5).

The bucket still holds `feldspar-debian13-python.tar.gz`, from the releases that
published it, and no release updates it any more. Nothing in this repository
fetches it; delete it from the bucket once no host does (`npx wrangler r2 object
delete feldspar-latest-static/feldspar-debian13-python.tar.gz --remote`, and the
same for its `.sha256`).

**The Docker image** goes out last, from the x86_64 run only, and only to the public
bucket: the image installs the x86_64 tarball from there. The script builds
`deploy/docker` as it is at tag `vX.Y.Z` (whose Dockerfile installs `X.Y.Z`), runs
`feldspar --version` in the image to check that it is `X.Y.Z`, and pushes it to Docker
Hub as `saltcorn/feldspar:X.Y.Z`. If `X.Y.Z` is the newest release, it also pushes it as
`saltcorn/feldspar:latest` (`scripts/lib/docker-release.sh`). So the x86_64 machine
needs docker with buildx (checked before the build), `docker login` with push access to
the `saltcorn` organisation, and `docker login dhi.io` for the base image.
`--no-docker-image` skips the image. A run where only the image failed is not finished
by running it again, because the release is published by then and a published version
is never published again. Run the image step on its own instead:

```bash
scripts/docker-release.sh 0.1.9      # build v0.1.9's image and push it; :latest if 0.1.9 is the newest
```

It works only for a tag whose Dockerfile names the version, which means releases from
0.1.9 on.

#### 13.1.1 Revoking a release

`scripts/revoke-release.sh X.Y.Z` takes a published version back out of the bucket. It
removes the version from `versions.txt`, rewrites `latest.txt`, and deletes every
platform's `feldspar-X.Y.Z-linux-<arch>.tar.gz` and `.sha256`. If `X.Y.Z` is the newest
release, the version-less latest names hold its tarball too. They are put back to the
newest remaining release that has a tarball for that platform: the script downloads it
from its versioned name, checks it against its `.sha256` and uploads it again. Where no
such release exists, the latest names are deleted. A version with a newer one listed is
not what those names hold, so they are left alone. `--restore-latest` puts them back even
without evidence that they hold `X.Y.Z` (a release that stopped while uploading them).

```bash
scripts/revoke-release.sh 0.1.1           # prints what it will do and asks for the version
scripts/revoke-release.sh 0.1.1 --yes     # without asking; --bucket NAME as for --release
```

Running it again is safe, and finishes a revoke that stopped half-way. Git is not
touched: `vX.Y.Z` stays tagged, and `scripts/build-static.sh --release X.Y.Z` would publish
that tag again. To retire the version for good, delete the tag too
(`git tag -d vX.Y.Z && git push origin :refs/tags/vX.Y.Z`). Docker Hub is not touched
either. Delete `saltcorn/feldspar:X.Y.Z` there by hand. If it was `:latest`, push the
release before it again with `scripts/docker-release.sh`.

### 13.2 The CPython pin

The bundled CPython (§1.3) is pinned in `scripts/build-static.sh`, by
python-build-standalone release tag and the SHA-256 of each architecture's
tarball:

```bash
readonly PBS_RELEASE="20261026"
readonly PBS_PYTHON="3.13.18"
readonly PBS_SHA256_X86_64="df15fe60…"
readonly PBS_SHA256_AARCH64="578d9da1…"
```

To take a new CPython **patch** release, change those four lines: the tag and
version from the [releases page](https://github.com/astral-sh/python-build-standalone/releases),
and each SHA-256 from that release's `SHA256SUMS`, for
`cpython-<version>+<tag>-<target>-install_only_stripped.tar.gz`. A build whose
download does not match its pin stops before it compiles anything.

A new **minor** version (3.14) is a release of its own, not a pin bump. Every
existing Python environment reports 3.13, and the server refuses to load one
built for another minor version until it is recreated and its modules reinstalled.

### 13.3 The smoke test

Unless `--no-verify`, every build on a machine with docker installs the tarball it
made with the curl installer (from a `file://` release laid out as the bucket is) in
a container of each of `debian:13-slim`, `debian:12-slim`, `ubuntu:24.04`,
`ubuntu:latest`, `fedora:latest`, `almalinux:10`, `archlinux:latest`,
`opensuse/leap:16.0`, `opensuse/tumbleweed` and `alpine:3`, then runs
`scripts/lib/smoke-linux.sh` there: `feldspar python check` with its HTTPS request,
which libc the process maps (the host's on a glibc image, the bundle's on Alpine),
and on Debian 13 and Alpine a venv with a pure-Python package and a manylinux wheel,
and an upgrade over a running install. As many containers run at a time as the machine
has performance cores (every physical core, on a CPU with one kind), or `N` with `-j N`. Their `/tmp` is in
memory where 3 GiB is available for each, because otherwise they all wait for the disk. An image that
fails does not stop the others: each failure is printed with its output, and the build
fails at the end with the list. It is skipped for a target that is not this
machine's architecture.

---

## 14. Source control: moving structure between instances

An installation's **structure** can live in a git repository and move between instances. The
structure is its tables and fields, applications with their views and pages, triggers, roles,
modules, file stores, settings that travel, and so on. Instances are separate installations,
each with its own database; "development", "staging" and "production" are only labels. The
design is [`APP_SYNC_PROPOSAL.md`](APP_SYNC_PROPOSAL.md), and the implementation is
[`TECHNICAL_DESIGN.md`](TECHNICAL_DESIGN.md) §9.3.

**What travels, and what never does.** One JSON file per entity, plus the code and asset
directories of local file stores. What never travels: rows, users, sessions, tokens, run history,
uploaded content, a git store's files (only its URL, branch and pinned commit go), the settings
that belong to the machine (`ssl`, `email`, `authentication`, `development`, backup schedules),
custom domains, store paths, build hosts, `feldspar.toml`, and the link itself. Every secret is
written as a mask. A new entity whose secret this instance has not got is created without it and
listed in the receipt as needing one.

Everything here is under **Administration → Source control** in the admin UI, and `feldspar sync`
does the same from a terminal. Every action is admin-only and is never offered to an agent over
MCP.

### 14.1 Linking

A link is a remote URL, a branch, and optionally a subdirectory, for a repository that holds other
things too. Set it up under **Source control → Link setup**, choosing one of two credentials:

- **A deploy key.** **Generate key** creates an ed25519 key under `<data dir>/keys` and shows its
  public half. Add it to the repository as a deploy key, with write access on an instance that
  commits. A read-only key is enough for an instance that only deploys: the remote then refuses
  its pushes.
- **An HTTPS token.** It is sealed with the instance key (`secrets.key`, §8.2) and given to git
  through its environment. It never appears in a command line, a log or `.git/config`.

**Test connection** lists the remote's branches without storing anything. From a terminal, after
generating a key in the UI:

```bash
sudo -u feldspar feldspar sync link git@github.com:acme/structure.git --branch main \
  --environment production
sudo -u feldspar feldspar sync status --environment production
```

Linking sets the **base**, the record of what was last in step. It starts from the branch tip,
leaving out each entity the instance does not have. So:

| Starting point | What Status shows |
|---|---|
| an empty repository | everything here is "local new"; the first Commit exports the installation |
| an empty instance | everything is incoming; Deploy builds it |
| both have content | identical entities are in sync; review anything else before the first deploy |

The clone at `<data dir>/sync-repo` is a mirror, never a workspace. Do not edit in it: every
Pull resets it to the remote.

### 14.2 The everyday loop

On the instance where the change is made (call it A):

1. Make the change as usual: a new field, an edited view, a new trigger.
2. **Status** lists it as **Local**. Expand a row to see its diff.
3. **Commit** pushes every ticked local change with a message. If another instance pushed first,
   the push is refused and nothing changes. Press Commit again to redo it on top of the new tip.

On the instance that receives it (B):

1. **Pull** fetches the branch. Live does not change. Status lists the changes as **Incoming**.
2. **Deploy** opens the review: every operation, grouped by class, with counts and blockers.
   Confirm it, and the receipt says what was applied, deferred or not reached, and whether the
   instance now matches the commit (`converged`) or not (`drifted`, with the differences listed).
3. **History** lists every deploy, discard, commit and registry save, with who, from where and the
   outcome.

**Deploy is refused while the instance has uncommitted changes**, with a sentence naming them.
Commit them, or **Discard** them (back to the base, reviewed like a deploy). A git store whose
checked-out commit moved is the one exception: it never blocks Deploy.

A **Conflict** is an entity changed both here and on the branch. On Commit, choose *keep mine*
(commit this instance's version), *discard mine* (go back to the base, so the entity becomes
incoming), or *merge in editor* (the registry editor shows mine, theirs and the base; save the
merge, then keep mine).

**Branches.** The branch selector switches which tip Status and Deploy compare against. It does
not change live, and local changes stay local, so creating a branch and then committing puts this
instance's changes on the new branch.

From a terminal:

```bash
feldspar sync pull
feldspar sync deploy --plan                     # print the plan, apply nothing
feldspar sync deploy --yes                      # apply it, if it has no blockers
feldspar sync commit -m "Add priority to tickets"
feldspar sync discard view:helpdesk/list --yes
feldspar sync branch feature --create
```

Restart a server that is running on the same database after a CLI deploy: it loaded its
structure when it started. A deploy from the admin UI reloads the running server itself.

**The registry editor** (**Source control → Registry**, or `feldspar registry`) edits any
entity's JSON directly, including what only this instance has (marked "this instance only"). A
save is planned and reviewed like a one-entity deploy. A save of a portable entity is an ordinary
local change, to commit or discard. An edit to an instance-only value never shows in Status.

### 14.3 Destructive changes

Every operation in a plan is classified, and the class sets whether it starts ticked:

| Class | Examples | In the review |
|---|---|---|
| safe | create anything, update a view, add a field, rename by id | ticked |
| metadata delete | delete a view, page, trigger or a synced file | ticked, listed in red |
| can fail | make a field required, add a unique constraint | ticked; checked against the data first, and a blocker with the reason ("312 rows have NULL in `status`") if it would fail |
| data-destructive | drop a table or a field, delete a role users hold, delete a file store | **unticked**; tick each one and type the branch's name to confirm |
| unsupported | change a column's SQL type, change a primary key | a blocker: add a new field, copy the values, then drop the old one |

**Unticked is deferred, not forgotten.** The table or field stays, Status keeps it as "Incoming
delete", and the next deploy offers the drop again. It never becomes a local change, so it does
not block a later deploy, and Commit does not put it back into the repository.

**A safety backup comes first.** When a data-destructive operation is ticked, a backup is written
before anything is applied. It holds the structure plus the rows of every table or field about to
be dropped, in `<data dir>/sync-backups/safety-<time>-<id>.zip`. Its path is in the receipt and in
History.

**A full backup is offered on the review.** Tick "Take a full backup first" (at the CLI,
`--full-backup`) and a backup goes through every backup schedule to its destination before the
deploy. With no schedule, the deploy is refused, so add one under Backups or untick it.

Every instance works this way. Older versions had a per-link policy under Link setup (`destructive:
never`, `full_backup: off | required`). A link that stored one, and an API client that still
sends one, is treated as above.

At the CLI, `--yes` applies only a plan with no blockers. It refuses a plan that loses data
unless `--allow-destructive` is given.

### 14.4 Rollback

Rollback is a deploy of an earlier commit. Revert the commit in git (or switch to a branch at the
earlier commit), then Pull and Deploy. The plan shows exactly what going back changes. It is
classified like any other: going back past a field's creation is a data-destructive drop of that
field.

**Dropped data comes back only from the safety backup.** It is an ordinary backup file. Restore it
under **Settings → Backup → Restore**, or:

```bash
sudo -u feldspar feldspar restore /var/lib/feldspar/sync-backups/safety-20261110T101500Z-1a2b3c4d.zip \
  --environment production
```

Deploy the structure that has the table or field first, so the restore has somewhere to put the
rows.

### 14.5 Without a repository: the structure zip

The same tree can travel as a zip, for an instance with no link or for a snapshot taken by hand:

```bash
sudo -u feldspar feldspar backup --structure-only /tmp/structure.zip --environment staging
sudo -u feldspar feldspar sync deploy --from /tmp/structure.zip --plan --environment production
sudo -u feldspar feldspar sync deploy --from /tmp/structure.zip --yes --environment production
```

Or upload it under **Source control → Deploy a zip**, which shows the same review. The zip holds
what a commit holds: no rows, no accounts, no uploads, and secrets as the mask. It is never
protected by a password, and `--password` is refused.

- **On an instance with a link**, the zip takes the branch tip's place: local changes block it,
  what the zip does not have is deleted (data-destructive drops start unticked), and the base is
  updated as after a deploy of the tip.
- **On an instance with no link** there is no base to tell a deletion from something that was
  never there. The zip is applied **additively**: what it has is created or updated, and nothing
  is deleted. That includes a field a table has here and the zip's version of it lacks.

### 14.6 Credentials and what is on disk

| What | Where |
|---|---|
| the link, its policy, the base, a sealed HTTPS token | the `_fd_sync` row |
| the deploy key | `<data dir>/keys/feldspar-sync.key`, and its public half |
| the mirror | `<data dir>/sync-repo` |
| safety backups | `<data dir>/sync-backups` |
| the ledger | `_fd_deployments` |

- **A backup does not carry the link**, its credential or the ledger: they belong to this
  instance. After restoring onto a new host, link it again (§14.1). Where the restored structure and
  the branch agree, Status shows them in sync.
- **Rotating a credential:** generate a new key (or type a new token) under Link setup. That keeps
  the base, so Status is unchanged. Then remove the old deploy key from the repository.
- **Unlinking** (`feldspar sync unlink`, or **Unlink** in Link setup) forgets the link and the base,
  and leaves the structure as it is. Linking again starts from §14.1's rules.
- **One deploy at a time.** A deploy, discard, commit or registry save holds the sync lock. A lock
  older than an hour belongs to a process that died, and the next action takes it over.

---

## 15. Security monitoring

Feldspar writes a JSON **security event** to stderr for a wrong password, a refused token, a
flood of either, and (with the access log on) each request. Each line starts
`{"feldspar_event":1,`. The schema and every type are in
[`SECURITY_EVENTS.md`](SECURITY_EVENTS.md). The verbosity (`--log-level`) does not affect them.

### 15.1 Reading the events

Under systemd they are in the journal with the rest of the log:

```sh
# Every event since the last boot
journalctl -u feldspar -b -o cat | grep '"feldspar_event"'

# Wrong passwords in the last hour, by client address
journalctl -u feldspar --since -1h -o cat | grep '"feldspar_event"' \
  | jq -r 'select(.type == "login_failed") | .client' | sort | uniq -c | sort -rn

# Follow them as they come
journalctl -u feldspar -f -o cat | grep --line-buffered '"feldspar_event"'
```

`-o cat` prints the line as Feldspar wrote it, without the journal's prefix, so each line is a
JSON object for `jq`.

An event names a person only by **pseudonym**: `"account":"h:…"`. The same account gives the
same value, so a run of failures against one account can be seen. To find who it is, run this
on the machine that holds the database:

```sh
feldspar user find h:5b1e0c9a4f3e2d1c7b6a5f4e3d2c1b0a
```

It prints the user's id and email, and says whether the pseudonym is of the account or of the
email typed at a sign-in. A pseudonym from another installation names nobody here. The key is
the config entry `security_event_pseudonym_key`, made the first time `feldspar` starts. A
backup does not include it: a restore onto a new machine makes a new key, so old events then
name nobody.

**The access log.** One `request` event per finished request, with the method, route (no query
string), status, duration and size, is written with `access_log = true` in the environment's
section of `feldspar.toml`, or with `serve --access-log`. `feldspar setup` writes it for a
production instance; without the key it is off.

**Behind a proxy**, `client` is the proxy's address unless the proxy is listed in
`trusted_proxies`, in which case it is the address the proxy reports, by `X-Forwarded-For` or
by a PROXY protocol header (`proxy_protocol`, see "Behind a proxy or CDN" in §8).

**Request ids.** Every response carries `x-request-id`. When a database error reaches an
application's user, the message they see quotes that id instead of the database's text. Search
for it to find the full error:

```sh
journalctl -u feldspar -o cat | grep 'request 5c8637f000000010'
```

### 15.2 How long the journal keeps them

journald keeps the log until it reaches its size limit, by default 10% of the file system, and
up to 4 GB. On a busy server with the access log on, that may only be days. To keep a fixed
period, set it in `/etc/systemd/journald.conf` (or a file in `journald.conf.d/`):

```ini
[Journal]
Storage=persistent
SystemMaxUse=2G
MaxRetentionSec=90day
```

and run `systemctl restart systemd-journald`. `Storage=persistent` matters on distributions
that keep the journal in `/run` only: without it, the events go at each reboot. To keep events
for longer, or off the host, ship them: journald's forwarding, `systemd-journal-upload`, or a
collector reading `journalctl -o cat -f`. BoxKeeper reads them this way.

### 15.3 Least privilege for the database role

At start, `feldspar serve` warns when the PostgreSQL role it connects as is a **superuser**:

```
feldspar: WARNING: the database role is a superuser. …
```

A superuser can run programs on the database host (`COPY … TO PROGRAM`), and can read any file
there. A SQL injection in a custom query would then reach the database server, not only the
data. Feldspar needs a role that **owns its database** and nothing more. That is what
`feldspar setup` creates (`createuser feldspar`, then `createdb -O feldspar feldspar`).

To move an installation that connects as `postgres`, stop it, and copy the database into one
the new role owns. `--no-owner` makes everything restored belong to the role that restores it:

```sh
sudo systemctl stop feldspar
sudo -u postgres createuser feldspar_app
sudo -u postgres createdb -O feldspar_app feldspar_new
# Extensions need a superuser, once: whichever the old database has
sudo -u postgres psql -d feldspar_new -c "CREATE EXTENSION IF NOT EXISTS postgis"
sudo -u postgres pg_dump --no-owner --no-privileges feldspar \
  | sudo -u postgres psql -d feldspar_new -c "SET ROLE feldspar_app" -f -
```

Then point `user` and `database` (or the URL) in `feldspar.toml` at the new role and database
and start it again. Keep the old database until the new one has run for a while. (`REASSIGN
OWNED BY postgres` does not work here: PostgreSQL refuses it for the bootstrap superuser.)

### 15.4 The session runner

On a server `feldspar setup --server` installed, an administrator's sessions are not started by
the server. These are IDE terminals, the commands the coding agent runs, and unsafe modules'
scripts. They are started by a second service, **`feldspar-runner`**. That name is stable:
scripts and monitoring may rely on it. It runs as the server's account with the same sandbox,
but holds no capabilities, and it has its own limits: `MemoryMax=50%` and `TasksMax=1024`,
shared by all sessions together. A runaway build in a terminal, or a fork bomb, hits those
limits and not the server.

`feldspar.toml` names its socket:

```toml
runner = "/run/feldspar/runner.sock"   # or "in-process", the default
```

The units are tied together. `feldspar.service` wants `feldspar-runner.service`. The runner is
`PartOf` the server, so `systemctl restart feldspar` (and the installer's restart) restarts it
too, always on the same release. Stopping the runner ends every open session. If the runner is
down, opening a terminal or running an agent command fails with:

```
the session runner is not running: `systemctl status feldspar-runner` (connecting to /run/feldspar/runner.sock: …)
```

and the server logs a warning at start. Nothing falls back to running in the server.

Each session is a `session_started` / `session_ended` event (docs/SECURITY_EVENTS.md), in the
runner's journal:

```sh
journalctl -u feldspar-runner -o cat | grep '"feldspar_event"' | jq -c 'select(.type | startswith("session_"))'
systemd-cgls -u feldspar-runner.service   # what the open sessions are running
```

**An existing server** keeps running its sessions in process after an upgrade: nothing changes
until `runner` is set. To move it, run `feldspar setup --server --force` again. That writes the
runner's unit, adds the two lines to the server's unit, and adds `runner` to the configuration
file. Without `--force`, setup refuses to replace files it wrote before, because they differ from
what it would write now. Or do it by hand: write the unit setup would write
(`/etc/systemd/system/feldspar-runner.service`, or `/etc/init.d/feldspar-runner` under OpenRC),
add `Wants=` and `After=feldspar-runner.service` to `feldspar.service`, set `runner`, then
`systemctl daemon-reload && systemctl restart feldspar`.

**Under OpenRC** the runner is a service of its own too (`need feldspar-runner` in the server's
`depend`), but OpenRC gives it no memory or task limits. The Docker image and a desktop keep
`"in-process"` (§12.3). The runner needs Unix: on another system `runner` must be `"in-process"`.


### 15.5 Access records: who saw which row

A table can keep **access records**: once an hour, for each row, signed-in account and way of
reading, one record of who read the row. Rows changed are row history's job; access records are
rows *seen*. They are off for every table until an admin turns them on in the table's settings
(the admin table screen, the admin API's table settings `PATCH`, or MCP `alter_table`). An
upgrade never turns them on. The design is TECHNICAL_DESIGN §14.13.

**What is recorded.** A record has the account, the application the request came through, the
table, the row's key, how the row was read, the hour, how many reads there were in the hour,
the first and last read, and the first read's route and request id. It never holds the row's
values. The ways are `list` (the REST API), `graphql`, `view` (a server-rendered view or its
code), `code`, `custom_query`, `live`, `sync`, `export`, `download`, `admin` (the admin
interface's table data) and `agent` (an agent's `query_table` for the person chatting).
Admins' reads are recorded like everyone else's.

**What is not recorded:**

- A read with no account: an anonymous visitor reading a public table, or background work
  such as a scheduled trigger or a workflow step.
- An aggregate (`count`, `sum`), which shows no row.
- A custom SQL query or `db.sql()` whose result has no column named like the table's key, or
  whose `FROM` names more than one table. A table that keeps records and is read by such a query
  is under-reported; the table's settings say so.
- A live change pushed as its key only, a delete, or a row leaving a subscription.
- A read straight from the database (`psql`, a reporting tool), outside Feldspar.

**The instance switch.** Settings → Development → "Access records" (`access_records_enabled`,
on by default) stops all recording, whatever the tables say. Switching a table or the instance
on or off is the security event `access_records_changed`, so a monitor can see records being
switched off just before a large read.

**Cost.** On a table without records, nothing measurable. On a table with them, a read adds
about a microsecond per row shown, and the records are written in the background every few
seconds, 500 to a statement. The table grows by at most one row per account, row and way per
hour: an account that lists the same 1,000 rows all day adds 1,000 records an hour, however
often it reloads. Measure what a busy table costs you with

```sh
psql "$DATABASE_URL" -c "select pg_size_pretty(pg_total_relation_size('_fd_access_records'))"
```

The recorder holds at most 100,000 distinct records in memory. Reads beyond that are counted,
not recorded, and their hour is marked **incomplete** (`_fd_access_record_gaps`). Up to a few
seconds of records can also be lost if the server is killed. Every report lists the incomplete
hours in its window, so a gap is never silent.

**Retention.** Settings → Development → "Keep access records for (days)"
(`access_records_retention_days`): 90 days by default, 0 keeps them forever. A table's own
keep-days setting, beside its access-records switch, wins over it. Records are pruned hourly.
Switching a table off keeps its records until retention removes them.

**Backups.** The records are left out of a backup unless "Access records" is ticked in the
backup dialog, or `feldspar backup --access-records` is given. A scheduled backup includes them
only if its stored selection does. They are personal data: a backup with them should be kept as
carefully, and for no longer, than the database.

**Reading them.** For one row: the row's "Seen by" tab on the table data screen. For one
account: "Rows seen" in the users screen's menu, which can also download a CSV and delete the
account's records. From a terminal:

```sh
# Everything ann@example.com read since 1 March
feldspar report access --user ann@example.com --since 2026-03-01
# The account behind a security event's "account" field, in one table, as JSON
feldspar report access --user h:3f2a… --since 2026-03-01 --table patients --json
# Who read row 42 of patients
feldspar report access --table patients --row 42
```

`--json` is a stable shape (`"format": 1`), for scripts and for BoxKeeper. An account id works
after the account has been deleted. Each read of the records, from any of these, is itself the
security event `access_records_read`.

**Privacy.** Access records are personal data about the people who read the rows, kept to show
who saw what. If you turn them on:

- Say so in the application's privacy policy: that reads of these tables are recorded, by
  whom, for how long (the retention above) and why.
- A **subject access request** from a user can be answered with `feldspar report access --user
  THEIR-EMAIL --since …` (`--json` for a machine-readable copy). Give them their own records,
  not the records of who read rows about them, unless you have decided that is theirs too.
- **Deleting a user keeps their records** until retention removes them, showing only the
  account's id. The records are a security log, and erasing them along with the account would
  let whoever deletes an account erase what it read (GDPR Art. 17(3)(b) and (e)). If you decide
  an erasure request does cover them, delete them with the Delete button in the user's "Rows
  seen", or `DELETE /api/access-records?user=ID`. The deletion is itself the security event
  `access_records_deleted`.
