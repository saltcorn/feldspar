#!/bin/sh
#
# Install the `feldspar` executable — and only that — from the latest
# release (or the one `--version X.Y.Z` names), or upgrade the one that is
# installed:
#
#     curl -fsSL https://feldspar-latest-static.saltcorn.com/install.sh | sh
#     wget -qO-  https://feldspar-latest-static.saltcorn.com/install.sh | sh
#
# It is the first of two steps. This one puts the release tree at /opt/feldspar
# (the binary, its own CPython and glibc, and the admin UI bundles whose paths
# are compiled into it) and links `feldspar` onto PATH; the second turns the
# machine into an instance:
#
#     sudo feldspar setup --server  # PostgreSQL here, a system service
#     feldspar setup --dev          # SQLite, `feldspar serve` started by hand
#     feldspar setup                # asks
#
# There is one release per architecture. A host on an older one — the static
# build, or the Debian 13 only `debian13-python` — gets it at its next upgrade.
#
# Running it again is the upgrade. The tarball's own install.sh does the
# install (scripts/lib/install-tree.sh): it copies the tree beside
# /opt/feldspar and swaps it in by rename, so a running server is never
# written over; it stops running feldspar.service and feldspar@*.service units
# for the swap and starts them again (`--no-restart` leaves them alone); and it
# keeps the previous tree as /opt/feldspar.old, printing the command that puts
# it back.
#
# What it installs beside the binary is what this script needs to fetch and
# unpack the release and what the binary needs to *run*: ca-certificates (the
# server makes outbound TLS connections — ACME, LLM providers, SMTP), a
# downloader, tar, gzip, find and awk. PostgreSQL, Node.js and a browser are
# `feldspar setup`'s business.
#
# Debian, Ubuntu, Fedora, RHEL (Alma, Rocky), openSUSE, Arch and Alpine on
# x86_64, and what /etc/os-release says derives from them (ID_LIKE): Mint, MX,
# CachyOS, Manjaro, EndeavourOS. Another Linux distribution is refused by name
# rather than half-installed; `--force` tries anyway, without the package
# manager. A platform with no release (another architecture, macOS, Windows
# outside WSL2, the BSDs) is told what to do instead, and `--force` does not
# change that: there is nothing to download.
#
# Plain POSIX sh, not bash: Alpine's /bin/sh is busybox ash, and bash is one of
# the things it does not have. Everything after `sh -s --` is an option of this
# script — `sh -s` makes sh read the script from stdin and pass it the words
# after `--` as its arguments. None is needed; `--help` lists them, and
# `--dry-run` prints the commands without running any.
#
set -eu

BASE_URL="${FELDSPAR_BASE_URL:-https://feldspar-latest-static.saltcorn.com}"
# The build's prefix. A tree runs from anywhere (the tree's own
# `install.sh --prefix`), but this installer manages the one install on PATH.
PREFIX="/opt/feldspar"
LINK="/usr/local/bin/feldspar"
# The glibc the linux artifact's normal binary needs (build-static.sh's
# BUILD_GLIBC); on an older one, or on musl, it runs on its bundled glibc.
BUILD_GLIBC="2.36"
# Release signatures (docs/RELEASING.md). The public keys a release's manifest
# may be signed with, each the base64 of its DER SubjectPublicKeyInfo as
# `openssl pkey -pubin -outform DER | base64 -w0` prints it: the key in use and
# the spare kept offline. Fixed here, not read from the environment: the
# installer is what decides what a release is. Empty: releases are not signed
# yet, and a download is checked against its .sha256 alone.
RELEASE_KEYS="MCowBQYDK2VwAyEACuIFUVCDQsh1fnUq14EhTauu2+ufXmU0qQuAEZWOutE= MCowBQYDK2VwAyEA/n/4/a9bog43k4CilYBz8FDrZSu54eowCfP/pYoGpNc="
# The newest release published before releases were signed. Once there are
# keys, a release at or below it may still be installed by --version, checked
# against its .sha256 only, with a warning; any other needs a signed manifest.
LAST_UNSIGNED_RELEASE="0.2.8"
# Read in place of /etc/os-release when set: how the tests stand in for
# another distribution.
OS_RELEASE="${FELDSPAR_OS_RELEASE:-/etc/os-release}"
DRY_RUN=0
FORCE=0
SKIP_PACKAGES=0
RESTART=1
# --version; empty: the latest release, under its version-less name. Not
# VERSION, which /etc/os-release sets when it is read below.
WANT_VERSION=""
ALLOW_DOWNGRADE=0

usage() {
    cat <<EOF
Install the feldspar executable from the latest release, or upgrade it.

Usage: curl -fsSL ${BASE_URL}/install.sh | sh -s -- [options]

      --version X.Y.Z   Install this release instead of the latest
                        (${BASE_URL}/versions.txt lists them).
      --allow-downgrade With --version, install a release older than the one
                        installed. Its database may already have been changed
                        by the newer one: take a dump first.
      --base-url URL    Where to download the release from (default ${BASE_URL},
                        or \$FELDSPAR_BASE_URL). A file:// URL reads a directory.
      --no-restart      Do not stop running feldspar units for the upgrade or
                        start them after it; they keep the old release until
                        they are restarted.
      --no-packages     Do not install ca-certificates, curl/wget, tar, gzip,
                        find or awk with the package manager; fail instead if
                        one is missing.
      --force           Install on a Linux distribution this script does not
                        recognise.
  -n, --dry-run         Print what would be done, do nothing.
  -h, --help            This message.

Then: feldspar setup --dev, or sudo feldspar setup --server.
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        # Gone with the static release; accepted so that a command line
        # written for an older installer still works.
        --variant)
            [ $# -ge 2 ] || { echo "error: --variant needs a value" >&2; exit 2; }
            shift 2 ;;
        --base-url)
            [ $# -ge 2 ] || { echo "error: --base-url needs a value" >&2; exit 2; }
            BASE_URL="$2"; shift 2 ;;
        --version)
            [ $# -ge 2 ] || { echo "error: --version needs a value" >&2; exit 2; }
            WANT_VERSION="$2"; shift 2 ;;
        --allow-downgrade) ALLOW_DOWNGRADE=1; shift ;;
        --no-restart)  RESTART=0; shift ;;
        --no-packages) SKIP_PACKAGES=1; shift ;;
        --force)       FORCE=1; shift ;;
        -n|--dry-run)  DRY_RUN=1; shift ;;
        -h|--help)     usage; exit 0 ;;
        *)             echo "error: unknown option $1" >&2; usage >&2; exit 2 ;;
    esac
done
BASE_URL="${BASE_URL%/}"
if [ -n "${WANT_VERSION}" ]; then
    WANT_VERSION="${WANT_VERSION#v}"
    printf '%s\n' "${WANT_VERSION}" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' ||
        { echo "error: --version takes a release version, X.Y.Z (e.g. 0.1.1), got ${WANT_VERSION}" >&2; exit 2; }
fi

log()  { printf '\033[1m==>\033[0m %s\n' "$*"; }
note() { printf '    %s\n' "$*"; }
die()  { printf 'error: %s\n' "$*" >&2; exit 1; }

# ---------------------------------------------------------------------------
# Is there a release for this platform?
# ---------------------------------------------------------------------------

# Checked first, before sudo or /etc/os-release, so that a Mac, a BSD or Git
# Bash on Windows hears what to do instead of failing at something else. There
# is no source-build fallback (TODO-portable-release D16): where there is no
# binary, a source build fails too, at V8, or needs more than a curl | sh
# should turn into. `--force` does not get past this: there is nothing to
# download.
SUPPORTED="Linux on x86_64 (Debian, Ubuntu, Fedora, RHEL, openSUSE, Arch, Alpine);
  Windows through WSL2"
OS="$(uname -s)"
ARCH="$(uname -m)"
case "${OS}" in
    Linux)
        case "${ARCH}" in
            x86_64|amd64) ARCH="x86_64" ;;
            # Built by the same script, but not published yet
            # (TODO-portable-release R5).
            aarch64|arm64)
                die "there is no aarch64 Linux release yet; only x86_64 is published.
  An aarch64 machine can compile feldspar from a checkout and run it there
  (docs/OPERATIONS.md §2.3)." ;;
            armv*|armhf|arm)
                die "this is 32-bit ARM (${ARCH}), which has no release: V8 has no
  prebuilt build for it. Every Raspberry Pi from the 3 onward runs a 64-bit OS;
  install that, and run this again once aarch64 releases are published." ;;
            *)
                die "there is no release for Linux on ${ARCH}. Supported:
  ${SUPPORTED}" ;;
        esac
        ;;
    Darwin)
        case "${ARCH}" in
            arm64|aarch64)
                die "there is no macOS release yet. Build feldspar from source on the
  Mac: README.md §4.2." ;;
            *)
                die "there is no release for Intel Macs. Build feldspar from source:
  README.md §4.2." ;;
        esac
        ;;
    MINGW*|MSYS*|CYGWIN*)
        die "this is Windows (${OS}), which runs the Linux release under WSL2. In
  PowerShell: wsl --install -d Debian, then run this same curl ... | sh inside it." ;;
    FreeBSD|OpenBSD|NetBSD|DragonFly)
        die "there is no release for ${OS}: V8 has no prebuilt build for it. Run
  feldspar in a Linux VM (bhyve on FreeBSD, vmm on OpenBSD)." ;;
    *)
        die "there is no release for ${OS} on ${ARCH}. Supported:
  ${SUPPORTED}" ;;
esac

# Everything that changes the machine goes through here, so that --dry-run is
# the same code path with the doing taken out.
SUDO=""
if [ "$(id -u)" -ne 0 ]; then
    if command -v sudo >/dev/null 2>&1; then
        SUDO="sudo"
    elif command -v doas >/dev/null 2>&1; then
        SUDO="doas"
    elif [ "${DRY_RUN}" -eq 0 ]; then
        die "${PREFIX} needs root: run this as root, or install sudo"
    fi
fi
run_root() {
    if [ "${DRY_RUN}" -eq 1 ]; then
        printf '    $ %s\n' "${SUDO:+${SUDO} }$*"
        return 0
    fi
    ${SUDO} "$@"
}

# ---------------------------------------------------------------------------
# Which release
# ---------------------------------------------------------------------------

# What is installed now, if anything: `linux`, or on a host installed before
# there was one release, `static` or `debian13-python`. Either way the upgrade
# is the same tarball.
INSTALLED="$(cat "${PREFIX}/VARIANT" 2>/dev/null || true)"
# Its name carries the platform, ${ARCH} as checked above; and the version,
# for a release other than the latest.
if [ -n "${WANT_VERSION}" ]; then
    OBJECT="feldspar-${WANT_VERSION}-linux-${ARCH}.tar.gz"
else
    OBJECT="feldspar-linux-${ARCH}.tar.gz"
fi

# The installed version, as `feldspar --version` says it ("feldspar 0.1.1 · ...").
INSTALLED_VERSION=""
if [ -n "${INSTALLED}" ] && [ -x "${PREFIX}/bin/feldspar" ]; then
    INSTALLED_VERSION="$("${PREFIX}/bin/feldspar" --version 2>/dev/null | awk 'NR == 1 { print $2 }' || true)"
fi
# Compared without a pre-release suffix: a build between releases calls itself
# X.Y.Z-dev, which is older than X.Y.Z.
INSTALLED_BASE="${INSTALLED_VERSION%%-*}"
# A named version older than the installed one: an older binary may not
# understand a database the newer one has migrated, so it takes asking for.
if [ -n "${WANT_VERSION}" ] && [ -n "${INSTALLED_BASE}" ] && [ "${WANT_VERSION}" != "${INSTALLED_BASE}" ] &&
    [ "$(printf '%s\n%s\n' "${WANT_VERSION}" "${INSTALLED_BASE}" | sort -t. -k1,1n -k2,2n -k3,3n | head -n 1)" = "${WANT_VERSION}" ]; then
    if [ "${ALLOW_DOWNGRADE}" -eq 1 ]; then
        printf 'warning: installing %s over the newer %s (--allow-downgrade)\n' "${WANT_VERSION}" "${INSTALLED_VERSION}" >&2
    else
        printf 'error: %s is older than the installed feldspar %s. Its database may already have\n  been changed by %s: take a dump first (docs/OPERATIONS.md §3), then run again\n  with --allow-downgrade.\n' \
            "${WANT_VERSION}" "${INSTALLED_VERSION}" "${INSTALLED_VERSION}" >&2
        exit 1
    fi
fi

# ---------------------------------------------------------------------------
# Is this a machine the release runs on?
# ---------------------------------------------------------------------------

ID=""
ID_LIKE=""
if [ -r "${OS_RELEASE}" ]; then
    # shellcheck disable=SC1090
    . "${OS_RELEASE}"
fi
# The package manager's family: by ID, else by the first family ID_LIKE names.
family_of() {
    case "$1" in
        debian|ubuntu)                                    echo debian ;;
        fedora|rhel|centos|almalinux|rocky)               echo fedora ;;
        opensuse|opensuse-leap|opensuse-tumbleweed|sles|suse) echo suse ;;
        arch|archarm|cachyos|manjaro|endeavouros)          echo arch ;;
        alpine)                                           echo alpine ;;
    esac
}
FAMILY="$(family_of "${ID}")"
if [ -z "${FAMILY}" ]; then
    for like in ${ID_LIKE}; do
        FAMILY="$(family_of "${like}")"
        [ -n "${FAMILY}" ] && break
    done
fi
if [ -z "${FAMILY}" ]; then
    [ "${FORCE}" -eq 1 ] ||
        die "this installer knows Debian, Ubuntu, Fedora, RHEL, openSUSE, Arch and Alpine
  (and what derives from them), and this is '${ID:-unknown}'. The release may well
  run here: --force installs it anyway, without the package manager (so
  ca-certificates, tar, gzip, find, awk and curl or wget must already be here)."
    SKIP_PACKAGES=1
fi

# What the release will run on here — the tarball's install.sh decides,
# by the same tests and by starting the binary; this is the forecast, for the
# log and for --dry-run.
libc_forecast() {
    if ldd --version 2>&1 | grep -qi musl; then
        echo "the bundled glibc (this is a musl host)"
        return 0
    fi
    _v="$(getconf GNU_LIBC_VERSION 2>/dev/null || true)"
    _v="${_v#glibc }"
    case "${_v}" in
        "") echo "decided by starting the binary: this host's libc is unknown" ;;
        *)
            # Version order, numerically, field by field: is ${_v} >= ${BUILD_GLIBC}?
            if [ "$(printf '%s\n%s\n' "${BUILD_GLIBC}" "${_v}" | sort -t. -k1,1n -k2,2n | head -n 1)" = "${BUILD_GLIBC}" ]; then
                echo "the host's glibc ${_v}"
            else
                echo "the bundled glibc (the host's ${_v} is older than ${BUILD_GLIBC})"
            fi
            ;;
    esac
}

if [ -n "${INSTALLED}" ]; then
    log "upgrading feldspar from ${BASE_URL} (${ID:-unknown} ${ARCH})"
    [ "${INSTALLED}" = linux ] ||
        note "this host has the older ${INSTALLED} release; it moves to the one release, which has Python"
else
    log "installing feldspar from ${BASE_URL} (${ID:-unknown} ${ARCH})"
fi
note "libc: $(libc_forecast)"
[ "${DRY_RUN}" -eq 1 ] && log "dry run: nothing below is executed"

# ---------------------------------------------------------------------------
# What it takes to download, check and unpack — and to run
# ---------------------------------------------------------------------------

DOWNLOADER=""
if command -v curl >/dev/null 2>&1; then
    DOWNLOADER="curl"
elif command -v wget >/dev/null 2>&1; then
    DOWNLOADER="wget"
fi

# Where each family keeps its certificate bundle: Debian, Arch and Alpine,
# then Fedora/RHEL, then openSUSE.
has_ca_bundle() {
    for _bundle in /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt \
                   /etc/ssl/ca-bundle.pem; do
        [ -e "${_bundle}" ] && return 0
    done
    return 1
}

PACKAGES=""
if ! has_ca_bundle; then
    PACKAGES="ca-certificates"
    # openSUSE's ca-certificates is the tooling; the certificates are this.
    [ "${FAMILY}" = suse ] && PACKAGES="${PACKAGES} ca-certificates-mozilla"
fi
command -v tar >/dev/null 2>&1 || PACKAGES="${PACKAGES} tar"
command -v gzip >/dev/null 2>&1 || PACKAGES="${PACKAGES} gzip"
command -v find >/dev/null 2>&1 || PACKAGES="${PACKAGES} findutils"
command -v awk >/dev/null 2>&1 || PACKAGES="${PACKAGES} gawk"
# What checks a release's signature, where there are keys to check it with.
if [ -n "${RELEASE_KEYS}" ] && ! command -v openssl >/dev/null 2>&1; then
    PACKAGES="${PACKAGES} openssl"
fi
# Alpine's busybox wget speaks TLS; Debian's minimal images have neither tool.
[ -n "${DOWNLOADER}" ] || { PACKAGES="${PACKAGES} curl"; DOWNLOADER="curl"; }
PACKAGES="${PACKAGES# }"

if [ -n "${PACKAGES}" ]; then
    if [ "${SKIP_PACKAGES}" -eq 1 ]; then
        die "missing: ${PACKAGES}; install them, or drop --no-packages"
    fi
    log "installing ${PACKAGES}"
    # shellcheck disable=SC2086  # a word list, deliberately split
    case "${FAMILY}" in
        debian)
            run_root apt-get update -qq
            run_root env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq ${PACKAGES}
            ;;
        fedora) run_root dnf install -y -q ${PACKAGES} ;;
        suse)   run_root zypper --non-interactive --quiet install ${PACKAGES} ;;
        # A full upgrade with the install: Arch does not support updating the
        # package database without one.
        arch)   run_root pacman -Syu --needed --noconfirm ${PACKAGES} ;;
        alpine) run_root apk add --no-cache ${PACKAGES} ;;
    esac
fi

# Ed25519 with `openssl pkeyutl -rawin` is OpenSSL 3's; LibreSSL and OpenSSL 1.1
# cannot check the signature, so they are refused rather than skipped.
if [ -n "${RELEASE_KEYS}" ] && [ "${DRY_RUN}" -eq 0 ]; then
    _openssl="$(openssl version 2>/dev/null || true)"
    case "${_openssl}" in
        "OpenSSL "[3-9].*|"OpenSSL "[1-9][0-9]*) ;;
        *)
            die "checking the release's signature needs OpenSSL 3 or newer, and this host has
  ${_openssl:-no openssl}. On Debian or Ubuntu: apt-get install openssl (Debian 12 and
  Ubuntu 22.04 onward have 3); on Alpine: apk add openssl (3.17 onward); on Fedora
  or RHEL: dnf install openssl." ;;
    esac
fi

download() {  # download URL FILE: whether it could be
    case "$1" in
        # A release directory on this machine or a mount: a mirror, or the
        # build's own smoke test (scripts/lib/smoke-linux.sh).
        file://*) cp "${1#file://}" "$2" 2>/dev/null ;;
        *)
            case "${DOWNLOADER}" in
                curl) curl -fsSL --proto-redir '=https' -o "$2" "$1" ;;
                wget) wget -qO "$2" "$1" ;;
            esac
            ;;
    esac
}

fetch() {  # fetch URL FILE
    if [ "${DRY_RUN}" -eq 1 ]; then
        printf '    $ %s %s -> %s\n' "${DOWNLOADER}" "$1" "$2"
        return 0
    fi
    download "$1" "$2" || die "could not download $1"
}

# verify_signature FILE: is FILE.sig a signature of FILE by one of RELEASE_KEYS?
verify_signature() {
    for _key in ${RELEASE_KEYS}; do
        printf '%s\n' '-----BEGIN PUBLIC KEY-----' "${_key}" '-----END PUBLIC KEY-----' > "${TMP}/release-key.pem"
        openssl pkeyutl -verify -pubin -inkey "${TMP}/release-key.pem" -rawin \
            -in "$1" -sigfile "$1.sig" >/dev/null 2>&1 && return 0
    done
    return 1
}

# version_le A B: is release A at or below B?
version_le() {
    [ "$(printf '%s\n%s\n' "$1" "$2" | sort -t. -k1,1n -k2,2n -k3,3n | head -n 1)" = "$1" ]
}

# check_signed_release TARBALL: the release's signed manifest names TARBALL's
# SHA-256, and the signed list of releases has its version, not withdrawn —
# and, for the latest, as the newest. The manifest and the list are fetched
# from the same place as the tarball; it is the signature, not the server,
# that is trusted. Returns 1 when the release has no manifest at all.
check_signed_release() {
    _manifest="${OBJECT%.tar.gz}.release.json"
    download "${BASE_URL}/${_manifest}" "${TMP}/${_manifest}" || return 1
    download "${BASE_URL}/${_manifest}.sig" "${TMP}/${_manifest}.sig" ||
        die "${BASE_URL}/${_manifest} is there but its signature (.sig) is not. Nothing was installed."
    verify_signature "${TMP}/${_manifest}" ||
        die "the signature of ${_manifest} is not one of feldspar's release keys: this is not
  a release as feldspar published it. Nothing was installed."
    RELEASE_VERSION="$(sed -n 's/^  "version": "\([0-9.]*\)",\{0,1\}$/\1/p' "${TMP}/${_manifest}")"
    [ -n "${RELEASE_VERSION}" ] || die "${_manifest} names no version"
    if [ -n "${WANT_VERSION}" ] && [ "${RELEASE_VERSION}" != "${WANT_VERSION}" ]; then
        die "${BASE_URL}/${_manifest} is the signed manifest of ${RELEASE_VERSION}, not of ${WANT_VERSION}. Nothing was installed."
    fi
    _artifact="feldspar-${RELEASE_VERSION}-linux-${ARCH}.tar.gz"
    _want="$(sed -n "s/^    \"${_artifact}\": \"\([0-9a-f]\{64\}\)\",\{0,1\}\$/\1/p" "${TMP}/${_manifest}")"
    [ -n "${_want}" ] || die "the signed manifest of ${RELEASE_VERSION} has no SHA-256 for ${_artifact}"
    _got="$(sha256sum "$1" | cut -d' ' -f1)"
    [ "${_got}" = "${_want}" ] ||
        die "the download is not the tarball the signed manifest of ${RELEASE_VERSION} names
  (SHA-256 ${_got}, signed ${_want}). Nothing was installed; try again, and if it
  happens again, report it."

    download "${BASE_URL}/releases.txt" "${TMP}/releases.txt" &&
        download "${BASE_URL}/releases.txt.sig" "${TMP}/releases.txt.sig" ||
        die "the signed list of releases (${BASE_URL}/releases.txt and .sig) could not be downloaded"
    verify_signature "${TMP}/releases.txt" ||
        die "the signature of releases.txt is not one of feldspar's release keys. Nothing was installed."
    _withdrawn="$(sed -n "s/^withdrawn ${RELEASE_VERSION} //p" "${TMP}/releases.txt")"
    [ -z "${_withdrawn}" ] ||
        die "feldspar ${RELEASE_VERSION} has been withdrawn: ${_withdrawn}"
    grep -qx "release ${RELEASE_VERSION}" "${TMP}/releases.txt" ||
        die "feldspar ${RELEASE_VERSION} is not in the signed list of releases. Nothing was installed."
    if [ -z "${WANT_VERSION}" ]; then
        _newest="$(sed -n 's/^release //p' "${TMP}/releases.txt" | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)"
        [ "${RELEASE_VERSION}" = "${_newest}" ] ||
            die "${BASE_URL} serves ${RELEASE_VERSION} as the latest release, but the newest signed
  release is ${_newest}: the mirror is out of date, or holding a release back.
  --version ${_newest} installs it."
    fi
    note "signature ok: feldspar ${RELEASE_VERSION}, as released"
    return 0
}

# ---------------------------------------------------------------------------
# Download, check, unpack, install
# ---------------------------------------------------------------------------

TMP="$(mktemp -d "${TMPDIR:-/tmp}/feldspar-install.XXXXXX")"
trap 'rm -rf "${TMP}"' EXIT INT TERM

log "downloading ${OBJECT}"
if [ -n "${WANT_VERSION}" ] && [ "${DRY_RUN}" -eq 0 ]; then
    # Said plainly, rather than as a download error: a version that was never
    # released, or not for this architecture.
    release_exists() {
        case "$1" in
            file://*) [ -f "${1#file://}" ] ;;
            *)
                case "${DOWNLOADER}" in
                    curl) curl -fsIL --proto-redir '=https' -o /dev/null "$1" ;;
                    wget) wget -q --spider "$1" ;;
                esac
                ;;
        esac
    }
    release_exists "${BASE_URL}/${OBJECT}" ||
        die "there is no feldspar ${WANT_VERSION} for linux ${ARCH} at ${BASE_URL}; ${BASE_URL}/versions.txt lists the releases"
fi
fetch "${BASE_URL}/${OBJECT}" "${TMP}/${OBJECT}"

# Checked against its .sha256 when releases are not signed (no RELEASE_KEYS),
# or for a release from before they were; otherwise against the signed
# manifest alone, since a .sha256 from the same server proves only that the
# download was not cut short.
check_sha256() {
    fetch "${BASE_URL}/${OBJECT}.sha256" "${TMP}/${OBJECT}.sha256"
    [ "${DRY_RUN}" -eq 1 ] && return 0
    # The checksum file names the published object, so it checks in place.
    # busybox's sha256sum takes -c as well as coreutils' does.
    (cd "${TMP}" && sha256sum -c "${OBJECT}.sha256" >/dev/null) ||
        die "the download does not match its checksum; try again"
    note "checksum ok"
}
if [ -z "${RELEASE_KEYS}" ]; then
    check_sha256
elif [ "${DRY_RUN}" -eq 1 ]; then
    fetch "${BASE_URL}/${OBJECT%.tar.gz}.release.json" "${TMP}/${OBJECT%.tar.gz}.release.json"
    fetch "${BASE_URL}/${OBJECT%.tar.gz}.release.json.sig" "${TMP}/${OBJECT%.tar.gz}.release.json.sig"
    fetch "${BASE_URL}/releases.txt" "${TMP}/releases.txt"
    note "(the tarball is checked against the signed manifest, and releases.txt's signature)"
elif ! check_signed_release "${TMP}/${OBJECT}"; then
    if [ -n "${WANT_VERSION}" ] && version_le "${WANT_VERSION}" "${LAST_UNSIGNED_RELEASE}"; then
        printf 'warning: %s is from before releases were signed: it is checked against its .sha256 only\n' "${WANT_VERSION}" >&2
        check_sha256
    else
        die "there is no signed manifest (${OBJECT%.tar.gz}.release.json) at ${BASE_URL}: this is not a
  release as feldspar published it. Nothing was installed."
    fi
fi

if [ "${DRY_RUN}" -eq 0 ]; then
    tar -xzf "${TMP}/${OBJECT}" -C "${TMP}"
    TREE=""
    for d in "${TMP}"/feldspar-*/; do
        [ -x "${d}install.sh" ] && TREE="${d%/}"
    done
    [ -n "${TREE}" ] || die "the tarball has no feldspar-*/install.sh in it"
else
    TREE="${TMP}/feldspar-<version>"
fi

log "installing to ${PREFIX}"
# The tarball's own installer: it knows the tree's layout, chooses the libc,
# swaps the tree in and restarts what was running — so the two install paths
# cannot drift apart. It also links feldspar onto PATH. Its closing advice
# is for a hand install; ours follows below.
if [ "${RESTART}" -eq 1 ]; then
    run_root "${TREE}/install.sh" --no-next-steps
else
    run_root "${TREE}/install.sh" --no-next-steps --no-restart
fi

if [ "${DRY_RUN}" -eq 1 ]; then
    log "dry run finished; nothing above was executed"
    exit 0
fi

log "installed ${PREFIX}/bin/feldspar, on PATH as ${LINK}"
if [ -n "${INSTALLED}" ]; then
    echo
    if [ "${RESTART}" -eq 1 ]; then
        echo "The upgrade is done: running feldspar units were stopped for the swap and started again."
    else
        echo "The upgrade is done. --no-restart left running feldspar processes on the old release"
        echo "until they are restarted."
    fi
    echo "Nothing else needs to run again: \`feldspar setup\` is for a new host."
    exit 0
fi
cat <<EOF

Next, make this machine an instance — either of:

  sudo feldspar setup --server  a production server: PostgreSQL on this host, a
                                feldspar system account and a service started at boot
  feldspar setup --dev          a development instance: SQLite, and you start
                                \`feldspar serve\` yourself
  feldspar setup                asks which, and which database

\`feldspar setup --help\` lists the options (a PostgreSQL elsewhere, a domain).
To upgrade later, run this installer again: it stops and starts running feldspar
units itself, and keeps the previous release as ${PREFIX}.old.
EOF
