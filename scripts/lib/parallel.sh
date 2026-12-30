# shellcheck shell=bash
#
# How much of this machine `scripts/build-static.sh` uses at once: the cargo jobs
# of its container build, and the distribution images its smoke test runs side by
# side. Sourced by it (bash 5.1 or newer, for `wait -n -p`); it provides `log`.

# performance_cores [SYSFS]: the number of physical performance cores.
#
# On an Intel hybrid CPU the kernel lists the P-cores' CPUs in
# devices/cpu_core/cpus. Anywhere else every core counts as one. Hyperthreads
# of one core are counted once.
performance_cores() {
    local sys="${1:-/sys}" list="" range cpu cores
    if [[ -r "${sys}/devices/cpu_core/cpus" ]]; then
        list="$(< "${sys}/devices/cpu_core/cpus")"
    elif [[ -r "${sys}/devices/system/cpu/online" ]]; then
        list="$(< "${sys}/devices/system/cpu/online")"
    fi
    [[ -n "${list}" ]] || { nproc; return; }
    # The list is ranges, `0-3,8`; a core is named by the CPUs that share it.
    cores="$(for range in ${list//,/ }; do
        for ((cpu = ${range%-*}; cpu <= ${range#*-}; cpu++)); do
            cat "${sys}/devices/system/cpu/cpu${cpu}/topology/core_cpus_list" 2>/dev/null ||
                echo "${cpu}"
        done
    done | sort -u | wc -l)"
    echo "${cores}"
}

# available_gib [MEMINFO]: the memory that can be had without swapping, in whole
# GiB; nothing where the kernel does not say.
available_gib() {
    awk '/^MemAvailable:/ { print int($2 / 1048576) }' "${1:-/proc/meminfo}" 2>/dev/null || true
}

# build_jobs [CORES] [MEMINFO]: cargo jobs for the container build.
#
# One per core, performance or not, where there is 1 GiB of available memory for
# each. Without this the build gets the `jobs = 4` of .cargo/config.toml, which
# is in the build context. That cap is for a test run in a desktop session, where
# running out of memory closes the terminal; a container is outside the session,
# and builds one binary rather than a hundred. Short of memory, it is still 4.
build_jobs() {
    local cores="${1:-$(nproc)}" jobs
    jobs="$(available_gib "${2:-}")"
    jobs="${jobs:-4}"
    ((jobs >= 4)) || jobs=4
    ((jobs <= cores)) || jobs="${cores}"
    echo "${jobs}"
}

# smoke_at_once [JOBS]: how many smoke test containers run at a time: JOBS (what
# build-static.sh's -j gave), or one per performance core without it.
smoke_at_once() {
    if [[ -n "${1:-}" ]]; then echo "$1"; else performance_cores; fi
}

# smoke_tmp_in_memory AT_ONCE [MEMINFO]: may AT_ONCE containers have /tmp in memory?
#
# The release is about 1 GB unpacked, and each install writes it twice: unpacked
# in /tmp, then copied to the prefix. Side by side, the containers wait for the
# disk and not for a core, so /tmp is kept off it. An upgrade has two trees in
# /tmp, hence 2 GiB a container, and one more that is left for everything else.
smoke_tmp_in_memory() {
    local gib
    gib="$(available_gib "${2:-}")"
    [[ -n "${gib}" ]] && ((gib >= $1 * 3))
}

# The docker clients smoke_images has running: process id -> container name.
declare -A SMOKE_RUNNING=()

# smoke_images AT_ONCE RELEASE INSTALLER SCRIPT OBJECT PREFIX LOGS IMAGE...
#
# Run SCRIPT (scripts/lib/smoke-linux.sh) in a container of each IMAGE, AT_ONCE
# of them at a time, in the order given. An IMAGE may be followed by the script's
# options, in the same word: "alpine:3 --venv". Each container's output is kept
# in LOGS, and shown when it fails, or for the lines that say what it found. A
# failure does not stop the others: every image that fails is reported, and
# then the status is 1.
smoke_images() {
    local at_once="$1" release="$2" installer="$3" script="$4" object="$5" prefix="$6" logs="$7"
    shift 7
    local -A image_of=() log_of=() started=()
    local failed=() mounts=() spec image options name pid status n=0
    mkdir -p "${logs}"
    # `exec`, which docker turns off by default: the tree's install.sh runs there.
    smoke_tmp_in_memory "${at_once}" && mounts=(--tmpfs "/tmp:exec,mode=1777")
    while [[ $# -gt 0 || ${#SMOKE_RUNNING[@]} -gt 0 ]]; do
        if [[ $# -gt 0 && ${#SMOKE_RUNNING[@]} -lt ${at_once} ]]; then
            spec="$1"
            shift
            read -ra options <<<"${spec}"
            image="${options[0]}"
            options=("${options[@]:1}")
            n=$((n + 1))
            name="feldspar-smoke-$$-${n}"
            log "smoke test on ${spec}"
            docker run --rm --name "${name}" \
                -v "${release}:/release:ro" \
                -v "${installer}:/install.sh:ro" \
                -v "${script}:/smoke.sh:ro" ${mounts[@]+"${mounts[@]}"} \
                "${image}" sh /smoke.sh /release "${object}" "${prefix}" \
                ${options[@]+"${options[@]}"} > "${logs}/${n}.log" 2>&1 &
            pid=$!
            SMOKE_RUNNING[${pid}]="${name}"
            image_of[${pid}]="${image}"
            log_of[${pid}]="${logs}/${n}.log"
            started[${pid}]="${SECONDS}"
            continue
        fi
        pid=""
        status=0
        wait -n -p pid "${!SMOKE_RUNNING[@]}" || status=$?
        # Not a container's status: `wait` found none of them. Never a pass.
        [[ -n "${pid}" ]] ||
            { echo "error: lost track of the smoke test's containers (wait: ${status})" >&2; return 1; }
        unset "SMOKE_RUNNING[${pid}]"
        image="${image_of[${pid}]}"
        if [[ ${status} -eq 0 ]]; then
            log "passed on ${image} ($((SECONDS - started[${pid}])) s)"
            grep -E '^smoke: (libc choice|maps|NEEDS)' "${log_of[${pid}]}" | sed 's/^/    /' || true
        else
            failed+=("${image}")
            echo "error: the artifact failed its smoke test on ${image}:" >&2
            cat "${log_of[${pid}]}" >&2
        fi
    done
    if [[ ${#failed[@]} -gt 0 ]]; then
        echo "error: the smoke test failed on: ${failed[*]}" >&2
        return 1
    fi
}

# Remove the containers a script that is stopping (Ctrl-C) leaves running. They
# are background jobs, which Ctrl-C does not reach.
smoke_cleanup() {
    [[ ${#SMOKE_RUNNING[@]} -gt 0 ]] || return 0
    kill "${!SMOKE_RUNNING[@]}" 2>/dev/null || true
    docker rm -f "${SMOKE_RUNNING[@]}" >/dev/null 2>&1 || true
    SMOKE_RUNNING=()
}
