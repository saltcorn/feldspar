//! **Drafts** (TODO-web-analytics WA10.5): the copy of a project that a brief's page is made in.
//!
//! # Why a copy in another directory
//!
//! A draft must not reach the live site when somebody builds the application for another reason. A
//! git branch does not give that: a project need not be a git repository, and one directory shows
//! one branch at a time, so the next build would take the draft. So a draft is a copy of the whole
//! project, in a store of its own ([`DRAFTS_STORE`]), which no application is built from.
//!
//! Each draft has two copies: `base`, which nobody changes, and `work`, which the agent does. Their
//! difference is what the reviewer sees and what publishing copies into the project. A file that was
//! changed in the project since the draft was made is not overwritten: publishing stops and says so.
//!
//! # What a draft may change
//!
//! A brief is text from outside, so an agent following it must not be able to choose what the server
//! runs during a build, which happens before anybody looks. A draft may only change files in the
//! usual source directories ([`SOURCE_DIRS`]). It may not change generated files, build
//! configuration, or a file the project's build scripts name ([`check_changes`]).
//!
//! A **variant brief** (TODO MK1.4) may do less: change the one file that has its test, keep every
//! option the test has, and add the ones it asks for ([`check_variant_changes`]). The options are
//! what results are counted by, so one renamed or dropped would end a test's history.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sc_catalog::Catalog;
use sc_error::{Context, Error, Result};

use crate::framework::BuildSpec;
use crate::{Application, app_source_from_config};

/// The name of the file store drafts are kept in.
pub const DRAFTS_STORE: &str = "page-drafts";

/// The directories of a project a draft may change files in.
pub const SOURCE_DIRS: [&str; 10] = [
    "src",
    "public",
    "pages",
    "app",
    "components",
    "content",
    "static",
    "assets",
    "styles",
    "layouts",
];

/// Directories that are not copied into a draft.
const NOT_COPIED: [&str; 3] = ["node_modules", ".git", ".claude"];

/// What the files of secrets begin with. They are not copied, so an agent reading a brief from
/// outside never sees them. They are linked while the draft is built.
const ENV_FILES: &str = ".env";

/// The largest project that is copied.
const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 500 * 1024 * 1024;

/// The largest file whose difference is shown line by line.
const MAX_DIFF_BYTES: usize = 200 * 1024;

/// What happened to one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Changed,
    Deleted,
}

impl ChangeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeKind::Added => "added",
            ChangeKind::Changed => "changed",
            ChangeKind::Deleted => "deleted",
        }
    }
}

/// One file a draft changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Its path in the project, with `/`.
    pub path: String,
    pub kind: ChangeKind,
}

/// A draft on disk.
#[derive(Debug, Clone)]
pub struct Draft {
    /// The draft's directory: `<store>/<name>`.
    dir: PathBuf,
}

impl Draft {
    /// The draft at `dir`, whether or not it has been made.
    pub fn at(dir: PathBuf) -> Draft {
        Draft { dir }
    }

    /// The copy nobody changes.
    pub fn base(&self) -> PathBuf {
        self.dir.join("base")
    }

    /// The copy the agent changes.
    pub fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    /// Make the draft anew from `project`. `skip` are paths in the project that are not copied, such
    /// as the build's output.
    pub fn make(&self, project: &Path, skip: &[String]) -> Result<()> {
        self.remove()?;
        let files = files_of(project, skip)?;
        let mut bytes = 0;
        for file in files.values() {
            bytes += std::fs::metadata(file)?.len();
        }
        if files.len() > MAX_FILES || bytes > MAX_BYTES {
            return Err(Error::invalid(format!(
                "the project is too large to copy for a draft: it has {} files and {} MB, and the \
                 limits are {MAX_FILES} files and {} MB",
                files.len(),
                bytes / 1_048_576,
                MAX_BYTES / 1_048_576
            )));
        }
        for (path, file) in &files {
            for copy in [self.base(), self.work()] {
                copy_file(file, &copy.join(path))?;
            }
        }
        std::fs::create_dir_all(self.base())?;
        std::fs::create_dir_all(self.work())?;
        Ok(())
    }

    /// Delete the draft, if it is there.
    pub fn remove(&self) -> Result<()> {
        match std::fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// What the agent changed, by path. `skip` is [`make`](Self::make)'s.
    pub fn changes(&self, skip: &[String]) -> Result<Vec<Change>> {
        let base = files_of(&self.base(), skip)?;
        let work = files_of(&self.work(), skip)?;
        let paths: BTreeSet<&String> = base.keys().chain(work.keys()).collect();
        let mut out = Vec::new();
        for path in paths {
            let kind = match (base.get(path), work.get(path)) {
                (None, Some(_)) => ChangeKind::Added,
                (Some(_), None) => ChangeKind::Deleted,
                (Some(a), Some(b)) if std::fs::read(a)? != std::fs::read(b)? => ChangeKind::Changed,
                _ => continue,
            };
            out.push(Change {
                path: path.clone(),
                kind,
            });
        }
        Ok(out)
    }

    /// The text of a changed file before and after, for a difference to show. `None` for a file that
    /// is not text, or is too large.
    pub fn texts(&self, change: &Change) -> Result<Option<(String, String)>> {
        let read = |root: PathBuf| -> Result<Option<String>> {
            match std::fs::read(root.join(&change.path)) {
                Ok(bytes) if bytes.len() > MAX_DIFF_BYTES => Ok(None),
                Ok(bytes) => Ok(String::from_utf8(bytes).ok().filter(|t| !t.contains('\0'))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Some(String::new())),
                Err(e) => Err(e.into()),
            }
        };
        Ok(read(self.base())?.zip(read(self.work())?))
    }

    /// Copy the changes into `project`. Nothing is copied when the project has changed under one of
    /// them. Answers how to undo it.
    pub fn apply(&self, project: &Path, changes: &[Change]) -> Result<Undo> {
        let mut undo = Undo {
            project: project.to_owned(),
            before: Vec::new(),
        };
        for change in changes {
            let live = read_or_none(&live_path(project, &change.path)?)?;
            let base = read_or_none(&self.base().join(&change.path))?;
            let work = read_or_none(&self.work().join(&change.path))?;
            if live != base && live != work {
                return Err(Error::invalid(format!(
                    "`{}` was changed in the project after this draft was made, so nothing was \
                     published. Build the page again.",
                    change.path
                )));
            }
            undo.before.push((change.path.clone(), live));
        }
        for change in changes {
            let done = (|| -> Result<()> {
                let to = live_path(project, &change.path)?;
                match change.kind {
                    ChangeKind::Deleted => remove_file(&to),
                    _ => copy_file(&self.work().join(&change.path), &to),
                }
            })();
            if let Err(e) = done {
                undo.undo()?;
                return Err(e).context(format!("publishing `{}`", change.path));
            }
        }
        Ok(undo)
    }
}

/// A draft's project: where it is live, how it is built, and what is made by a build.
#[derive(Debug, Clone)]
pub struct DraftProject {
    /// The live project's directory.
    pub live: PathBuf,
    build: BuildSpec,
    /// The build's output, in the project.
    output: String,
    /// The generated client's directory, in the project.
    generated: Option<String>,
}

impl DraftProject {
    /// The project `app` is built from.
    pub fn of(catalog: &Catalog, app: &Application) -> Result<DraftProject> {
        let source = app_source_from_config(&app.framework)?;
        let root = source.build.source_dir.trim_matches('/').to_owned();
        let inside = |path: &str| -> Option<String> {
            let path = path.trim_matches('/');
            match root.as_str() {
                "" => Some(path.to_owned()),
                root => path
                    .strip_prefix(root)?
                    .strip_prefix('/')
                    .map(str::to_owned),
            }
        };
        let output = inside(&source.build.output_dir)
            .filter(|path| !path.is_empty())
            .ok_or_else(|| {
                Error::invalid(format!(
                    "`{}` is built to a directory outside its project, so it cannot have drafts",
                    app.name
                ))
            })?;
        Ok(DraftProject {
            live: crate::store_dir(catalog, &source.store.0, &source.build.source_dir)?,
            generated: source.client_path.as_deref().and_then(|path| {
                inside(path)?
                    .rsplit_once('/')
                    .map(|(dir, _)| dir.to_owned())
            }),
            build: source.build,
            output,
        })
    }

    /// What is neither copied nor compared.
    pub fn skip(&self) -> Vec<String> {
        vec![self.output.clone()]
    }

    /// [`check_changes`] for this project.
    pub fn check(&self, draft: &Draft, changes: &[Change]) -> Result<()> {
        check_changes(
            changes,
            &draft.base(),
            &self.build.args,
            self.generated.as_deref(),
        )
    }

    /// Where a build of `draft` lands.
    pub fn output_of(&self, draft: &Draft) -> PathBuf {
        draft.work().join(&self.output)
    }

    /// Build `draft`. Nothing is installed: the live project's packages are used, through a link that
    /// is there only while it builds.
    pub async fn build(&self, draft: &Draft) -> Result<crate::BuildReport> {
        let mut linked = Linked(Vec::new());
        let mut link = |name: &str| -> Result<()> {
            let (from, to) = (self.live.join(name), draft.work().join(name));
            if from.exists() && !to.exists() {
                #[cfg(unix)]
                std::os::unix::fs::symlink(&from, &to)?;
                #[cfg(windows)]
                if from.is_dir() {
                    std::os::windows::fs::symlink_dir(&from, &to)?;
                } else {
                    std::os::windows::fs::symlink_file(&from, &to)?;
                }
                linked.0.push(to);
            }
            Ok(())
        };
        link("node_modules")?;
        for entry in std::fs::read_dir(&self.live)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.starts_with(ENV_FILES) {
                link(&name)?;
            }
        }
        if let Some(install) = &self.build.install
            && !self.live.join(&install.marker).exists()
        {
            return Err(Error::invalid(
                "the application's packages are not installed: build the application first",
            ));
        }
        let spec = BuildSpec {
            source_dir: "work".to_owned(),
            output_dir: format!("work/{}", self.output),
            install: None,
            ..self.build.clone()
        };
        crate::run_build(&spec, &draft.dir).await
    }
}

/// Links that go when this does.
struct Linked(Vec<PathBuf>);

impl Drop for Linked {
    fn drop(&mut self) {
        for link in &self.0 {
            let _ = remove_file(link);
        }
    }
}

/// How the project was before a draft was copied into it.
#[derive(Debug)]
pub struct Undo {
    project: PathBuf,
    before: Vec<(String, Option<Vec<u8>>)>,
}

impl Undo {
    /// Put the project's files back.
    pub fn undo(&self) -> Result<()> {
        for (path, before) in &self.before {
            let to = live_path(&self.project, path)?;
            match before {
                None => remove_file(&to)?,
                Some(bytes) => std::fs::write(&to, bytes)?,
            }
        }
        Ok(())
    }
}

/// Whether a draft may make these changes to the project at `base`, whose generated files are in
/// `generated`. The error names the first it may not make.
pub fn check_changes(
    changes: &[Change],
    base: &Path,
    build_args: &[String],
    generated: Option<&str>,
) -> Result<()> {
    let named = build_texts(base, build_args)?;
    for change in changes {
        let path = change.path.as_str();
        let refuse = |why: &str| {
            Err(Error::invalid(format!(
                "the draft changes `{path}`, which a page's draft may not: {why}"
            )))
        };
        let first = path.split('/').next().unwrap_or_default();
        if !path.contains('/') || !SOURCE_DIRS.contains(&first) {
            return refuse("it is outside the project's source directories");
        }
        if path.split('/').any(|part| part.starts_with('.')) {
            return refuse("its name begins with a dot");
        }
        if let Some(generated) = generated
            && within(path, generated)
        {
            return refuse("it is a generated file");
        }
        let parsed = sc_files::StorePath::parse(path)?;
        if parsed.host_code_kind().is_some() {
            return refuse("it decides what a build runs on the server");
        }
        let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
        if named.iter().any(|text| text.contains(stem)) {
            return refuse("the project's build names it, so it runs on the server");
        }
    }
    Ok(())
}

/// The options of the test `<Optimise name="experiment">` in `text`, in their order, as the Astro
/// components name them: `None` when `text` has no such test. A `<Variant>` without a name is
/// `control` when it is the first and `variant-<n>` otherwise.
///
/// It reads the source, not a render: a `<Variant>` inside another component is not one, as it is
/// not to `<Optimise>` either.
pub fn variant_names(text: &str, experiment: &str) -> Option<Vec<String>> {
    let open = regex_lite::Regex::new(r"<Optimise(\s[^>]*)?>").ok()?;
    let variant = regex_lite::Regex::new(r"<Variant(\s[^>]*)?/?>").ok()?;
    for found in open.captures_iter(text) {
        let attributes = found.get(1).map_or("", |m| m.as_str());
        if attribute(attributes, "name").as_deref() != Some(experiment) {
            continue;
        }
        let start = found.get(0).map_or(0, |m| m.end());
        let end = text[start..]
            .find("</Optimise>")
            .map_or(text.len(), |at| start + at);
        let names = variant
            .captures_iter(&text[start..end])
            .enumerate()
            .map(|(index, tag)| {
                let given = tag
                    .get(1)
                    .and_then(|m| attribute(m.as_str(), "name"))
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty());
                given.unwrap_or_else(|| match index {
                    0 => "control".to_owned(),
                    n => format!("variant-{}", n + 1),
                })
            })
            .collect();
        return Some(names);
    }
    None
}

/// The value of `name="…"`, `name='…'` or `name={"…"}` among a tag's attributes.
fn attribute(attributes: &str, name: &str) -> Option<String> {
    let pattern = format!(
        r#"(?:^|\s){}\s*=\s*(?:"([^"]*)"|'([^']*)'|\{{\s*["'`]([^"'`]*)["'`]\s*\}})"#,
        regex_lite::escape(name)
    );
    let found = regex_lite::Regex::new(&pattern)
        .ok()?
        .captures(attributes)?;
    (1..=3)
        .find_map(|i| found.get(i))
        .map(|m| m.as_str().to_owned())
}

/// The source files of the project at `root` that have the test `experiment`.
pub fn files_with_test(root: &Path, experiment: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for (path, file) in files_of(root, &[])? {
        let first = path.split('/').next().unwrap_or_default();
        if !SOURCE_DIRS.contains(&first) || !path.contains('/') {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        if text.contains("<Optimise") && variant_names(&text, experiment).is_some() {
            out.push(path);
        }
    }
    Ok(out)
}

/// Whether a variant brief's draft only adds `wanted` to the test `experiment`: it changes one file
/// that had the test, and the brief's own images in `images_dir`. Every option that was there is
/// still there, and each of `wanted` is. The error says what is wrong, for the agent to correct.
pub fn check_variant_changes(
    draft: &Draft,
    changes: &[Change],
    images_dir: &str,
    experiment: &str,
    wanted: &[String],
) -> Result<()> {
    let refuse = |why: String| Err(Error::invalid(why));
    let mut pages = changes.iter().filter(|c| !within(&c.path, images_dir));
    let Some(page) = pages.next() else {
        return refuse("no file was changed: add the options to the test".to_owned());
    };
    if let Some(other) = pages.next() {
        return refuse(format!(
            "the draft changes `{}` and `{}`, but a brief for new variants may change only the \
             file that has `<Optimise name=\"{experiment}\">`. Put the other back as it was.",
            page.path, other.path
        ));
    }
    if page.kind != ChangeKind::Changed {
        return refuse(format!(
            "the draft {} `{}`, but a brief for new variants only changes the file that has \
             `<Optimise name=\"{experiment}\">`",
            if page.kind == ChangeKind::Added {
                "adds"
            } else {
                "deletes"
            },
            page.path
        ));
    }
    let read = |root: PathBuf| std::fs::read_to_string(root.join(&page.path)).unwrap_or_default();
    let Some(before) = variant_names(&read(draft.base()), experiment) else {
        return refuse(format!(
            "`{}` had no `<Optimise name=\"{experiment}\">`, so it is not the file to change",
            page.path
        ));
    };
    let Some(after) = variant_names(&read(draft.work()), experiment) else {
        return refuse(format!(
            "`{}` no longer has `<Optimise name=\"{experiment}\">`: keep the test, with its name",
            page.path
        ));
    };
    let gone: Vec<&String> = before.iter().filter(|n| !after.contains(n)).collect();
    if !gone.is_empty() {
        return refuse(format!(
            "the test lost its options {}: keep every `<Variant>` that was there, with its name and \
             in its place, and add the new ones after them",
            quoted(&gone)
        ));
    }
    let missing: Vec<&String> = wanted.iter().filter(|n| !after.contains(n)).collect();
    if !missing.is_empty() {
        return refuse(format!(
            "the test has no option {} yet: add each as `<Variant name=\"…\">` inside \
             `<Optimise name=\"{experiment}\">`",
            quoted(&missing)
        ));
    }
    Ok(())
}

fn quoted(names: &[&String]) -> String {
    names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the build of the project at `base` is told to run: its command, its package scripts and its
/// build configuration.
fn build_texts(base: &Path, build_args: &[String]) -> Result<Vec<String>> {
    let mut texts = vec![build_args.join(" ")];
    if let Ok(entries) = std::fs::read_dir(base) {
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_build = name.ends_with(".sh")
                || sc_files::StorePath::parse(&name).is_ok_and(|p| p.host_code_kind().is_some());
            // A lockfile names packages, not files of the project.
            if !is_build || name.contains("lock") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(entry.path()) {
                texts.push(text);
            }
        }
    }
    Ok(texts)
}

/// Whether every change is one that may be published without approval: no file is deleted, and all
/// are in `publish_dir` or among the brief's own images in `images_dir`.
pub fn publishes_itself(changes: &[Change], publish_dir: &str, images_dir: &str) -> bool {
    changes.iter().all(|c| {
        c.kind != ChangeKind::Deleted
            && (within(&c.path, publish_dir) || within(&c.path, images_dir))
    })
}

/// A directory whose pages may be published without approval: inside a source directory.
pub fn checked_publish_dir(dir: &str) -> Result<String> {
    let path = sc_files::StorePath::parse(dir.trim())?;
    let path = path.as_str().trim_matches('/').to_owned();
    let (first, rest) = path.split_once('/').unwrap_or((path.as_str(), ""));
    if !SOURCE_DIRS.contains(&first) || rest.is_empty() {
        return Err(Error::invalid(format!(
            "`{dir}` cannot be published to without approval. Give a directory inside one of the \
             project's source directories, such as `src/pages/landing`."
        )));
    }
    Ok(path)
}

/// Whether `path` is inside `dir`.
fn within(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir.trim_matches('/'))
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Every file under `root`, by its path in it. Links are left out, as are [`NOT_COPIED`] and `skip`.
fn files_of(root: &Path, skip: &[String]) -> Result<BTreeMap<String, PathBuf>> {
    let mut found = BTreeMap::new();
    let mut waiting = vec![(root.to_owned(), String::new())];
    while let Some((dir, prefix)) = waiting.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && prefix.is_empty() => {
                return Ok(found);
            }
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{prefix}{name}");
            let kind = entry.file_type()?;
            if NOT_COPIED.contains(&name.as_str())
                || name.starts_with(ENV_FILES)
                || skip.contains(&path)
                || kind.is_symlink()
            {
                continue;
            }
            if kind.is_dir() {
                waiting.push((entry.path(), format!("{path}/")));
            } else if kind.is_file() {
                found.insert(path, entry.path());
            }
        }
    }
    Ok(found)
}

/// `path` in the project, refusing one that a link on the way leads elsewhere.
fn live_path(project: &Path, path: &str) -> Result<PathBuf> {
    let mut at = project.to_owned();
    for part in path.split('/') {
        at.push(part);
        if at.is_symlink() {
            return Err(Error::invalid(format!(
                "`{path}` is or is under a link in the project, so a draft cannot be published to it"
            )));
        }
    }
    Ok(at)
}

fn read_or_none(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn copy_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::copy(from, to)?;
    Ok(())
}

fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn project() -> (Dir, PathBuf, Draft) {
        let root = std::env::temp_dir().join(format!("sc-drafts-{}", uuid::Uuid::new_v4()));
        let project = root.join("live");
        for (path, text) in [
            (
                "package.json",
                r#"{"scripts":{"build":"node src/make.mjs"}}"#,
            ),
            ("src/make.mjs", "build"),
            ("src/pages/index.astro", "home"),
            ("src/feldspar/client.ts", "generated"),
            ("dist/index.html", "built"),
            ("node_modules/a/index.js", "a"),
        ] {
            let to = project.join(path);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, text).unwrap();
        }
        let draft = Draft::at(root.join("drafts/abc"));
        draft.make(&project, &["dist".to_owned()]).unwrap();
        (Dir(root), project, draft)
    }

    fn write(draft: &Draft, path: &str, text: &str) {
        let to = draft.work().join(path);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }

    fn changes(draft: &Draft) -> Vec<Change> {
        draft.changes(&["dist".to_owned()]).unwrap()
    }

    #[test]
    fn a_draft_is_published_and_undone() {
        let (_dir, project, draft) = project();
        assert!(!draft.work().join("dist").exists() && !draft.work().join("node_modules").exists());
        write(&draft, "src/pages/new.astro", "new");
        write(&draft, "src/pages/index.astro", "home, with a link");
        let found = changes(&draft);
        assert_eq!(found.len(), 2, "{found:?}");
        // The live project is as it was until the draft is applied.
        assert!(!project.join("src/pages/new.astro").exists());
        let undo = draft.apply(&project, &found).unwrap();
        assert_eq!(
            std::fs::read_to_string(project.join("src/pages/new.astro")).unwrap(),
            "new"
        );
        undo.undo().unwrap();
        assert!(!project.join("src/pages/new.astro").exists());
        assert_eq!(
            std::fs::read_to_string(project.join("src/pages/index.astro")).unwrap(),
            "home"
        );
    }

    #[test]
    fn a_project_changed_meanwhile_is_not_overwritten() {
        let (_dir, project, draft) = project();
        write(&draft, "src/pages/a.astro", "added");
        write(&draft, "src/pages/index.astro", "the draft's");
        std::fs::write(project.join("src/pages/index.astro"), "somebody else's").unwrap();
        let e = draft
            .apply(&project, &changes(&draft))
            .unwrap_err()
            .to_string();
        assert!(e.contains("src/pages/index.astro"), "{e}");
        assert!(
            !project.join("src/pages/a.astro").exists(),
            "nothing was copied"
        );
    }

    #[test]
    fn a_draft_may_not_choose_what_the_build_runs() {
        let (_dir, _project, draft) = project();
        let refused = |path: &str| {
            let change = Change {
                path: path.to_owned(),
                kind: ChangeKind::Added,
            };
            check_changes(&[change], &draft.base(), &[], Some("src/feldspar")).is_err()
        };
        for path in [
            "package.json",
            "vite.config.ts",
            "src/vite.config.ts",
            "src/package.json",
            "src/.env",
            "src/feldspar/client.ts",
            "src/make.mjs",
            "scripts/x.js",
            "src/node_modules/a/index.js",
            "AGENTS.md",
        ] {
            assert!(refused(path), "{path}");
        }
        for path in [
            "src/pages/new.astro",
            "src/components/Hero.tsx",
            "public/brief/a.png",
        ] {
            assert!(!refused(path), "{path}");
        }
    }

    #[test]
    fn a_test_s_options_are_read_as_the_components_name_them() {
        let page = r#"<h1>
  <Optimise name="other"><Variant name="x">X</Variant></Optimise>
  <Optimise allocate="thompson" name="hero">
    <Variant>The best tool</Variant>
    <Variant name='speed'>Be done!</Variant>
    <Variant>Cheap</Variant>
    <Variant name={"bold"} />
  </Optimise>
</h1>"#;
        assert_eq!(
            variant_names(page, "hero").unwrap(),
            ["control", "speed", "variant-3", "bold"]
        );
        assert_eq!(variant_names(page, "other").unwrap(), ["x"]);
        assert_eq!(variant_names(page, "her"), None);
    }

    #[test]
    fn a_variant_draft_only_adds_options() {
        let (_dir, _project, draft) = project();
        let test = |options: &str| {
            format!("<Optimise name=\"hero\">\n<Variant>A</Variant>\n{options}</Optimise>")
        };
        for copy in [draft.base(), draft.work()] {
            std::fs::write(copy.join("src/pages/index.astro"), test("")).unwrap();
        }
        assert_eq!(
            files_with_test(&draft.base(), "hero").unwrap(),
            ["src/pages/index.astro"]
        );
        let wanted = ["speed".to_owned(), "price".to_owned()];
        let check = |draft: &Draft| {
            let found = changes(draft);
            check_variant_changes(draft, &found, "public/brief/x", "hero", &wanted)
        };
        let two = "<Variant name=\"speed\">S</Variant><Variant name=\"price\">P</Variant>\n";
        write(&draft, "src/pages/index.astro", &test(two));
        write(&draft, "public/brief/x/fast.png", "png");
        check(&draft).unwrap();
        // One of the two is missing.
        write(
            &draft,
            "src/pages/index.astro",
            &test("<Variant name=\"speed\">S</Variant>\n"),
        );
        assert!(check(&draft).unwrap_err().to_string().contains("`price`"));
        // The first one was named, so it is not `control` any more.
        let renamed =
            format!("<Optimise name=\"hero\">\n<Variant name=\"a\">A</Variant>\n{two}</Optimise>");
        write(&draft, "src/pages/index.astro", &renamed);
        assert!(check(&draft).unwrap_err().to_string().contains("`control`"));
        // Another page changed too.
        write(&draft, "src/pages/index.astro", &test(two));
        write(&draft, "src/pages/other.astro", "other");
        assert!(
            check(&draft)
                .unwrap_err()
                .to_string()
                .contains("other.astro")
        );
        std::fs::remove_file(draft.work().join("src/pages/other.astro")).unwrap();
        check(&draft).unwrap();
        // The test was renamed.
        write(
            &draft,
            "src/pages/index.astro",
            &test(two).replace("hero", "hero-2"),
        );
        assert!(check(&draft).is_err());
    }

    #[test]
    fn only_the_chosen_directory_publishes_itself() {
        let change = |path: &str, kind| Change {
            path: path.to_owned(),
            kind,
        };
        let dir = checked_publish_dir("/src/pages/landing/").unwrap();
        assert!(publishes_itself(
            &[
                change("src/pages/landing/a.astro", ChangeKind::Added),
                change("public/brief/x/a.png", ChangeKind::Added),
            ],
            &dir,
            "public/brief/x"
        ));
        for c in [
            change("src/pages/landing-page.astro", ChangeKind::Added),
            change("src/pages/index.astro", ChangeKind::Changed),
            change("src/pages/landing/a.astro", ChangeKind::Deleted),
            change("public/brief/y/a.png", ChangeKind::Added),
        ] {
            assert!(
                !publishes_itself(std::slice::from_ref(&c), &dir, "public/brief/x"),
                "{c:?}"
            );
        }
        for bad in ["src", "/", "../src/pages", "dist/x", "node_modules/a"] {
            assert!(checked_publish_dir(bad).is_err(), "{bad}");
        }
    }
}
