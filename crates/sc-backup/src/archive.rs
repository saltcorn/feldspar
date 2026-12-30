//! Reading a backup a piece at a time.
//!
//! A restore used to expand the whole zip into memory first, which made the
//! largest backup an installation could restore smaller than the largest it
//! could take. [`Archive`] reads from the file instead: the metadata documents
//! whole (they are small), and the things that can be large — a table's rows, a
//! file store's bytes and the model fits' document — as a stream, through a
//! blocking thread that hands them over a few at a time.
//!
//! The thread is there because the zip reader is synchronous and borrows the
//! archive, and the restore is asynchronous: a borrow cannot be held across an
//! `await`. So each streamed entry gets its own clone of the archive (the parsed
//! central directory is shared, and the file is read positionally — see
//! [`SharedFile`]), its own thread, and a channel two items deep, which is what
//! bounds how far the reader can run ahead of the inserts.
//!
//! A Saltcorn 1 backup is the exception: [`super::v1::convert`] rewrites it in
//! memory, as it always has, and the result is an [`Archive::Memory`] read
//! through the same methods.
//!
//! A **password-protected** backup (WinZip AES, as [`super::write`] writes it)
//! is opened with its password, which travels with the archive and decrypts
//! each entry as it is read. Opening checks it once, against the first
//! encrypted entry, so a wrong password is refused before anything else is
//! read rather than as a damaged entry halfway through a restore.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use sc_error::{Error, Result};
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value as Json;
use serde_json::de::IoRead;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use zip::ZipArchive;

/// A backup's entries as path → bytes: what a Saltcorn 1 import is converted
/// into, and what the unit tests build archives from.
pub(super) type Entries = BTreeMap<String, Vec<u8>>;

/// At most this many rows in one [`RowBatch`] — the size of one multi-row
/// `INSERT` on the way back in.
pub(super) const BATCH_ROWS: usize = 250;

/// …or this many bytes of row text, whichever comes first, so a table of large
/// rows is handed over a few at a time.
const BATCH_BYTES: usize = 4 * 1024 * 1024;

/// The size of one read of a file store's bytes.
const CHUNK: usize = 64 * 1024;

/// A file up to this size is read into memory and written with one call; a
/// larger one is appended a chunk at a time.
const WHOLE_FILE_LIMIT: usize = 1024 * 1024;

/// A file shared by every reader of one archive, each at its own position.
///
/// Read with `pread` (`seek_read` on Windows), never by moving the file's own
/// cursor, so cloning it is cheap and the clones do not disturb one another.
#[derive(Clone)]
pub(super) struct SharedFile {
    file: Arc<File>,
    len: u64,
    pos: u64,
}

impl SharedFile {
    fn open(path: &Path) -> Result<SharedFile> {
        let file = File::open(path)
            .map_err(|e| Error::file(format!("opening `{}`: {e}", path.display())))?;
        let len = file
            .metadata()
            .map_err(|e| Error::file(format!("reading `{}`: {e}", path.display())))?
            .len();
        Ok(SharedFile {
            file: Arc::new(file),
            len,
            pos: 0,
        })
    }
}

impl Read for SharedFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let read = read_at(&self.file, buf, self.pos)?;
        self.pos += read as u64;
        Ok(read)
    }
}

impl Seek for SharedFile {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
        };
        self.pos = pos.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a seek before the start of the file",
            )
        })?;
        Ok(self.pos)
    }
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}

#[cfg(windows)]
fn read_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, offset)
}

/// A backup to restore from.
#[derive(Clone)]
pub(super) enum Archive {
    /// A zip on disk, read as the restore goes, with the password its entries
    /// are encrypted with when they are.
    Zip(ZipArchive<SharedFile>, Option<Arc<str>>),
    /// Entries already in memory — a converted Saltcorn 1 backup.
    Memory(Arc<Entries>),
}

impl Archive {
    /// Open a zip, refusing a file that is not one, and an encrypted one whose
    /// `password` is missing or wrong. A password for a zip that is not
    /// encrypted is not needed, and is not an error.
    pub(super) fn open_zip(path: &Path, password: Option<&str>) -> Result<Archive> {
        let mut zip = open_zip_archive(path)?;
        // Asked once, here: a name that cannot be read is an entry the listings
        // below would leave out, and a restore must not skip one in silence.
        if let Some(e) = zip.file_names().find_map(std::result::Result::err) {
            return Err(Error::invalid(format!(
                "a file name in this backup cannot be read, so the file is damaged: {e}"
            )));
        }
        let Some(first) = first_encrypted(&mut zip) else {
            return Ok(Archive::Zip(zip, None));
        };
        // The manifest when there is one (small, and written last, after
        // everything that might be large), else the first encrypted entry.
        let check = zip
            .index_for_name(super::MANIFEST_FILE)
            .filter(|&i| zip.by_index_raw(i).is_ok_and(|entry| entry.encrypted()))
            .unwrap_or(first);
        let Some(password) = password.filter(|p| !p.is_empty()) else {
            return Err(Error::invalid(PASSWORD_REQUIRED));
        };
        // Read to the end, not just opened: the two-byte check AES puts at an
        // entry's start passes one wrong password in 65,536, and the HMAC at
        // its end is what settles it.
        let mut entry = zip
            .by_index_decrypt(check, password.as_bytes())
            .map_err(|e| entry_error(super::MANIFEST_FILE, e))?;
        std::io::copy(&mut entry, &mut std::io::sink()).map_err(|_| {
            Error::invalid(
                "the password is not the one this backup was protected with, \
                 or the file is damaged",
            )
        })?;
        drop(entry);
        Ok(Archive::Zip(zip, Some(Arc::from(password))))
    }

    /// Every entry's name, directories left out.
    pub(super) fn names(&self) -> Vec<String> {
        match self {
            Archive::Zip(zip, _) => zip
                .file_names()
                .flatten()
                .filter(|name| !name.ends_with('/'))
                .map(Cow::into_owned)
                .collect(),
            Archive::Memory(entries) => entries.keys().cloned().collect(),
        }
    }

    /// Every entry, read whole — what a Saltcorn 1 backup is converted from.
    pub(super) fn expand(&self) -> Result<Entries> {
        let mut out = Entries::new();
        for name in self.names() {
            let bytes = self.bytes(&name)?;
            out.insert(name, bytes);
        }
        Ok(out)
    }

    pub(super) fn contains(&self, path: &str) -> bool {
        match self {
            Archive::Zip(zip, _) => zip.index_for_name(path).is_some(),
            Archive::Memory(entries) => entries.contains_key(path),
        }
    }

    /// The entries whose names start with `prefix`, sorted, directories left
    /// out.
    pub(super) fn names_under(&self, prefix: &str) -> Vec<String> {
        let mut names: Vec<String> = match self {
            Archive::Zip(zip, _) => zip
                .file_names()
                .flatten()
                .filter(|name| name.starts_with(prefix) && !name.ends_with('/'))
                .map(Cow::into_owned)
                .collect(),
            Archive::Memory(entries) => entries
                .keys()
                .filter(|name| name.starts_with(prefix))
                .cloned()
                .collect(),
        };
        names.sort();
        names
    }

    /// One entry, read whole and parsed as JSON — for the metadata documents,
    /// which are small.
    pub(super) fn json(&self, path: &str) -> Result<Json> {
        let bytes = self.bytes(path)?;
        serde_json::from_slice(&bytes).map_err(|e| not_json(path, &e))
    }

    /// One entry's bytes, whole. The zip's checksum is checked as the entry is
    /// read to its end, and a mismatch is reported against the entry.
    pub(super) fn bytes(&self, path: &str) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        with_entry(self.clone(), path, |reader| {
            reader
                .read_to_end(&mut out)
                .map_err(|e| damaged(path, &e))?;
            Ok(())
        })?;
        Ok(out)
    }

    /// An NDJSON entry's rows, a batch at a time ([`RowReader`]).
    pub(super) fn rows(&self, path: &str) -> RowReader {
        let (tx, rx) = mpsc::channel(2);
        let archive = self.clone();
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = read_rows(archive, &path, &tx) {
                let _ = tx.blocking_send(Err(e));
            }
        });
        RowReader { rx }
    }

    /// Read a JSON entry to its end, keeping nothing: that it is one whole
    /// document, and that the zip's checksum of it matches. Asked before
    /// [`array_items`](Archive::array_items), which hands items over before it
    /// has seen the rest.
    pub(super) async fn check_json(&self, path: &str) -> Result<()> {
        let archive = self.clone();
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || {
            with_entry(archive, &path, |reader| {
                let mut document = json_reader(reader);
                IgnoredAny::deserialize(&mut document)
                    .and_then(|_| document.end())
                    .map_err(|e| not_json(&path, &e))
            })
        })
        .await
        .map_err(|e| Error::msg(format!("reading the backup: {e}")))?
    }

    /// The items of the array under `key` in the object that is the JSON entry
    /// at `path`, one at a time: for a document whose items can each be large.
    /// The rest of the document is read past, so two of its arrays are two
    /// calls, whatever order they are in. No array under `key` is no items.
    pub(super) fn array_items(&self, path: &str, key: &'static str) -> ItemReader {
        let (tx, rx) = mpsc::channel(1);
        let archive = self.clone();
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || {
            let result = with_entry(archive, &path, |reader| {
                let mut document = json_reader(reader);
                let read = document
                    .deserialize_map(ArrayUnder { key, tx: &tx })
                    .and_then(|()| document.end());
                match read {
                    // Nobody is listening any more, which is not the file's
                    // fault and has nobody to be told.
                    Err(_) if tx.is_closed() => Ok(()),
                    read => read.map_err(|e| not_json(&path, &e)),
                }
            });
            if let Err(e) = result {
                let _ = tx.blocking_send(Err(e));
            }
        });
        ItemReader { rx }
    }

    /// Copy one entry into a file store, a chunk at a time, returning how many
    /// bytes were written.
    ///
    /// A small file is written with a single [`write`](sc_files::FileStore::write),
    /// as it always was. A larger one is written empty and then appended to
    /// ([`open_append`](sc_files::FileStore::open_append)), which the local store
    /// streams to disk; a backend without its own append buffers it, as its
    /// uploads do. A file that cannot be read to the end is removed again
    /// rather than left half-written.
    pub(super) async fn copy_into(
        &self,
        path: &str,
        store: &dyn sc_files::FileStore,
        store_path: &sc_files::StorePath,
    ) -> Result<u64> {
        let (tx, mut rx) = mpsc::channel::<Result<Bytes>>(2);
        let archive = self.clone();
        let entry = path.to_owned();
        tokio::task::spawn_blocking(move || {
            let result = with_entry(archive, &entry, |reader| {
                loop {
                    let mut buffer = vec![0u8; CHUNK];
                    let read = reader.read(&mut buffer).map_err(|e| damaged(&entry, &e))?;
                    if read == 0 {
                        return Ok(());
                    }
                    buffer.truncate(read);
                    if tx.blocking_send(Ok(Bytes::from(buffer))).is_err() {
                        return Ok(());
                    }
                }
            });
            if let Err(e) = result {
                let _ = tx.blocking_send(Err(e));
            }
        });

        // Gather up to the limit: most files end before it.
        let mut head = Vec::new();
        let mut ended = false;
        while head.len() <= WHOLE_FILE_LIMIT {
            match rx.recv().await {
                Some(chunk) => head.extend_from_slice(&chunk?),
                None => {
                    ended = true;
                    break;
                }
            }
        }
        let mut written = head.len() as u64;
        if ended {
            store.write(store_path, Bytes::from(head)).await?;
            return Ok(written);
        }

        store.write(store_path, Bytes::new()).await?;
        let streamed = async {
            let mut writer = store.open_append(store_path).await?;
            let io = |e: std::io::Error| Error::file(format!("writing `{store_path}`: {e}"));
            writer.write_all(&head).await.map_err(io)?;
            drop(head);
            while let Some(chunk) = rx.recv().await {
                let chunk = chunk?;
                writer.write_all(&chunk).await.map_err(io)?;
                written += chunk.len() as u64;
            }
            writer.shutdown().await.map_err(io)?;
            Ok::<_, Error>(())
        }
        .await;
        if let Err(e) = streamed {
            let _ = store.delete(store_path).await;
            return Err(e);
        }
        Ok(written)
    }
}

/// Run `read` over one entry's bytes, decompressed and checksummed.
fn with_entry<T>(
    archive: Archive,
    path: &str,
    read: impl FnOnce(&mut dyn Read) -> Result<T>,
) -> Result<T> {
    match archive {
        Archive::Zip(mut zip, password) => {
            let entry = match &password {
                Some(password) => zip.by_name_decrypt(path, password.as_bytes()),
                None => zip.by_name(path),
            };
            let mut entry = entry.map_err(|e| entry_error(path, e))?;
            read(&mut entry)
        }
        Archive::Memory(entries) => {
            let bytes = entries.get(path).ok_or_else(|| missing(path))?;
            read(&mut bytes.as_slice())
        }
    }
}

/// What a backup that needs its password says without one — the CLI and the
/// admin UI ask for it beforehand ([`is_encrypted`]), so this is for a caller
/// that did not.
const PASSWORD_REQUIRED: &str =
    "this backup is protected by a password: give the password to read it";

fn open_zip_archive(path: &Path) -> Result<ZipArchive<SharedFile>> {
    let file = SharedFile::open(path)?;
    ZipArchive::new(file).map_err(|e| {
        Error::invalid(format!(
            "this file is not a zip archive, so it is not a Saltcorn backup: {e}"
        ))
    })
}

/// The index of the first encrypted entry, if any is.
fn first_encrypted(zip: &mut ZipArchive<SharedFile>) -> Option<usize> {
    (0..zip.len()).find(|&i| zip.by_index_raw(i).is_ok_and(|entry| entry.encrypted()))
}

/// Whether the zip at `path` is protected by a password — asked before
/// [`Archive::open_zip`], so the password can be asked for. Only the central
/// directory is read, which is not encrypted.
pub(super) fn is_encrypted(path: &Path) -> Result<bool> {
    let mut zip = open_zip_archive(path)?;
    Ok(first_encrypted(&mut zip).is_some())
}

fn entry_error(path: &str, e: zip::result::ZipError) -> Error {
    match e {
        zip::result::ZipError::FileNotFound => missing(path),
        zip::result::ZipError::InvalidPassword => {
            Error::invalid("the password is not the one this backup was protected with")
        }
        zip::result::ZipError::UnsupportedArchive(zip::result::ZipError::PASSWORD_REQUIRED) => {
            Error::invalid(PASSWORD_REQUIRED)
        }
        other => Error::invalid(format!("`{path}` cannot be read from the backup: {other}")),
    }
}

fn missing(path: &str) -> Error {
    Error::invalid(format!("the backup has no `{path}`"))
}

/// An entry that could not be read to its end: a checksum that does not match,
/// a stream that will not decompress, a file cut short.
fn damaged(path: &str, e: &std::io::Error) -> Error {
    Error::invalid(format!(
        "`{path}` in the backup is damaged and could not be read to its end: {e}"
    ))
}

/// A document that does not parse, or whose entry could not be read to its end.
fn not_json(path: &str, e: &serde_json::Error) -> Error {
    if e.is_io() {
        return Error::invalid(format!(
            "`{path}` in the backup is damaged and could not be read to its end: {e}"
        ));
    }
    Error::invalid(format!("`{path}` in the backup is not valid JSON: {e}"))
}

type JsonReader<'a> = serde_json::Deserializer<IoRead<BufReader<&'a mut dyn Read>>>;

fn json_reader(reader: &mut dyn Read) -> JsonReader<'_> {
    serde_json::Deserializer::from_reader(BufReader::with_capacity(CHUNK, reader))
}

/// The consuming end of [`Archive::array_items`].
pub(super) struct ItemReader {
    rx: mpsc::Receiver<Result<Json>>,
}

impl ItemReader {
    /// The next item, `None` at the end. An `Err` is the end too.
    pub(super) async fn next(&mut self) -> Option<Result<Json>> {
        self.rx.recv().await
    }
}

/// The reading thread's half of [`Archive::array_items`]: an object, whose
/// array under `key` is sent item by item and whose other values are dropped
/// as they are read.
struct ArrayUnder<'a> {
    key: &'static str,
    tx: &'a mpsc::Sender<Result<Json>>,
}

impl<'de> Visitor<'de> for ArrayUnder<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "an object with a list `{}`", self.key)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            if key == self.key {
                map.next_value_seed(Items(self.tx))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

/// An array's items, each sent as soon as it is read.
struct Items<'a>(&'a mpsc::Sender<Result<Json>>);

impl<'de> DeserializeSeed<'de> for Items<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, value: D) -> std::result::Result<(), D::Error> {
        value.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Items<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a list")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> std::result::Result<(), A::Error> {
        while let Some(item) = items.next_element::<Json>()? {
            self.0
                .blocking_send(Ok(item))
                .map_err(|_| serde::de::Error::custom("nobody is reading"))?;
        }
        Ok(())
    }
}

/// Rows handed over from the reading thread.
#[derive(Debug, Default)]
pub(super) struct RowBatch {
    /// The rows that parsed, in file order.
    pub rows: Vec<Json>,
    /// One line per line that did not: `line 12: …`.
    pub bad: Vec<String>,
    /// How many lines this batch covers, rows and bad lines both — what the
    /// restore counts against the manifest.
    pub lines: u64,
}

/// The consuming end of [`Archive::rows`].
pub(super) struct RowReader {
    rx: mpsc::Receiver<Result<RowBatch>>,
}

impl RowReader {
    /// The next batch, `None` at the end. An `Err` is the end too: the entry
    /// could not be read any further.
    pub(super) async fn next_batch(&mut self) -> Option<Result<RowBatch>> {
        self.rx.recv().await
    }
}

/// The reading thread's half of [`Archive::rows`]: one line at a time, so
/// neither end holds more than a batch.
///
/// A line that is not a JSON object costs that row, reported with its line
/// number, and the reading goes on. A read that fails — a checksum, a stream cut
/// short — ends it, reported against the entry.
fn read_rows(archive: Archive, path: &str, tx: &mpsc::Sender<Result<RowBatch>>) -> Result<()> {
    with_entry(archive, path, |reader| {
        let mut reader = BufReader::with_capacity(CHUNK, reader);
        let mut batch = RowBatch::default();
        let mut bytes = 0;
        let mut line_no = 0u64;
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = reader
                .read_until(b'\n', &mut line)
                .map_err(|e| damaged(path, &e))?;
            if read == 0 {
                break;
            }
            line_no += 1;
            let text = line.trim_ascii();
            if text.is_empty() {
                continue;
            }
            batch.lines += 1;
            bytes += text.len();
            match serde_json::from_slice::<Json>(text) {
                Ok(row @ Json::Object(_)) => batch.rows.push(row),
                Ok(_) => batch.bad.push(format!("line {line_no}: not a row object")),
                Err(e) => batch.bad.push(format!("line {line_no}: {e}")),
            }
            if batch.rows.len() >= BATCH_ROWS || bytes >= BATCH_BYTES {
                if tx.blocking_send(Ok(std::mem::take(&mut batch))).is_err() {
                    return Ok(());
                }
                bytes = 0;
            }
        }
        if batch.lines > 0 {
            let _ = tx.blocking_send(Ok(batch));
        }
        Ok(())
    })
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "test code: casts over test data whose range the test chose"
)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A zip of `entries` in a temporary file, kept for as long as the guard.
    fn zip_of(entries: &[(&str, &[u8])]) -> (super::super::spool::SpoolFile, Archive) {
        let spool = super::super::spool::SpoolFile::new("backup");
        let mut zip = zip::ZipWriter::new(spool.create().unwrap());
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        let archive = Archive::open_zip(spool.path(), None).unwrap();
        (spool, archive)
    }

    async fn all(reader: &mut RowReader) -> Result<(Vec<RowBatch>, u64)> {
        let mut batches = Vec::new();
        let mut lines = 0;
        while let Some(batch) = reader.next_batch().await {
            let batch = batch?;
            lines += batch.lines;
            batches.push(batch);
        }
        Ok((batches, lines))
    }

    async fn items(archive: &Archive, key: &'static str) -> Result<Vec<Json>> {
        let mut reader = archive.array_items("d.json", key);
        let mut items = Vec::new();
        while let Some(item) = reader.next().await {
            items.push(item?);
        }
        Ok(items)
    }

    /// Either list of a document, whichever comes first and whatever is around
    /// them; and a list that is not there is empty, as it always was.
    #[tokio::test]
    async fn a_documents_lists_are_read_an_item_at_a_time() {
        use serde_json::json;
        let (_spool, archive) = zip_of(&[(
            "d.json",
            br#"{ "outputs": [{"n": 0.1}, {"n": [2]}], "more": {"instances": [9]}, "instances": [{"id": "a"}] }
"#,
        )]);
        archive.check_json("d.json").await.unwrap();
        assert_eq!(
            items(&archive, "instances").await.unwrap(),
            [json!({ "id": "a" })]
        );
        assert_eq!(
            items(&archive, "outputs").await.unwrap(),
            [json!({ "n": 0.1 }), json!({ "n": [2] })]
        );
        assert!(items(&archive, "nothing").await.unwrap().is_empty());
    }

    /// The check sees what reading the items would only find out after handing
    /// some over: a document cut short, one with something after it, and one
    /// whose bytes are not the ones that were written.
    #[tokio::test]
    async fn a_damaged_document_is_found_before_its_items_are_used() {
        for text in [
            &br#"{ "instances": [{"id": "a"}, {"id""#[..],
            &br#"{ "instances": [{"id": "a"}] } x"#[..],
        ] {
            let (_spool, archive) = zip_of(&[("d.json", text)]);
            let error = archive.check_json("d.json").await.unwrap_err().to_string();
            assert!(error.contains("`d.json`"), "{error}");
            assert!(error.contains("not valid JSON"), "{error}");
            assert!(items(&archive, "instances").await.is_err());
        }

        // Stored, so its text can be altered in place and still be JSON.
        let spool = super::super::spool::SpoolFile::new("backup");
        let mut zip = zip::ZipWriter::new(spool.create().unwrap());
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("d.json", stored).unwrap();
        zip.write_all(br#"{ "instances": ["before"] }"#).unwrap();
        zip.finish().unwrap();
        let mut bytes = std::fs::read(spool.path()).unwrap();
        let at = bytes.windows(6).position(|w| w == b"before").unwrap();
        bytes[at..at + 6].copy_from_slice(b"behind");
        std::fs::write(spool.path(), bytes).unwrap();
        let archive = Archive::open_zip(spool.path(), None).unwrap();
        let error = archive.check_json("d.json").await.unwrap_err().to_string();
        assert!(error.contains("damaged"), "{error}");
    }

    /// Every entry of a protected backup is authenticated, an empty one too: its
    /// ten-byte code went unchecked in `zip` before 9 (RUSTSEC-2026-0545), and
    /// a backup somebody has altered must not restore as if they had not.
    #[test]
    fn an_altered_empty_entry_of_a_protected_backup_is_refused() {
        const PASSWORD: &str = "pässwörd";
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .with_aes_encryption(zip::AesMode::Aes256, PASSWORD);
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("manifest.json", options).unwrap();
        zip.write_all(b"{}").unwrap();
        zip.start_file("empty.txt", options).unwrap();
        let mut bytes = zip.finish().unwrap().into_inner();

        let read = |bytes: &[u8]| {
            let spool = super::super::spool::SpoolFile::new("backup");
            std::fs::write(spool.path(), bytes).unwrap();
            let archive = Archive::open_zip(spool.path(), Some(PASSWORD)).unwrap();
            archive.bytes("empty.txt")
        };
        assert!(read(&bytes).unwrap().is_empty());

        // The last byte of the entry's data is the last of its code.
        let end = {
            let mut zip = ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
            let i = zip.index_for_name("empty.txt").unwrap();
            let entry = zip.by_index_raw(i).unwrap();
            entry.data_start().unwrap() + entry.compressed_size()
        };
        bytes[usize::try_from(end).unwrap() - 1] ^= 1;
        read(&bytes).unwrap_err();
    }

    #[tokio::test]
    async fn rows_are_read_back_in_batches() {
        let mut text = String::new();
        for i in 0..(BATCH_ROWS * 2 + 3) {
            text.push_str(&format!("{{\"id\":{i}}}\n"));
        }
        let (_spool, archive) = zip_of(&[("tables/t/rows.ndjson", text.as_bytes())]);
        let (batches, lines) = all(&mut archive.rows("tables/t/rows.ndjson"))
            .await
            .unwrap();
        assert_eq!(lines, (BATCH_ROWS * 2 + 3) as u64);
        let sizes: Vec<usize> = batches.iter().map(|b| b.rows.len()).collect();
        assert_eq!(sizes, vec![BATCH_ROWS, BATCH_ROWS, 3]);
        assert_eq!(
            batches[2].rows[2],
            serde_json::json!({ "id": BATCH_ROWS * 2 + 2 })
        );
    }

    #[tokio::test]
    async fn large_rows_are_handed_over_a_few_at_a_time() {
        let big = "x".repeat(BATCH_BYTES / 2 + 1);
        let mut text = String::new();
        for _ in 0..5 {
            text.push_str(&format!("{{\"blob\":\"{big}\"}}\n"));
        }
        let (_spool, archive) = zip_of(&[("rows.ndjson", text.as_bytes())]);
        let (batches, lines) = all(&mut archive.rows("rows.ndjson")).await.unwrap();
        assert_eq!(lines, 5);
        let sizes: Vec<usize> = batches.iter().map(|b| b.rows.len()).collect();
        assert_eq!(sizes, vec![2, 2, 1]);
    }

    #[tokio::test]
    async fn a_damaged_line_costs_its_row_and_says_which() {
        let text = b"{\"id\":1}\n{\"id\":2,\"tit\n{\"id\":3}\n[1]\n{\"id\":4}";
        let (_spool, archive) = zip_of(&[("rows.ndjson", text.as_slice())]);
        let (batches, lines) = all(&mut archive.rows("rows.ndjson")).await.unwrap();
        assert_eq!(lines, 5, "a bad line is still a line");
        let rows: Vec<&Json> = batches.iter().flat_map(|b| &b.rows).collect();
        assert_eq!(rows.len(), 3, "the last line needs no newline");
        let bad: Vec<&String> = batches.iter().flat_map(|b| &b.bad).collect();
        assert_eq!(bad.len(), 2);
        assert!(bad[0].starts_with("line 2:"), "{bad:?}");
        assert!(bad[1].starts_with("line 4:"), "{bad:?}");
    }

    #[tokio::test]
    async fn a_checksum_that_does_not_match_is_reported_against_the_entry() {
        // Stored, so the bytes are in the file as they are: flip one.
        let spool2 = super::super::spool::SpoolFile::new("backup");
        let mut zip = zip::ZipWriter::new(spool2.create().unwrap());
        zip.start_file(
            "rows.ndjson",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(b"{\"id\":1}\n{\"id\":2}\n").unwrap();
        zip.finish().unwrap();
        let mut bytes = std::fs::read(spool2.path()).unwrap();
        let at = bytes.windows(8).position(|w| w == b"{\"id\":2}").unwrap();
        bytes[at + 6] = b'3';
        std::fs::write(spool2.path(), &bytes).unwrap();

        let archive = Archive::open_zip(spool2.path(), None).unwrap();
        let e = all(&mut archive.rows("rows.ndjson")).await.unwrap_err();
        assert!(e.to_string().contains("`rows.ndjson`"), "{e}");
        assert!(e.to_string().contains("damaged"), "{e}");
        assert!(archive.json("rows.ndjson").is_err());
    }

    #[tokio::test]
    async fn an_entry_is_copied_into_a_store_small_or_large() {
        let large: Vec<u8> = (0..(WHOLE_FILE_LIMIT * 3 + 17))
            .map(|i| (i % 251) as u8)
            .collect();
        let (_spool, archive) = zip_of(&[
            ("small.txt", b"small".as_slice()),
            ("large.bin", large.as_slice()),
        ]);
        let root = std::env::temp_dir().join(format!("sc-archive-copy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let store = sc_files::LocalFileStore::new("s", &root).unwrap();
        assert_eq!(
            archive
                .copy_into(
                    "small.txt",
                    &store,
                    &sc_files::StorePath::from_static("a/small.txt")
                )
                .await
                .unwrap(),
            5
        );
        assert_eq!(
            archive
                .copy_into(
                    "large.bin",
                    &store,
                    &sc_files::StorePath::from_static("b/large.bin")
                )
                .await
                .unwrap(),
            large.len() as u64
        );
        assert_eq!(std::fs::read(root.join("a/small.txt")).unwrap(), b"small");
        assert!(std::fs::read(root.join("b/large.bin")).unwrap() == large);
        // A second copy replaces the first rather than appending to it.
        archive
            .copy_into(
                "large.bin",
                &store,
                &sc_files::StorePath::from_static("b/large.bin"),
            )
            .await
            .unwrap();
        assert_eq!(
            std::fs::metadata(root.join("b/large.bin")).unwrap().len(),
            large.len() as u64
        );
        assert!(
            archive
                .copy_into("absent", &store, &sc_files::StorePath::from_static("c"))
                .await
                .is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn names_and_documents_are_found_by_path() {
        let (_spool, archive) = zip_of(&[
            ("manifest.json", b"{\"a\":1}".as_slice()),
            ("file-stores/s/files/b.txt", b"b".as_slice()),
            ("file-stores/s/files/a.txt", b"a".as_slice()),
            ("file-stores/s/store.json", b"{}".as_slice()),
        ]);
        assert!(archive.contains("manifest.json"));
        assert!(!archive.contains("nothing.json"));
        assert_eq!(archive.json("manifest.json").unwrap()["a"], 1);
        assert_eq!(
            archive.names_under("file-stores/s/files/"),
            vec!["file-stores/s/files/a.txt", "file-stores/s/files/b.txt"]
        );
        assert!(
            archive
                .json("nothing.json")
                .unwrap_err()
                .to_string()
                .contains("no `nothing.json`")
        );
    }
}
