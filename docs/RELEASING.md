# Releasing feldspar, and what a release says about itself

How a release is published is in `scripts/build-static.sh --help` and at the top of
`scripts/lib/release.sh`. This document covers what was added in
TODO-security-monitoring SM4:

- the signature over each release;
- the keys behind it;
- the data a release carries (`RELEASE.json`, the manifest, `releases.txt`, the SBOM);
- what may read that data, and what it can rely on.

## 1. What is published

For each version and architecture the bucket holds the following.

| Object | What it is |
|---|---|
| `feldspar-X.Y.Z-linux-<arch>.tar.gz` | The release tree. |
| `….tar.gz.sha256` | Its checksum. It is unsigned and kept for older installers. |
| `feldspar-X.Y.Z-linux-<arch>.release.json` | The **manifest**: the tree's `RELEASE.json`, plus the release date and the SHA-256 of each artifact. |
| `….release.json.sig` | The manifest's Ed25519 signature: 64 raw bytes. |
| `feldspar-X.Y.Z-linux-<arch>.cdx.json` | The SBOM (CycloneDX 1.5). The manifest lists its SHA-256. |
| `feldspar-linux-<arch>.{tar.gz,release.json,…}` | The same, under the latest release's version-less names. |
| `versions.txt`, `latest.txt` | Plain lists. They are unchanged, because older installers and feldspar-hosted read them. |
| `releases.txt`, `releases.txt.sig` | The **signed list** of releases (§3). |
| `install.sh` | The curl installer. |

## 2. `RELEASE.json`, and `feldspar version --json`

Every tree has `/opt/feldspar/RELEASE.json`. It can be read without running the binary.
`feldspar version --json` prints the same fields, apart from those only the build knows:
`migrates_from`, `security`, `variant` and `libc`.

The fields are listed below. The format is **stable**: BoxKeeper and feldspar-hosted read it.
Fields may be added. While `feldspar_release` is 1, none is renamed or removed.

| Field | Meaning |
|---|---|
| `feldspar_release` | `1`: this format. |
| `version` | `X.Y.Z`, or `X.Y.Z-dev` for a build between releases. |
| `commit`, `built` | The git commit and build time. They are `null` for a build from a checkout. |
| `schema` | The newest database migration this release has (an `sc-migrate` id). |
| `migrations` | Every migration id, oldest first. An upgrade from a release with list *A* runs migrations if this list has an id that *A* does not. |
| `oldest_direct_upgrade` | The oldest release whose database this one upgrades in one step. |
| `migrates_from` | For each earlier tagged release, whether upgrading from it runs migrations (take a dump first). |
| `security` | Whether this release fixes a security problem (`--security`). |
| `variant`, `libc`, `os`, `arch` | `linux`, the glibc it was built against (`glibc-2.36`), `linux`, `x86_64`/`aarch64`. |

The published manifest adds two fields:

- `date`: when the release was published.
- `artifacts`: the SHA-256 of each file, one per line, keyed by its versioned name.

The build makes the file from the source: from the migration ids in `crates/sc-migrate/src` and
from `OLDEST_DIRECT_UPGRADE` in `crates/sc-cli/src/release.rs`. A test
(`build_static_release::a_signed_release_publishes_its_manifest_and_the_list_signed`) checks that
the file and `feldspar version --json` agree.

## 3. `releases.txt`

Each line is one fact:

```
feldspar-releases 1
serial 12
date 2026-12-28T10:00:00Z
release 0.2.9
release 0.3.0
security 0.3.0
withdrawn 0.2.8 loses uploads on restart
```

- `serial` goes up by one with every change, and `date` is when that change was made. A reader
  that remembers the highest serial it has seen can refuse an older list. An older list could
  otherwise be served to hide a security release or a withdrawal.
- `scripts/revoke-release.sh X.Y.Z --reason TEXT` moves a version from `release` to `withdrawn`,
  with the reason. Publishing the version again moves it back.
- The `withdrawn` lines are the only record of a revoked version's withdrawal. `versions.txt`
  drops the version altogether, as it always has.

## 4. What `install.sh` checks

`scripts/install.sh` embeds the public keys in `RELEASE_KEYS`. If that is empty, the installer
checks a download only against its `.sha256`, as before.

Once keys are embedded, the installer does the following:

1. It needs OpenSSL 3. It installs the `openssl` package if openssl is missing, and refuses
   OpenSSL 1.1 and LibreSSL, naming the package to install.
2. It downloads the manifest and its `.sig`, and checks the signature with
   `openssl pkeyutl -verify -pubin -rawin` against each embedded key.
3. It checks the tarball's SHA-256 against the manifest. It does not check it against the
   `.sha256`: whoever can replace the tarball on the server can replace its `.sha256` too.
4. It downloads `releases.txt` and its signature, and refuses a release in any of these cases:
   - the release is withdrawn;
   - it is not listed;
   - it is the latest name's release, but the list has a newer one (a mirror holding a release
     back).
5. A release with no manifest is refused. The exception is a version at or below
   `LAST_UNSIGNED_RELEASE`, named by `--version`: it is checked against its `.sha256`, with a
   warning.

**A limit worth knowing.** `curl …/install.sh | sh` fetches the installer from the same place as
the release. Anyone who can change the bucket can therefore also change the installer that would
check it. The signature protects:

- a host that runs an installer it already has (a copy taken from the git tag, or the previous
  download, kept by the operator);
- any mirror or `--base-url` that is not ours;
- BoxKeeper and feldspar-hosted, which pin the keys themselves (HS9).

For a first install from the public URL, compare the installer with the one in the repository at
the release's tag before running it:

```
git show vX.Y.Z:scripts/install.sh | sha256sum
```

## 5. The keys

There are two Ed25519 keys:

- **The release key** signs every release. It is a PEM file that is only ever on the machine a
  release is made from, at `~/feldspar-release-keys/feldspar-release.pem`. The scripts look there
  without being told. `FELDSPAR_RELEASE_SIGNING_KEY` names another file, on removable media say.
- **The spare** is generated at the same time and kept offline, apart from the release key (a
  safe, or another person). Its public key is in `install.sh` from the start, so that losing the
  release key does not mean shipping an installer that hosts have never seen.

Neither key is ever in the repository, the bucket or CI.

### First use

This was done on 2026-12-28; both public keys are in `scripts/install.sh`. The steps were:

```
mkdir -m 700 ~/feldspar-release-keys
scripts/release-key.sh generate ~/feldspar-release-keys/feldspar-release.pem   # prints the public key
scripts/release-key.sh generate ~/feldspar-release-keys/feldspar-spare.pem     # the same, for the spare
```

Move the spare off the machine afterwards. Then, in `scripts/install.sh`:

- Set `RELEASE_KEYS="<release public key> <spare public key>"`.
- Set `LAST_UNSIGNED_RELEASE` to the newest version already published. Everything after it will
  be signed.

Commit the change and release as usual:

```
scripts/build-static.sh --release X.Y.Z
```

Before anything is built, `--release` checks that the key is there, that it can sign, and that its
public key is one of `RELEASE_KEYS`. It refuses to go on otherwise: a release signed with any other
key would be refused by every installer. (With `RELEASE_KEYS` empty, a release goes out with an
unsigned manifest and a warning.)
`scripts/revoke-release.sh` also signs the list again, so it needs the key in the same way.

`scripts/release-key.sh verify FILE` checks a downloaded manifest or list against the keys in
`install.sh`.

### Replacing a key

The procedure is the same whether the key is lost, leaked, or simply old.

1. Make the spare the release key. Generate a new spare, and set `RELEASE_KEYS` to those two
   public keys, without the old one.
2. Release. The new `install.sh` refuses anything signed by the old key alone.
3. If the old key leaked, revoke (§3) any release made after the leak that you did not make.
   Then tell operators to fetch the installer again, because copies of the old one still trust
   the old key.

## 6. The SBOM

`feldspar-X.Y.Z-linux-<arch>.cdx.json` is written next to the tarball by `scripts/lib/sbom.mjs`.
It is a CycloneDX 1.5 JSON document that lists:

- the Rust crates the binary is built from (`Cargo.lock`, minus the workspace's own crates);
- the JavaScript in the UI bundles (each `ui/*/package-lock.json`);
- the npm packages the tree carries (`ui/ide/node_modules`);
- the bundled CPython and the Python packages installed in it.
