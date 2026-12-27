//! What SolidCraft answered in earlier conversions, kept in a folder the caller names.
//!
//! Off unless [`FOLDER`] is set. An entry is found by the SolidCraft binary's contents, the
//! `SOLIDCRAFT_` settings it runs with, the question, and the exact bytes of the design it was
//! asked about. An entry that cannot be read in full is asked for again.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// The environment variable naming the folder.
pub(crate) const FOLDER: &str = "DUTCHMAN_ANSWERS";
/// Raised when an entry's key or contents change their meaning.
const FORMAT: u32 = 1;
/// The most bytes one entry may hold when it is read back.
const LARGEST: u64 = 256 << 20;
const ENTRY: &str = "answer.json";

static HITS: AtomicU64 = AtomicU64::new(0);
static ASKED: AtomicU64 = AtomicU64::new(0);
static UNKEPT: AtomicU64 = AtomicU64::new(0);
static WAITED: AtomicU64 = AtomicU64::new(0);

/// The kept answers of one SolidCraft binary.
#[derive(Clone, Debug)]
pub(crate) struct Answers {
    folder: PathBuf,
    engine: [u8; 32],
}

impl Answers {
    /// The folder the environment names, for the binary at `cli`. `None` when none is named or
    /// the binary cannot be read.
    pub(crate) fn from_environment(cli: &Path) -> Option<Self> {
        let folder = std::env::var_os(FOLDER).filter(|folder| !folder.is_empty())?;
        Self::new(PathBuf::from(folder), cli)
    }

    fn new(folder: PathBuf, cli: &Path) -> Option<Self> {
        let mut engine = Sha256::new().chain_update(contents(cli)?);
        let mut settings: Vec<_> = std::env::vars_os()
            .filter(|(name, _)| {
                let name = name.to_string_lossy();
                name.starts_with("SOLIDCRAFT_") && name != "SOLIDCRAFT_CLI"
            })
            .collect();
        settings.sort();
        for (name, value) in settings {
            engine.update(Sha256::digest(name.as_encoded_bytes()));
            engine.update(Sha256::digest(value.as_encoded_bytes()));
        }
        Some(Self {
            folder,
            engine: engine.finalize().into(),
        })
    }

    /// The kept answer to `question` about `design`, or what `ask` answers, kept when it is one.
    pub(crate) fn answer(
        &self,
        question: &str,
        design: &[u8],
        ask: impl FnOnce() -> Result<Value, String>,
    ) -> Result<Value, String> {
        let path = self.path(question, design);
        if let Some(known) = read(&path) {
            HITS.fetch_add(1, Ordering::Relaxed);
            return Ok(known);
        }
        let started = Instant::now();
        let found = ask();
        let waited = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        WAITED.fetch_add(waited, Ordering::Relaxed);
        ASKED.fetch_add(1, Ordering::Relaxed);
        match &found {
            // Without the entry the answer is asked for again: nothing else is lost.
            Ok(answer) if keeps(answer) => {
                let _ = write(&path, answer);
            }
            _ => {
                UNKEPT.fetch_add(1, Ordering::Relaxed);
            }
        }
        found
    }

    fn path(&self, question: &str, design: &[u8]) -> PathBuf {
        let key = Sha256::new()
            .chain_update(FORMAT.to_le_bytes())
            .chain_update(self.engine)
            .chain_update(Sha256::digest(question))
            .chain_update(design)
            .finalize();
        let key = crate::container::hex(&key);
        let (shelf, _) = key.split_at(2);
        self.folder.join(shelf).join(&key)
    }
}

/// Says on standard error what was answered from the folder since the last call.
pub(crate) fn tell(when: &str) {
    if std::env::var_os(FOLDER).is_none() {
        return;
    }
    let take = |count: &AtomicU64| count.swap(0, Ordering::Relaxed);
    eprintln!(
        "answers {when}: {} known, {} asked in {} s, {} of them not kept",
        take(&HITS),
        take(&ASKED),
        Duration::from_millis(take(&WAITED)).as_secs(),
        take(&UNKEPT)
    );
}

/// Whether an answer is a result through and through. A step SolidCraft refuses is one too,
/// where it gives a reason of the design's own: want of time or memory is none, and an answer
/// that does not say why may be that.
fn keeps(answer: &Value) -> bool {
    match answer {
        Value::Array(rows) => rows.iter().all(keeps),
        Value::Object(fields) => {
            let refusal = match fields.get("error") {
                None | Some(Value::Null) => None,
                Some(Value::String(why)) => Some(why.as_str()),
                Some(_) => return false,
            };
            let refused = refusal.is_some_and(|why| !why.is_empty() && !unsure(why));
            let whole = refused && fields.get("evaluation_failed").is_none_or(Value::is_null);
            (whole || !crate::evaluator::failed(answer)) && fields.values().all(keeps)
        }
        Value::String(text) => !unsure(text),
        _ => true,
    }
}

/// Whether `why` may be a matter of time, memory or the machine.
fn unsure(why: &str) -> bool {
    let text = why.to_ascii_lowercase();
    crate::evaluator::transport_stop(why)
        || [
            "deadline",
            "budget",
            "memory",
            "allocat",
            "cancel",
            "interrupt",
            "signal",
            "panick",
            "crash",
        ]
        .iter()
        .any(|word| text.contains(word))
}

/// The digest of the file at `path`, read once for each state of the file.
fn contents(path: &Path) -> Option<[u8; 32]> {
    type Known = Vec<(PathBuf, u64, SystemTime, [u8; 32])>;
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    let path = path.canonicalize().ok()?;
    let state = path.metadata().ok()?;
    let (length, changed) = (state.len(), state.modified().ok()?);
    let mut known = KNOWN.get_or_init(Mutex::default).lock().ok()?;
    if let Some((.., digest)) = known
        .iter()
        .find(|(file, len, at, _)| *file == path && *len == length && *at == changed)
    {
        return Some(*digest);
    }
    let mut file = std::fs::File::open(&path).ok()?;
    let mut hash = Sha256::new();
    let mut part = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut part).ok()?;
        if read == 0 {
            break;
        }
        hash.update(part.get(..read)?);
    }
    let digest = hash.finalize().into();
    known.push((path, length, changed, digest));
    Some(digest)
}

/// The entry at `path`; `None` when there is none or it is damaged.
fn read(path: &Path) -> Option<Value> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    let mut text = String::new();
    // Read to its end, which compares the checksum.
    let entry = archive.by_name(ENTRY).ok()?;
    let read = entry.take(LARGEST + 1).read_to_string(&mut text).ok()?;
    if u64::try_from(read).ok()? > LARGEST {
        return None;
    }
    serde_json::from_str(&text).ok()
}

/// Writes the entry under another name first, so that a reader sees all of it or nothing.
fn write(path: &Path, answer: &Value) -> Result<(), Box<dyn std::error::Error>> {
    let shelf = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(shelf)?;
    let mut archive = zip::ZipWriter::new(tempfile::NamedTempFile::new_in(shelf)?);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive.start_file(ENTRY, options)?;
    archive.write_all(serde_json::to_string(answer)?.as_bytes())?;
    archive.finish()?.persist(path)?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Bench {
        _dir: tempfile::TempDir,
        folder: PathBuf,
        cli: PathBuf,
    }

    fn bench() -> Bench {
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("engine");
        std::fs::write(&cli, "one").unwrap();
        Bench {
            folder: dir.path().join("answers"),
            _dir: dir,
            cli,
        }
    }

    impl Bench {
        fn answers(&self) -> Answers {
            Answers::new(self.folder.clone(), &self.cli).unwrap()
        }
    }

    fn unasked() -> Result<Value, String> {
        Err("asked again".to_owned())
    }

    #[test]
    fn another_run_is_given_the_kept_answer_in_full() {
        let bench = bench();
        let full = json!([{"volume": 0.1 + 0.2, "bodies": ["Körper 1"], "none": null}]);
        let first = bench
            .answers()
            .answer("run", b"design", || Ok(full.clone()));
        assert_eq!(first, Ok(full.clone()));
        let again = bench.answers().answer("run", b"design", unasked);
        assert_eq!(again, Ok(full));
    }

    #[test]
    fn another_question_design_or_engine_is_asked_for() {
        let bench = bench();
        let _ = bench.answers().answer("run", b"design", || Ok(json!(1)));
        assert!(bench
            .answers()
            .answer("measure", b"design", unasked)
            .is_err());
        assert!(bench.answers().answer("run", b"another", unasked).is_err());
        std::fs::write(&bench.cli, "another").unwrap();
        assert!(bench.answers().answer("run", b"design", unasked).is_err());
    }

    #[test]
    fn a_failure_without_a_reason_of_the_design_is_not_kept() {
        let bench = bench();
        for failure in [
            json!({"evaluation_failed": "exited"}),
            json!([{"ok": true}, {"ok": false}]),
            json!([{"error": ""}]),
            json!([{"error": {"kind": "refused"}}]),
            json!([{"ok": true, "timeline": [{"name": "Cut", "error": "the step timed out"}]}]),
            json!([{"error": "out of memory"}]),
            json!([{"error": "stopped at its deadline"}]),
            json!([{"error": "the kernel ended by signal 9"}]),
            json!([{"error": "no solid", "evaluation_failed": "exited"}]),
            json!([{"ok": true, "warnings": ["a check was left out: time limit"]}]),
        ] {
            let _ = bench.answers().answer("run", b"design", || Ok(failure));
            assert!(bench.answers().answer("run", b"design", unasked).is_err());
        }
        assert!(bench.answers().answer("run", b"design", unasked).is_err());
    }

    #[test]
    fn a_step_the_design_itself_fails_at_is_kept() {
        let bench = bench();
        let refused = json!([{"ok": true, "failing": ["Cut"],
            "timeline": [{"name": "Cut", "error": "the result is no closed solid"}]}]);
        let _ = bench
            .answers()
            .answer("run", b"design", || Ok(refused.clone()));
        let again = bench.answers().answer("run", b"design", unasked);
        assert_eq!(again, Ok(refused));
    }

    #[test]
    fn a_damaged_entry_is_asked_for_and_replaced() {
        let bench = bench();
        let answers = bench.answers();
        let long = json!("0123456789".repeat(50));
        let _ = answers.answer("run", b"design", || Ok(long.clone()));
        let path = answers.path("run", b"design");
        let whole = std::fs::read(&path).unwrap();
        let mut flipped = whole.clone();
        flipped[45] ^= 0x10;
        for damaged in [&whole[..whole.len() / 2], &flipped, &[]] {
            std::fs::write(&path, damaged).unwrap();
            assert!(answers.answer("run", b"design", unasked).is_err());
        }
        let _ = answers.answer("run", b"design", || Ok(long.clone()));
        assert_eq!(answers.answer("run", b"design", unasked), Ok(long));
    }
}
