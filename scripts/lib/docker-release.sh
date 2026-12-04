# shellcheck shell=bash
#
# Publishing a release's Docker image to Docker Hub: deploy/docker, as tagged
# vX.Y.Z, built and pushed as saltcorn/feldspar:X.Y.Z, and as
# saltcorn/feldspar:latest when X.Y.Z is the newest release. The last step of
# `scripts/build-static.sh --release` on an x86_64 machine, and the whole of
# `scripts/docker-release.sh`, which pushes it again when that step failed (or
# for a release published before there was one).
#
# The image installs the release from the bucket, by its versioned name, and
# which release is written in the Dockerfile (RELEASE_VERSION=, set by the
# release commit, scripts/lib/release.sh). So it is built from the tag's own
# deploy/docker, not this checkout's, and only once the tarball is published:
# the build downloads it.
#
# x86_64 only, as the Dockerfile is: the aarch64 run of a release pushes no
# image, and a multi-architecture image is for when the Dockerfile has a
# second architecture.
#
# Needs, on the machine that publishes: docker with buildx, `docker login`
# (Docker Hub, with push access to the saltcorn organisation), and
# `docker login dhi.io` (the image's base).
#
# The caller provides REPO_ROOT, log, and scripts/lib/release.sh, sourced.

# Where the image is pushed.
readonly DOCKER_REPOSITORY="${DOCKER_REPOSITORY:-saltcorn/feldspar}"
# What it is built for: the architecture the Dockerfile downloads.
readonly DOCKER_PLATFORM="linux/amd64"

# docker_release_preflight: before the build, can this machine build and push
# the image? (Whether it is logged in shows only at the push; that failure is
# the one scripts/docker-release.sh is for.)
docker_release_preflight() {
    command -v docker >/dev/null ||
        release_die "a release pushes its Docker image, and docker is not on PATH (--no-docker-image to publish without it)"
    docker buildx version >/dev/null 2>&1 ||
        release_die "a release builds its Docker image with docker buildx, which is not available (--no-docker-image to publish without it)"
}

# docker_release VERSION IS_LATEST WORKDIR: build vVERSION's deploy/docker,
# check that the image runs and is VERSION, and push it as VERSION (and as
# latest, when IS_LATEST is 1). Returns non-zero, having said why, on any
# failure: the caller decides what that means for the run.
docker_release() {
    local version="$1" is_latest="$2" workdir="$3"
    local context="${workdir}/docker-context" image="${DOCKER_REPOSITORY}:${version}"
    local tags=() pinned out
    tags=(--tag "${image}")
    [[ "${is_latest}" -eq 1 ]] && tags+=(--tag "${DOCKER_REPOSITORY}:latest")

    rm -rf "${context}"
    mkdir -p "${context}"
    git -C "${REPO_ROOT}" archive "v${version}" deploy/docker | tar -x -C "${context}" || {
        echo "error: could not read deploy/docker at v${version}" >&2
        return 1
    }
    pinned="$(release_dockerfile_version < "${context}/${RELEASE_DOCKERFILE}")"
    [[ "${pinned}" == "${version}" ]] || {
        echo "error: the Dockerfile at v${version} installs ${pinned:-the latest release}, not ${version}; it was tagged before releases set the Dockerfile's version" >&2
        return 1
    }

    log "building the Docker image ${image} from v${version}'s deploy/docker"
    docker buildx build --pull --load --platform "${DOCKER_PLATFORM}" "${tags[@]}" \
        "${context}/deploy/docker" || {
        echo "error: the Docker image did not build (is this machine logged in to dhi.io? docker login dhi.io)" >&2
        return 1
    }
    # The image's binary is the release's: it starts, and says so.
    out="$(docker run --rm --platform "${DOCKER_PLATFORM}" --entrypoint feldspar "${image}" --version)" || {
        echo "error: feldspar --version does not run in ${image}" >&2
        return 1
    }
    [[ "${out}" == "feldspar ${version} "* ]] || {
        echo "error: ${image} holds '${out}', not feldspar ${version}" >&2
        return 1
    }
    log "${image}: ${out}"

    log "pushing ${image}"
    docker push "${image}" || {
        echo "error: could not push ${image} (is this machine logged in to Docker Hub? docker login)" >&2
        return 1
    }
    if [[ "${is_latest}" -eq 1 ]]; then
        log "pushing ${DOCKER_REPOSITORY}:latest"
        docker push "${DOCKER_REPOSITORY}:latest" || {
            echo "error: could not push ${DOCKER_REPOSITORY}:latest" >&2
            return 1
        }
    else
        log "a newer release is published: leaving ${DOCKER_REPOSITORY}:latest as it is"
    fi
    cat <<EOF

The Docker image is published:

  docker pull ${image}
EOF
}
