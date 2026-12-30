//! A build to look at before anybody else gets it.
//!
//! [`build_application`](crate::build_application) writes the application's output directory, and
//! that directory is what the server mounts when it starts, when it is told to reload, and when the
//! application's record changes. So a build that is only to be looked at must not land there: the
//! next restart would publish it. [`build_application_preview`] runs the same build in a temporary
//! copy of the project, and the output is in that copy.
//!
//! What still touches the project is what is the same whichever build comes next: the generated
//! client and runtime are brought up to date, and packages that `package.json` asks for and
//! `node_modules` lacks are installed.
//!
//! In the copy, `node_modules`, the `.env` files and anything that was a link are links to the
//! project's own. `.git` and `.claude` are not there, so a build that asks git for the current
//! commit does not get it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sc_action::TriggerDispatcher;
use sc_catalog::Catalog;
use sc_error::{Error, Repr, Result};

use crate::Application;
use crate::build::{AppSource, BuildReport, emit_generated, install_dependencies, store_root};
use crate::framework::BuildSpec;

/// The largest project that is copied.
const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 500 * 1024 * 1024;

/// A finished preview build. Its output directory goes when this value does.
#[derive(Debug)]
pub struct PreviewBuild {
    /// What the build answered; `output_dir` is in the temporary copy.
    pub report: BuildReport,
    _copy: Copy,
}

/// The temporary copy, deleted when this value goes. Deleting it does not follow its links.
#[derive(Debug)]
struct Copy(PathBuf);

impl Copy {
    fn new() -> Result<Copy> {
        let dir = std::env::temp_dir().join(format!("sc-preview-{}", uuid::Uuid::new_v4()));
        let mut make = std::fs::DirBuilder::new();
        // The project's source, on a machine other people may have accounts on.
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(&dir)?;
        Ok(Copy(dir))
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Build `app` as [`build_application`](crate::build_application) does, without writing its output
/// directory. A failed build is an error with the bundler's diagnostics, naming the project's files
/// rather than the copy's.
pub async fn build_application_preview(
    cat: &Catalog,
    app: &Application,
    source: &AppSource,
    dispatcher: Option<&Arc<TriggerDispatcher>>,
) -> Result<PreviewBuild> {
    let (client_path, _) = emit_generated(cat, app, source, dispatcher).await?;
    let store = cat.require_file_store(&source.store.0, crate::APP_SOURCES)?;
    let root = store_root(&store, source)?;
    let live = crate::store_dir(cat, &source.store.0, &source.build.source_dir)?;
    if !live.is_dir() {
        return Err(Error::config(format!(
            "build source directory {} does not exist",
            live.display()
        )));
    }
    let install_log = install_dependencies(&source.build, &live).await?;

    let copy = Copy::new()?;
    // The same places relative to the copy as to the store, so the build finds its output where it
    // is configured to be, inside the project or beside it.
    let source_dir = sc_files::StorePath::parse(&source.build.source_dir)?;
    let output_dir = sc_files::StorePath::parse(&source.build.output_dir)?;
    let work = copy.0.join(source_dir.as_str());
    let output = root.join(output_dir.as_str());
    {
        let (live, work) = (live.clone(), work.clone());
        let beside = copy.0.join(output_dir.as_str());
        tokio::task::spawn_blocking(move || -> Result<()> {
            if let Some(parent) = beside.parent() {
                std::fs::create_dir_all(parent)?;
            }
            copy_project(&live, &work, &output)
        })
        .await
        .map_err(|e| Error::msg(format!("copying the project for a preview: {e}")))??;
    }
    let spec = BuildSpec {
        install: None,
        ..source.build.clone()
    };
    let (from, to) = (work.display().to_string(), live.display().to_string());
    let mut report = crate::run_build(&spec, &copy.0)
        .await
        .map_err(|e| match e.repr() {
            Repr::Config(said) => Error::config(said.replace(&from, &to)),
            _ => e,
        })?;
    report.stdout = report.stdout.replace(&from, &to);
    report.stderr = report.stderr.replace(&from, &to);
    report.git_repo = store.is_git_repo();
    report.client_path = client_path;
    report.installed = install_log.is_some();
    report.install_log = install_log;
    crate::server_render::prerender(cat, app, &source.build, &mut report, dispatcher).await?;
    Ok(PreviewBuild {
        report,
        _copy: copy,
    })
}

/// Copy the project at `live` to `work`, without its build `output`.
fn copy_project(live: &Path, work: &Path, output: &Path) -> Result<()> {
    let (mut files, mut bytes) = (0, 0);
    let mut waiting = vec![(live.to_owned(), work.to_owned())];
    while let Some((from, to)) = waiting.pop() {
        std::fs::create_dir_all(&to)?;
        for entry in std::fs::read_dir(&from)? {
            let entry = entry?;
            let (path, name) = (entry.path(), entry.file_name());
            let to = to.join(&name);
            let name = name.to_string_lossy();
            if path == output || name == ".git" || name == ".claude" {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() || name == "node_modules" || name.starts_with(".env") {
                // A link that leads nowhere is left out: the build could not have read it.
                if let Ok(target) = path.canonicalize() {
                    link(&target, &to)?;
                }
            } else if kind.is_dir() {
                waiting.push((path, to));
            } else if kind.is_file() {
                files += 1;
                bytes += entry.metadata()?.len();
                if files > MAX_FILES || bytes > MAX_BYTES {
                    return Err(Error::invalid(format!(
                        "the project is too large to copy for a preview: the limits are \
                         {MAX_FILES} files and {} MB, without node_modules and the build's output",
                        MAX_BYTES / 1_048_576
                    )));
                }
                std::fs::copy(&path, &to)?;
            }
        }
    }
    Ok(())
}

fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    return match target.is_dir() {
        true => std::os::windows::fs::symlink_dir(target, at),
        false => std::os::windows::fs::symlink_file(target, at),
    };
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_has_the_source_and_links_to_the_rest() {
        let (live, copy) = (Copy::new().unwrap(), Copy::new().unwrap());
        let project = live.0.join("web");
        for path in [
            "package.json",
            "src/main.ts",
            "dist/index.html",
            "src/dist/kept.ts",
            "node_modules/a/index.js",
            ".env.local",
            ".git/HEAD",
        ] {
            let to = project.join(path);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, path).unwrap();
        }
        std::os::unix::fs::symlink("main.ts", project.join("src/alias.ts")).unwrap();
        std::os::unix::fs::symlink("nowhere", project.join("src/broken.ts")).unwrap();

        let work = copy.0.join("web");
        copy_project(&project, &work, &project.join("dist")).unwrap();
        for path in [
            "src/main.ts",
            "src/dist/kept.ts",
            "node_modules/a/index.js",
            ".env.local",
        ] {
            assert_eq!(std::fs::read_to_string(work.join(path)).unwrap(), path);
        }
        let alias = std::fs::read_to_string(work.join("src/alias.ts")).unwrap();
        assert_eq!(alias, "src/main.ts");
        for path in ["dist", ".git", "src/broken.ts"] {
            assert!(!work.join(path).exists(), "{path}");
        }
        assert!(work.join("node_modules").is_symlink());
        assert!(!work.join("src/main.ts").is_symlink());

        // Deleting the copy leaves what it links to.
        drop(copy);
        assert!(!work.exists());
        assert!(project.join("node_modules/a/index.js").exists());
    }
}
