//! `scripts/install.sh`: the curl-to-sh installer published beside the release.
//!
//! Run for real against a fake release served from a `file://` URL, with
//! `sudo` on `PATH` replaced by a stub that records what it was asked to run
//! and runs none of it — the install target is the fixed `/opt/feldspar`, which
//! a test may not write. Under the stub, a recorded `install.sh` call *is* the
//! install.
//!
//! The release is named after the machine's architecture, so the runs that use
//! the real `uname` need an x86_64 machine. Another distribution is stood in for with
//! `FELDSPAR_OS_RELEASE`, and a machine missing a tool with a `PATH` of links
//! that leaves it out.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixture: starts the programs a test drives (the server binary, git, npm, a browser) directly"
)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "feldspar-install-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_executable(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A release directory as the bucket holds it: `feldspar-linux-x86_64.tar.gz`
/// (a `feldspar-<version>/` tree with an install.sh) and its checksum.
fn fake_release(dir: &Path) -> PathBuf {
    let tree = dir.join("build/feldspar-0.1.0-test");
    write_executable(&tree.join("bin/feldspar"), "#!/bin/sh\necho feldspar\n");
    write_executable(&tree.join("install.sh"), "#!/bin/sh\necho installed\n");
    let release = dir.join("release");
    fs::create_dir_all(&release).unwrap();
    let ok = Command::new("tar")
        .arg("-czf")
        .arg(release.join(OBJECT))
        .arg("-C")
        .arg(dir.join("build"))
        .arg("feldspar-0.1.0-test")
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let sum = Command::new("sha256sum")
        .arg(OBJECT)
        .current_dir(&release)
        .output()
        .unwrap();
    fs::write(release.join(format!("{OBJECT}.sha256")), sum.stdout).unwrap();
    release
}

/// What the installer fetches on an x86_64 machine.
const OBJECT: &str = "feldspar-linux-x86_64.tar.gz";

fn on_x86_64() -> bool {
    Command::new("uname").arg("-m").output().is_ok_and(|o| {
        matches!(
            String::from_utf8_lossy(&o.stdout).trim(),
            "x86_64" | "amd64"
        )
    })
}

/// Run the installer with a recording `sudo` first on PATH.
fn install(dir: &Path, release: &Path, extra: &[&str]) -> (Output, String) {
    install_with(&installer_with_key(dir, ""), dir, release, extra)
}

/// The same, with another copy of the installer.
fn install_with(script: &Path, dir: &Path, release: &Path, extra: &[&str]) -> (Output, String) {
    let bin = dir.join("bin");
    let log = dir.join("sudo.log");
    write_executable(
        &bin.join("sudo"),
        &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n", log.display()),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = Command::new("sh")
        .arg(script)
        .args([
            "--base-url",
            &format!("file://{}", release.display()),
            "--no-packages",
        ])
        .args(extra)
        .env("PATH", path)
        .env("TMPDIR", dir)
        .output()
        .unwrap();
    (out, fs::read_to_string(&log).unwrap_or_default())
}

fn as_root() -> bool {
    // A root test run would not go through the sudo stub, and would install.
    Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
}

fn on_a_known_distribution() -> bool {
    let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    [
        "ID=debian",
        "ID=ubuntu",
        "ID=alpine",
        "ID=fedora",
        "ID=arch",
        "ID_LIKE=debian",
        "ID_LIKE=\"ubuntu debian\"",
    ]
    .iter()
    .any(|l| release.lines().any(|r| r == *l))
}

#[test]
fn installs_the_downloaded_tree_with_its_own_installer() {
    if as_root() || !on_a_known_distribution() || !on_x86_64() {
        eprintln!("skipped: needs a non-root run on x86_64 Debian, Ubuntu or Alpine");
        return;
    }
    let dir = scratch("ok");
    let release = fake_release(&dir);
    let (out, sudo) = install(&dir, &release, &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "install.sh failed\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Only the tarball's own installer, out of the unpacked tree — which links
    // feldspar onto PATH (`install_tree`) and prints its own outcome, and leaves
    // the next step to this script.
    let calls: Vec<&str> = sudo.lines().collect();
    assert_eq!(calls.len(), 1, "{calls:#?}");
    assert!(
        calls[0].ends_with("/feldspar-0.1.0-test/install.sh --no-next-steps"),
        "{calls:#?}"
    );
    assert!(stdout.contains("checksum ok"));
    // It points at the next step — or, where /opt/feldspar already holds an
    // install (the machine running the tests may have one), says the upgrade
    // is the whole job.
    if Path::new("/opt/feldspar/VARIANT").exists() {
        assert!(stdout.contains("The upgrade is done"), "{stdout}");
        assert!(!stdout.contains("restart the service"), "{stdout}");
    } else {
        assert!(
            stdout.contains("feldspar setup --dev") && stdout.contains("feldspar setup --server"),
            "{stdout}"
        );
    }
    // And cleans up after itself.
    assert!(
        !fs::read_dir(&dir).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("feldspar-install.")),
        "the download directory was left behind"
    );
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_download_that_does_not_match_its_checksum_installs_nothing() {
    if as_root() || !on_a_known_distribution() || !on_x86_64() {
        eprintln!("skipped: needs a non-root run on x86_64 Debian, Ubuntu or Alpine");
        return;
    }
    let dir = scratch("bad-sum");
    let release = fake_release(&dir);
    fs::write(
        release.join(format!("{OBJECT}.sha256")),
        format!("{}  {OBJECT}\n", "0".repeat(64)),
    )
    .unwrap();
    let (out, sudo) = install(&dir, &release, &[]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("checksum"));
    assert!(
        sudo.is_empty(),
        "nothing should have been installed: {sudo}"
    );
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn dry_run_downloads_and_installs_nothing() {
    if as_root() || !on_a_known_distribution() || !on_x86_64() {
        eprintln!("skipped: needs a non-root run on x86_64 Debian, Ubuntu or Alpine");
        return;
    }
    let dir = scratch("dry");
    let (out, sudo) = install(&dir, &dir.join("no-release-here"), &["--dry-run"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(sudo.is_empty(), "{sudo}");
    assert!(
        stdout.contains(&format!("{OBJECT} -> ")) && stdout.contains("install.sh --no-next-steps"),
        "{stdout}"
    );
    fs::remove_dir_all(&dir).ok();
}

/// `--version X.Y.Z` installs that release, by its versioned name, beside a
/// latest release it leaves alone; a version that is not there is said to be
/// missing, and one that is not X.Y.Z is refused before anything is fetched.
#[test]
fn version_installs_that_release_or_says_it_is_not_there() {
    if as_root() || !on_a_known_distribution() || !on_x86_64() {
        eprintln!("skipped: needs a non-root run on x86_64 Debian, Ubuntu or Alpine");
        return;
    }
    let dir = scratch("version");
    let release = fake_release(&dir);
    let versioned = "feldspar-0.3.2-linux-x86_64.tar.gz";
    fs::copy(release.join(OBJECT), release.join(versioned)).unwrap();
    let sum = fs::read_to_string(release.join(format!("{OBJECT}.sha256"))).unwrap();
    fs::write(
        release.join(format!("{versioned}.sha256")),
        sum.replace(OBJECT, versioned),
    )
    .unwrap();
    // The latest is not what is asked for: a broken one shows it is not read.
    fs::write(release.join(OBJECT), "not this one").unwrap();

    let (out, sudo) = install(&dir, &release, &["--version", "0.3.2"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains(&format!("downloading {versioned}")),
        "{stdout}"
    );
    assert!(sudo.contains("/install.sh --no-next-steps"), "{sudo}");

    let (out, sudo) = install(&dir, &release, &["--version", "0.3.3"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("there is no feldspar 0.3.3 for linux x86_64")
            && stderr.contains("versions.txt"),
        "{stderr}"
    );
    assert!(sudo.lines().count() == 1, "installed again: {sudo}");

    for bad in ["0.3", "latest", "0.3.2-rc1"] {
        let (out, _) = install(&dir, &release, &["--version", bad]);
        assert_eq!(out.status.code(), Some(2), "{bad}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("--version takes a release version"),
            "{bad}"
        );
    }
    fs::remove_dir_all(&dir).ok();
}

/// It is published as plain `sh`, and must stay that way: Alpine has no bash.
#[test]
fn the_installer_is_posix_sh_and_documented() {
    let text = fs::read_to_string(script()).unwrap();
    assert!(text.starts_with("#!/bin/sh\n"));
    assert!(
        !text.contains("[["),
        "a bashism ([[) in a script Alpine's sh runs"
    );
    let mode = fs::metadata(script()).unwrap().permissions().mode();
    assert!(mode & 0o111 != 0, "scripts/install.sh should be executable");
    let ok = Command::new("sh")
        .arg("-n")
        .arg(script())
        .status()
        .unwrap()
        .success();
    assert!(ok, "sh -n rejects scripts/install.sh");

    let readme =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../README.md")).unwrap();
    assert!(
        readme.contains("curl -fsSL https://feldspar-latest-static.saltcorn.com/install.sh | sh"),
        "README should give the one-line install"
    );
}

/// Run the installer in `--dry-run` as if on another distribution
/// (`os_release` is the file's contents), with `PATH` limited to links to
/// `tools` plus a sudo that does nothing: the plan is what is checked.
fn dry_run_as(dir: &Path, os_release: &str, tools: &[&str], extra: &[&str]) -> Output {
    let osr = dir.join("os-release");
    fs::write(&osr, os_release).unwrap();
    let bin = dir.join("tools");
    fs::create_dir_all(&bin).unwrap();
    for tool in tools {
        let found = std::env::var_os("PATH")
            .into_iter()
            .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .map(|d| d.join(tool))
            .find(|c| c.is_file());
        if let Some(found) = found {
            let link = bin.join(tool);
            if fs::symlink_metadata(&link).is_err() {
                std::os::unix::fs::symlink(found, link).unwrap();
            }
        }
    }
    if fs::symlink_metadata(bin.join("sudo")).is_err() {
        write_executable(&bin.join("sudo"), "#!/bin/sh\nexit 0\n");
    }
    Command::new(bin.join("sh"))
        .arg(installer_with_key(dir, ""))
        .arg("--dry-run")
        .args(extra)
        .env("PATH", &bin)
        .env("FELDSPAR_OS_RELEASE", &osr)
        .env("TMPDIR", dir)
        .output()
        .unwrap()
}

/// What every run needs, and no downloader: so the plan installs one.
const BASE_TOOLS: &[&str] = &[
    "sh", "id", "cat", "uname", "mktemp", "rm", "dirname", "grep", "sed", "sort", "head",
    "getconf", "tar", "gzip", "find", "awk", "printf",
];

/// R2.1: Fedora/RHEL, openSUSE and Arch, and their derivatives by ID_LIKE,
/// are known, and get their own package manager.
#[test]
fn each_family_installs_what_is_missing_with_its_own_package_manager() {
    if as_root() {
        eprintln!("skipped: needs a non-root run");
        return;
    }
    let cases = [
        ("ID=fedora\n", "dnf install -y -q curl"),
        (
            "ID=almalinux\nID_LIKE=\"rhel centos fedora\"\n",
            "dnf install -y -q curl",
        ),
        (
            "ID=rocky\nID_LIKE=\"rhel centos fedora\"\n",
            "dnf install -y -q curl",
        ),
        (
            "ID=opensuse-tumbleweed\nID_LIKE=\"opensuse suse\"\n",
            "zypper --non-interactive --quiet install curl",
        ),
        (
            "ID=opensuse-leap\nID_LIKE=\"suse opensuse\"\n",
            "zypper --non-interactive --quiet install curl",
        ),
        ("ID=arch\n", "pacman -Syu --needed --noconfirm curl"),
        (
            "ID=cachyos\nID_LIKE=arch\n",
            "pacman -Syu --needed --noconfirm curl",
        ),
        (
            "ID=manjaro\nID_LIKE=arch\n",
            "pacman -Syu --needed --noconfirm curl",
        ),
        (
            "ID=endeavouros\nID_LIKE=arch\n",
            "pacman -Syu --needed --noconfirm curl",
        ),
        (
            "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n",
            "apt-get install -y -qq curl",
        ),
        ("ID=mx\nID_LIKE=debian\n", "apt-get install -y -qq curl"),
        ("ID=alpine\n", "apk add --no-cache curl"),
    ];
    for (os_release, expected) in cases {
        let dir = scratch("family");
        let out = dry_run_as(&dir, os_release, BASE_TOOLS, &[]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{os_release}: {stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            stdout.contains(expected),
            "{os_release}: expected `{expected}`:\n{stdout}"
        );
        fs::remove_dir_all(&dir).ok();
    }

    // A minimal container's missing find and awk are installed too, under the
    // family's names; the tools that are here are not.
    let dir = scratch("family-tools");
    let tools: Vec<&str> = BASE_TOOLS
        .iter()
        .copied()
        .filter(|t| *t != "find" && *t != "awk")
        .chain(["curl"])
        .collect();
    let out = dry_run_as(&dir, "ID=fedora\n", &tools, &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("dnf install -y -q findutils gawk"),
        "{stdout}"
    );
    fs::remove_dir_all(&dir).ok();

    // And what it does not know is refused, naming what it does.
    let dir = scratch("family-unknown");
    let out = dry_run_as(&dir, "ID=gentoo\n", BASE_TOOLS, &[]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Fedora, RHEL, openSUSE, Arch and Alpine") && stderr.contains("'gentoo'"),
        "{stderr}"
    );
    fs::remove_dir_all(&dir).ok();
}

/// The one release is fetched, whatever an older host has installed, and the
/// plan says which libc it will run on; `--no-restart` reaches the tarball's
/// installer.
#[test]
fn the_release_is_fetched_and_its_libc_forecast() {
    if as_root() {
        eprintln!("skipped: needs a non-root run");
        return;
    }
    let dir = scratch("linux");
    let tools: Vec<&str> = BASE_TOOLS.iter().copied().chain(["curl", "ldd"]).collect();
    let out = dry_run_as(&dir, "ID=debian\n", &tools, &["--no-restart"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains("feldspar-linux-x86_64.tar.gz -> "),
        "{stdout}"
    );
    assert!(
        stdout.contains("install.sh --no-next-steps --no-restart"),
        "{stdout}"
    );
    let libc = stdout
        .lines()
        .find(|l| l.trim_start().starts_with("libc: "))
        .unwrap_or_else(|| panic!("no libc line:\n{stdout}"));
    // This machine's glibc decides which of the two; either is a forecast the
    // tarball's installer then makes for real.
    assert!(
        libc.contains("the host's glibc") || libc.contains("the bundled glibc"),
        "{libc}"
    );

    // A musl host gets the bundled glibc.
    let ldd = dir.join("tools/ldd");
    fs::remove_file(&ldd).ok();
    write_executable(&ldd, "#!/bin/sh\necho 'musl libc (x86_64)' >&2\nexit 1\n");
    let out = dry_run_as(&dir, "ID=alpine\n", &tools, &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("libc: the bundled glibc (this is a musl host)"),
        "{stdout}"
    );

    // `--variant`, which chose between the releases there used to be, is still
    // accepted from an old command line, and changes nothing.
    for variant in ["static", "linux"] {
        let out = dry_run_as(&dir, "ID=debian\n", &tools, &["--variant", variant]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{stdout}");
        assert!(
            stdout.contains("feldspar-linux-x86_64.tar.gz -> "),
            "{variant}: {stdout}"
        );
    }
    fs::remove_dir_all(&dir).ok();
}

/// A `file://` base URL is a directory — for a mirror, or the build's smoke
/// test — and works with busybox's wget alone, which cannot fetch one.
#[test]
fn a_file_url_release_installs_with_wget_alone() {
    if as_root() || !on_x86_64() {
        eprintln!("skipped: needs a non-root run on x86_64");
        return;
    }
    let dir = scratch("file-url");
    let release = fake_release(&dir);
    let log = dir.join("sudo.log");
    let tools: Vec<&str> = BASE_TOOLS
        .iter()
        .copied()
        .chain(["cp", "sha256sum", "wget"])
        .collect();
    // Builds the PATH of links (and checks that the plan runs on it).
    let out = dry_run_as(&dir, "ID=alpine\n", &tools, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    fs::remove_file(dir.join("tools/sudo")).unwrap();
    write_executable(
        &dir.join("tools/sudo"),
        &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n", log.display()),
    );
    let out = Command::new(dir.join("tools/sh"))
        .arg(installer_with_key(&dir, ""))
        .args(["--base-url", &format!("file://{}", release.display())])
        .arg("--no-packages")
        .env("PATH", dir.join("tools"))
        .env("FELDSPAR_OS_RELEASE", dir.join("os-release"))
        .env("TMPDIR", &dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("checksum ok"), "{stdout}");
    assert!(
        fs::read_to_string(&log)
            .unwrap()
            .contains("feldspar-0.1.0-test/install.sh --no-next-steps"),
    );
    fs::remove_dir_all(&dir).ok();
}

/// R4.1 (D16): the platform decides the download, and a platform with no
/// release is told what to do instead, before anything else runs. `uname` is
/// stubbed for each case; `--force` does not get past a missing release.
#[test]
fn the_platform_picks_the_tarball_or_says_what_to_do() {
    if as_root() {
        eprintln!("skipped: needs a non-root run");
        return;
    }
    let tools: Vec<&str> = BASE_TOOLS.iter().copied().chain(["curl", "ldd"]).collect();
    let run = |os: &str, arch: &str, extra: &[&str]| {
        let dir = scratch("platform");
        // Builds the PATH of links, then swaps in the stubbed uname.
        dry_run_as(&dir, "ID=debian\n", &tools, &["--help"]);
        let uname = dir.join("tools/uname");
        fs::remove_file(&uname).unwrap();
        write_executable(
            &uname,
            &format!("#!/bin/sh\ncase \"$1\" in -s) echo {os} ;; -m) echo {arch} ;; esac\n"),
        );
        let out = dry_run_as(&dir, "ID=debian\n", &tools, extra);
        fs::remove_dir_all(&dir).ok();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    for arch in ["x86_64", "amd64"] {
        let (ok, stdout, stderr) = run("Linux", arch, &[]);
        assert!(ok, "{arch}: {stdout}{stderr}");
        assert!(
            stdout.contains("/feldspar-linux-x86_64.tar.gz -> "),
            "{arch}: {stdout}"
        );
    }

    let refused = [
        ("Linux", "aarch64", "no aarch64 Linux release yet"),
        ("Linux", "arm64", "no aarch64 Linux release yet"),
        ("Linux", "armv7l", "64-bit OS"),
        ("Linux", "armv6l", "64-bit OS"),
        ("Linux", "riscv64", "no release for Linux on riscv64"),
        ("Darwin", "arm64", "no macOS release yet"),
        ("Darwin", "x86_64", "no release for Intel Macs"),
        ("FreeBSD", "amd64", "Linux VM"),
        ("OpenBSD", "amd64", "Linux VM"),
        ("MINGW64_NT-10.0-22631", "x86_64", "wsl --install -d Debian"),
        ("CYGWIN_NT-10.0", "x86_64", "wsl --install -d Debian"),
        ("SunOS", "i86pc", "no release for SunOS on i86pc"),
    ];
    for (os, arch, message) in refused {
        let (ok, stdout, stderr) = run(os, arch, &["--force"]);
        assert!(!ok, "{os} {arch} was not refused: {stdout}");
        assert!(stderr.contains(message), "{os} {arch}: {stderr}");
        // Refused before anything was planned, let alone downloaded.
        assert!(!stdout.contains("downloading"), "{os} {arch}: {stdout}");
    }
}

// ---------------------------------------------------------------------------
// Signed releases (TODO-security-monitoring SM4.4)
// ---------------------------------------------------------------------------

/// A release key: the private key's file, and the public key as install.sh
/// embeds it (base64 of the DER SubjectPublicKeyInfo).
fn release_key(dir: &Path, name: &str) -> (PathBuf, String) {
    let key = dir.join(format!("{name}.pem"));
    let out = Command::new("sh")
        .arg("-c")
        .arg("openssl genpkey -algorithm ed25519 -out \"$1\" && openssl pkey -pubout -outform DER -in \"$1\" | base64 -w0")
        .arg("sh")
        .arg(&key)
        .output()
        .expect("run openssl");
    assert!(out.status.success(), "{out:?}");
    (key, String::from_utf8(out.stdout).unwrap())
}

fn sign(key: &Path, file: &Path) {
    let ok = Command::new("openssl")
        .args(["pkeyutl", "-sign", "-rawin", "-inkey"])
        .arg(key)
        .arg("-in")
        .arg(file)
        .arg("-out")
        .arg(format!("{}.sig", file.display()))
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

/// A copy of the installer that embeds PUBLIC as its release key; with none
/// (""), it checks a download against its .sha256 alone.
fn installer_with_key(dir: &Path, public: &str) -> PathBuf {
    let script = fs::read_to_string(script()).unwrap();
    let line = script
        .lines()
        .find(|l| l.starts_with("RELEASE_KEYS=\""))
        .expect("install.sh's key line moved");
    let copy = dir.join(if public.is_empty() {
        "install-unsigned.sh"
    } else {
        "install-signed.sh"
    });
    fs::write(
        &copy,
        script.replacen(line, &format!("RELEASE_KEYS=\"{public}\""), 1),
    )
    .unwrap();
    copy
}

/// The manifest scripts/lib/release.sh publishes for TARBALL as VERSION, made
/// by its own functions, so the installer is tested against what is published.
fn write_manifest(tarball: &Path, version: &str, out: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let ok = Command::new("bash")
        .arg("-c")
        .arg(
            "set -euo pipefail; REPO_ROOT=\"$1\"; log() { :; }; source \"$1/scripts/lib/release.sh\"; \
             release_tree_json \"$2\" x86_64 glibc-2.36 > \"$4.tree\"; \
             release_manifest \"$4.tree\" \"$3\" \"feldspar-$2-linux-x86_64.tar.gz\" \"$4\"",
        )
        .arg("bash")
        .arg(&root)
        .arg(version)
        .arg(tarball)
        .arg(out)
        .status()
        .unwrap()
        .success();
    assert!(ok, "release_manifest");
}

/// A release directory holding VERSION as the latest and under its own name,
/// with its signed manifests, and a signed releases.txt of LIST's lines.
fn signed_release(dir: &Path, key: &Path, version: &str, list: &[&str]) -> PathBuf {
    let release = fake_release(dir);
    let versioned = format!("feldspar-{version}-linux-x86_64.tar.gz");
    fs::copy(release.join(OBJECT), release.join(&versioned)).unwrap();
    let manifest = release.join(format!("feldspar-{version}-linux-x86_64.release.json"));
    write_manifest(&release.join(OBJECT), version, &manifest);
    sign(key, &manifest);
    fs::copy(
        &manifest,
        release.join("feldspar-linux-x86_64.release.json"),
    )
    .unwrap();
    fs::copy(
        format!("{}.sig", manifest.display()),
        release.join("feldspar-linux-x86_64.release.json.sig"),
    )
    .unwrap();
    write_list(&release, key, list);
    release
}

fn write_list(release: &Path, key: &Path, lines: &[&str]) {
    let list = release.join("releases.txt");
    let mut text = String::from("feldspar-releases 1\nserial 7\ndate 2026-12-28T00:00:00Z\n");
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    fs::write(&list, text).unwrap();
    sign(key, &list);
}

fn can_test_signatures() -> bool {
    if as_root() || !on_a_known_distribution() || !on_x86_64() {
        eprintln!("skipped: needs a non-root run on x86_64 Debian, Ubuntu or Alpine");
        return false;
    }
    let three = Command::new("openssl")
        .arg("version")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).starts_with("OpenSSL 3"));
    if !three {
        eprintln!("skipped: needs OpenSSL 3");
    }
    three
}

/// With a release key embedded, a correctly signed release installs, checked
/// against its signed manifest; and a tarball replaced on the server together
/// with its .sha256 — which the unsigned check cannot tell — installs nothing.
#[test]
fn a_signed_release_installs_and_a_replaced_tarball_does_not() {
    if !can_test_signatures() {
        return;
    }
    let dir = scratch("signed");
    let (key, public) = release_key(&dir, "release");
    let installer = installer_with_key(&dir, &public);
    let release = signed_release(&dir, &key, "0.3.2", &["release 0.3.1", "release 0.3.2"]);

    let (out, sudo) = install_with(&installer, &dir, &release, &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("signature ok: feldspar 0.3.2"), "{stdout}");
    assert!(sudo.contains("/install.sh --no-next-steps"), "{sudo}");

    // By its version, too.
    let (out, _) = install_with(&installer, &dir, &release, &["--version", "0.3.2"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Someone with the server swaps the tarball and writes a matching .sha256.
    let evil_dir = scratch("signed-evil");
    let evil = fake_release(&evil_dir);
    for name in [OBJECT.to_owned(), format!("{OBJECT}.sha256")] {
        fs::copy(evil.join(&name), release.join(&name)).unwrap();
    }
    fs::write(release.join(OBJECT), b"another tarball").unwrap();
    let sum = Command::new("sha256sum")
        .arg(OBJECT)
        .current_dir(&release)
        .output()
        .unwrap();
    fs::write(release.join(format!("{OBJECT}.sha256")), sum.stdout).unwrap();
    // The old installer's check passes it…
    let (out, _) = install(&dir, &release, &["--dry-run"]);
    assert!(out.status.success());
    let (out, sudo) = install_with(&installer, &dir, &release, &[]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("not the tarball the signed manifest of 0.3.2 names"),
        "{stderr}"
    );
    assert_eq!(
        sudo.lines().count(),
        2,
        "installed the replaced tarball: {sudo}"
    );
    fs::remove_dir_all(&dir).ok();
    fs::remove_dir_all(&evil_dir).ok();
}

/// A manifest signed by another key, a withdrawn release, a held-back latest
/// and a release with no manifest are each refused; a release from before
/// signing, named by --version, still installs by its .sha256.
#[test]
fn what_the_signature_and_the_signed_list_refuse() {
    if !can_test_signatures() {
        return;
    }
    let dir = scratch("signed-refusals");
    let (key, public) = release_key(&dir, "release");
    let (other, _) = release_key(&dir, "other");
    let installer = installer_with_key(&dir, &public);
    let refused = |release: &Path, extra: &[&str], expect: &str| {
        let (out, sudo) = install_with(&installer, &dir, release, extra);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{extra:?} installed");
        assert!(stderr.contains(expect), "{extra:?}: {stderr}");
        assert!(sudo.is_empty(), "{sudo}");
    };

    // Signed by a key that is not embedded.
    let release = signed_release(&dir.join("a"), &other, "0.3.2", &["release 0.3.2"]);
    refused(&release, &[], "is not one of feldspar's release keys");

    // Withdrawn, with its reason.
    let release = signed_release(
        &dir.join("b"),
        &key,
        "0.3.2",
        &["release 0.3.1", "withdrawn 0.3.2 corrupts uploads"],
    );
    refused(&release, &[], "withdrawn: corrupts uploads");

    // The latest name holds a release, but a newer one is signed.
    let release = signed_release(
        &dir.join("c"),
        &key,
        "0.3.2",
        &["release 0.3.2", "release 0.3.3"],
    );
    refused(&release, &[], "the newest signed\n  release is 0.3.3");
    // …and an old releases.txt cannot be signed again by someone else.
    fs::write(
        release.join("releases.txt"),
        "feldspar-releases 1\nserial 8\nrelease 0.3.2\n",
    )
    .unwrap();
    refused(&release, &[], "signature of releases.txt");

    // No manifest at all: a release from before signing.
    let release = fake_release(&dir.join("d"));
    refused(&release, &[], "there is no signed manifest");
    for (version, ok) in [("0.2.8", true), ("0.3.0", false)] {
        let versioned = format!("feldspar-{version}-linux-x86_64.tar.gz");
        fs::copy(release.join(OBJECT), release.join(&versioned)).unwrap();
        let sum = Command::new("sha256sum")
            .arg(&versioned)
            .current_dir(&release)
            .output()
            .unwrap();
        fs::write(release.join(format!("{versioned}.sha256")), sum.stdout).unwrap();
        let (out, _) = install_with(&installer, &dir, &release, &["--version", version]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.success(), ok, "{version}: {stderr}");
        if ok {
            assert!(
                stderr.contains("from before releases were signed"),
                "{stderr}"
            );
        }
    }
    fs::remove_dir_all(&dir).ok();
}
