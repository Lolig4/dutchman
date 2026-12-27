//! SolidCraft processes kept open between the questions of a conversion.
//!
//! While a history is built, SolidCraft is asked about one design after another, each the last
//! one with a few steps more. A run of the CLI computes every design from its first step. A
//! process kept open (`solidcraft-cli mcp`) holds the steps it has computed: the design is taken
//! back to where the new one differs and given the steps from there on, as the design file holds
//! them, and SolidCraft computes only those. The answers are the ones a run gives.
//!
//! Only questions about a history being built are asked this way. The finished file is opened and
//! checked by runs of their own. Whatever a kept process does not answer exactly as asked is
//! asked of a run instead: [`ask`] then returns `None`.
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use dutchman_core::activity::Process;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// `0` asks every question of a run of its own; `check` asks both and says where they differ;
/// `say` says what each answer cost.
const SWITCH: &str = "DUTCHMAN_SESSIONS";
/// The most processes kept open. Each holds the bodies of all steps of its design.
const MOST: usize = 4;
/// Failures in a row after which runs are asked for the rest of the conversion.
const PATIENCE: usize = 4;
/// The most checkpoints kept in a process; SolidCraft drops the oldest beyond sixteen.
const POINTS: usize = 15;
/// How long a process may take to say it is there.
const GREETING: Duration = Duration::from_secs(20);
/// The largest `document.json` taken.
const DOCUMENT_LIMIT: u64 = 256 << 20;
/// The steps SolidCraft reads only in a design that has the components they name: a session is
/// opened with them.
const OPENED: &str = "body_transfer";
/// The members of a design that `timeline.add` and the empty design together restate. A design
/// with another one is asked of a run.
const MEMBERS: [&str; 11] = [
    "assembly",
    "components",
    "occurrences",
    "features",
    "format",
    "name",
    "next_id",
    "params",
    "units",
    "visibility",
    "appearances",
];

/// A design takes the process that shares most steps with it, however few: two readings of an early
/// step are asked about in turn, and the process has the results of both.
static OPEN: Mutex<Vec<Session>> = Mutex::new(Vec::new());
/// What the processes now answering hold. Locked before [`OPEN`] where both are.
static BUSY: Mutex<Vec<Arc<Held>>> = Mutex::new(Vec::new());
/// A process is free again.
static FREED: Condvar = Condvar::new();
/// The digests of the imported files a run has read.
static READ: Mutex<Vec<(PathBuf, [u8; 32])>> = Mutex::new(Vec::new());
/// The most imports read at once, and the memory to allow each run.
const IMPORTS: usize = 6;
const IMPORT_BYTES: u64 = 512 << 20;
static FAILED: AtomicUsize = AtomicUsize::new(0);
static ANSWERED: AtomicU64 = AtomicU64::new(0);
static ADDED: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicU64 = AtomicU64::new(0);

/// A design as a session is given it.
struct Design {
    /// Everything but the steps, digested: designs that agree in it share a session.
    base: [u8; 32],
    /// That everything, for saying what kept a session from being used.
    rest: Value,
    /// For each file a step imports: its digest and the archive with that step alone.
    imports: Vec<([u8; 32], Vec<u8>)>,
    /// The archive with only the steps a session has to be opened with.
    start: Vec<u8>,
    format: Value,
    steps: Vec<Arc<Value>>,
    name: Value,
    hidden_sketches: Vec<u64>,
}

impl Design {
    /// `None` for anything a session could not be given in full.
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
        let mut document = None;
        let mut blobs = std::collections::BTreeMap::new();
        for at in 0..archive.len() {
            let entry = archive.by_index(at).ok()?;
            let name = entry.name().ok()?.into_owned();
            let mut content = Vec::new();
            let read = entry
                .take(DOCUMENT_LIMIT + 1)
                .read_to_end(&mut content)
                .ok()?;
            if u64::try_from(read).ok()? > DOCUMENT_LIMIT {
                return None;
            }
            match name.as_str() {
                "document.json" => document = Some(serde_json::from_slice(&content).ok()?),
                "container.json" => {}
                _ if name.starts_with("blobs/") => {
                    blobs.insert(name, content);
                }
                _ => return None,
            }
        }
        let Some(Value::Object(mut document)) = document else {
            return None;
        };
        if !document.keys().all(|key| MEMBERS.contains(&key.as_str())) {
            return None;
        }
        let Some(Value::Array(mut steps)) = document.insert("features".to_owned(), json!([]))
        else {
            return None;
        };
        let opened: Vec<Value> = steps.iter().filter(|step| is_opened(step)).cloned().collect();
        let mut imported = Vec::new();
        for step in &steps {
            if let Some(name) = step.get("step_blob").and_then(Value::as_str) {
                imported.push((Sha256::digest(blobs.get(name)?).into(), step.clone()));
            }
        }
        for step in &mut steps {
            let step = step.as_object_mut()?;
            // The converter's own notes, which SolidCraft does not read.
            step.retain(|key, _| !key.starts_with('_'));
            inline(step, &blobs)?;
        }
        let hidden_sketches = hidden(&mut document)?;
        // Given back by SolidCraft with each step's own id.
        let next = document.remove("next_id");
        // No question asks for the colors.
        document.remove("appearances");
        // Only repeated in an answer.
        let name = document.insert("name".to_owned(), json!("design"))?;
        let format = document.get("format")?.clone();
        let base = Sha256::new()
            .chain_update(serde_json::to_vec(&document).ok()?)
            .chain_update(serde_json::to_vec(&opened).ok()?)
            .finalize()
            .into();
        let mut container = Vec::new();
        archive
            .by_name("container.json")
            .ok()?
            .read_to_end(&mut container)
            .ok()?;
        let of = |steps: Vec<Value>| {
            let mut whole = document.clone();
            let named: Vec<&str> = steps
                .iter()
                .filter_map(|step| step.get("step_blob").and_then(Value::as_str))
                .collect();
            let parts: Vec<_> = blobs
                .iter()
                .filter(|(name, _)| named.contains(&name.as_str()))
                .map(|(name, content)| (name.as_str(), content.as_slice()))
                .collect();
            whole.insert("features".to_owned(), json!(steps));
            whole.extend(next.clone().map(|next| ("next_id".to_owned(), next)));
            packed(&whole, &container, &parts)
        };
        let start = of(opened)?;
        let mut imports: Vec<([u8; 32], Vec<u8>)> = Vec::new();
        for (digest, mut step) in imported {
            if imports.iter().any(|(known, _)| *known == digest) {
                continue;
            }
            step.as_object_mut()?
                .insert("suppressed".to_owned(), json!(false));
            imports.push((digest, of(vec![step])?));
        }
        Some(Self {
            base,
            rest: Value::Object(document),
            imports,
            start,
            format,
            steps: steps.into_iter().map(Arc::new).collect(),
            name,
            hidden_sketches,
        })
    }
}

/// The design archive of `document`, with `blobs`.
fn packed(
    document: &Map<String, Value>,
    container: &[u8],
    blobs: &[(&str, &[u8])],
) -> Option<Vec<u8>> {
    let text = serde_json::to_vec(document).ok()?;
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    let parts = [("document.json", text.as_slice()), ("container.json", container)];
    for (name, content) in parts.iter().chain(blobs) {
        archive.start_file(*name, options).ok()?;
        archive.write_all(content).ok()?;
    }
    Some(archive.finish().ok()?.into_inner())
}

/// The files `design` imports that are not among the `known` ones a run has read.
fn unread<'a>(
    cli: &'a Path,
    design: &'a Design,
    known: &'a [(PathBuf, [u8; 32])],
) -> impl Iterator<Item = &'a ([u8; 32], Vec<u8>)> {
    let read = move |digest| known.iter().any(|(by, known)| by == cli && known == digest);
    design.imports.iter().filter(move |(digest, _)| !read(digest))
}

/// Whether a run answers a question about `design` sooner: there is nothing in it but an import
/// that a run has to read first.
fn is_one_new_import(cli: &Path, design: &Design) -> bool {
    let known = READ.lock().map(|read| read.clone()).unwrap_or_default();
    design.steps.len() == 1 && unread(cli, design, &known).next().is_some()
}

/// Has a run read each file `design` imports that none has read yet. SolidCraft checks the bodies
/// of an import, and heals them: a run waits for that and stores what it made, a kept process
/// answers before the check has ended unless it finds the import stored.
fn read_imports(cli: &Path, design: &Design) -> Result<(), String> {
    let known = READ.lock().map(|read| read.clone()).unwrap_or_default();
    let new: Vec<_> = unread(cli, design, &known).collect();
    let workers = dutchman_core::parallel::workers(IMPORTS, new.len(), IMPORT_BYTES);
    let read = dutchman_core::parallel::prepare_ordered(&new, workers, |(digest, alone)| {
        let said = read_import(cli, alone);
        if let (Ok(()), Ok(mut read)) = (&said, READ.lock()) {
            read.push((cli.to_owned(), *digest));
        }
        Ok::<_, ()>(said)
    });
    read.into_iter()
        .try_for_each(|said| said.unwrap_or_else(|| Err("an import was not read".to_owned())))
}

/// Has a run read the only step of the design `alone`, an import.
fn read_import(cli: &Path, alone: &[u8]) -> Result<(), String> {
    let folder = crate::verify::scratch_folder(cli).map_err(|err| err.to_string())?;
    let file = folder.path().join("import.solidcraft");
    std::fs::write(&file, alone).map_err(|err| err.to_string())?;
    let mut process = crate::verify::spawn(cli, "check an import", |command| {
        command
            .arg("eval")
            .arg(&file)
            .args(["--allow-errors", "--quiet", "--json-out"])
            .arg(folder.path().join("import.json"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    })
    .map_err(|err| err.to_string())?;
    let ended = process.wait().map_err(|err| err.to_string())?;
    if ended.success() {
        Ok(())
    } else {
        Err(format!("the run of an import ended with {ended}"))
    }
}

/// Puts the file an import names into the step itself. `None` when it names another kind of part.
fn inline(
    step: &mut Map<String, Value>,
    blobs: &std::collections::BTreeMap<String, Vec<u8>>,
) -> Option<()> {
    if let Some(name) = step.remove("step_blob") {
        let text = String::from_utf8(blobs.get(name.as_str()?)?.clone()).ok()?;
        step.insert("step".to_owned(), Value::String(text));
    }
    let whole = step.contains_key("id")
        && step.contains_key("name")
        && !step.keys().any(|key| key.ends_with("_blob"))
        && step
            .get("meshes")
            .is_none_or(|meshes| meshes.as_array().is_some_and(Vec::is_empty));
    // Those a design file leaves out are none; `timeline.add` would look for them.
    for names in ["face_names", "edge_names", "edge_refs"] {
        step.entry(names).or_insert_with(|| json!([]));
    }
    whole.then_some(())
}

/// Takes the hidden sketches out of `document`: they change from design to design and only the
/// `visible` of an answer's sketches. Hidden occurrences stay, being there without any step.
/// `None` when something else is hidden.
fn hidden(document: &mut Map<String, Value>) -> Option<Vec<u64>> {
    let Some(visibility) = document.get_mut("visibility") else {
        return Some(Vec::new());
    };
    let fields = visibility.as_object_mut()?;
    let sketches = fields.remove("hidden_sketches");
    if !fields.keys().all(|key| key == "hidden_occurrences") {
        return None;
    }
    if fields.is_empty() {
        document.remove("visibility");
    }
    let Some(sketches) = sketches else {
        return Some(Vec::new());
    };
    sketches.as_array()?.iter().map(Value::as_u64).collect()
}

/// Why a session gave no answer.
enum Failure {
    /// SolidCraft refused the command, and why. The session goes on.
    Refused(String),
    /// The process is of no more use.
    Broken(String),
}

struct Session {
    cli: PathBuf,
    base: [u8; 32],
    rest: Value,
    process: Process,
    input: ChildStdin,
    lines: mpsc::Receiver<String>,
    asked: u64,
    steps: Vec<Arc<Value>>,
    /// Checkpoints, each with the steps the design had, the design as opened first.
    points: Vec<(usize, Value)>,
    used: Instant,
    /// How long the last design took to be given.
    took: Duration,
    /// How long all of them took.
    worked: Duration,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Session {
    fn start(cli: &Path, design: &Design) -> Result<Self, String> {
        let folder =
            crate::verify::scratch_folder(cli).map_err(|err| format!("no scratch folder: {err}"))?;
        let file = folder.path().join("empty.solidcraft");
        std::fs::write(&file, &design.start).map_err(|err| err.to_string())?;
        let mut process = crate::verify::spawn(cli, "replay the history being built", |command| {
            command
                .args(["mcp", "--headless", "--allow-path"])
                .arg(folder.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            // They change what an answer looks like.
            for (name, _) in std::env::vars_os() {
                if name.to_string_lossy().starts_with("SOLIDCRAFT_MCP_") {
                    command.env_remove(name);
                }
            }
        })
        .map_err(|err| err.to_string())?;
        let (Some(input), Some(output)) = (process.stdin.take(), process.stdout.take()) else {
            return Err("no pipes".to_owned());
        };
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let mut session = Self {
            cli: cli.to_owned(),
            base: design.base,
            rest: design.rest.clone(),
            process,
            input,
            lines,
            asked: 0,
            steps: Vec::new(),
            points: Vec::new(),
            used: Instant::now(),
            took: Duration::ZERO,
            worked: Duration::ZERO,
        };
        session.request(
            "initialize",
            &json!({"protocolVersion": "2025-03-26", "capabilities": {},
                "clientInfo": {"name": "dutchman", "version": env!("CARGO_PKG_VERSION")}}),
            Some(Instant::now() + GREETING),
        )?;
        session.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        let opened = |failure| match failure {
            Failure::Refused(why) | Failure::Broken(why) => why,
        };
        session
            .command("doc.open", &json!({"path": file}))
            .map_err(opened)?;
        if design.steps.iter().any(|step| is_opened(step)) {
            session
                .command("timeline.roll_to", &json!({"position": 0}))
                .map_err(opened)?;
        }
        session.point().map_err(opened)?;
        STARTED.fetch_add(1, Ordering::Relaxed);
        Ok(session)
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        let mut line = message.to_string();
        line.push('\n');
        self.input
            .write_all(line.as_bytes())
            .and_then(|()| self.input.flush())
            .map_err(|err| format!("cannot reach the process: {err}"))
    }

    fn request(
        &mut self,
        method: &str,
        params: &Value,
        until: Option<Instant>,
    ) -> Result<Value, String> {
        self.asked += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": self.asked, "method": method, "params": params}))?;
        loop {
            let line = match until {
                None => self.lines.recv().map_err(|err| err.to_string())?,
                Some(until) => self
                    .lines
                    .recv_timeout(until.saturating_duration_since(Instant::now()))
                    .map_err(|err| err.to_string())?,
            };
            let mut reply: Value = serde_json::from_str(&line).map_err(|err| err.to_string())?;
            if reply.get("id").and_then(Value::as_u64) != Some(self.asked) {
                continue;
            }
            return match reply.get_mut("result") {
                Some(result) => Ok(result.take()),
                None => Err(reply.to_string()),
            };
        }
    }

    /// The raw result of one engine command, as a run with `--results` gives it. The tool
    /// `call_command` would shorten it: long lists of a sketch's curves become their number.
    fn command(&mut self, id: &str, params: &Value) -> Result<Value, Failure> {
        let call = json!({"name": "execute", "arguments": {"command": id, "params": params}});
        let reply = self
            .request("tools/call", &call, None)
            .map_err(Failure::Broken)?;
        let text = reply
            .pointer("/content/0/text")
            .and_then(Value::as_str)
            .ok_or_else(|| Failure::Broken("a reply without text".to_owned()))?;
        if reply.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(Failure::Refused(text.to_owned()));
        }
        serde_json::from_str(text).map_err(|err| Failure::Broken(err.to_string()))
    }

    /// Keeps the design as it is now to go back to.
    fn point(&mut self) -> Result<(), Failure> {
        let steps = self.steps.len();
        if self.points.last().is_some_and(|(at, _)| *at == steps) {
            return Ok(());
        }
        let mut made = self.command("edit.checkpoint", &json!({"internal": true}))?;
        let made = made
            .get_mut("checkpoint")
            .map(Value::take)
            .ok_or_else(|| Failure::Broken("no checkpoint".to_owned()))?;
        self.points.push((steps, made));
        if self.points.len() > POINTS {
            let places: Vec<usize> = self.points.iter().map(|(at, _)| *at).collect();
            let (_, point) = self.points.remove(spare(&places));
            self.forget(&point)?;
        }
        Ok(())
    }

    fn forget(&mut self, point: &Value) -> Result<(), Failure> {
        self.command(
            "edit.restore_checkpoint",
            &json!({"checkpoint": point, "forget": true}),
        )
        .map(|_| ())
    }

    /// Goes back to the last design kept with at most `most` steps. The steps from there on are
    /// given again; SolidCraft has their results still.
    fn back(&mut self, most: usize) -> Result<(), Failure> {
        while let Some((_, later)) = self.points.pop_if(|(at, _)| *at > most) {
            self.forget(&later)?;
        }
        let (at, point) = self
            .points
            .last()
            .cloned()
            .ok_or_else(|| Failure::Broken("no checkpoint".to_owned()))?;
        self.command(
            "edit.restore_checkpoint",
            &json!({"checkpoint": point, "keep": true}),
        )?;
        self.steps.truncate(at);
        Ok(())
    }

    /// How many of its first steps the session's design shares with `design`.
    fn shared(&self, design: &Design) -> usize {
        in_common(&self.steps, &design.steps)
    }

    /// Whether `design` can be reached from the session's design.
    fn reaches(&self, design: &Design) -> bool {
        self.base == design.base
    }

    /// Makes the session's design `design`.
    fn take(&mut self, design: &Design) -> Result<(), Failure> {
        let kept = self.shared(design);
        if kept < self.steps.len() {
            self.back(kept)?;
        }
        for step in design.steps.iter().skip(self.steps.len()) {
            if is_opened(step) {
                let there = self.command("timeline.step_forward", &json!({}))?;
                let passed = self.steps.len() + 1;
                if there.get("marker").and_then(Value::as_u64) != u64::try_from(passed).ok() {
                    return Err(Failure::Broken("a step is not where it was opened".to_owned()));
                }
                self.steps.push(step.clone());
                self.point()?;
                ADDED.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let added = self.command(
                "timeline.add",
                &json!({"feature": step.as_ref(), "format": design.format}),
            )?;
            if added.get("feature") != step.get("id") || added.get("name") != step.get("name") {
                return Err(Failure::Broken("a step was taken as another one".to_owned()));
            }
            self.steps.push(step.clone());
            self.point()?;
            ADDED.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// The results of `commands` on `design`; where one is refused, those before it.
    fn answer(
        &mut self,
        design: &Design,
        commands: &[Value],
    ) -> Result<(Vec<Value>, bool), String> {
        let why = |failure| match failure {
            Failure::Refused(why) | Failure::Broken(why) => why,
        };
        let started = Instant::now();
        self.take(design).map_err(why)?;
        self.took = started.elapsed();
        self.worked += self.took;
        let mut results = Vec::with_capacity(commands.len());
        let mut refused = false;
        for (at, command) in commands.iter().enumerate() {
            let before = commands.iter().take(at);
            let edits = before.filter(|command| !only_reads(command)).count();
            let id = command
                .get("command")
                .and_then(Value::as_str)
                .ok_or("a step without a command")?;
            let none = json!({});
            match self.command(id, command.get("params").unwrap_or(&none)) {
                Ok(mut result) => {
                    match id {
                        "document.inspect" => as_opened(&mut result, design, edits),
                        "sketch.inspect" => as_stored(&mut result, design),
                        _ => {}
                    }
                    results.push(result);
                }
                Err(Failure::Refused(_)) => {
                    refused = true;
                    break;
                }
                Err(Failure::Broken(why)) => return Err(why),
            }
        }
        if !commands.iter().all(only_reads) {
            self.back(design.steps.len()).map_err(why)?;
        }
        self.used = Instant::now();
        Ok((results, refused))
    }
}

/// How many first steps two designs share.
fn in_common(ours: &[Arc<Value>], theirs: &[Arc<Value>]) -> usize {
    let pairs = ours.iter().zip(theirs);
    pairs.take_while(|(ours, theirs)| ours == theirs).count()
}

/// What a process that is answering holds: the design it had and the one it is asked about.
struct Held {
    cli: PathBuf,
    base: [u8; 32],
    designs: [Vec<Arc<Value>>; 2],
}

impl Held {
    /// Whether waiting for this process saves `design` more than half of its steps.
    fn is_worth_waiting(&self, cli: &Path, design: &Design, free: usize) -> bool {
        let shared = self.designs.iter().map(|held| in_common(held, &design.steps));
        let shared = shared.max().unwrap_or(0);
        self.cli == cli
            && self.base == design.base
            && shared > free
            && shared.saturating_mul(2) > design.steps.len()
    }
}

/// Keeps a process among the busy ones until it is dropped.
struct Turn(Arc<Held>);

impl Drop for Turn {
    fn drop(&mut self) {
        if let Ok(mut busy) = BUSY.lock() {
            busy.retain(|held| !Arc::ptr_eq(held, &self.0));
        }
        FREED.notify_all();
    }
}

/// The free process that shares most steps with `design`, if there is one, after waiting for a
/// busy one that shares more. A second process would compute those steps again, and each would
/// then hold only half of the results the next questions build on.
fn take_turn(cli: &Path, design: &Design) -> Option<(Option<Session>, Turn)> {
    let mut busy = BUSY.lock().ok()?;
    loop {
        let mut open = OPEN.lock().ok()?;
        let best = open
            .iter()
            .enumerate()
            .filter(|(_, session)| session.cli == cli && session.reaches(design))
            .map(|(at, session)| (session.shared(design), at))
            .max();
        let free = best.map_or(0, |(shared, _)| shared);
        if busy.iter().any(|held| held.is_worth_waiting(cli, design, free)) {
            drop(open);
            busy = FREED.wait(busy).ok()?;
            continue;
        }
        let session = best.map(|(_, at)| open.swap_remove(at));
        let had = session.as_ref().map(|session| session.steps.clone());
        let held = Arc::new(Held {
            cli: cli.to_owned(),
            base: design.base,
            designs: [had.unwrap_or_default(), design.steps.clone()],
        });
        busy.push(Arc::clone(&held));
        return Some((session, Turn(held)));
    }
}

/// Whether a session has to be opened with `step`.
fn is_opened(step: &Value) -> bool {
    step.get("type").and_then(Value::as_str) == Some(OPENED)
}

/// Which of the checkpoints at `places` is missed least: near the end they stay close to each
/// other, since the next design mostly differs there.
fn spare(places: &[usize]) -> usize {
    let end = places.last().copied().unwrap_or_default();
    places
        .windows(3)
        .enumerate()
        .filter_map(|(at, three)| match three {
            [before, place, after] => {
                let gap = (after - before) as f64 / (end - place + 1) as f64;
                Some((at + 1, gap))
            }
            _ => None,
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0, |(at, _)| at)
}

/// Whether `command` leaves the design as it was.
fn only_reads(command: &Value) -> bool {
    matches!(
        command.get("command").and_then(Value::as_str),
        Some(
            "document.inspect"
                | "inspect.measure"
                | "model.edges"
                | "model.faces"
                | "sketch.inspect"
        )
    )
}

/// States what a design just opened and given `edits` commands says of itself instead of what the
/// session's edits left.
fn as_opened(answer: &mut Value, design: &Design, edits: usize) {
    let Some(fields) = answer.as_object_mut() else {
        return;
    };
    for (name, value) in [
        ("dirty", json!(edits > 0)),
        ("undo", json!(edits)),
        ("redo", json!(0)),
        ("revision", json!(edits + 1)),
        ("name", design.name.clone()),
    ] {
        if let Some(field) = fields.get_mut(name) {
            *field = value;
        }
    }
    let sketches = fields.get_mut("sketches").and_then(Value::as_array_mut);
    for sketch in sketches.into_iter().flatten() {
        as_stored(sketch, design);
    }
}

/// States of a sketch in an answer whether the design as stored shows it.
fn as_stored(sketch: &mut Value, design: &Design) {
    let id = sketch.get("id").and_then(Value::as_u64);
    if let (Some(id), Some(shown)) = (id, sketch.get_mut("visible")) {
        if design.hidden_sketches.contains(&id) {
            *shown = json!(false);
        }
    }
}

/// The results of `commands` on `design`, from a kept process, and whether the last one was
/// refused. `None` where a run has to be asked.
fn from_session(cli: &Path, design: &[u8], commands: &[Value]) -> Option<(Vec<Value>, bool)> {
    if FAILED.load(Ordering::Relaxed) >= PATIENCE {
        return None;
    }
    let started = Instant::now();
    let Some(design) = Design::read(design) else {
        if switch().is_some() {
            eprintln!("sessions: a design they cannot be given is asked of a run");
        }
        return None;
    };
    if is_one_new_import(cli, &design) {
        return None;
    }
    // Ends when this answer is there and the process free again.
    let (taken, _turn) = take_turn(cli, &design)?;
    if taken.is_none() && switch().is_some() {
        if let Ok(open) = OPEN.lock() {
            for session in open.iter().filter(|session| session.steps.len() > 1) {
                let mut differences = Vec::new();
                differ("", &session.rest, &design.rest, &mut differences);
                let shared = session.shared(&design);
                let steps = session.steps.len();
                eprintln!(
                    "sessions: one with {shared} of {steps} steps not taken: {}",
                    excerpt(&differences.join("; "))
                );
            }
        }
    }
    let kept = taken.as_ref().map(|session| session.shared(&design));
    if switch().as_deref() == Some("say") {
        if let (Some(session), Some(at)) = (&taken, kept) {
            if let (Some(ours), Some(theirs)) = (session.steps.get(at), design.steps.get(at)) {
                let mut differences = Vec::new();
                differ("", ours, theirs, &mut differences);
                eprintln!(
                    "sessions: step {at} of {} differs: {}",
                    design.steps.len(),
                    excerpt(&differences.join("; "))
                );
            }
        }
    }
    let answered = read_imports(cli, &design)
        .and_then(|()| match taken {
            Some(session) => Ok(session),
            None => Session::start(cli, &design),
        })
    .and_then(|mut session| {
        let answer = session.answer(&design, commands)?;
        Ok((session, answer))
    });
    match answered {
        Ok((session, answer)) => {
            FAILED.store(0, Ordering::Relaxed);
            ANSWERED.fetch_add(1, Ordering::Relaxed);
            if switch().as_deref() == Some("say") {
                let first = commands.first().and_then(|command| command.get("command"));
                eprintln!(
                    "sessions: {} ms ({} for the steps), {kept:?} of {} steps kept, {} times {first:?}",
                    started.elapsed().as_millis(),
                    session.took.as_millis(),
                    design.steps.len(),
                    commands.len()
                );
            }
            if let Ok(mut open) = OPEN.lock() {
                open.push(session);
                while open.len() > MOST {
                    // The one last used stays; of the others, the one made again soonest goes.
                    let quickest = open
                        .iter()
                        .enumerate()
                        .take(open.len().saturating_sub(1))
                        .min_by_key(|(_, session)| (session.worked, session.used))
                        .map(|(at, _)| at)?;
                    drop(open.swap_remove(quickest));
                }
            }
            Some(answer)
        }
        Err(why) => {
            FAILED.fetch_add(1, Ordering::Relaxed);
            if switch().is_some() {
                eprintln!("sessions: asked of a run instead: {}", excerpt(&why));
            }
            None
        }
    }
}

fn switch() -> Option<String> {
    std::env::var(SWITCH).ok()
}

/// What a run of `commands` on `design` gives, from a kept process where one can answer, else
/// from `run`. Only for a history being built, whose questions have no deadline.
pub(crate) fn answer(
    cli: &Path,
    design: &[u8],
    commands: &[Value],
    to_refusal: bool,
    run: impl Fn() -> Result<Vec<Value>, String>,
) -> Result<Vec<Value>, String> {
    let switch = switch();
    if !crate::verify::constructing() || switch.as_deref() == Some("0") {
        return run();
    }
    match from_session(cli, design, commands) {
        Some((results, refused)) if to_refusal || !refused => {
            if switch.as_deref() == Some("check") {
                compare(&results, &run()?);
            }
            Ok(results)
        }
        _ => run(),
    }
}

/// Says on standard error where a session's answer is not the one a run gave.
fn compare(ours: &[Value], run: &[Value]) {
    let mut differences = Vec::new();
    differ("", &json!(ours), &json!(run), &mut differences);
    eprintln!(
        "sessions: {} differences {}",
        differences.len(),
        excerpt(&differences.join("; "))
    );
}

fn excerpt(text: &str) -> String {
    text.chars().take(600).collect()
}

fn differ(at: &str, ours: &Value, run: &Value, found: &mut Vec<String>) {
    match (ours, run) {
        (Value::Object(a), Value::Object(b)) => {
            let names: std::collections::BTreeSet<_> = a.keys().chain(b.keys()).collect();
            for name in names {
                // The time a step took, where the design was staged, and what counts the edits of the
                // question itself (a roll to where the design stands is none): nothing reads them.
                let unread = ["ms", "path", "dirty", "undo", "redo", "revision"];
                if !unread.contains(&name.as_str()) {
                    let field = |map: &Map<String, Value>| map.get(name).cloned();
                    let of = (field(a), field(b));
                    differ(
                        &format!("{at}/{name}"),
                        &json!(of.0),
                        &json!(of.1),
                        found,
                    );
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (row, (a, b)) in a.iter().zip(b).enumerate() {
                differ(&format!("{at}/{row}"), a, b, found);
            }
        }
        _ if ours == run => {}
        _ => found.push(format!(
            "{at}: {} | {}",
            excerpt(&ours.to_string()),
            excerpt(&run.to_string())
        )),
    }
}

/// Says on standard error what the kept processes did since the last call, where the answers
/// folder is on, and ends them.
pub(crate) fn finish() {
    let take = |count: &AtomicU64| count.swap(0, Ordering::Relaxed);
    let (answered, added, started) = (take(&ANSWERED), take(&ADDED), take(&STARTED));
    if std::env::var_os(crate::answers::FOLDER).is_some() || switch().is_some() {
        eprintln!("sessions: {answered} answers, {added} steps computed, {started} processes");
    }
    FAILED.store(0, Ordering::Relaxed);
    let ended = OPEN.lock().map(|mut open| std::mem::take(&mut *open));
    drop(ended);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn archive(document: &Value, blobs: &[(&str, &str)]) -> Vec<u8> {
        let mut file = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        let document = document.to_string();
        let parts = [("document.json", document.as_str()), ("container.json", "{}")];
        for (name, content) in parts.iter().chain(blobs) {
            file.start_file(*name, options).unwrap();
            file.write_all(content.as_bytes()).unwrap();
        }
        file.finish().unwrap().into_inner()
    }

    fn design(steps: &[u64]) -> Value {
        let steps: Vec<_> = steps
            .iter()
            .map(|id| json!({"id": id, "name": format!("S{id}")}))
            .collect();
        json!({"format": "solidcraft/1", "name": "d", "params": [], "features": steps})
    }

    /// Speaks the protocol and logs every command; `timeline.suppress` is refused.
    fn server(dir: &Path) -> PathBuf {
        // None another test left: beyond the most kept, one of this test would end.
        OPEN.lock().unwrap().clear();
        let path = dir.join("solidcraft-cli");
        let script = r#"#!/bin/sh
[ "$1" = eval ] && { echo read >> "$0.log"; exit 0; }
[ "$1" = mcp ] || exit 3
n=0
while read -r line; do
  case "$line" in *notifications/initialized*) continue;; esac
  n=$((n+1)); text='{}'; error=false
  case "$line" in
    *edit.checkpoint*) text="{\\\"checkpoint\\\":$n}";;
    *'"forget":true'*) ;;
    *edit.restore_checkpoint*) echo back >> "$0.log";;
    *timeline.add*)
      step=$(printf '%s' "$line" | sed 's/.*"name":"S\([0-9]*\)".*/\1/')
      echo "add $step" >> "$0.log"
      text="{\\\"feature\\\":$step,\\\"name\\\":\\\"S$step\\\"}";;
    *timeline.step_forward*) echo pass >> "$0.log"; text='{\"marker\":2}';;
    *timeline.suppress*) error=true;;
    *document.inspect*) text='{\"dirty\":true,\"undo\":7,\"name\":\"design\"}';;
  esac
  printf '{"id":%s,"result":{"isError":%s,"content":[{"text":"%s"}]}}\n' "$n" "$error" "$text"
done
"#;
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn ask(cli: &Path, steps: &[u64], commands: &[Value]) -> Option<(Vec<Value>, bool)> {
        from_session(cli, &archive(&design(steps), &[]), commands)
    }

    #[test]
    fn a_design_is_given_from_where_it_differs_from_the_last_one() {
        let _turn = crate::testing::scripts();
        let dir = tempfile::tempdir().unwrap();
        let cli = server(dir.path());
        let log = || {
            let file = dir.path().join("solidcraft-cli.log");
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let _ = std::fs::remove_file(file);
            text.lines().collect::<Vec<_>>().join(",")
        };
        let inspect = [json!({"command": "document.inspect"})];
        let (results, refused) = ask(&cli, &[1, 2, 3], &inspect).unwrap();
        assert!(!refused);
        assert_eq!(results, [json!({"dirty": false, "undo": 0, "name": "d"})]);
        assert_eq!(log(), "add 1,add 2,add 3");
        // The same design again computes nothing, a longer one only its new step.
        ask(&cli, &[1, 2, 3], &inspect).unwrap();
        ask(&cli, &[1, 2, 3, 4], &inspect).unwrap();
        assert_eq!(log(), "add 4");
        ask(&cli, &[1, 2, 5], &inspect).unwrap();
        assert_eq!(log(), "back,add 5");
        // A command that edits is undone; a refused one ends the answer.
        let edits = [
            json!({"command": "timeline.roll_to"}),
            inspect[0].clone(),
            json!({"command": "timeline.suppress"}),
            inspect[0].clone(),
        ];
        let (results, refused) = ask(&cli, &[1, 2, 5], &edits).unwrap();
        assert_eq!((results.len(), refused), (2, true));
        assert_eq!(results[1], json!({"dirty": true, "undo": 1, "name": "d"}));
        assert_eq!(log(), "back");
    }

    #[test]
    fn a_design_waits_for_the_busy_process_that_has_most_of_its_steps() {
        let _turn = crate::testing::scripts();
        let dir = tempfile::tempdir().unwrap();
        let cli = server(dir.path());
        let read = |steps: &[u64]| Design::read(&archive(&design(steps), &[])).unwrap();
        let (_, busy) = take_turn(&cli, &read(&[1, 2, 3])).unwrap();
        let answered = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                ask(&cli, &[1, 2, 3, 4], &[json!({"command": "document.inspect"})]).unwrap();
                answered.store(1, Ordering::SeqCst);
            });
            // Half of the steps or fewer are computed at once.
            assert!(take_turn(&cli, &read(&[1, 2, 5, 6])).is_some());
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(answered.load(Ordering::SeqCst), 0);
            drop(busy);
        });
        assert_eq!(answered.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_run_reads_an_imported_file_once_before_a_session_is_given_it() {
        let _turn = crate::testing::scripts();
        let dir = tempfile::tempdir().unwrap();
        let cli = server(dir.path());
        let mut import = design(&[1, 2]);
        import["name"] = json!("import");
        import["features"][0]["step_blob"] = json!("blobs/a");
        let blobs = [("blobs/a", "a file read by this test")];
        let inspect = [json!({"command": "document.inspect"})];
        // Alone, it is asked of a run.
        let mut alone = import.clone();
        alone["features"].as_array_mut().unwrap().truncate(1);
        assert!(from_session(&cli, &archive(&alone, &blobs), &inspect).is_none());
        from_session(&cli, &archive(&import, &blobs), &inspect).unwrap();
        import["features"][1]["suppressed"] = json!(true);
        from_session(&cli, &archive(&import, &blobs), &inspect).unwrap();
        let log = std::fs::read_to_string(dir.path().join("solidcraft-cli.log")).unwrap();
        assert_eq!(log, "read\nadd 1\nadd 2\nback\nadd 2\n");
    }

    #[test]
    fn a_step_naming_components_is_opened_with_the_design() {
        let _turn = crate::testing::scripts();
        let dir = tempfile::tempdir().unwrap();
        let cli = server(dir.path());
        let log = || std::fs::read_to_string(dir.path().join("solidcraft-cli.log")).unwrap();
        let mut moved = design(&[1, 2, 3, 4]);
        moved["features"][1]["type"] = json!(OPENED);
        moved["name"] = json!("moved");
        let inspect = [json!({"command": "document.inspect"})];
        from_session(&cli, &archive(&moved, &[]), &inspect).unwrap();
        assert_eq!(log(), "add 1\npass\nadd 3\nadd 4\n");
        // A design that differs before that step goes past it again.
        moved["features"][0]["suppressed"] = json!(true);
        from_session(&cli, &archive(&moved, &[]), &inspect).unwrap();
        let again = "back\nadd 1\npass\nadd 3\nadd 4\n";
        assert_eq!(log(), format!("add 1\npass\nadd 3\nadd 4\n{again}"));
        // One that names another component there is opened anew.
        moved["features"][1]["to"] = json!(9);
        from_session(&cli, &archive(&moved, &[]), &inspect).unwrap();
        assert!(log().ends_with(&format!("{again}add 1\npass\nadd 3\nadd 4\n")));
    }

    #[test]
    fn what_a_session_cannot_be_given_in_full_is_asked_of_a_run() {
        let read = |document: &Value, blobs: &[(&str, &str)]| Design::read(&archive(document, blobs));
        assert!(read(&design(&[1]), &[]).is_some());
        assert!(read(&design(&[1]), &[("drawings/1", "")]).is_none());
        let mut other = design(&[1]);
        other["occurrences"] = json!([]);
        assert!(read(&other, &[]).is_some());
        other["configurations"] = json!([]);
        assert!(read(&other, &[]).is_none());
        let mut hidden = design(&[1]);
        hidden["visibility"] = json!({"hidden_sketches": [1]});
        assert_eq!(read(&hidden, &[]).unwrap().hidden_sketches, [1]);
        hidden["visibility"] = json!({"hidden_occurrences": [1]});
        assert_eq!(read(&hidden, &[]).unwrap().rest["visibility"], hidden["visibility"]);
        let mut sketch = json!({"id": 1, "visible": true});
        let mut stored = design(&[1]);
        stored["visibility"] = json!({"hidden_sketches": [1]});
        as_stored(&mut sketch, &read(&stored, &[]).unwrap());
        assert_eq!(sketch["visible"], false);
        hidden["visibility"] = json!({"hidden_bodies": [1]});
        assert!(read(&hidden, &[]).is_none());
        let mut noted = design(&[1]);
        noted["features"][0]["_note"] = json!(true);
        assert_eq!(read(&noted, &[]).unwrap().steps, read(&design(&[1]), &[]).unwrap().steps);
        let mut import = design(&[1]);
        import["features"][0]["step_blob"] = json!("blobs/a");
        assert!(read(&import, &[]).is_none());
        let steps = read(&import, &[("blobs/a", "solid")]).unwrap().steps;
        assert_eq!(steps[0]["step"], "solid");
        import["features"][0]["mesh_blob"] = json!("blobs/a");
        assert!(read(&import, &[("blobs/a", "solid")]).is_none());
    }

    #[test]
    fn designs_share_a_session_only_where_all_but_the_steps_agree() {
        let base = |document: &Value| Design::read(&archive(document, &[])).unwrap().base;
        let mut other = design(&[1]);
        assert_eq!(base(&other), base(&design(&[1, 2])));
        other["params"] = json!([{"name": "a", "expression": "1"}]);
        assert_ne!(base(&other), base(&design(&[1])));
    }

    #[test]
    fn checkpoints_stay_at_the_start_and_close_together_near_the_end() {
        let mut places: Vec<usize> = Vec::new();
        for at in 0..200 {
            places.push(at);
            if places.len() > POINTS {
                places.remove(spare(&places));
            }
        }
        assert_eq!((places.len(), places[0]), (POINTS, 0));
        assert!(places.ends_with(&[197, 198, 199]), "{places:?}");
    }
}
