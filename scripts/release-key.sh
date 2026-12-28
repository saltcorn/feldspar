#!/usr/bin/env bash
#
# The Ed25519 keys feldspar releases are signed with (docs/RELEASING.md).
#
#   scripts/release-key.sh generate FILE   make a private key in FILE (mode 600)
#                                          and print its public key
#   scripts/release-key.sh public FILE     print FILE's public key, as
#                                          scripts/install.sh's RELEASE_KEYS has it
#   scripts/release-key.sh sign FILE...    sign each FILE with the key in
#                                          $FELDSPAR_RELEASE_SIGNING_KEY, as FILE.sig
#   scripts/release-key.sh verify FILE     check FILE.sig against every key in
#                                          scripts/install.sh
#
# Needs OpenSSL 3. The private key never goes into the repository, the bucket
# or CI: keep it offline, and the spare apart from it.

set -euo pipefail

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"

die() { echo "error: $*" >&2; exit 1; }

public_of() {
    openssl pkey -in "$1" -pubout -outform DER | base64 -w0
    echo
}

case "${1:-}" in
    generate)
        [[ $# -eq 2 ]] || die "usage: $0 generate FILE"
        [[ ! -e "$2" ]] || die "$2 exists; a key is never written over"
        (umask 077 && openssl genpkey -algorithm ed25519 -out "$2")
        public_of "$2"
        ;;
    public)
        [[ $# -eq 2 ]] || die "usage: $0 public FILE"
        public_of "$2"
        ;;
    sign)
        shift
        [[ -n "${FELDSPAR_RELEASE_SIGNING_KEY:-}" ]] || die "set FELDSPAR_RELEASE_SIGNING_KEY to the key's file"
        for file in "$@"; do
            openssl pkeyutl -sign -rawin -inkey "${FELDSPAR_RELEASE_SIGNING_KEY}" -in "${file}" -out "${file}.sig"
            echo "signed ${file}"
        done
        ;;
    verify)
        [[ $# -eq 2 ]] || die "usage: $0 verify FILE"
        keys="$(sed -n 's/^RELEASE_KEYS="\(.*\)"$/\1/p' "${REPO_ROOT}/scripts/install.sh")"
        [[ -n "${keys}" ]] || die "scripts/install.sh embeds no release keys yet"
        pem="$(mktemp)"
        trap 'rm -f "${pem}"' EXIT
        for key in ${keys}; do
            printf '%s\n' '-----BEGIN PUBLIC KEY-----' "${key}" '-----END PUBLIC KEY-----' > "${pem}"
            if openssl pkeyutl -verify -pubin -inkey "${pem}" -rawin -in "$2" -sigfile "$2.sig" >/dev/null 2>&1; then
                echo "$2: signed by ${key}"
                exit 0
            fi
        done
        die "$2.sig is not a signature by any key in scripts/install.sh"
        ;;
    *)
        sed -n '3,16p' "$0" | sed 's/^# \{0,1\}//'
        [[ "${1:-}" == -h || "${1:-}" == --help ]] || exit 2
        ;;
esac
