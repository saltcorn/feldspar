#!/usr/bin/env bash
#
# Build and push the Docker image of a published release, X.Y.Z:
#
#   scripts/docker-release.sh 0.1.9
#
# `scripts/build-static.sh --release X.Y.Z` does this itself, last, on its
# x86_64 run. This is for when that step failed after the release was
# published (no `docker login`, a registry that refused the push), which running
# the release again cannot finish: a published version is never published
# again. It pushes saltcorn/feldspar:X.Y.Z, and :latest when X.Y.Z is the
# newest release in the bucket (latest.txt). scripts/lib/docker-release.sh has
# the how and the why.
set -euo pipefail

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
readonly REPO_ROOT
# shellcheck source-path=SCRIPTDIR source=lib/release.sh
source "${REPO_ROOT}/scripts/lib/release.sh"
# shellcheck source-path=SCRIPTDIR source=lib/docker-release.sh
source "${REPO_ROOT}/scripts/lib/docker-release.sh"

log() { printf '\033[1m==>\033[0m %s\n' "$*"; }

usage() {
    cat <<EOF
Usage: scripts/docker-release.sh X.Y.Z

Build the Docker image of release X.Y.Z from deploy/docker at its tag, vX.Y.Z,
and push it to Docker Hub as ${DOCKER_REPOSITORY}:X.Y.Z, and as
${DOCKER_REPOSITORY}:latest when X.Y.Z is the newest release. X.Y.Z must be
published (its x86_64 tarball is in ${R2_PUBLIC_BASE}).
Needs docker with buildx, docker login (Docker Hub) and docker login dhi.io.
EOF
}

[[ $# -eq 1 ]] || { usage >&2; exit 2; }
case "$1" in -h|--help) usage; exit 0 ;; esac
VERSION="$1"
release_version_is_valid "${VERSION}" ||
    { echo "error: the version is X.Y.Z (e.g. 0.1.9), got '${VERSION}'" >&2; exit 2; }

docker_release_preflight
command -v curl >/dev/null || release_die "this needs curl, to ask the bucket which release is the latest"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/feldspar-docker-release.XXXXXX")"
trap 'rm -rf "${WORK}"' EXIT

git -C "${REPO_ROOT}" rev-parse -q --verify "refs/tags/v${VERSION}" >/dev/null ||
    git -C "${REPO_ROOT}" fetch --quiet --tags origin ||
    release_die "could not fetch the tags from origin"
git -C "${REPO_ROOT}" rev-parse -q --verify "refs/tags/v${VERSION}" >/dev/null ||
    release_die "v${VERSION} is not tagged; release it with scripts/build-static.sh --release ${VERSION}"

# Published, to the end (its checksum is uploaded last): the build downloads it.
OBJECT="$(release_versioned_object "${VERSION}" linux-x86_64)"
curl -fsSI "${R2_PUBLIC_BASE}/${OBJECT}.sha256" >/dev/null ||
    release_die "${R2_PUBLIC_BASE}/${OBJECT} is not published; the image installs it"

LATEST="$(curl -fsS "${R2_PUBLIC_BASE}/${RELEASE_LATEST_OBJECT}")" ||
    release_die "could not read ${R2_PUBLIC_BASE}/${RELEASE_LATEST_OBJECT}"
IS_LATEST=0
release_version_ge "${VERSION}" "${LATEST}" && IS_LATEST=1

docker_release "${VERSION}" "${IS_LATEST}" "${WORK}" ||
    release_die "the image of ${VERSION} was not published"
