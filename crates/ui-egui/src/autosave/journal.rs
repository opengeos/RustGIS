//! Append-only recovery files. The copy commits its journal position before the writer trims
//! the covered prefix. A crash between those writes leaves a valid base and a longer journal.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rustgis_engine::Session;
use rustgis_engine::analysis::control::Control;
use rustgis_engine::journal::{ENTRY_BYTES, Refusal, Replay};
use serde::{Deserialize, Serialize};

use super::Recovery;

const VERSION: u32 = 1;
const FILE_BYTES: u64 = 64 << 20;
pub(super) const QUEUE_BYTES: usize = 1 << 20;

/// A recovery copy covers exactly this prefix of the journal beside it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Anchor {
    pub(super) id: u64,
    pub(super) position: u64,
    pub(super) state: u64,
}

#[derive(Deserialize, Serialize)]
struct Header {
    version: u32,
    rustgis: String,
    id: u64,
    position: u64,
}

fn path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("commands-{id}.journal"))
}

pub(super) fn remove(dir: &Path, anchor: Anchor) {
    let _ = std::fs::remove_file(path(dir, anchor.id));
}

/// Each queued record owns its charge until the writer takes it off the queue.
pub(super) struct Queued {
    pub(super) bytes: Vec<u8>,
    budget: Arc<AtomicUsize>,
}

impl Queued {
    pub(super) fn new(bytes: Vec<u8>, budget: &Arc<AtomicUsize>) -> Option<Self> {
        let size = bytes.capacity().saturating_add(128);
        budget
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                let next = used.saturating_add(size);
                (next <= QUEUE_BYTES).then_some(next)
            })
            .ok()?;
        Some(Self { bytes, budget: budget.clone() })
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        self.budget.fetch_sub(self.bytes.capacity().saturating_add(128), Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Writer {
    id: u64,
    position: u64,
    file: Option<File>,
    bytes: u64,
    stopped: bool,
}

impl Writer {
    /// Starts an identity unused by either live or parked copies.
    pub(super) fn anchor(&mut self, dir: &Path, state: u64) -> Anchor {
        if self.id == 0 {
            let time = super::SystemTime::now().duration_since(super::UNIX_EPOCH).unwrap_or_default();
            let mut id = u64::try_from(time.as_nanos()).unwrap_or(u64::MAX).max(1);
            while path(dir, id).exists() {
                id = id.wrapping_add(1).max(1);
            }
            self.id = id;
        }
        Anchor { id: self.id, position: self.position, state }
    }

    pub(super) fn reset(&mut self, dir: &Path) {
        self.file = None;
        if self.id != 0 {
            let _ = std::fs::remove_file(path(dir, self.id));
        }
        *self = Self::default();
    }

    /// The copy is already durable. If trim fails, its position still covers the old prefix.
    pub(super) fn trim(&mut self, dir: &Path) -> Result<(), String> {
        self.file = None;
        self.stopped = true;
        let path = path(dir, self.id);
        // An empty prefix needs no journal file until the first edit.
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        self.bytes = 0;
        self.stopped = false;
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        self.stopped = true;
    }

    /// A failed write leaves its synced prefix in place and never appends past a possible torn line.
    pub(super) fn append(&mut self, dir: &Path, bytes: &[u8]) -> Result<(), String> {
        if self.id == 0 || self.stopped {
            return Ok(());
        }
        let result = self.append_inner(dir, bytes);
        self.stopped = result.is_err();
        result.map_err(|e| e.to_string())
    }

    fn append_inner(&mut self, dir: &Path, bytes: &[u8]) -> io::Result<()> {
        if self.file.is_none() {
            let header = Header { version: VERSION, rustgis: env!("CARGO_PKG_VERSION").into(), id: self.id, position: self.position };
            let mut line = serde_json::to_vec(&header)?;
            line.push(b'\n');
            let mut options = OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let mut file = options.open(path(dir, self.id))?;
            file.write_all(&line)?;
            self.bytes = line.len() as u64;
            self.file = Some(file);
            #[cfg(unix)]
            File::open(dir)?.sync_all()?;
        }
        let size = bytes.len() as u64 + 1;
        if size > FILE_BYTES.saturating_sub(self.bytes) {
            return Err(io::Error::other("the recovery journal reached 64 MiB"));
        }
        let file = self.file.as_mut().ok_or_else(|| io::Error::other("the journal file was not opened"))?;
        file.write_all(bytes)?;
        file.write_all(b"\n")?;
        self.position += 1;
        self.bytes += size;
        file.sync_all()?;
        Ok(())
    }
}

fn open_read_only(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32);
    }
    if !std::fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(io::Error::other("the recovery journal is not a regular file"));
    }
    let file = options.open(path)?;
    if file.metadata()?.is_file() { Ok(file) } else { Err(io::Error::other("the recovery journal is not a regular file")) }
}

pub(super) struct Replayed {
    pub(super) count: usize,
    pub(super) stopped: Option<Refusal>,
}

impl Replayed {
    fn stop(&mut self, reason: &str) {
        self.stopped = Some(Refusal { command: String::new(), reason: reason.into(), external: false });
    }
}

/// Reads at most one entry at a time. A line without its ending newline was never a complete
/// entry. Recognize the header before replaying anything, including when the base covers a prefix.
pub(super) fn replay(dir: &Path, about: &Recovery, session: &mut Session, control: &Arc<Control>) -> Result<Replayed, String> {
    let mut result = Replayed { count: 0, stopped: None };
    let Some(anchor) = about.journal else { return Ok(result) };
    let file = match open_read_only(&path(dir, anchor.id)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(result),
        Err(e) => return Err(format!("the recovery journal could not be opened: {e}")),
    };
    let size = file.metadata().map_or(FILE_BYTES + 1, |m| m.len());
    if size > FILE_BYTES {
        result.stop("the recovery journal exceeds 64 MiB");
        return Ok(result);
    }
    let mut reader = BufReader::new(file.take(FILE_BYTES));
    let mut line = Vec::new();
    let complete = |line: &[u8]| line.last() == Some(&b'\n');
    if reader.by_ref().take(1024).read_until(b'\n', &mut line).is_err() || !complete(&line) {
        if !line.is_empty() {
            result.stop("the recovery journal has an incomplete header");
        }
        return Ok(result);
    }
    let Ok(header) = serde_json::from_slice::<Header>(&line) else {
        result.stop("the recovery journal has an invalid header");
        return Ok(result);
    };
    if header.version != VERSION || rustgis_engine::plugins::manifest::version_cmp(&header.rustgis, env!("CARGO_PKG_VERSION")).is_gt() {
        return Err("this version of RustGIS cannot read the recovery journal".into());
    }
    if header.id != anchor.id || header.position > anchor.position {
        result.stop("the recovery journal version or base does not match");
        return Ok(result);
    }

    let mut position = header.position;
    let mut replay = Replay::new(anchor.state, session);
    let progress = rustgis_engine::analysis::control::install_progress(Some(control.clone()));
    use rustgis_engine::data::progress;
    progress::begin(usize::try_from(size).unwrap_or(usize::MAX));
    let mut consumed = line.len();
    loop {
        if progress::step(consumed).is_err() {
            result.stop("recovery was cancelled");
            break;
        }
        line.clear();
        match reader.by_ref().take((ENTRY_BYTES + 2) as u64).read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(n) if n > ENTRY_BYTES + 1 => {
                result.stop("a recovery journal record exceeds its size limit");
                break;
            }
            Ok(_) if !complete(&line) => break,
            Ok(n) => consumed = n,
            Err(_) => {
                result.stop("the recovery journal could not be read");
                break;
            }
        }
        position += 1;
        if position <= anchor.position {
            continue;
        }
        let ctl = control.clone();
        let step = progress::without_counting(|| {
            rustgis_engine::data::source::remote::with_still(Arc::new(move || !ctl.is_cancelled()), || replay.step(session, &line))
        });
        match step {
            Ok(()) => result.count += 1,
            Err(refusal) => {
                result.stopped = Some(refusal);
                break;
            }
        }
    }
    drop(progress);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgis_engine::{Project, journal::Recorded};
    use serde_json::{Value, json};
    use std::sync::Mutex;

    #[test]
    fn each_synced_edit_recovers_and_a_torn_tail_is_ignored() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut live = Session::new(Project::default());
        live.run("layer.template", &json!({"template":"points","name":"Sites"})).unwrap();
        let base = live.project.clone();
        let bytes = Arc::new(Mutex::new(None));
        let captured = bytes.clone();
        live.on_journal = Some(Box::new(move |_, event| {
            if let Recorded::Entry { bytes, checkpoint: false } = event {
                *captured.lock().unwrap() = Some(bytes);
            }
        }));
        let mut writer = Writer::default();
        let about = Recovery { journal: Some(writer.anchor(dir, live.state())), ..Recovery::default() };
        let recover = |count: usize, live: &Session| {
            let mut recovered = Session::new(base.clone());
            let result = replay(dir, &about, &mut recovered, &Control::new()).unwrap();
            assert_eq!(result.count, count);
            assert!(result.stopped.is_none());
            assert_eq!(recovered.project.clone().recovery_text().unwrap(), live.project.clone().recovery_text().unwrap());
            let points = |s: &Session| s.map().layer_by_name("Sites").unwrap().dataset.features.clone();
            assert_eq!(points(&recovered), points(live));
            recovered.run("edit.undo", &Value::Null).unwrap();
            assert_eq!(points(&recovered).len(), count - 1);
        };
        for i in 1..=3 {
            live.run("edit.addFeature", &json!({"layer":"Sites","geometry":{"type":"Point","coordinates":[i, i]}})).unwrap();
            writer.append(dir, &bytes.lock().unwrap().take().unwrap()).unwrap();
            recover(i, &live);
        }
        let file = writer.file.as_mut().unwrap();
        file.write_all(b"{\"command\":").unwrap();
        file.sync_all().unwrap();
        recover(3, &live);
    }

    #[test]
    fn journal_full_preserves_its_synced_position() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut writer = Writer::default();
        let anchor = writer.anchor(dir, 0);
        writer.append(dir, b"{}").unwrap();
        writer.bytes = FILE_BYTES;
        let error = writer.append(dir, b"{\"edit\":2}").unwrap_err();
        assert!(error.contains("64 MiB"));
        writer.append(dir, b"{\"edit\":3}").unwrap();
        assert_eq!(writer.anchor(dir, 0).position, 1);
        let text = std::fs::read_to_string(path(dir, anchor.id)).unwrap();
        assert_eq!(text.lines().count(), 2);
    }

    #[test]
    fn hostile_and_newer_journals_preserve_the_base() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut s = Session::new(Project::new("Base"));
        let mut writer = Writer::default();
        let anchor = writer.anchor(dir, s.state());
        let about = Recovery { journal: Some(anchor), ..Recovery::default() };
        writer.append(dir, b"{}").unwrap();
        let result = replay(dir, &about, &mut s, &Control::new()).unwrap();
        assert_eq!(result.count, 0);
        assert!(result.stopped.unwrap().reason.contains("unreadable"));
        drop(writer);
        let file = path(dir, anchor.id);
        let future = format!(
            "{}\n{{}}\n",
            serde_json::to_string(&Header { version: VERSION + 1, rustgis: env!("CARGO_PKG_VERSION").into(), id: anchor.id, position: 0 })
                .unwrap()
        );
        std::fs::write(&file, &future).unwrap();
        assert!(replay(dir, &about, &mut s, &Control::new()).is_err());
        assert_eq!(std::fs::read_to_string(file).unwrap(), future);
        assert_eq!(s.project.name, "Base");
    }
}
