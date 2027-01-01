//! Work on files strangers sent, in a child process (TODO-pdf §9, PD2.1).
//!
//! `lopdf` parses uploads, and a parser can be made to crash, loop or eat
//! memory. So the host writes the files and a [`Job`] into a private
//! temporary directory, and runs `feldspar pdf-worker <dir>` — the same
//! binary, a hidden subcommand — through `sc-proc`'s `HostCommand`: a cleared
//! environment, no database settings or secrets, at most
//! [`MEMORY_LIMIT`] of address space (`RLIMIT_AS`, set before it runs), and
//! a deadline of what is left of the code body's time.
//!
//! The child reads the job on stdin, writes `out.pdf` beside its inputs, and
//! prints one line of JSON on stdout: `{"ok": …}` or `{"error": "…"}`. Before
//! it reads each file it prints `working on: <label>` on stderr, so that when
//! it crashes, the host can say which file it was reading.
//!
//! [`PdfWorker`] is the host's side, a catalog extension that `serve`
//! installs. Without one — in tests, and in a tool that never sees an upload —
//! [`PdfWorker::in_process`] does the same work on a blocking thread.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset};
use sc_error::{Error, Result};
use serde::{Deserialize, Serialize};

use crate::finish::Finish;
use crate::inspect::{Inspection, inspect};
use crate::merge::{Part, Placed, merge_reporting};
use crate::seal::{SealSpace, prepare};
use crate::stamp::{PageBox, stamp};

/// The most address space the child may have: 1 GB (§9). The prototype's
/// 300-page merge used 85 MB.
pub const MEMORY_LIMIT: u64 = 1 << 30;

/// The name of the subcommand.
pub const SUBCOMMAND: &str = "pdf-worker";

/// The file the child writes a merged document to.
const OUT: &str = "out.pdf";

/// The file the child writes a thumbnail to.
const OUT_PNG: &str = "out.png";

/// One input file of a job.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobFile {
    /// Its name in the job's directory.
    pub file: String,
    /// How an error names it: ``part 4, "Accounts" (papers/accounts.pdf)``.
    pub label: String,
}

/// One part of a merge.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobPart {
    /// Its file.
    #[serde(flatten)]
    pub file: JobFile,
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: Option<String>,
}

/// What the child is asked to do.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Job {
    /// Say what each file is.
    Inspect {
        /// The files.
        files: Vec<JobFile>,
    },
    /// Merge the parts into `out.pdf`.
    Merge {
        /// The parts, in order.
        parts: Vec<JobPart>,
        /// The document's title.
        title: Option<String>,
        /// Its language.
        lang: Option<String>,
        /// The date to record.
        date: Option<DateTime<FixedOffset>>,
        /// Make it PDF/A-2a and PDF/UA-1 (PD4.1).
        #[serde(default)]
        archival: bool,
    },
    /// Lay the overlay's pages over the pages `onto` of the pack (PD3), into
    /// `out.pdf`.
    Stamp {
        /// The pack.
        pack: JobFile,
        /// The overlay: one page for each of `onto`.
        overlay: JobFile,
        /// The pack's pages to stamp, from 0.
        onto: Vec<usize>,
        /// The document's title.
        title: Option<String>,
        /// Its language.
        lang: Option<String>,
        /// The date to record.
        date: Option<DateTime<FixedOffset>>,
        /// Make it PDF/A-2a and PDF/UA-1 (PD4.1).
        #[serde(default)]
        archival: bool,
    },
    /// Make room for a seal in the document (PD4.4), into `out.pdf`: the
    /// file is parsed here, where a hostile part can do no harm; the key
    /// never leaves the server, which fills the room in.
    Seal {
        /// The document.
        file: JobFile,
        /// How many bytes the signature may take.
        reserve: usize,
        /// When it is sealed.
        at: DateTime<FixedOffset>,
    },
    /// The text of a document's pages (PD6.2).
    Text {
        /// The document.
        file: JobFile,
        /// The pages, from 1; all of them when absent.
        #[serde(default)]
        pages: Option<Vec<usize>>,
    },
    /// Draw one page as a PNG (PD6.3), into `out.png`.
    Thumbnail {
        /// The document.
        file: JobFile,
        /// The page, from 1.
        page: usize,
        /// The width in pixels.
        width: u32,
    },
}

/// What a merged or stamped document is to say of itself: its
/// [`Finish`], owned.
#[derive(Debug, Clone, Default)]
pub struct Describe {
    /// The document's title.
    pub title: Option<String>,
    /// Its language.
    pub lang: Option<String>,
    /// The date to record.
    pub date: Option<DateTime<FixedOffset>>,
    /// Make it PDF/A-2a and PDF/UA-1.
    pub archival: bool,
}

/// What a merge answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MergeAnswer {
    /// How many pages the pack has.
    pub pages: usize,
    /// The SHA-256 of its bytes.
    pub sha256: String,
    /// Where each part landed.
    pub parts: Vec<PlacedPart>,
    /// How many scripts, attachments and form fields were taken out.
    pub scripts: usize,
    /// Attachments and media taken out.
    pub attachments: usize,
    /// Form fields flattened.
    pub fields: usize,
    /// How each page is seen: the size its stamp is made at.
    #[serde(default)]
    pub boxes: Vec<PageBox>,
}

/// What stamping answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StampAnswer {
    /// How many pages the document has.
    pub pages: usize,
    /// The SHA-256 of its bytes.
    pub sha256: String,
}

/// What drawing a thumbnail answers: its size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThumbnailAnswer {
    /// Its width.
    pub width: u32,
    /// Its height.
    pub height: u32,
}

/// Where a part landed, as the job answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacedPart {
    /// Its id.
    pub id: String,
    /// Its title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The page it starts on, from 1.
    pub page: usize,
    /// How many pages it has.
    pub pages: usize,
}

impl From<Placed> for PlacedPart {
    fn from(p: Placed) -> PlacedPart {
        PlacedPart {
            id: p.id,
            title: p.title,
            page: p.page,
            pages: p.pages,
        }
    }
}

/// What the child prints on stdout.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reply {
    Ok(serde_json::Value),
    Error(String),
}

/// A file's bytes, read from the job's directory. Only a plain name is a
/// file there.
fn read_input(dir: &Path, file: &JobFile) -> Result<Vec<u8>> {
    if file.file.is_empty() || file.file.contains(['/', '\\']) || file.file.starts_with('.') {
        return Err(Error::invalid(format!(
            "{}: not a file of the job",
            file.label
        )));
    }
    std::fs::read(dir.join(&file.file))
        .map_err(|e| Error::msg(format!("{}: could not be read: {e}", file.label)))
}

/// Do `job` on the files in `dir`, saying on `progress` which file is being
/// read. A merge writes `out.pdf` there.
pub fn run_job(dir: &Path, job: &Job, progress: &mut dyn FnMut(&str)) -> Result<serde_json::Value> {
    match job {
        Job::Inspect { files } => {
            let mut out: Vec<Inspection> = Vec::with_capacity(files.len());
            for file in files {
                progress(&file.label);
                out.push(inspect(&read_input(dir, file)?));
            }
            to_json(&out)
        }
        Job::Merge {
            parts,
            title,
            lang,
            date,
            archival,
        } => {
            let mut bytes = Vec::with_capacity(parts.len());
            for part in parts {
                bytes.push(read_input(dir, &part.file)?);
            }
            let parts: Vec<Part<'_>> = parts
                .iter()
                .zip(&bytes)
                .map(|(p, b)| Part {
                    id: &p.id,
                    title: p.title.as_deref(),
                    label: &p.file.label,
                    bytes: b,
                })
                .collect();
            // Each part is named as it is opened: the parse is where a file
            // can crash the worker.
            let merged = merge_reporting(
                &parts,
                &Finish {
                    title: title.as_deref(),
                    lang: lang.as_deref(),
                    date: *date,
                    archival: *archival,
                },
                progress,
            )?;
            std::fs::write(dir.join(OUT), &merged.finished.bytes)
                .map_err(|e| Error::msg(format!("the pack could not be written: {e}")))?;
            to_json(&MergeAnswer {
                pages: merged.finished.pages,
                sha256: merged.finished.sha256,
                parts: merged.parts.into_iter().map(PlacedPart::from).collect(),
                scripts: merged.cleaned.scripts,
                attachments: merged.cleaned.attachments,
                fields: merged.cleaned.fields,
                boxes: merged.boxes,
            })
        }
        Job::Stamp {
            pack,
            overlay,
            onto,
            title,
            lang,
            date,
            archival,
        } => {
            progress(&pack.label);
            let pack = read_input(dir, pack)?;
            let overlay = read_input(dir, overlay)?;
            let stamped = stamp(
                &pack,
                &overlay,
                onto,
                &Finish {
                    title: title.as_deref(),
                    lang: lang.as_deref(),
                    date: *date,
                    archival: *archival,
                },
            )?;
            std::fs::write(dir.join(OUT), &stamped.bytes)
                .map_err(|e| Error::msg(format!("the pack could not be written: {e}")))?;
            to_json(&StampAnswer {
                pages: stamped.pages,
                sha256: stamped.sha256,
            })
        }
        Job::Seal { file, reserve, at } => {
            progress(&file.label);
            let bytes = read_input(dir, file)?;
            let (prepared, space) = prepare(&bytes, *reserve, at)?;
            std::fs::write(dir.join(OUT), &prepared)
                .map_err(|e| Error::msg(format!("the document could not be written: {e}")))?;
            to_json(&space)
        }
        Job::Text { file, pages } => {
            progress(&file.label);
            let bytes = read_input(dir, file)?;
            let text = crate::read::text(&bytes, pages.as_deref())
                .map_err(|e| Error::invalid(format!("{}: {e}", file.label)))?;
            to_json(&text)
        }
        Job::Thumbnail { file, page, width } => {
            progress(&file.label);
            let bytes = read_input(dir, file)?;
            let made = crate::read::thumbnail(&bytes, *page, *width)
                .map_err(|e| Error::invalid(format!("{}: {e}", file.label)))?;
            std::fs::write(dir.join(OUT_PNG), &made.png)
                .map_err(|e| Error::msg(format!("the thumbnail could not be written: {e}")))?;
            to_json(&ThumbnailAnswer {
                width: made.width,
                height: made.height,
            })
        }
    }
}

/// `feldspar pdf-worker <dir>`: the child's main. Answers the exit code.
pub fn worker_main(args: &[String]) -> i32 {
    let [dir] = args else {
        eprintln!("usage: feldspar {SUBCOMMAND} <dir> < job.json");
        return 2;
    };
    let dir = Path::new(dir);
    let mut job = String::new();
    let reply = match std::io::stdin().read_to_string(&mut job) {
        Err(e) => Reply::Error(format!("the job could not be read: {e}")),
        Ok(_) => match serde_json::from_str::<Job>(&job) {
            Err(e) => Reply::Error(format!("the job is not one this worker knows: {e}")),
            Ok(job) => {
                let mut progress = |label: &str| {
                    eprintln!("working on: {label}");
                };
                match run_job(dir, &job, &mut progress) {
                    Ok(value) => Reply::Ok(value),
                    Err(e) => Reply::Error(e.to_string()),
                }
            }
        },
    };
    let line = serde_json::to_string(&reply)
        .unwrap_or_else(|_| r#"{"error":"the answer could not be written"}"#.to_owned());
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{line}").and_then(|()| out.flush()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

// ---------------------------------------------------------------------------
// The host's side

/// A private directory, removed when dropped.
struct JobDir(PathBuf);

impl JobDir {
    fn new() -> Result<JobDir> {
        let path = std::env::temp_dir().join(format!("feldspar-pdf-{}", uuid::Uuid::new_v4()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(&path).map_err(|e| {
            Error::msg(format!("the PDF worker's directory could not be made: {e}"))
        })?;
        Ok(JobDir(path))
    }
}

impl Drop for JobDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How the work is done.
#[derive(Debug, Clone)]
enum Mode {
    /// In this process, on a blocking thread.
    InProcess,
    /// In `feldspar pdf-worker`, this executable.
    Child(PathBuf),
}

/// The host's way to the worker: a catalog extension (`serve` installs
/// [`PdfWorker::child`]); where none is installed, the code host uses
/// [`PdfWorker::in_process`].
#[derive(Debug, Clone)]
pub struct PdfWorker {
    mode: Mode,
    memory: u64,
}

/// An input to a job: its bytes and how errors name it.
#[derive(Debug, Clone)]
pub struct Input {
    /// How an error names it.
    pub label: String,
    /// Its bytes.
    pub bytes: Vec<u8>,
}

/// One part to merge.
#[derive(Debug, Clone)]
pub struct MergeInput {
    /// The file.
    pub input: Input,
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: Option<String>,
}

/// A merged document, and where its parts landed.
#[derive(Debug, Clone)]
pub struct MergeOutput {
    /// Its bytes.
    pub bytes: Vec<u8>,
    /// What the worker answered.
    pub answer: MergeAnswer,
}

impl PdfWorker {
    /// Work in this process. Uploads parsed here can take the server down
    /// with them: for tests and tools.
    pub fn in_process() -> PdfWorker {
        PdfWorker {
            mode: Mode::InProcess,
            memory: MEMORY_LIMIT,
        }
    }

    /// Work in `exe pdf-worker`: `exe` is the running `feldspar` binary.
    pub fn child(exe: PathBuf) -> PdfWorker {
        PdfWorker {
            mode: Mode::Child(exe),
            memory: MEMORY_LIMIT,
        }
    }

    /// Another memory limit for the child than [`MEMORY_LIMIT`].
    #[must_use]
    pub fn with_memory_limit(mut self, bytes: u64) -> PdfWorker {
        self.memory = bytes;
        self
    }

    /// Whether the work is done in a child.
    pub fn isolated(&self) -> bool {
        matches!(self.mode, Mode::Child(_))
    }

    /// What each of `files` is, in order.
    pub async fn inspect(&self, files: Vec<Input>, deadline: Instant) -> Result<Vec<Inspection>> {
        let dir = JobDir::new()?;
        let mut job_files = Vec::with_capacity(files.len());
        for (n, file) in files.into_iter().enumerate() {
            let name = format!("in-{n}");
            write_input(&dir.0, &name, &file.bytes)?;
            job_files.push(JobFile {
                file: name,
                label: file.label,
            });
        }
        let value = self
            .run(
                "pdf.inspect",
                &dir,
                Job::Inspect { files: job_files },
                deadline,
            )
            .await?;
        serde_json::from_value(value).map_err(|e| {
            Error::msg(format!(
                "pdf.inspect: the worker's answer was not understood: {e}"
            ))
        })
    }

    /// Merge `parts`, in order.
    pub async fn merge(
        &self,
        parts: Vec<MergeInput>,
        describe: Describe,
        deadline: Instant,
    ) -> Result<MergeOutput> {
        let dir = JobDir::new()?;
        let mut job_parts = Vec::with_capacity(parts.len());
        for (n, part) in parts.into_iter().enumerate() {
            let name = format!("in-{n}");
            write_input(&dir.0, &name, &part.input.bytes)?;
            job_parts.push(JobPart {
                file: JobFile {
                    file: name,
                    label: part.input.label,
                },
                id: part.id,
                title: part.title,
            });
        }
        let job = Job::Merge {
            parts: job_parts,
            title: describe.title,
            lang: describe.lang,
            date: describe.date,
            archival: describe.archival,
        };
        let value = self.run("pdf.build", &dir, job, deadline).await?;
        let answer: MergeAnswer = serde_json::from_value(value).map_err(|e| {
            Error::msg(format!(
                "pdf.build: the worker's answer was not understood: {e}"
            ))
        })?;
        let bytes = std::fs::read(dir.0.join(OUT)).map_err(|e| {
            Error::msg(format!("pdf.build: the merged file could not be read: {e}"))
        })?;
        Ok(MergeOutput { bytes, answer })
    }

    /// Lay the pages of `overlay` over the pages `onto` of `pack` (from 0),
    /// and finish the result. Answers its bytes, pages and SHA-256.
    pub async fn stamp(
        &self,
        pack: Vec<u8>,
        overlay: Vec<u8>,
        onto: Vec<usize>,
        describe: Describe,
        deadline: Instant,
    ) -> Result<(Vec<u8>, StampAnswer)> {
        let dir = JobDir::new()?;
        write_input(&dir.0, "pack", &pack)?;
        write_input(&dir.0, "overlay", &overlay)?;
        let job = Job::Stamp {
            pack: JobFile {
                file: "pack".to_owned(),
                label: "the pack".to_owned(),
            },
            overlay: JobFile {
                file: "overlay".to_owned(),
                label: "the stamps".to_owned(),
            },
            onto,
            title: describe.title,
            lang: describe.lang,
            date: describe.date,
            archival: describe.archival,
        };
        let value = self.run("stamp", &dir, job, deadline).await?;
        let answer: StampAnswer = serde_json::from_value(value).map_err(|e| {
            Error::msg(format!(
                "stamp: the worker's answer was not understood: {e}"
            ))
        })?;
        let bytes = std::fs::read(dir.0.join(OUT))
            .map_err(|e| Error::msg(format!("stamp: the stamped file could not be read: {e}")))?;
        Ok((bytes, answer))
    }

    /// Make room for a seal of `reserve` bytes in `bytes`, dated `at`: the
    /// prepared bytes and where the room is, for [`crate::fill_seal`].
    pub async fn prepare_seal(
        &self,
        bytes: Vec<u8>,
        reserve: usize,
        at: DateTime<FixedOffset>,
        deadline: Instant,
    ) -> Result<(Vec<u8>, SealSpace)> {
        let dir = JobDir::new()?;
        write_input(&dir.0, "document", &bytes)?;
        let job = Job::Seal {
            file: JobFile {
                file: "document".to_owned(),
                label: "the document".to_owned(),
            },
            reserve,
            at,
        };
        let value = self.run("seal", &dir, job, deadline).await?;
        let space: SealSpace = serde_json::from_value(value).map_err(|e| {
            Error::msg(format!("seal: the worker's answer was not understood: {e}"))
        })?;
        let bytes = std::fs::read(dir.0.join(OUT))
            .map_err(|e| Error::msg(format!("seal: the prepared file could not be read: {e}")))?;
        Ok((bytes, space))
    }

    /// The text of `pages` (from 1) of `file`, or of every page (PD6.2).
    pub async fn text(
        &self,
        file: Input,
        pages: Option<Vec<usize>>,
        deadline: Instant,
    ) -> Result<Vec<crate::read::PageText>> {
        let dir = JobDir::new()?;
        write_input(&dir.0, "document", &file.bytes)?;
        let job = Job::Text {
            file: JobFile {
                file: "document".to_owned(),
                label: file.label,
            },
            pages,
        };
        let value = self.run("pdf.text", &dir, job, deadline).await?;
        serde_json::from_value(value).map_err(|e| {
            Error::msg(format!(
                "pdf.text: the worker's answer was not understood: {e}"
            ))
        })
    }

    /// Page `page` (from 1) of `file` drawn `width` pixels wide, as a PNG
    /// (PD6.3): its bytes and size.
    pub async fn thumbnail(
        &self,
        file: Input,
        page: usize,
        width: u32,
        deadline: Instant,
    ) -> Result<(Vec<u8>, ThumbnailAnswer)> {
        let dir = JobDir::new()?;
        write_input(&dir.0, "document", &file.bytes)?;
        let job = Job::Thumbnail {
            file: JobFile {
                file: "document".to_owned(),
                label: file.label,
            },
            page,
            width,
        };
        let value = self.run("pdf.thumbnail", &dir, job, deadline).await?;
        let answer: ThumbnailAnswer = serde_json::from_value(value).map_err(|e| {
            Error::msg(format!(
                "pdf.thumbnail: the worker's answer was not understood: {e}"
            ))
        })?;
        let png = std::fs::read(dir.0.join(OUT_PNG)).map_err(|e| {
            Error::msg(format!(
                "pdf.thumbnail: the thumbnail could not be read: {e}"
            ))
        })?;
        Ok((png, answer))
    }

    async fn run(
        &self,
        call: &str,
        dir: &JobDir,
        job: Job,
        deadline: Instant,
    ) -> Result<serde_json::Value> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(timed_out(call, None));
        }
        match &self.mode {
            Mode::InProcess => {
                let path = dir.0.clone();
                let work = tokio::task::spawn_blocking(move || run_job(&path, &job, &mut |_| {}));
                match tokio::time::timeout(left, work).await {
                    Err(_) => Err(timed_out(call, None)),
                    Ok(Err(e)) => Err(Error::msg(format!("{call}: the PDF work failed: {e}"))),
                    Ok(Ok(answer)) => answer.map_err(|e| prefixed(call, e)),
                }
            }
            Mode::Child(exe) => self.run_child(call, exe, dir, &job, left).await,
        }
    }

    async fn run_child(
        &self,
        call: &str,
        exe: &Path,
        dir: &JobDir,
        job: &Job,
        left: Duration,
    ) -> Result<serde_json::Value> {
        let job_path = dir.0.join("job.json");
        std::fs::write(
            &job_path,
            serde_json::to_vec(job).map_err(|e| Error::msg(e.to_string()))?,
        )
        .map_err(|e| Error::msg(format!("{call}: the job could not be written: {e}")))?;
        let stdin = std::fs::File::open(&job_path)
            .map_err(|e| Error::msg(format!("{call}: the job could not be read: {e}")))?;
        let dir_arg = sc_proc::Operand::new(dir.0.as_os_str())?;
        let mut command = sc_proc::HostCommand::new(
            sc_proc::Program::path(exe),
            &sc_proc::SystemTask::new("pdf worker"),
            sc_proc::Timeout::after(left),
        );
        command
            .arg(SUBCOMMAND)
            .positional(dir_arg)
            .cwd(&dir.0)
            .stdin_file(stdin)
            .memory_limit(self.memory);
        let output = match command.output_bounded().await? {
            Some(output) => output,
            None => return Err(timed_out(call, None)),
        };
        let stderr = String::from_utf8_lossy(&output.stderr);
        let working_on = stderr
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix("working on: "))
            .map(str::to_owned);
        let stdout = String::from_utf8_lossy(&output.stdout);
        if let Some(line) = stdout.lines().rev().find(|l| !l.trim().is_empty())
            && let Ok(reply) = serde_json::from_str::<Reply>(line)
        {
            return match reply {
                Reply::Ok(value) => Ok(value),
                Reply::Error(e) => Err(Error::invalid(format!("{call}: {e}"))),
            };
        }
        let reading = working_on
            .as_deref()
            .map_or_else(String::new, |l| format!(" while reading {l}"));
        if stderr.contains("memory allocation of") || stderr.contains("capacity overflow") {
            return Err(Error::invalid(format!(
                "{call}: the PDF worker ran out of the {} MB of memory it may use{reading}",
                self.memory >> 20
            )));
        }
        let how = describe_exit(&output.status);
        Err(Error::invalid(format!(
            "{call}: the PDF worker crashed{reading} ({how}); the file may be damaged or made to \
             break readers"
        )))
    }
}

fn describe_exit(status: &std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    match status.code() {
        Some(code) => format!("exit status {code}"),
        None => "no exit status".to_owned(),
    }
}

fn write_input(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    std::fs::write(dir.join(name), bytes)
        .map_err(|e| Error::msg(format!("the PDF worker's input could not be written: {e}")))
}

fn timed_out(call: &str, label: Option<&str>) -> Error {
    let on = label.map_or_else(String::new, |l| format!(" on {l}"));
    Error::invalid(format!(
        "{call}: the PDF work{on} ran past the code body's time and was stopped; raise the \
         body's `timeout_ms`"
    ))
}

fn to_json(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value)
        .map_err(|e| Error::msg(format!("the answer could not be written: {e}")))
}

fn prefixed(call: &str, e: Error) -> Error {
    Error::invalid(format!("{call}: {e}"))
}
