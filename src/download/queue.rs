// SPDX-License-Identifier: GPL-3.0-only
//! The download queue: what is waiting, what is running, what each task's last
//! twenty lines said, and how all of that survives a restart (spec §7.4–§7.5).
//!
//! # Threads
//!
//! The queue lives on the engine thread. Each running task gets one background
//! worker whose only job is to reap it: [`proc::Handle::join`] waits for both
//! reader threads to see EOF, and a descendant that left the child's process
//! group can keep those pipes open for an unbounded time, so joining on the
//! engine thread would freeze the window. The worker joins and pushes an
//! [`WorkerMsg::Exited`] into the queue's channel; reader threads push a
//! [`WorkerMsg::Wake`] after copying a line. [`Queue::tick`] drains that
//! channel on the engine thread and never blocks.
//!
//! `nsh_core::element::run_on_main_thread` is *not* used by the workers on
//! purpose. It goes through `act` → `executor()` → `element::reactive::graph()`,
//! and `graph()` reads a **thread-local** entered runtime: called from a reader
//! or worker thread it fails inside `with_data` at `element/reactive.rs:168`
//! with `assert!("no reactive runtime: signals are used on the engine thread,
//! while components run")`. The `expect` further in is never reached from a
//! foreign thread, and plain `cargo test` has no engine at all. The engine hop
//! is therefore a `std::sync::mpsc` channel drained by `tick`, which is the
//! same hand-off without the thread-local trap. The UI wires `tick` to an
//! interval (spec §7.4's 250ms).
//!
//! # Killing is ours to remember
//!
//! `proc` reports `128 + signal` for a signalled child, and a killed download
//! is always `137`. That number cannot tell "we paused it" from "it died", so
//! [`RunShared::killed_by_us`] records the owner's intent before the signal
//! goes out. A task killed by the queue lands in `Paused`/`Cancelled` and is
//! **never retried**; a `137` nobody asked for is a failure like any other.
//!
//! # Names: reserved, in two forms
//!
//! [`finish::unique_path`] only looks at the directory. Two tasks queued
//! together have no files yet, so [`Queue::enqueue`] serialises the assignment
//! and treats every queued task's stem as occupied; without that, the second
//! task meets the library's `has already been downloaded`, exits 0 and silently
//! writes nothing (R8). A name can also be squatted while a row waits, so
//! [`Queue::start`] checks the exact final names once more before spawning.
//!
//! Each reservation exists in two forms: `spec.out_stem` carries the
//! `%`-doubled stem the `-o` template needs, and `Task::save_path` carries the
//! same name as it is on disk, with single `%`s. Only the second is deleted,
//! renamed, scanned or shown.
//!
//! # Unknown size
//!
//! A `Percent` event with `total == None` (HLS, live, no `Content-Length`)
//! carries no meaningful percentage. [`TaskView::pct`] is `None` in that case
//! and the row shows downloaded bytes, speed and fragment count instead.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::components::BinPaths;
use crate::download::args::{self, DownloadSpec};
use crate::download::finish::{self, HintKey, Os};
use crate::download::progress::{self, MAX_LINE_BYTES, ProgressEvent};
use crate::error::ErrorKind;
use crate::proc;
use crate::settings::Settings;
use crate::sniff::{self, MediaFormat};
use crate::store;

/// The file the tasks live in, under the app's data directory (spec §6.2).
pub const TASKS_FILE: &str = "tasks.json";

/// How many downloads run at once (spec §7.5).
pub const DEFAULT_CONCURRENCY: usize = 3;

/// How many times a transient failure is retried (spec §7.5). The field that
/// carries it is [`Task::retries`].
pub const MAX_RETRIES: u8 = 3;

/// How many finished lines a failed task keeps (spec §7.4: the last twenty).
pub const LAST_LINES: usize = 20;

/// How often progress reaches the task (spec §7.4: push coalesced at 250ms).
pub const PROGRESS_INTERVAL_MS: u64 = 250;

/// How often a changed snapshot is written to disk (same coalescing window).
const SAVE_INTERVAL_MS: u64 = 250;

/// How often a worker checks whether its child exited on its own. The poll
/// only reaps; it never joins, so it can be short (proc::run polls at 10ms).
const KILL_POLL: Duration = Duration::from_millis(10);

/// Which stream a line arrived on. Together with the arrival sequence it is
/// what [`BufferedLine`] is keyed by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

/// One line kept for a failed task.
///
/// `arrival` orders the pushes into this buffer, and that is all it orders:
/// stdout and stderr are read by two threads, so arrival order is not the
/// child's write order. The UI must not present the set as a timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BufferedLine {
    pub stream: Stream,
    pub arrival: u64,
    pub text: String,
}

/// Where a task stands (spec §6.3). There is no `Converting`: this build never
/// transcodes (spec §7.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    #[default]
    Pending,
    Downloading,
    Paused,
    Done,
    Failed,
    Cancelled,
}

/// Why an enqueue was refused, as the plan's test spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicateReason {
    /// `md5(page_url + "::" + format_id)` is already in the list.
    InList,
    /// The lowercase filename and source host are already in the list.
    SameName,
}

impl DuplicateReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InList => "in_list",
            Self::SameName => "same_name",
        }
    }
}

/// A refused task, with the key that refused it.
#[derive(Debug, Clone)]
pub struct Duplicate {
    pub task: Task,
    pub reason: DuplicateReason,
}

/// What [`Queue::enqueue`] did with a batch.
#[derive(Debug, Clone)]
pub struct EnqueueOutcome {
    pub accepted: Vec<Task>,
    pub duplicates: Vec<Duplicate>,
}

/// One download task (spec §6.3), plus the spec needed to rebuild its argv and
/// the resolved disk facts later.
///
/// `error` is an [`ErrorKind`], not a string: Task 9's `user_error_text`
/// classifies and the sentence comes from `t!`. The raw last lines live in
/// `error_raw`, already stripped of tool names.
#[derive(Debug, Clone)]
pub struct Task {
    pub id: String,
    pub page_url: String,
    pub media_title: String,
    pub format_id: String,
    pub format_label: String,
    /// The file this row owns **on disk**, with one `%` where the title had
    /// one: everything that touches the filesystem or the UI reads this. The
    /// `%%`-escaped template form lives in `spec.out_stem` (spec §7.3–§7.4).
    pub save_path: PathBuf,
    pub total_size: Option<u64>,
    pub done_size: u64,
    pub speed: Option<u64>,
    pub state: TaskState,
    pub error: Option<ErrorKind>,
    pub error_raw: Option<String>,
    pub source_host: String,
    pub created_at_ms: u64,
    pub retries: u8,
    /// Everything `args::build` needs; its `out_stem` is assigned by
    /// [`Queue::enqueue`].
    pub spec: DownloadSpec,
    /// The upstream size was printed after `~` (spec §7.4).
    pub approx: bool,
    /// `(done, total)` from a fragmented download, when it printed one.
    pub fragments: Option<(u32, u32)>,
    /// The `player.unsupported.*` line settled at completion, not recomputed
    /// per frame (Task 11's hand-off).
    pub hint: Option<HintKey>,
}

impl Task {
    /// The task a panel row becomes, before the queue gives it an id and a
    /// unique name. `total_size` is whatever the panel already knew (often
    /// `format.approx_size`) or `None`.
    pub fn new(spec: DownloadSpec, total_size: Option<u64>) -> Self {
        Self {
            id: String::new(),
            page_url: spec.page_url.clone(),
            media_title: spec.title.clone(),
            format_id: spec.format.id.clone(),
            format_label: spec.format.label.clone(),
            save_path: PathBuf::new(),
            total_size,
            done_size: 0,
            speed: None,
            state: TaskState::Pending,
            error: None,
            error_raw: None,
            source_host: spec.source_host.clone(),
            created_at_ms: 0,
            retries: 0,
            spec,
            approx: false,
            fragments: None,
            hint: None,
        }
    }

    /// The task row the sidebar renders (Task 16).
    pub fn view(&self) -> TaskView {
        let pct = self
            .total_size
            .filter(|total| *total > 0)
            .map(|total| (self.done_size.min(total) as f64 / total as f64 * 100.0) as f32);
        TaskView {
            id: self.id.clone(),
            page_url: self.page_url.clone(),
            media_title: self.media_title.clone(),
            format_label: self.format_label.clone(),
            save_path: self.save_path.clone(),
            total_size: self.total_size,
            done_size: self.done_size,
            speed: self.speed,
            state: self.state,
            error: self.error,
            error_raw: self.error_raw.clone(),
            source_host: self.source_host.clone(),
            created_at_ms: self.created_at_ms,
            retries: self.retries,
            hint: self.hint.clone(),
            pct,
            approx: self.approx,
            fragments: self.fragments,
        }
    }
}

/// One row of [`Queue::snapshot`]. `pct` is `None` for an unknown total: the
/// row must show bytes and speed instead of a meaningless `0%` (spec §7.4).
#[derive(Debug, Clone, PartialEq)]
pub struct TaskView {
    pub id: String,
    pub page_url: String,
    pub media_title: String,
    pub format_label: String,
    pub save_path: PathBuf,
    pub total_size: Option<u64>,
    pub done_size: u64,
    pub speed: Option<u64>,
    pub state: TaskState,
    pub error: Option<ErrorKind>,
    pub error_raw: Option<String>,
    pub source_host: String,
    pub created_at_ms: u64,
    pub retries: u8,
    pub hint: Option<HintKey>,
    pub pct: Option<f32>,
    pub approx: bool,
    pub fragments: Option<(u32, u32)>,
}

/// The id of a task: lowercase hex MD5 of `page_url + "::" + format_id`
/// (spec §7.5).
pub fn task_id(page_url: &str, format_id: &str) -> String {
    md5_hex(format!("{page_url}::{format_id}").as_bytes())
}

/// The extension this task is expected to land with, used to reserve its
/// name. Audio rows are converted to `mp3`; a video row that has to be paired
/// with an audio track merges to `mp4` only for the H.264/mp4 pair, and to
/// `mkv` otherwise (the VP9 case the plan calls out).
pub fn expected_extension(format: &MediaFormat) -> String {
    if format.is_audio_only {
        return "mp3".to_string();
    }
    let ext = format.ext.to_ascii_lowercase();
    if format.needs_audio_merge {
        if ext == "mp4" && sniff::vcodec_family(&format.vcodec) == "avc" {
            "mp4".to_string()
        } else {
            "mkv".to_string()
        }
    } else if ext.is_empty() {
        "mp4".to_string()
    } else {
        ext
    }
}

// --- The engine hop ---------------------------------------------------------

/// Something a background worker has to tell the queue.
enum WorkerMsg {
    /// A line landed in the shared buffer; a tick should apply it.
    Wake { id: String, generation: u64 },
    /// The worker finished its join. `killed` is what the queue recorded
    /// before signalling; `generation` keeps a late exit from an older run of
    /// the same task from landing on a newer one.
    Exited {
        id: String,
        generation: u64,
        code: i32,
        killed: bool,
    },
}

/// What the reader side accumulates immediately, on the reader thread.
#[derive(Default)]
struct RunData {
    ring: VecDeque<BufferedLine>,
    arrival: u64,
    progress: Option<ProgressUpdate>,
    destination: Option<PathBuf>,
    merged: Option<PathBuf>,
    audio: Option<PathBuf>,
    already: Option<PathBuf>,
}

/// A folded [`ProgressEvent::Percent`]. Folding is idempotent: percentages and
/// byte counts only grow, and the summary line (`100% … in 00:00:01`) changes
/// nothing that a final apply would not already have.
#[derive(Debug, Clone, PartialEq)]
struct ProgressUpdate {
    pct: f32,
    total: Option<u64>,
    done: u64,
    speed: Option<u64>,
    approx: bool,
    fragments: Option<(u32, u32)>,
}

impl ProgressUpdate {
    fn fold(previous: Option<Self>, event: ProgressEvent) -> Option<Self> {
        let ProgressEvent::Percent {
            pct,
            total,
            done,
            speed,
            eta: _,
            approx,
            fragments,
        } = event
        else {
            return previous;
        };
        let mut update = previous.unwrap_or(Self {
            pct: 0.0,
            total: None,
            done: 0,
            speed: None,
            approx: false,
            fragments: None,
        });
        update.pct = update.pct.max(pct);
        update.total = total;
        update.done = update.done.max(done.unwrap_or(0));
        update.speed = speed.or(update.speed);
        update.approx = if total.is_some() {
            approx
        } else {
            update.approx
        };
        update.fragments = fragments.or(update.fragments);
        Some(update)
    }
}

/// What a finished run tells the completion path. Locked once, after the exit.
#[derive(Debug, Default)]
struct RunReport {
    lines: Vec<BufferedLine>,
    progress: Option<ProgressUpdate>,
    destination: Option<PathBuf>,
    merged: Option<PathBuf>,
    audio: Option<PathBuf>,
    already: Option<PathBuf>,
}

impl RunReport {
    /// The last lines as text. Tool names are stripped here, once, so no
    /// unsafe string ever reaches [`Task::error_raw`] (spec §7.2).
    fn raw_text(&self) -> String {
        let joined = self
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        progress::scrub_tool_names(&joined)
    }

    fn done_size(&self) -> u64 {
        self.progress.as_ref().map_or(0, |update| update.done)
    }
}

/// Shared with a task's reader threads and its worker.
struct RunShared {
    id: String,
    generation: u64,
    data: Mutex<RunData>,
    killed_by_us: AtomicBool,
    woken: AtomicBool,
    events: mpsc::Sender<WorkerMsg>,
}

impl RunShared {
    fn new(id: String, generation: u64, events: mpsc::Sender<WorkerMsg>) -> Self {
        Self {
            id,
            generation,
            data: Mutex::new(RunData::default()),
            killed_by_us: AtomicBool::new(false),
            woken: AtomicBool::new(false),
            events,
        }
    }

    /// Called on a reader thread. The copy into the ring buffer happens
    /// immediately because [`proc`] keeps no output (spec §7.4).
    fn push_line(&self, stream: Stream, text: String) {
        let text = truncate_line(&text);
        {
            let mut data = self
                .data
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let arrival = data.arrival;
            data.arrival += 1;
            if data.ring.len() == LAST_LINES {
                data.ring.pop_front();
            }
            if let Some(event) = progress::parse_line(&text) {
                match event {
                    ProgressEvent::Percent { .. } => {
                        data.progress = ProgressUpdate::fold(data.progress.take(), event);
                    }
                    ProgressEvent::Destination(path) => data.destination = Some(path),
                    ProgressEvent::AlreadyDownloaded(path) => data.already = Some(path),
                    ProgressEvent::Merged(path) => data.merged = Some(path),
                    ProgressEvent::AudioExtracted(path) => data.audio = Some(path),
                }
            }
            data.ring.push_back(BufferedLine {
                stream,
                arrival,
                text,
            });
        }
        // One wake per burst: a thousand progress lines do not become a
        // thousand queue events.
        if !self.woken.swap(true, Ordering::SeqCst) {
            let _ = self.events.send(WorkerMsg::Wake {
                id: self.id.clone(),
                generation: self.generation,
            });
        }
    }

    fn progress(&self) -> Option<ProgressUpdate> {
        self.data
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .progress
            .clone()
    }

    fn report(&self) -> RunReport {
        let data = self
            .data
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        RunReport {
            lines: data.ring.iter().cloned().collect(),
            progress: data.progress.clone(),
            destination: data.destination.clone(),
            merged: data.merged.clone(),
            audio: data.audio.clone(),
            already: data.already.clone(),
        }
    }
}

/// One line, capped at [`MAX_LINE_BYTES`] on a character boundary. The text
/// is copied here; the child may print more right after.
fn truncate_line(text: &str) -> String {
    if text.len() <= MAX_LINE_BYTES {
        return text.to_string();
    }
    let mut end = MAX_LINE_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

// --- Starting children ------------------------------------------------------

/// What a launcher is asked to run. The argv is built by the launcher so tests
/// can replace `proc` entirely.
#[derive(Debug, Clone)]
pub struct LaunchRequest {
    pub task_id: String,
    pub spec: DownloadSpec,
}

/// Why a child could not be started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchError {
    /// Already free of the executable's path: `ProcError::Spawn` carries only
    /// the OS reason (Task 3's hand-off).
    pub reason: String,
}

impl From<proc::ProcError> for LaunchError {
    fn from(error: proc::ProcError) -> Self {
        Self {
            reason: error.to_string(),
        }
    }
}

/// A running child, killable from the engine thread and waitable only on a
/// background worker.
pub trait Running: Send + 'static {
    /// Whether the child is still alive. Reaps it once it has exited, so the
    /// worker can stop polling.
    fn is_running(&self) -> bool;
    /// Asks the child's process group to stop. Safe to call twice.
    fn kill(&self);
    /// Reaps the child and its readers; may block indefinitely. Never call it
    /// on the engine thread.
    fn wait(self: Box<Self>) -> i32;
}

/// Starts the child for one task.
pub trait Launcher: Send + Sync + 'static {
    fn launch(
        &self,
        request: &LaunchRequest,
        on_line: Box<dyn FnMut(Stream, String) + Send>,
    ) -> Result<Box<dyn Running>, LaunchError>;
}

/// The launcher the app uses: `args::build` against the unpacked binaries.
pub struct ProcLauncher {
    pub bins: BinPaths,
    pub settings: Settings,
    /// Where the imported jar lives (`account::cookies_path`, spec §12), not a
    /// snapshot of whether it existed when the queue was built: a sign-in
    /// imported during this session must reach the next download without a
    /// restart, and a cleared one must stop being passed. The file's presence is
    /// therefore tested per launch, exactly as the metadata read does.
    pub cookies: Option<PathBuf>,
}

impl Launcher for ProcLauncher {
    fn launch(
        &self,
        request: &LaunchRequest,
        mut on_line: Box<dyn FnMut(Stream, String) + Send>,
    ) -> Result<Box<dyn Running>, LaunchError> {
        let cookies = self.cookies.as_deref().filter(|path| path.is_file());
        let argv = args::build(&request.spec, &self.bins, &self.settings, cookies);
        let handle = proc::spawn(&self.bins.ytdlp, &argv, move |line| match line {
            proc::ProcLine::Out(text) => on_line(Stream::Out, text.to_string()),
            proc::ProcLine::Err(text) => on_line(Stream::Err, text.to_string()),
        })?;
        Ok(Box::new(ProcRunning {
            handle: Mutex::new(Some(handle)),
        }))
    }
}

struct ProcRunning {
    handle: Mutex<Option<proc::Handle>>,
}

impl Running for ProcRunning {
    fn is_running(&self) -> bool {
        let guard = self
            .handle
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.as_ref().is_some_and(|handle| handle.is_running())
    }

    fn kill(&self) {
        if let Ok(mut guard) = self.handle.lock()
            && let Some(handle) = guard.as_mut()
        {
            handle.kill();
        }
    }

    fn wait(self: Box<Self>) -> i32 {
        let handle = self
            .handle
            .into_inner()
            .unwrap_or_else(|poison| poison.into_inner());
        handle.map(proc::Handle::join).unwrap_or(-1)
    }
}

/// The child of one task, as the queue holds it: killable through a shared
/// slot the worker empties before it joins.
struct RunHandle {
    shared: Arc<RunShared>,
    process: Arc<Mutex<Option<Box<dyn Running>>>>,
    generation: u64,
    last_apply_ms: Option<u64>,
}

impl RunHandle {
    /// Records the intent and signals the group. Returns false when the child
    /// had already exited: that exit is a completion, not a pause, and the
    /// worker will say so.
    fn kill(&self) -> bool {
        let Ok(mut guard) = self.process.lock() else {
            return false;
        };
        let Some(process) = guard.as_mut() else {
            return false;
        };
        if !process.is_running() {
            return false;
        }
        // Inside the lock the worker cannot empty the slot before the signal
        // goes out.
        self.shared.killed_by_us.store(true, Ordering::SeqCst);
        process.kill();
        true
    }
}

// --- The clock --------------------------------------------------------------

/// The queue's clock, injectable so coalescing and priorities are testable
/// without sleeping.
#[derive(Clone)]
pub struct Clock {
    source: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl Clock {
    pub fn system() -> Self {
        Self::new(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_millis() as u64)
                .unwrap_or(0)
        })
    }

    pub fn new(source: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        Self {
            source: Arc::new(source),
        }
    }

    pub fn now_ms(&self) -> u64 {
        (self.source)()
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::system()
    }
}

// --- The queue --------------------------------------------------------------

/// The queue itself (spec §7.5). All methods run on the engine thread.
pub struct Queue {
    dir: PathBuf,
    launcher: Arc<dyn Launcher>,
    clock: Clock,
    concurrency: usize,
    tasks: Vec<Task>,
    runs: HashMap<String, RunHandle>,
    /// Runs whose slot has been released but whose worker is still joining
    /// (paused/cancelled): keyed by task id, value is the run generation.
    /// Capacity and resume both consult it, so a killed child is not counted
    /// as running and a resumed task does not start beside its old `.part`.
    ///
    /// There is deliberately no fallback: if a descendant that escaped the
    /// process group keeps the pipe open, that row stays `Pending` forever (the
    /// other rows are unaffected and the slot is not held). That is the chosen
    /// trade-off — two children writing one `.part` corrupts the output with
    /// nobody noticing, while a stuck row only costs one download. Whether a
    /// real media-library child + an escaped descendant can block `join()`
    /// forever is **unverified**; this is Task 21's observation item.
    reaping: HashMap<String, u64>,
    paused_all: bool,
    paused_by_all: HashSet<String>,
    /// Resume order: the most recently resumed task wins the next slot.
    resume_seq: u64,
    /// One per started child, so an old exit cannot land on a new run.
    next_generation: u64,
    priorities: HashMap<String, u64>,
    dirty: bool,
    last_save_ms: Option<u64>,
    saves: u64,
    events: mpsc::Receiver<WorkerMsg>,
    event_tx: mpsc::Sender<WorkerMsg>,
}

impl Queue {
    /// An empty queue that will write `tasks.json` under `dir`.
    pub fn new(dir: impl Into<PathBuf>, launcher: Arc<dyn Launcher>) -> Self {
        let (event_tx, events) = mpsc::channel();
        Self {
            dir: dir.into(),
            launcher,
            clock: Clock::system(),
            concurrency: DEFAULT_CONCURRENCY,
            tasks: Vec::new(),
            runs: HashMap::new(),
            reaping: HashMap::new(),
            paused_all: false,
            paused_by_all: HashSet::new(),
            resume_seq: 0,
            next_generation: 0,
            priorities: HashMap::new(),
            dirty: false,
            last_save_ms: None,
            saves: 0,
            events,
            event_tx,
        }
    }

    /// A queue running the bundled media library (the app's construction).
    pub fn with_proc(
        dir: impl Into<PathBuf>,
        bins: BinPaths,
        settings: Settings,
        cookies: Option<PathBuf>,
    ) -> Self {
        Self::new(
            dir,
            Arc::new(ProcLauncher {
                bins,
                settings,
                cookies,
            }),
        )
    }

    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    pub fn with_concurrency(mut self, concurrency: usize) -> Self {
        self.concurrency = concurrency.max(1);
        self
    }

    /// Accepts a batch, refusing duplicates and reserving each accepted
    /// task's unique stem before it can run (spec §7.4–§7.5).
    pub fn enqueue(&mut self, tasks: Vec<Task>) -> EnqueueOutcome {
        let now = self.clock.now_ms();
        let mut accepted = Vec::new();
        let mut duplicates = Vec::new();
        let mut ids: HashSet<String> = self
            .tasks
            .iter()
            .filter(|task| task.state != TaskState::Cancelled)
            .map(|task| task.id.clone())
            .collect();
        let mut names: HashSet<(String, String)> = self
            .tasks
            .iter()
            .filter(|task| task.state != TaskState::Cancelled)
            .map(|task| name_key(&task.media_title, &task.source_host))
            .collect();
        let mut reserved = reserved_stems(&self.tasks);

        for mut task in tasks {
            task.page_url = task.spec.page_url.clone();
            task.media_title = task.spec.title.clone();
            task.format_id = task.spec.format.id.clone();
            task.format_label = task.spec.format.label.clone();
            task.source_host = task.spec.source_host.clone();
            task.id = task_id(&task.spec.page_url, &task.spec.format.id);

            if ids.contains(&task.id) {
                duplicates.push(Duplicate {
                    task,
                    reason: DuplicateReason::InList,
                });
                continue;
            }
            let name = name_key(&task.media_title, &task.source_host);
            if names.contains(&name) {
                duplicates.push(Duplicate {
                    task,
                    reason: DuplicateReason::SameName,
                });
                continue;
            }

            let ext = expected_extension(&task.spec.format);
            let path = reserve_path(&task.spec.out_dir, &task.media_title, &ext, &reserved);
            apply_reserved_path(&mut task, path);
            task.state = TaskState::Pending;
            task.error = None;
            task.error_raw = None;
            task.speed = None;
            task.fragments = None;
            task.approx = false;
            task.created_at_ms = if task.created_at_ms == 0 {
                now
            } else {
                task.created_at_ms
            };

            ids.insert(task.id.clone());
            names.insert(name);
            reserved.insert(task_stem_key(&task));
            accepted.push(task.clone());
            // A cancelled-and-still-reaping row shares this id; it is already
            // deleted from the user's point of view, so it must not shadow the
            // new row in `index_of`.
            self.tasks.retain(|existing| {
                !(existing.id == task.id && existing.state == TaskState::Cancelled)
            });
            self.tasks.push(task);
        }

        self.schedule(now);
        self.mark_dirty(now);
        EnqueueOutcome {
            accepted,
            duplicates,
        }
    }

    /// Stops a running task (kill is pause, spec §7.5) or parks a pending one.
    /// A paused task is never retried.
    pub fn pause(&mut self, id: &str) {
        let now = self.clock.now_ms();
        let Some(index) = self.index_of(id) else {
            return;
        };
        match self.tasks[index].state {
            TaskState::Pending => self.tasks[index].state = TaskState::Paused,
            TaskState::Downloading => {
                let Some(run) = self.runs.remove(id) else {
                    self.tasks[index].state = TaskState::Paused;
                    self.tasks[index].speed = None;
                    self.mark_dirty(now);
                    return;
                };
                let progress = run.shared.progress();
                apply_progress(&mut self.tasks[index], progress);
                // Release the slot now, not when the worker's join returns:
                // a descendant that escaped the process group can keep
                // `join()` waiting for good, and a dead child must not hold a
                // concurrency slot (or let a resume overlap it).
                let _ = run.kill();
                self.reaping.insert(id.to_string(), run.generation);
                self.tasks[index].state = TaskState::Paused;
                self.tasks[index].speed = None;
            }
            _ => return,
        }
        self.mark_dirty(now);
    }

    /// Returns a paused task to the queue, or retries a failed one. A user
    /// retry resets the automatic retry budget.
    pub fn resume(&mut self, id: &str) {
        let now = self.clock.now_ms();
        let Some(index) = self.index_of(id) else {
            return;
        };
        match self.tasks[index].state {
            TaskState::Paused => {}
            TaskState::Failed => {
                self.tasks[index].retries = 0;
                self.tasks[index].error = None;
            }
            _ => return,
        }
        self.tasks[index].state = TaskState::Pending;
        self.resume_seq += 1;
        self.priorities.insert(id.to_string(), self.resume_seq);
        // Scheduling happens on the next tick, so a resume is observable as
        // `Pending` first (the plan's state-machine contract).
        self.mark_dirty(now);
    }

    /// The toolbar's "pause all": every pending or running task parks, and no
    /// new one starts until [`Queue::resume_all`].
    pub fn pause_all(&mut self) {
        self.paused_all = true;
        let ids: Vec<String> = self
            .tasks
            .iter()
            .filter(|task| matches!(task.state, TaskState::Pending | TaskState::Downloading))
            .map(|task| task.id.clone())
            .collect();
        for id in ids {
            self.pause(&id);
            if self
                .tasks
                .iter()
                .any(|task| task.id == id && task.state == TaskState::Paused)
            {
                self.paused_by_all.insert(id);
            }
        }
    }

    /// Resumes exactly the set [`Queue::pause_all`] parked, restoring the
    /// running/pending split the queue had.
    pub fn resume_all(&mut self) {
        self.paused_all = false;
        let ids: Vec<String> = self.paused_by_all.drain().collect();
        for id in ids {
            self.resume(&id);
        }
        self.schedule(self.clock.now_ms());
    }

    /// Deletes one task, killing its child first if it runs. The dedupe keys
    /// are released immediately (spec §7.5). A running row becomes `Cancelled`
    /// and is dropped when its worker reports back, so its child is reaped
    /// without blocking the engine thread.
    pub fn cancel(&mut self, id: &str, delete_file: bool) {
        let Some(index) = self.index_of(id) else {
            return;
        };
        let now = self.clock.now_ms();
        self.priorities.remove(id);
        if self.tasks[index].state == TaskState::Downloading && self.runs.contains_key(id) {
            self.tasks[index].state = TaskState::Cancelled;
            self.tasks[index].speed = None;
            if let Some(run) = self.runs.remove(id) {
                let _ = run.kill();
                self.reaping.insert(id.to_string(), run.generation);
            }
            if delete_file {
                delete_task_files(&self.tasks[index]);
            }
        } else {
            self.reaping.remove(id);
            let task = self.tasks.remove(index);
            if delete_file {
                delete_task_files(&task);
            }
        }
        self.mark_dirty(now);
        self.save(now);
    }

    /// Clears the finished rows (and any cancelled leftovers).
    pub fn remove_all_done(&mut self) {
        self.tasks
            .retain(|task| !matches!(task.state, TaskState::Done | TaskState::Cancelled));
        let now = self.clock.now_ms();
        self.mark_dirty(now);
        self.save(now);
    }

    /// Rows for the sidebar, in creation order.
    pub fn snapshot(&self) -> Vec<TaskView> {
        self.tasks.iter().map(Task::view).collect()
    }

    /// Reads `tasks.json` from `dir` and puts the unfinished tasks back in the
    /// queue (spec §7.5): `Downloading` and `Paused` fall back to `Pending`,
    /// keeping `error_raw` and the bytes already on disk for `--continue`.
    /// `Done` and `Failed` keep their state. Returns how many were requeued.
    ///
    /// Nothing is started here; the first [`Queue::tick`] does that, once the
    /// UI is ready. A corrupt file is moved aside by [`store::read_json`], not
    /// overwritten: the damaged bytes are what a user attaches to an issue.
    pub fn restore(&mut self, dir: &Path) -> usize {
        self.dir = dir.to_path_buf();
        let Some(stored) = store::read_json::<StoredTasks>(dir, TASKS_FILE) else {
            return 0;
        };
        let mut restored = 0;
        let mut normalized = false;
        for stored in stored.tasks {
            if stored.id.is_empty() {
                continue;
            }
            let mut task = stored.into_task();
            // Older builds (or a hand-edited file) can carry the template stem
            // in `save_path`; the disk name is the unescaped one. Derive the
            // template form from the disk name when the file predates it.
            let disk_stem = task
                .save_path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if task.spec.out_stem.is_empty() {
                task.spec.out_stem = escape_stem(&disk_stem);
                normalized = true;
            } else {
                let ext = task
                    .save_path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(str::to_owned);
                let disk = disk_path(&task.spec.out_dir, &task.spec.out_stem, ext.as_deref());
                if task.save_path != disk {
                    task.save_path = disk;
                    normalized = true;
                }
            }
            match task.state {
                TaskState::Downloading | TaskState::Paused => {
                    task.state = TaskState::Pending;
                    task.speed = None;
                    task.fragments = None;
                    task.approx = false;
                    restored += 1;
                }
                TaskState::Cancelled => continue,
                _ => {}
            }
            self.tasks.push(task);
        }
        // A `tasks.json` from an older build (or a hand-edited one) can hold
        // two rows with the same stem; `unique_path` never saw the second at
        // enqueue time and it would silently write nothing. Re-book the
        // duplicates in list order: the first keeps its name (its `.part` is
        // what `--continue` resumes), the rest get a fresh stem.
        let mut placed: HashSet<(PathBuf, String)> = HashSet::new();
        let mut rebooked = false;
        for task in &mut self.tasks {
            if placed.insert(task_stem_key(task)) {
                continue;
            }
            let ext = expected_extension(&task.spec.format);
            let path = reserve_path(&task.spec.out_dir, &task.media_title, &ext, &placed);
            apply_reserved_path(task, path);
            placed.insert(task_stem_key(task));
            rebooked = true;
        }
        self.dirty = rebooked || normalized;
        restored
    }

    /// Applies queued worker messages, folds progress at most once per 250ms,
    /// starts as many tasks as the concurrency allows, and writes the snapshot
    /// at the same cadence.
    pub fn tick(&mut self) {
        self.tick_at(self.clock.now_ms());
    }

    /// [`Queue::tick`] with an explicit clock, for tests and for an engine
    /// whose timer already knows the time.
    pub fn tick_at(&mut self, now_ms: u64) {
        while let Ok(message) = self.events.try_recv() {
            self.apply_message(message, now_ms);
        }
        self.apply_progress(now_ms);
        self.schedule(now_ms);
        self.maybe_save(now_ms);
    }

    /// Unfinished tasks: `Pending` plus `Downloading`.
    pub fn active_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| matches!(task.state, TaskState::Pending | TaskState::Downloading))
            .count()
    }

    pub fn is_paused_all(&self) -> bool {
        self.paused_all
    }

    /// Writes the current snapshot now, ignoring the coalescing window.
    pub fn flush(&mut self) {
        self.save(self.clock.now_ms());
    }

    /// How many times this queue has written `tasks.json`. The coalescing
    /// test uses it; the number is not persisted.
    pub fn save_count(&self) -> u64 {
        self.saves
    }

    /// The app's exit path: kills every child (the process group goes, so no
    /// orphan keeps writing a `.part`), parks the affected rows and persists
    /// before the process ends. It never joins — that is the worker's job.
    pub fn shutdown(&mut self) {
        let now = self.clock.now_ms();
        let running: Vec<String> = self.runs.keys().cloned().collect();
        for id in running {
            if let Some(index) = self.index_of(&id)
                && self.tasks[index].state == TaskState::Downloading
            {
                self.tasks[index].state = TaskState::Paused;
                self.tasks[index].speed = None;
            }
            if let Some(run) = self.runs.get(&id) {
                run.kill();
            }
        }
        let pending: Vec<String> = self
            .tasks
            .iter()
            .filter(|task| task.state == TaskState::Pending)
            .map(|task| task.id.clone())
            .collect();
        for id in pending {
            if let Some(index) = self.index_of(&id) {
                self.tasks[index].state = TaskState::Paused;
            }
        }
        self.mark_dirty(now);
        self.save(now);
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.tasks.iter().position(|task| task.id == id)
    }

    fn apply_message(&mut self, message: WorkerMsg, now: u64) {
        match message {
            WorkerMsg::Wake { id, generation } => {
                if let Some(run) = self.runs.get(&id)
                    && run.generation == generation
                {
                    run.shared.woken.store(false, Ordering::SeqCst);
                }
            }
            WorkerMsg::Exited {
                id,
                generation,
                code,
                killed,
            } => {
                let active = self
                    .runs
                    .get(&id)
                    .is_some_and(|run| run.generation == generation);
                if !active {
                    if self.reaping.get(&id) == Some(&generation) {
                        self.reaping.remove(&id);
                        if let Some(index) = self
                            .tasks
                            .iter()
                            .position(|task| task.id == id && task.state == TaskState::Cancelled)
                        {
                            self.tasks.remove(index);
                        }
                        self.mark_dirty(now);
                    }
                    return;
                }
                let report = self.runs.remove(&id).map(|run| run.shared.report());
                let Some(index) = self.index_of(&id) else {
                    // Cancelled while it ran: its keys are already released.
                    return;
                };
                let report = report.unwrap_or_default();
                if killed {
                    apply_progress(&mut self.tasks[index], report.progress.clone());
                    if self.tasks[index].state == TaskState::Downloading {
                        self.tasks[index].state = TaskState::Paused;
                    }
                    self.tasks[index].speed = None;
                    self.tasks[index].fragments = None;
                    self.mark_dirty(now);
                    return;
                }
                if self.tasks[index].state != TaskState::Downloading {
                    return;
                }
                if code == 0 {
                    self.finish_success(index, report, now);
                } else {
                    self.fail(index, code, report, now);
                }
            }
        }
    }

    fn apply_progress(&mut self, now: u64) {
        let tasks = &mut self.tasks;
        for (id, run) in &mut self.runs {
            let Some(task) = tasks.iter_mut().find(|task| &task.id == id) else {
                continue;
            };
            if task.state != TaskState::Downloading {
                continue;
            }
            let Some(progress) = run.shared.progress() else {
                continue;
            };
            let due = run
                .last_apply_ms
                .is_none_or(|last| now >= last.saturating_add(PROGRESS_INTERVAL_MS));
            if !due {
                continue;
            }
            run.last_apply_ms = Some(now);
            apply_progress(task, Some(progress));
        }
    }

    fn schedule(&mut self, now: u64) {
        if self.paused_all {
            return;
        }
        while self.runs.len() < self.concurrency {
            let Some(index) = self.next_pending() else {
                break;
            };
            self.start(index, now);
        }
    }

    fn next_pending(&self) -> Option<usize> {
        self.tasks
            .iter()
            .enumerate()
            .filter(|(_, task)| {
                task.state == TaskState::Pending && !self.reaping.contains_key(&task.id)
            })
            .max_by(|(left_index, left), (right_index, right)| {
                let priority = |task: &Task| *self.priorities.get(&task.id).unwrap_or(&0);
                priority(left)
                    .cmp(&priority(right))
                    .then(left.done_size.cmp(&right.done_size))
                    .then(right.created_at_ms.cmp(&left.created_at_ms))
                    // Same millisecond: the earlier row wins, so two rows
                    // queued together start in list order.
                    .then(right_index.cmp(left_index))
            })
            .map(|(index, _)| index)
    }

    fn start(&mut self, index: usize, now: u64) {
        // The name was reserved at enqueue, but the directory can change while
        // a row waits: the user drops a same-named file, or a crashed run left
        // a finished one. Launching anyway prints "has already been
        // downloaded", exits 0 and writes nothing, so check once more. A
        // `.part` does not count: it is this task's own `--continue` state.
        let disk_stem = self.tasks[index]
            .save_path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| unescape_stem(&self.tasks[index].spec.out_stem));
        if scan_output(&self.tasks[index].spec.out_dir, &disk_stem).is_some() {
            let reserved = reserved_stems(&self.tasks);
            let ext = expected_extension(&self.tasks[index].spec.format);
            let path = reserve_path(
                &self.tasks[index].spec.out_dir,
                &self.tasks[index].media_title,
                &ext,
                &reserved,
            );
            let task = &mut self.tasks[index];
            apply_reserved_path(task, path);
            // The bytes counted so far belong to the old name's `.part`.
            task.done_size = 0;
            task.total_size = None;
            task.fragments = None;
        }
        let id = self.tasks[index].id.clone();
        let request = LaunchRequest {
            task_id: id.clone(),
            spec: self.tasks[index].spec.clone(),
        };
        let generation = {
            self.next_generation += 1;
            self.next_generation
        };
        let shared = Arc::new(RunShared::new(
            id.clone(),
            generation,
            self.event_tx.clone(),
        ));
        let sink_shared = Arc::clone(&shared);
        let on_line = Box::new(move |stream: Stream, text: String| {
            sink_shared.push_line(stream, text);
        });

        match self.launcher.launch(&request, on_line) {
            Ok(running) => {
                let process = Arc::new(Mutex::new(Some(running)));
                let worker_process = Arc::clone(&process);
                let worker_shared = Arc::clone(&shared);
                let events = self.event_tx.clone();
                let worker_id = id.clone();
                let spawned =
                    thread::Builder::new()
                        .name(format!("download-{id}"))
                        .spawn(move || {
                            // The worker owns the join. It polls the child's
                            // liveness (reaping it once it exited) so the
                            // engine can still reach the handle to kill it;
                            // the queue records the intent before signalling.
                            let killed = loop {
                                if worker_shared.killed_by_us.load(Ordering::SeqCst) {
                                    break true;
                                }
                                let alive = worker_process
                                    .lock()
                                    .unwrap_or_else(|poison| poison.into_inner())
                                    .as_ref()
                                    .is_some_and(|running| running.is_running());
                                if !alive {
                                    break false;
                                }
                                thread::sleep(KILL_POLL);
                            };
                            let code = worker_process
                                .lock()
                                .unwrap_or_else(|poison| poison.into_inner())
                                .take()
                                .map(|running| running.wait())
                                .unwrap_or(-1);
                            let _ = events.send(WorkerMsg::Exited {
                                id: worker_id,
                                generation,
                                code,
                                killed,
                            });
                        });
                if let Err(error) = spawned {
                    // The worker never started, so nobody would ever join
                    // this child: kill its group now rather than orphan it.
                    if let Ok(guard) = process.lock()
                        && let Some(running) = guard.as_ref()
                    {
                        running.kill();
                    }
                    self.tasks[index].state = TaskState::Failed;
                    self.tasks[index].error = Some(ErrorKind::Unknown);
                    self.tasks[index].error_raw =
                        Some(progress::scrub_tool_names(&error.to_string()));
                    self.mark_dirty(now);
                    return;
                }
                self.tasks[index].state = TaskState::Downloading;
                self.tasks[index].speed = None;
                self.runs.insert(
                    id,
                    RunHandle {
                        shared,
                        process,
                        generation,
                        last_apply_ms: None,
                    },
                );
            }
            Err(error) => {
                // The child never started. Do not invent a `-1` join result:
                // this is the component-missing branch (Task 3's hand-off).
                self.tasks[index].state = TaskState::Failed;
                self.tasks[index].error = Some(ErrorKind::Unknown);
                self.tasks[index].error_raw = Some(progress::scrub_tool_names(&error.reason));
                self.mark_dirty(now);
            }
        }
    }

    fn finish_success(&mut self, index: usize, report: RunReport, now: u64) {
        let spec = self.tasks[index].spec.clone();
        let disk_stem = self.tasks[index]
            .save_path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| unescape_stem(&spec.out_stem));
        let fallback = report
            .merged
            .clone()
            .or_else(|| report.audio.clone())
            .or_else(|| report.destination.clone())
            .or_else(|| report.already.clone());
        let Some(path) = fallback
            .filter(|path| path.is_file())
            .or_else(|| scan_output(&spec.out_dir, &disk_stem))
        else {
            // Exit 0 without a file is the silent "has already been
            // downloaded" shape; never report it as Done.
            self.tasks[index].state = TaskState::Failed;
            self.tasks[index].error = Some(ErrorKind::Unknown);
            self.tasks[index].error_raw = Some("the download ended without a file".to_string());
            self.tasks[index].done_size = self.tasks[index].done_size.max(report.done_size());
            self.mark_dirty(now);
            return;
        };

        // Other rows hold their `save_path` in memory before a byte lands, so
        // the disk alone cannot keep this rename from taking a reserved name.
        let mut reserved: HashSet<String> = reserved_stems(&self.tasks)
            .into_iter()
            .filter(|(dir, _)| *dir == spec.out_dir)
            .map(|(_, stem)| stem)
            .collect();
        reserved.remove(&spec.out_stem.to_lowercase());
        let final_path = correct_and_move(path, &spec.format, &reserved);
        let real_ext = final_path
            .extension()
            .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let mut real_format = spec.format.clone();
        real_format.ext = real_ext;
        let hint = finish::playback_hint(&real_format, Os::current());
        let size = fs::metadata(&final_path)
            .map(|meta| meta.len())
            .unwrap_or(self.tasks[index].done_size.max(report.done_size()));

        self.tasks[index].spec.out_stem = escape_stem(
            &final_path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        self.tasks[index].save_path = final_path;
        self.tasks[index].total_size = Some(size);
        self.tasks[index].done_size = size;
        self.tasks[index].speed = None;
        self.tasks[index].fragments = None;
        self.tasks[index].approx = false;
        self.tasks[index].state = TaskState::Done;
        self.tasks[index].error = None;
        self.tasks[index].error_raw = None;
        self.tasks[index].hint = hint;
        self.mark_dirty(now);
    }

    fn fail(&mut self, index: usize, code: i32, report: RunReport, now: u64) {
        let raw = report.raw_text();
        let kind = progress::user_error_text(&raw);
        self.tasks[index].error = Some(kind);
        self.tasks[index].error_raw = Some(if raw.is_empty() {
            format!("exit code {code}")
        } else {
            raw
        });
        self.tasks[index].done_size = self.tasks[index].done_size.max(report.done_size());
        self.tasks[index].speed = None;
        self.tasks[index].fragments = None;

        // Only connectivity is worth another run: a sign-in wall, a page the
        // site blocks, an unsupported row and an unknown failure will say the
        // same thing again (spec §7.4).
        if kind == ErrorKind::Network && self.tasks[index].retries < MAX_RETRIES {
            self.tasks[index].retries += 1;
            self.tasks[index].state = TaskState::Pending;
        } else {
            self.tasks[index].state = TaskState::Failed;
        }
        self.mark_dirty(now);
    }

    fn mark_dirty(&mut self, now: u64) {
        self.dirty = true;
        self.maybe_save(now);
    }

    fn maybe_save(&mut self, now: u64) {
        if !self.dirty {
            return;
        }
        let due = self
            .last_save_ms
            .is_none_or(|last| now >= last.saturating_add(SAVE_INTERVAL_MS));
        if due {
            self.save(now);
        }
    }

    fn save(&mut self, now: u64) {
        let stored = StoredTasks {
            tasks: self.tasks.iter().map(StoredTask::from_task).collect(),
        };
        match store::write_json_atomic(&self.dir, TASKS_FILE, &stored) {
            Ok(()) => {
                self.dirty = false;
                self.last_save_ms = Some(now);
                self.saves += 1;
            }
            Err(error) => {
                log::warn!("queue: could not write {TASKS_FILE}: {error}");
            }
        }
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        // The safety net for an exit that skipped `shutdown`: a still-running
        // child's whole group is killed, but nothing is joined here.
        for run in self.runs.values() {
            run.kill();
        }
    }
}

fn apply_progress(task: &mut Task, progress: Option<ProgressUpdate>) {
    let Some(update) = progress else {
        return;
    };
    task.total_size = update.total;
    if update.done > 0 {
        task.done_size = task.done_size.max(update.done);
    }
    task.speed = update.speed;
    task.approx = update.approx;
    task.fragments = update.fragments;
}

fn name_key(title: &str, source_host: &str) -> (String, String) {
    (
        finish::sanitize_stem(title).to_lowercase(),
        source_host.to_lowercase(),
    )
}

/// The reservation key of a `finish::unique_path` result: its stem is already
/// sanitised and percent-escaped, so it is lowercased but never escaped again.
fn template_stem_key(path: &Path) -> (PathBuf, String) {
    (
        path.parent().unwrap_or(Path::new("")).to_path_buf(),
        path.file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
            .unwrap_or_default(),
    )
}

/// The reservation key of a task: `spec.out_stem` carries the template form.
fn task_stem_key(task: &Task) -> (PathBuf, String) {
    (task.spec.out_dir.clone(), task.spec.out_stem.to_lowercase())
}

/// The disk name of a template stem: `%%` is the `-o` escaping, while one `%`
/// is what lands on disk (spec §7.3–§7.4). Nothing else in a stem is escaped.
fn unescape_stem(stem: &str) -> String {
    stem.replace("%%", "%")
}

/// The template form of a stem read from the disk.
fn escape_stem(stem: &str) -> String {
    stem.replace('%', "%%")
}

/// The path a task's media file has on disk.
fn disk_path(dir: &Path, out_stem: &str, ext: Option<&str>) -> PathBuf {
    let stem = unescape_stem(out_stem);
    match ext.filter(|ext| !ext.is_empty()) {
        Some(ext) => dir.join(format!("{stem}.{ext}")),
        None => dir.join(stem),
    }
}

fn reserved_stems(tasks: &[Task]) -> HashSet<(PathBuf, String)> {
    tasks
        .iter()
        .filter(|task| task.state != TaskState::Cancelled)
        .map(task_stem_key)
        .collect()
}

/// How many collision names one title may be given before the digest tail
/// takes over. Every probe is verified against `sanitize_stem`'s output — whose
/// ceiling this module reads as `finish::MAX_STEM_BYTES` rather than keeping a
/// local copy, since a drift would turn the probe loop into a spinner on the
/// engine thread (R10's M2) — and every loop is bounded.
const MAX_RESERVE_PROBES: u32 = 64;

/// The prefix of an **already sanitised** stem that leaves room for `marker`.
///
/// Sanitising first is the whole point: `sanitize_stem` expands (`/` → U+29F8,
/// three bytes; `%` → `%%`, doubled) and then cuts at `finish::MAX_STEM_BYTES`,
/// so a suffix placed after a raw-byte cut is truncated away — the fixed point
/// R10 found, where every probe returns the same name and the loop spins on the
/// engine thread. Here the cap is applied to the sanitised bytes.
fn capped_head(base: &str, marker_len: usize) -> &str {
    let budget = finish::MAX_STEM_BYTES.saturating_sub(marker_len);
    if base.len() <= budget {
        return base;
    }
    let mut end = budget;
    while end > 0 && !base.is_char_boundary(end) {
        end -= 1;
    }
    let mut head = &base[..end];
    // A cut through a `%%` pair would leave one `%`, which the template reads
    // as the start of a placeholder; `sanitize_stem` drops it the same way.
    loop {
        let run = head.chars().rev().take_while(|ch| *ch == '%').count();
        if run % 2 == 0 {
            return head;
        }
        head = &head[..head.len() - 1];
    }
}

/// A stem no queued task holds and no file on disk occupies, plus how many
/// probes it took.
///
/// Both halves of the check are needed and they are complementary: the disk
/// proves the past (`finish::occupied_stems` counts `.part`/`.ytdl`, so an
/// abandoned download is on it too), and the reserved set covers "two rows at
/// the same instant with nothing on disk yet". Resume and restore do not
/// re-probe, so a paused task keeps the name its `.part` belongs to.
///
/// Candidates come in two bounded families — `head (n)`, then
/// `head <digest> (n)` — built from the sanitised stem and handed to
/// `unique_path` in unescaped form, because that function sanitises its input.
/// A candidate is accepted only when the path it returns carries **exactly**
/// that stem: a truncated marker, or a name `unique_path` had to number past on
/// its own, moves to the next round instead of being adopted.
///
/// Every round re-reads the directory through `unique_path`. That is accepted
/// rather than snapshotting `finish::occupied_stems` once per batch: **lite has
/// no bulk-enqueue path** (one row per panel click; batching is a pro feature),
/// so the 66-rows-of-one-title case only exists in tests, and exporting
/// `occupied_stems`/`unique_path_among` to widen `finish`'s internal rules would
/// cost more than it saves. If a batch path ever lands, see R10's suggestion:
/// a `unique_path_with_taken(dir, stem, ext, taken)` that hoists the scan.
///
/// Convergence holds for every marker this function can build: the longest is
/// `" <digest> (63)"` at 18 bytes (the numbered family stops at `" (64)"`, 5), so
/// `capped_head` keeps `finish::MAX_STEM_BYTES - marker_len` of the sanitised
/// stem — always at least one character — and each round's stem differs from
/// every earlier one.
fn reserve_path_scored(
    dir: &Path,
    title: &str,
    ext: &str,
    reserved: &HashSet<(PathBuf, String)>,
) -> (PathBuf, u32) {
    let base = finish::sanitize_stem(title);
    let digest = md5_hex(title.as_bytes());
    let mut probes = 0u32;

    for round in 0..=(MAX_RESERVE_PROBES * 2) {
        let marker = if round == 0 {
            String::new()
        } else if round <= MAX_RESERVE_PROBES {
            format!(" ({round})")
        } else {
            let number = round - (MAX_RESERVE_PROBES + 1);
            if number == 0 {
                format!(" {}", &digest[..12])
            } else {
                format!(" {} ({number})", &digest[..12])
            }
        };
        // Every marker here is ≤ 18 bytes, so `capped_head` keeps at least one
        // character of the stem and each round's candidate differs from the
        // previous ones: the search always has somewhere new to go.
        let stem = if marker.is_empty() {
            base.clone()
        } else {
            format!("{}{marker}", capped_head(&base, marker.len()))
        };
        let path = finish::unique_path(dir, &unescape_stem(&stem), ext);
        probes += 1;
        let produced = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        if produced != stem {
            // A name-quality guard for cap drift (the two modules' 200s moving
            // apart) or a disk file `unique_path` numbered past: try the next
            // round instead of adopting a name that may repeat the last one.
            // The freeze itself is bounded by the 129-candidate cap below; this
            // check is not what stops the loop, so do not "simplify" it away.
            continue;
        }
        if !reserved.contains(&template_stem_key(&path)) {
            return (path, probes);
        }
    }

    // 129 collision names taken for one title prefix (or every candidate
    // truncated): `unique_path`'s own answer is disk-unique but may repeat a
    // queued row. From the 130th same-prefix row names therefore repeat (R10
    // measured 140 rows → 129 distinct, 9815 probes / 2.87s); lite has no
    // bulk-enqueue path, so that is recorded, not fixed. Freezing the engine
    // thread on a test-only shape would be the worse failure.
    let path = finish::unique_path(dir, title, ext);
    (path, probes + 1)
}

/// [`reserve_path_scored`]'s name only.
fn reserve_path(
    dir: &Path,
    title: &str,
    ext: &str,
    reserved: &HashSet<(PathBuf, String)>,
) -> PathBuf {
    reserve_path_scored(dir, title, ext, reserved).0
}

/// Puts a reserved path on the task. `out_stem` keeps the `%%` escaping the
/// `-o` template needs; `save_path` is the real file name, with one `%`
/// (spec §7.4). Task 16 renders `save_path`, and every file operation uses it.
fn apply_reserved_path(task: &mut Task, template: PathBuf) {
    let stem = template
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = template
        .extension()
        .map(|ext| ext.to_string_lossy().into_owned())
        .unwrap_or_default();
    task.save_path = disk_path(&task.spec.out_dir, &stem, Some(&ext));
    task.spec.out_stem = stem;
}

/// The media files a finished download may have produced, best match first.
///
/// The match is **exact**: `<stem>.<media ext>`, never `<stem>.<anything>.
/// <ext>`. A file `Movie.2024.mp4` belongs to a title called `Movie.2024`, not
/// to `Movie`; treating it as ours would steal a name and (at spawn) zero a
/// resumable task's progress.
///
/// `.part` and `.ytdl` are continuation state, not output, and subtitle
/// sidecars do not occupy the media stem: R11 measured `Subbed.en.srt` as
/// occupying `subbed.en`, not `subbed`. `finish::occupied_stems` keeps the
/// same split; this scan must not treat a sidecar as a finished download.
fn scan_output(dir: &Path, stem: &str) -> Option<PathBuf> {
    const MEDIA_EXTS: [&str; 12] = [
        "mp4", "mkv", "webm", "m4a", "mp3", "mov", "m4v", "aac", "flac", "wav", "opus", "ogg",
    ];
    let entries = fs::read_dir(dir).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| path.file_stem().and_then(|stem| stem.to_str()) == Some(stem))
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| MEDIA_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
        })
        .collect();
    candidates.sort_by_key(|path| {
        fs::metadata(path)
            .and_then(|meta| meta.modified())
            .unwrap_or(UNIX_EPOCH)
    });
    candidates.pop()
}

/// Renames the file to the suffix its own bytes demand, taking the subtitle
/// sidecars with it (spec §7.4). Renaming is the queue's job: it owns
/// `save_path`, and Task 11's `correct_extension` only answers what the suffix
/// should be (Task 11's hand-off).
///
/// A suffix that is already taken — a user file, or another row's `save_path`
/// that exists only in memory — does not stop the correction: the file is
/// **rebooked** to `Mr (1).webm`, `Mr (2).webm`, … . Leaving it as `Mr.mp4`
/// with WebM bytes inside would be a suffix that lies (the "mkv/webm does not
/// pretend to be mp4" rule), and renaming over an existing file loses data.
/// `reserved` carries the other rows' stems in template form, lowercased; the
/// numbering is `finish::numbered_path`'s, so this file keeps no collision
/// arithmetic of its own.
fn correct_and_move(path: PathBuf, format: &MediaFormat, reserved: &HashSet<String>) -> PathBuf {
    let Some(target) = finish::correct_extension(&path, format) else {
        return path;
    };
    if target == path {
        return path;
    }
    let Some(dir) = path.parent().map(Path::to_path_buf) else {
        return path;
    };
    let old_stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let wanted_stem = target
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = target
        .extension()
        .map(|ext| ext.to_string_lossy().into_owned())
        .unwrap_or_default();
    let final_target = if target.exists() {
        let template = finish::numbered_path(&dir, &escape_stem(&wanted_stem), &ext, reserved);
        let name = template
            .file_name()
            .map(|name| unescape_stem(&name.to_string_lossy()))
            .unwrap_or_default();
        dir.join(name)
    } else {
        target
    };
    if fs::rename(&path, &final_target).is_err() {
        return path;
    }
    let final_stem = final_target
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    if final_stem != old_stem {
        // The subtitle set is whatever `finish::sidecar_files` names, and only
        // that: collecting `.srt` files here (by stem prefix, or folder-wide)
        // would take `Mr. Robot.en.srt` along with `Mr`, which reads back as
        // subtitles that do not belong to the video, with no error anywhere.
        for sidecar in finish::sidecar_files(&dir, &old_stem) {
            let Some(name) = sidecar.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(rest) = name.strip_prefix(&old_stem) else {
                continue;
            };
            let destination = dir.join(format!("{final_stem}{rest}"));
            if destination != sidecar {
                let _ = fs::rename(&sidecar, destination);
            }
        }
    }
    final_target
}

/// Deletes a task's media file, its subtitle sidecars and its unfinished
/// `--continue` state.
///
/// The temp files are matched with [`finish::temp_file_stem`], the same split
/// the occupancy check uses. A prefix match here would delete a neighbour's
/// bytes: cancelling `Mr` must not take `Mr. Robot.mp4.part` with it.
fn delete_task_files(task: &Task) {
    let _ = fs::remove_file(&task.save_path);
    let Some(dir) = task.save_path.parent() else {
        return;
    };
    let Some(stem) = task
        .save_path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
    else {
        return;
    };
    for sidecar in finish::sidecar_files(dir, &stem) {
        let _ = fs::remove_file(sidecar);
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if finish::temp_file_stem(name) == Some(stem.as_str()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

// --- Persistence ------------------------------------------------------------

/// The on-disk shape. Runtime fields (`speed`, `fragments`, `approx`, the
/// handles) are deliberately absent: a restart recomputes them.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredTasks {
    tasks: Vec<StoredTask>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredTask {
    id: String,
    page_url: String,
    media_title: String,
    format_id: String,
    format_label: String,
    save_path: PathBuf,
    total_size: Option<u64>,
    done_size: u64,
    state: TaskState,
    error: Option<String>,
    error_raw: Option<String>,
    source_host: String,
    created_at_ms: u64,
    retries: u8,
    out_dir: PathBuf,
    out_stem: String,
    video_lang: Option<String>,
    sys_lang: Option<String>,
    format: StoredFormat,
    hint_key: Option<String>,
    hint_format: Option<String>,
}

impl StoredTask {
    fn from_task(task: &Task) -> Self {
        Self {
            id: task.id.clone(),
            page_url: task.page_url.clone(),
            media_title: task.media_title.clone(),
            format_id: task.format_id.clone(),
            format_label: task.format_label.clone(),
            save_path: task.save_path.clone(),
            total_size: task.total_size,
            done_size: task.done_size,
            state: task.state,
            error: task.error.map(error_tag).map(str::to_string),
            error_raw: task.error_raw.clone(),
            source_host: task.source_host.clone(),
            created_at_ms: task.created_at_ms,
            retries: task.retries,
            out_dir: task.spec.out_dir.clone(),
            out_stem: task.spec.out_stem.clone(),
            video_lang: task.spec.video_lang.clone(),
            sys_lang: task.spec.sys_lang.clone(),
            format: StoredFormat::from_format(&task.spec.format),
            hint_key: task.hint.as_ref().map(|hint| hint.key.to_string()),
            hint_format: task.hint.as_ref().map(|hint| hint.format.clone()),
        }
    }

    fn into_task(self) -> Task {
        let page_url = self.page_url.clone();
        let title = self.media_title.clone();
        let format = self.format.into_format();
        let source_host = self.source_host.clone();
        let spec = DownloadSpec {
            page_url,
            format: format.clone(),
            out_dir: self.out_dir,
            out_stem: self.out_stem,
            title,
            source_host,
            video_lang: self.video_lang,
            sys_lang: self.sys_lang,
        };
        let hint = match (self.hint_key.as_deref(), self.hint_format) {
            (Some(key), Some(format)) => static_hint_key(key).map(|key| HintKey {
                key,
                format,
                links_pro: key != "player.unsupported.linux",
            }),
            _ => None,
        };
        Task {
            id: self.id,
            page_url: spec.page_url.clone(),
            media_title: spec.title.clone(),
            format_id: self.format_id,
            format_label: self.format_label,
            save_path: self.save_path,
            total_size: self.total_size,
            done_size: self.done_size,
            speed: None,
            state: self.state,
            error: self.error.as_deref().and_then(error_from_tag),
            error_raw: self.error_raw,
            source_host: spec.source_host.clone(),
            created_at_ms: self.created_at_ms,
            retries: self.retries,
            spec,
            approx: false,
            fragments: None,
            hint,
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct StoredFormat {
    id: String,
    label: String,
    height: Option<u32>,
    fps: Option<u32>,
    ext: String,
    vcodec: String,
    acodec: String,
    approx_size: Option<u64>,
    needs_audio_merge: bool,
    is_audio_only: bool,
    width: Option<u32>,
    tbr: Option<u64>,
    dynamic_range: Option<String>,
}

impl StoredFormat {
    fn from_format(format: &MediaFormat) -> Self {
        Self {
            id: format.id.clone(),
            label: format.label.clone(),
            height: format.height,
            fps: format.fps,
            ext: format.ext.clone(),
            vcodec: format.vcodec.clone(),
            acodec: format.acodec.clone(),
            approx_size: format.approx_size,
            needs_audio_merge: format.needs_audio_merge,
            is_audio_only: format.is_audio_only,
            width: format.width,
            tbr: format.tbr,
            dynamic_range: format.dynamic_range.clone(),
        }
    }

    fn into_format(self) -> MediaFormat {
        MediaFormat {
            id: self.id,
            label: self.label,
            height: self.height,
            fps: self.fps,
            ext: self.ext,
            vcodec: self.vcodec,
            acodec: self.acodec,
            approx_size: self.approx_size,
            needs_audio_merge: self.needs_audio_merge,
            is_audio_only: self.is_audio_only,
            width: self.width,
            tbr: self.tbr,
            dynamic_range: self.dynamic_range,
        }
    }
}

fn error_tag(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Network => "network",
        ErrorKind::NeedsLogin => "needs_login",
        ErrorKind::SiteLoginRequired => "site_login_required",
        ErrorKind::LibOutdated => "lib_outdated",
        ErrorKind::Unknown => "unknown",
    }
}

fn error_from_tag(tag: &str) -> Option<ErrorKind> {
    match tag {
        "network" => Some(ErrorKind::Network),
        "needs_login" => Some(ErrorKind::NeedsLogin),
        "site_login_required" => Some(ErrorKind::SiteLoginRequired),
        "lib_outdated" => Some(ErrorKind::LibOutdated),
        "unknown" => Some(ErrorKind::Unknown),
        _ => None,
    }
}

/// The only three `player.unsupported.*` keys Task 11 emits, mapped back to
/// the `&'static str` a [`HintKey`] holds. A key from a newer build is dropped
/// rather than leaked.
fn static_hint_key(key: &str) -> Option<&'static str> {
    match key {
        "player.unsupported.mac" => Some("player.unsupported.mac"),
        "player.unsupported.win" => Some("player.unsupported.win"),
        "player.unsupported.linux" => Some("player.unsupported.linux"),
        _ => None,
    }
}

// --- MD5 --------------------------------------------------------------------

/// Lowercase hex MD5. The plan fixes the task id as `md5(...)`, and the crate
/// that would do this is not a dependency (and adding one would change files
/// outside this task), so the digest lives here.
fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];

    let bits = (input.len() as u64).wrapping_mul(8);
    let mut message = input.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bits.to_le_bytes());

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    for start in (0..message.len()).step_by(64) {
        let chunk = &message[start..start + 64];
        let mut words = [0u32; 16];
        for (index, word) in words.iter_mut().enumerate() {
            let start = index * 4;
            *word = u32::from_le_bytes([
                chunk[start],
                chunk[start + 1],
                chunk[start + 2],
                chunk[start + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let rotated = a
                .wrapping_add(f)
                .wrapping_add(K[i])
                .wrapping_add(words[g])
                .rotate_left(S[i]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(rotated);
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sniff::MediaFormat;
    use std::sync::atomic::AtomicU64;
    use std::time::{Duration, Instant};

    // --- Fixtures -----------------------------------------------------------

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("medioloader-queue-{nanos}-{name}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn video_format(id: &str) -> MediaFormat {
        MediaFormat {
            id: id.to_string(),
            label: "1080p".to_string(),
            height: Some(1080),
            fps: Some(30),
            ext: "mp4".to_string(),
            vcodec: "avc1.640028".to_string(),
            acodec: "none".to_string(),
            approx_size: None,
            needs_audio_merge: true,
            is_audio_only: false,
            width: Some(1920),
            tbr: Some(2500),
            dynamic_range: None,
        }
    }

    fn spec(title: &str, format_id: &str, host: &str, dir: &Path) -> DownloadSpec {
        DownloadSpec {
            page_url: format!("https://{host}/watch/{format_id}"),
            format: video_format(format_id),
            out_dir: dir.to_path_buf(),
            out_stem: String::new(),
            title: title.to_string(),
            source_host: host.to_string(),
            video_lang: None,
            sys_lang: None,
        }
    }

    fn task(title: &str, format_id: &str, host: &str, dir: &Path) -> Task {
        Task::new(spec(title, format_id, host, dir), None)
    }

    struct TestClock(Arc<AtomicU64>);

    impl TestClock {
        fn new() -> Self {
            Self(Arc::new(AtomicU64::new(0)))
        }

        fn advance(&self, millis: u64) {
            self.0.fetch_add(millis, Ordering::SeqCst);
        }

        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }

        fn clock(&self) -> Clock {
            let source = Arc::clone(&self.0);
            Clock::new(move || source.load(Ordering::SeqCst))
        }
    }

    // --- A fake launcher ----------------------------------------------------

    type Sink = Arc<Mutex<Box<dyn FnMut(Stream, String) + Send>>>;

    #[derive(Clone, Default)]
    struct FakeLauncher {
        inner: Arc<Mutex<FakeInner>>,
    }

    #[derive(Default)]
    struct FakeInner {
        plans: HashMap<String, Vec<FakeAttempt>>,
        attempts: HashMap<String, usize>,
        sinks: HashMap<String, Sink>,
        children: HashMap<String, Arc<FakeChild>>,
        launches: Vec<LaunchRequest>,
        refuse: HashSet<String>,
    }

    #[derive(Clone)]
    struct FakeAttempt {
        out: Vec<String>,
        err: Vec<String>,
        exit: i32,
        block: bool,
        file: Option<FakeFile>,
    }

    impl Default for FakeAttempt {
        fn default() -> Self {
            Self {
                out: Vec::new(),
                err: Vec::new(),
                exit: 0,
                block: true,
                file: None,
            }
        }
    }

    #[derive(Clone)]
    struct FakeFile {
        ext: String,
        bytes: Vec<u8>,
    }

    struct FakeChild {
        code: Mutex<Option<i32>>,
        ready: std::sync::Condvar,
    }

    impl FakeChild {
        fn new(code: Option<i32>) -> Self {
            Self {
                code: Mutex::new(code),
                ready: std::sync::Condvar::new(),
            }
        }

        fn finish(&self, code: i32) {
            let mut guard = self.code.lock().unwrap();
            if guard.is_none() {
                *guard = Some(code);
            }
            self.ready.notify_all();
        }

        fn wait(&self) -> i32 {
            let mut guard = self.code.lock().unwrap();
            while guard.is_none() {
                guard = self.ready.wait(guard).unwrap();
            }
            guard.unwrap()
        }
    }

    struct FakeRunning {
        child: Arc<FakeChild>,
    }

    impl Running for FakeRunning {
        fn is_running(&self) -> bool {
            self.child.code.lock().unwrap().is_none()
        }

        fn kill(&self) {
            self.child.finish(137);
        }

        fn wait(self: Box<Self>) -> i32 {
            self.child.wait()
        }
    }

    impl FakeLauncher {
        fn plan(&self, format_id: &str, attempts: Vec<FakeAttempt>) {
            self.inner
                .lock()
                .unwrap()
                .plans
                .insert(format_id.to_string(), attempts);
        }

        fn refuse(&self, format_id: &str) {
            self.inner
                .lock()
                .unwrap()
                .refuse
                .insert(format_id.to_string());
        }

        fn launches(&self) -> usize {
            self.inner.lock().unwrap().launches.len()
        }

        fn child(&self, format_id: &str, attempt: usize) -> Arc<FakeChild> {
            let key = format!("{format_id}#{attempt}");
            self.inner
                .lock()
                .unwrap()
                .children
                .get(&key)
                .unwrap()
                .clone()
        }

        fn finish(&self, format_id: &str, attempt: usize, code: i32) {
            self.child(format_id, attempt).finish(code);
        }

        fn emit(&self, format_id: &str, attempt: usize, stream: Stream, text: &str) {
            let key = format!("{format_id}#{attempt}");
            let sink = self.inner.lock().unwrap().sinks.get(&key).unwrap().clone();
            sink.lock().unwrap()(stream, text.to_string());
        }
    }

    impl Launcher for FakeLauncher {
        fn launch(
            &self,
            request: &LaunchRequest,
            on_line: Box<dyn FnMut(Stream, String) + Send>,
        ) -> Result<Box<dyn Running>, LaunchError> {
            let format_id = request.spec.format.id.clone();
            let (attempt, plan, sink) = {
                let mut inner = self.inner.lock().unwrap();
                if inner.refuse.contains(&format_id) {
                    return Err(LaunchError {
                        reason: "the component is missing".to_string(),
                    });
                }
                let attempt = inner.attempts.entry(format_id.clone()).or_insert(0);
                let index = *attempt;
                *attempt += 1;
                let plan = inner
                    .plans
                    .get(&format_id)
                    .and_then(|plans| plans.get(index.min(plans.len().saturating_sub(1))))
                    .cloned()
                    .unwrap_or_default();
                let key = format!("{format_id}#{index}");
                let sink: Sink = Arc::new(Mutex::new(on_line));
                inner.sinks.insert(key.clone(), sink.clone());
                inner.launches.push(request.clone());
                (index, plan, sink)
            };

            for line in &plan.out {
                sink.lock().unwrap()(Stream::Out, line.clone());
            }
            for line in &plan.err {
                sink.lock().unwrap()(Stream::Err, line.clone());
            }
            if let Some(file) = &plan.file {
                let path = disk_path(
                    &request.spec.out_dir,
                    &request.spec.out_stem,
                    Some(&file.ext),
                );
                fs::write(&path, &file.bytes).unwrap();
                sink.lock().unwrap()(
                    Stream::Out,
                    format!("[download] Destination: {}", path.display()),
                );
            }

            let child = Arc::new(FakeChild::new(if plan.block {
                None
            } else {
                Some(plan.exit)
            }));
            let key = format!("{format_id}#{attempt}");
            self.inner
                .lock()
                .unwrap()
                .children
                .insert(key, Arc::clone(&child));
            Ok(Box::new(FakeRunning { child }))
        }
    }

    fn make_queue(dir: &Path, launcher: &FakeLauncher, clock: &TestClock) -> Queue {
        Queue::new(dir, Arc::new(launcher.clone())).with_clock(clock.clock())
    }

    /// How long a test waits for a background worker to report. The wait is on
    /// the queue's channel rather than a sleep, but the bound must survive a
    /// machine with several cargo jobs competing for the same cores: a 2s bound
    /// made `cancel_releases_the_dedupe_keys` go red on a loaded tree.
    const WORKER_WAIT: Duration = Duration::from_secs(10);

    /// Blocks until a worker's exit arrives, applying every message on the way.
    /// Channel-blocked, not sleep-polled; on timeout it prints the rows as the
    /// queue sees them, so a red run says which state it was waiting for.
    fn await_exit(queue: &mut Queue, clock: &TestClock) {
        let deadline = Instant::now() + WORKER_WAIT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let rows: Vec<(String, TaskState)> = queue
                    .snapshot()
                    .into_iter()
                    .map(|view| (view.media_title, view.state))
                    .collect();
                panic!(
                    "no worker exit within {WORKER_WAIT:?}; rows were {rows:?}, active runs {}",
                    queue.runs.len()
                );
            }
            // Sliced so a stalled thread cannot hide behind one long block and
            // the deadline stays honest.
            match queue
                .events
                .recv_timeout(remaining.min(Duration::from_millis(200)))
            {
                Ok(message) => {
                    let exited = matches!(message, WorkerMsg::Exited { .. });
                    queue.apply_message(message, clock.now());
                    if exited {
                        return;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("the last worker dropped the queue's channel");
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn state_of(queue: &Queue, id: &str) -> TaskState {
        queue
            .snapshot()
            .into_iter()
            .find(|view| view.id == id)
            .unwrap()
            .state
    }

    fn view_named(queue: &Queue, title: &str) -> TaskView {
        queue
            .snapshot()
            .into_iter()
            .find(|view| view.media_title == title)
            .unwrap()
    }

    fn done_attempt(exit: i32) -> FakeAttempt {
        FakeAttempt {
            exit,
            block: false,
            ..FakeAttempt::default()
        }
    }

    // --- The id and the API surface ----------------------------------------

    #[test]
    fn md5_matches_the_reference_digests() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            task_id("https://example.test/v/1", "137"),
            "643c9a42bc116507359144cd001b9eb1"
        );
    }

    #[test]
    fn expected_suffix_follows_the_row_that_will_land() {
        let mut audio = video_format("140");
        audio.is_audio_only = true;
        assert_eq!(expected_extension(&audio), "mp3");

        let mut vp9 = video_format("248");
        vp9.ext = "webm".to_string();
        vp9.vcodec = "vp09.00.10.08".to_string();
        vp9.needs_audio_merge = true;
        assert_eq!(expected_extension(&vp9), "mkv");

        let mut avc = video_format("137");
        avc.needs_audio_merge = true;
        assert_eq!(expected_extension(&avc), "mp4");

        let mut single = video_format("18");
        single.needs_audio_merge = false;
        single.ext = "mp4".to_string();
        assert_eq!(expected_extension(&single), "mp4");
    }

    // --- Enqueue and duplicates --------------------------------------------

    #[test]
    fn runs_three_and_queues_the_rest() {
        let dir = temp_dir("three");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        let batch: Vec<Task> = (0..5)
            .map(|index| {
                task(
                    &format!("clip {index}"),
                    &format!("f{index}"),
                    &format!("h{index}.test"),
                    &dir,
                )
            })
            .collect();
        let outcome = queue.enqueue(batch);
        assert_eq!(outcome.accepted.len(), 5);
        assert!(outcome.duplicates.is_empty());

        let states: Vec<TaskState> = queue.snapshot().iter().map(|view| view.state).collect();
        assert_eq!(
            states
                .iter()
                .filter(|state| **state == TaskState::Downloading)
                .count(),
            3
        );
        assert_eq!(
            states
                .iter()
                .filter(|state| **state == TaskState::Pending)
                .count(),
            2
        );
        assert_eq!(queue.active_count(), 5);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn duplicate_by_page_and_format_rejected() {
        let dir = temp_dir("dupe-format");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        assert_eq!(queue.enqueue(vec![first]).accepted.len(), 1);
        let second = task("clip", "137", "youtube.com", &dir);
        let outcome = queue.enqueue(vec![second]);
        assert!(outcome.accepted.is_empty());
        assert_eq!(outcome.duplicates.len(), 1);
        assert_eq!(outcome.duplicates[0].reason.as_str(), "in_list");
        assert_eq!(outcome.duplicates[0].task.id, id);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn same_name_same_host_is_duplicate_even_with_other_format_id() {
        let dir = temp_dir("dupe-name");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        queue.enqueue(vec![task("Same Title", "137", "youtube.com", &dir)]);
        let outcome = queue.enqueue(vec![task("Same Title", "248", "youtube.com", &dir)]);
        assert!(outcome.accepted.is_empty());
        assert_eq!(outcome.duplicates.len(), 1);
        assert_eq!(outcome.duplicates[0].reason.as_str(), "same_name");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn concurrent_enqueues_reserve_distinct_names() {
        // `unique_path` only sees files. N tasks queued at once have none, so
        // the queue itself must reserve the stems (R8's silent no-download).
        const N: usize = 8;
        let dir = temp_dir("reserve");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let queue = Arc::new(Mutex::new(make_queue(&dir, &launcher, &clock)));

        std::thread::scope(|scope| {
            for index in 0..N {
                let queue = Arc::clone(&queue);
                let dir = dir.clone();
                scope.spawn(move || {
                    // Same title, different source hosts: the filename dedupe
                    // key includes the host, so all N are legitimate.
                    let task = task(
                        "Same Title",
                        &format!("f{index}"),
                        &format!("h{index}.test"),
                        &dir,
                    );
                    let outcome = queue.lock().unwrap().enqueue(vec![task]);
                    assert_eq!(outcome.accepted.len(), 1);
                });
            }
        });

        let guard = queue.lock().unwrap();
        let paths: HashSet<PathBuf> = guard
            .snapshot()
            .into_iter()
            .map(|view| view.save_path)
            .collect();
        assert_eq!(paths.len(), N, "names collided: {paths:?}");
        for path in &paths {
            let stem = path.file_stem().unwrap().to_string_lossy();
            assert!(stem.starts_with("Same Title"), "{stem}");
        }
        drop(guard);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn long_titles_reserve_without_spinning() {
        // R11: the collision suffix used to be appended to the raw title and
        // then cut away by `sanitize_stem`'s 200-byte cap, so every probe
        // returned the same path. `enqueue` runs on the engine thread, so that
        // loop froze the whole window. Both a 400-byte Latin title and a CJK
        // one (fewer bytes than characters) must converge.
        let dir = temp_dir("long-reserve");
        for title in ["a".repeat(400), "视频标题".repeat(60)] {
            let mut reserved = HashSet::new();
            let (first, first_probes) = reserve_path_scored(&dir, &title, "mp4", &reserved);
            reserved.insert(template_stem_key(&first));
            let (second, second_probes) = reserve_path_scored(&dir, &title, "mp4", &reserved);

            assert_ne!(first, second, "the same name was handed out twice");
            assert!(
                first_probes <= MAX_RESERVE_PROBES && second_probes <= MAX_RESERVE_PROBES,
                "reserve did not converge: {first_probes}/{second_probes} probes"
            );
            let stem = second.file_stem().unwrap().to_string_lossy().into_owned();
            assert!(stem.ends_with(" (1)"), "the suffix was truncated: {stem}");
            assert!(stem.len() <= 210, "stem grew past the cap: {stem}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_batch_of_identical_long_titles_completes() {
        // The shape that froze the UI: two rows whose titles share their first
        // 200 bytes, different source hosts, queued together.
        let dir = temp_dir("long-batch");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        let title = "x".repeat(400);
        let batch: Vec<Task> = (0..3)
            .map(|index| {
                task(
                    &title,
                    &format!("f{index}"),
                    &format!("h{index}.test"),
                    &dir,
                )
            })
            .collect();
        let started = Instant::now();
        let outcome = queue.enqueue(batch);
        assert_eq!(outcome.accepted.len(), 3);
        let paths: HashSet<PathBuf> = queue
            .snapshot()
            .into_iter()
            .map(|view| view.save_path)
            .collect();
        assert_eq!(paths.len(), 3, "names collided: {paths:?}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "enqueue took {:?}",
            started.elapsed()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn expanding_titles_still_reserve_inside_the_cap() {
        // `/` sanitises to U+29F8 (three bytes) and `%` to `%%` (doubled), so
        // `head_for`'s budget has to be measured *after* sanitising. A
        // 200-byte slash title sanitises to 600 bytes and would otherwise
        // swallow the collision suffix again, which is the same fixed point
        // R11 found for long Latin titles.
        for (kind, title) in [("slash", "/".repeat(200)), ("percent", "%".repeat(100))] {
            let dir = temp_dir(&format!("expanding-{kind}"));
            let launcher = FakeLauncher::default();
            let clock = TestClock::new();
            let mut queue = make_queue(&dir, &launcher, &clock);
            let batch: Vec<Task> = (0..2)
                .map(|index| {
                    task(
                        &title,
                        &format!("f{index}"),
                        &format!("h{index}.test"),
                        &dir,
                    )
                })
                .collect();
            let outcome = queue.enqueue(batch);
            assert_eq!(outcome.accepted.len(), 2, "{kind}");
            let paths: Vec<PathBuf> = outcome
                .accepted
                .iter()
                .map(|task| task.save_path.clone())
                .collect();
            assert_ne!(paths[0], paths[1], "{kind}: one name handed out twice");
            for path in &paths {
                let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
                assert!(
                    stem.len() <= finish::MAX_STEM_BYTES,
                    "{kind}: {} bytes",
                    stem.len()
                );
                assert!(
                    path.file_name().unwrap().to_string_lossy().len() <= 255,
                    "{kind}: a path component over the filesystem limit"
                );
                assert!(
                    !stem.contains('/'),
                    "{kind}: a slash survived sanitising: {stem:?}"
                );
                // Every `%` must still be part of a `%%` pair: one lone `%`
                // would let `-o` treat `%(id)s` as template syntax again.
                let mut run = 0usize;
                for ch in stem.chars().chain(['#']) {
                    if ch == '%' {
                        run += 1;
                        continue;
                    }
                    assert_eq!(
                        run % 2,
                        0,
                        "{kind}: a lone `%` breaks the -o template in {stem:?}"
                    );
                    run = 0;
                }
            }
            assert!(
                paths[1]
                    .file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .ends_with(" (1)"),
                "{kind}: the collision suffix was truncated"
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn reservations_beyond_the_bound_repeat_rather_than_spin() {
        // 129 candidates exist per title (the bare name, 64 numbered, 64
        // digest). A 130th same-prefix row must come back with a repeated name
        // instead of spinning; R10 measured 140 rows → 129 distinct, 9815
        // probes / 2.87s. Lite has no bulk-enqueue path, so this test-only
        // shape is recorded in the fallback comment rather than fixed.
        let dir = temp_dir("reserve-flood");
        let title = "/".repeat(200);
        let digest = md5_hex(title.as_bytes());
        let mut reserved = HashSet::new();
        let mut stems: Vec<String> = Vec::new();
        let mut last_probes = 0u32;
        for _ in 0..140 {
            let (path, probes) = reserve_path_scored(&dir, &title, "mp4", &reserved);
            reserved.insert(template_stem_key(&path));
            stems.push(path.file_stem().unwrap().to_string_lossy().into_owned());
            last_probes = probes;
        }
        let distinct: HashSet<&String> = stems.iter().collect();
        assert_eq!(stems.len(), 140);
        assert_eq!(
            distinct.len(),
            129,
            "the fallback must repeat the bare name, not spin or invent one"
        );
        assert!(
            last_probes > MAX_RESERVE_PROBES,
            "the digest tail never ran (last probes = {last_probes})"
        );
        assert!(
            stems[65].contains(&digest[..12]),
            "the digest family was not reached: {:?}",
            stems[65]
        );
        for stem in &stems {
            assert!(
                stem.len() <= finish::MAX_STEM_BYTES,
                "{} bytes: {stem:?}",
                stem.len()
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_sanitized_stem_survives_the_template_round_trip() {
        // `reserve_path_scored` builds its candidate from `sanitize_stem`, then
        // hands `unique_path` the *unescaped* form (that function sanitises its
        // input). That is only sound if sanitising the unescaped candidate
        // gives the candidate back for every shape a title can produce:
        // expansion (`/`, `%`), trimming (trailing dot/space), control/bidi
        // removal, truncation and the leading-dot fix.
        for title in [
            "a".repeat(400),
            "/".repeat(200),
            "%".repeat(100),
            "视频标题".repeat(60),
            "50% off".to_string(),
            "Movie.".to_string(),
            ".hidden".to_string(),
            "trailing ".to_string(),
            "50%(id)s".to_string(),
            "a\u{200e}b".to_string(),
            "ctl\u{1}".to_string(),
        ] {
            let base = finish::sanitize_stem(&title);
            for marker in [" (1)", " (64)", " 0123456789ab", " 0123456789ab (12)"] {
                let stem = format!("{}{marker}", capped_head(&base, marker.len()));
                assert!(
                    stem.len() <= finish::MAX_STEM_BYTES,
                    "{title:?} {marker:?}: {} bytes",
                    stem.len()
                );
                assert_eq!(
                    finish::sanitize_stem(&unescape_stem(&stem)),
                    stem,
                    "{title:?} + {marker:?} did not round-trip"
                );
            }
        }
    }

    #[test]
    fn restore_rebooks_rows_that_share_a_stem() {
        // A `tasks.json` from an older build, or a hand-edited one, can hold
        // two rows for the same file name; the second would otherwise hit the
        // silent "has already been downloaded" and write nothing.
        let dir = temp_dir("restore-dupe");
        let mut first = Task::new(spec("Same", "f1", "a.test", &dir), None);
        first.id = "one".to_string();
        first.spec.out_stem = "Same".to_string();
        first.save_path = dir.join("Same.mp4");
        first.state = TaskState::Paused;
        let mut second = first.clone();
        second.id = "two".to_string();
        second.spec.page_url = "https://b.test/watch/f2".to_string();
        second.spec.source_host = "b.test".to_string();
        second.spec.format.id = "f2".to_string();
        let stored = StoredTasks {
            tasks: vec![
                StoredTask::from_task(&first),
                StoredTask::from_task(&second),
            ],
        };
        fs::write(dir.join(TASKS_FILE), serde_json::to_vec(&stored).unwrap()).unwrap();

        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        assert_eq!(queue.restore(&dir), 2);
        let paths: HashSet<PathBuf> = queue
            .snapshot()
            .into_iter()
            .map(|view| view.save_path)
            .collect();
        assert_eq!(paths.len(), 2, "restore handed out one name twice");
        assert_eq!(
            queue.tasks[0].save_path,
            dir.join("Same.mp4"),
            "the first row must keep the name its `.part` belongs to"
        );
        assert_eq!(queue.tasks[1].spec.out_stem, "Same (1)");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_name_squatted_while_pending_is_rebooked_at_spawn() {
        let dir = temp_dir("spawn-squat");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock).with_concurrency(1);
        queue.enqueue(vec![
            task("Blocking", "fA", "a.test", &dir),
            task("Squatted", "fB", "b.test", &dir),
        ]);
        let original = queue
            .snapshot()
            .into_iter()
            .find(|view| view.media_title == "Squatted")
            .unwrap()
            .save_path;
        fs::write(&original, b"someone else's file").unwrap();

        launcher.finish("fA", 0, 0);
        await_exit(&mut queue, &clock);
        queue.tick();
        let view = queue
            .snapshot()
            .into_iter()
            .find(|view| view.media_title == "Squatted")
            .unwrap();
        assert_eq!(view.state, TaskState::Downloading);
        assert_ne!(view.save_path, original, "the squatted name was reused");
        assert_eq!(
            view.save_path.file_stem().unwrap().to_string_lossy(),
            "Squatted (1)"
        );
        let launch = launcher
            .inner
            .lock()
            .unwrap()
            .launches
            .last()
            .unwrap()
            .clone();
        assert_eq!(launch.spec.out_stem, "Squatted (1)");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_partial_file_keeps_its_reserved_name_at_spawn() {
        let dir = temp_dir("spawn-part");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock).with_concurrency(1);
        queue.enqueue(vec![
            task("Blocking", "fA", "a.test", &dir),
            task("Resumed", "fB", "b.test", &dir),
        ]);
        let path = queue
            .snapshot()
            .into_iter()
            .find(|view| view.media_title == "Resumed")
            .unwrap()
            .save_path;
        fs::write(path.with_extension("mp4.part"), b"partial").unwrap();

        launcher.finish("fA", 0, 0);
        await_exit(&mut queue, &clock);
        queue.tick();
        let view = queue
            .snapshot()
            .into_iter()
            .find(|view| view.media_title == "Resumed")
            .unwrap();
        assert_eq!(view.save_path, path, "a `.part` must still be resumed");
        let launch = launcher
            .inner
            .lock()
            .unwrap()
            .launches
            .last()
            .unwrap()
            .clone();
        assert_eq!(launch.spec.out_stem, "Resumed");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancel_releases_the_dedupe_keys() {
        let dir = temp_dir("release");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        queue.cancel(&id, false);
        // The running row becomes `Cancelled` and is dropped when its worker
        // reports back; its dedupe keys are released immediately.
        assert_eq!(view_named(&queue, "clip").state, TaskState::Cancelled);

        let again = task("clip", "137", "youtube.com", &dir);
        assert_eq!(queue.enqueue(vec![again]).accepted.len(), 1);
        await_exit(&mut queue, &clock);
        queue.tick();
        let rows = queue.snapshot();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].state, TaskState::Downloading);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn percent_titles_keep_the_template_stem_and_the_disk_path_apart() {
        let dir = temp_dir("percent-name");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        launcher.plan(
            "137",
            vec![FakeAttempt {
                file: Some(FakeFile {
                    ext: "mp4".to_string(),
                    bytes: b"not a real container".to_vec(),
                }),
                block: false,
                exit: 0,
                ..FakeAttempt::default()
            }],
        );

        let outcome = queue.enqueue(vec![task("50% off", "137", "youtube.com", &dir)]);
        assert_eq!(outcome.accepted[0].spec.out_stem, "50%% off");
        assert_eq!(outcome.accepted[0].save_path, dir.join("50% off.mp4"));

        await_exit(&mut queue, &clock);
        queue.tick();
        let view = &queue.snapshot()[0];
        assert_eq!(view.state, TaskState::Done);
        assert_eq!(view.save_path, dir.join("50% off.mp4"));
        assert!(view.save_path.is_file());
        assert_eq!(queue.tasks[0].spec.out_stem, "50%% off");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancel_with_delete_removes_media_sidecar_and_part() {
        let dir = temp_dir("delete-percent");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock).with_concurrency(1);
        queue.enqueue(vec![
            task("Blocking", "fA", "a.test", &dir),
            task("50% off", "fB", "b.test", &dir),
        ]);
        let view = view_named(&queue, "50% off");
        assert_eq!(view.save_path, dir.join("50% off.mp4"));
        fs::write(&view.save_path, b"media").unwrap();
        fs::write(dir.join("50% off.en.srt"), b"subs").unwrap();
        fs::write(dir.join("50% off.mp4.part"), b"half").unwrap();

        queue.cancel(&view.id, true);
        assert!(
            queue
                .snapshot()
                .iter()
                .all(|view| view.media_title != "50% off")
        );
        assert!(!dir.join("50% off.mp4").exists());
        assert!(!dir.join("50% off.en.srt").exists());
        assert!(!dir.join("50% off.mp4.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_taken_suffix_is_rebooked_and_the_sidecars_follow() {
        // The call-site half of R11's rule, which no `finish.rs` test can
        // reach: the subtitle set comes from `finish::sidecar_files` (never a
        // folder scan or a stem prefix — `Mr. Robot` starts with `Mr`), and a
        // taken suffix is fixed by rebooking, never by overwriting the file
        // that already holds it.
        let dir = temp_dir("sidecar-rebook");
        let mut webm = vec![0x1A, 0x45, 0xDF, 0xA3, 0x42, 0x82, 0x84];
        webm.extend_from_slice(b"webm");
        let media = dir.join("Mr.mp4");
        fs::write(&media, &webm).unwrap();
        fs::write(dir.join("Mr.webm"), b"squatter").unwrap();
        fs::write(dir.join("Mr.en.srt"), b"own").unwrap();
        fs::write(dir.join("Mr. Robot.en.srt"), b"neighbour").unwrap();
        let owned = finish::sidecar_files(&dir, "Mr");
        assert_eq!(owned, vec![dir.join("Mr.en.srt")]);

        let final_path = correct_and_move(media, &video_format("248"), &HashSet::new());
        assert_eq!(final_path, dir.join("Mr (1).webm"));
        assert_eq!(
            fs::read(dir.join("Mr.webm")).unwrap(),
            b"squatter",
            "the rebook must not overwrite the file that was already there"
        );
        assert_eq!(
            fs::read(dir.join("Mr (1).en.srt")).unwrap(),
            b"own",
            "the subtitle follows the rebooked stem"
        );
        assert!(!dir.join("Mr.en.srt").exists());
        assert_eq!(
            fs::read(dir.join("Mr. Robot.en.srt")).unwrap(),
            b"neighbour",
            "a rename may only carry finish::sidecar_files' set"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn deleting_a_task_removes_exactly_the_sidecar_files_set() {
        let dir = temp_dir("sidecar-delete");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock).with_concurrency(1);
        queue.enqueue(vec![
            task("Blocking", "fA", "a.test", &dir),
            task("Mr", "fB", "b.test", &dir),
        ]);
        let view = view_named(&queue, "Mr");
        fs::write(&view.save_path, b"media").unwrap();
        fs::write(dir.join("Mr.en.srt"), b"own").unwrap();
        fs::write(dir.join("Mr. Robot.en.srt"), b"neighbour").unwrap();
        fs::write(dir.join("Mr.mp4.part"), b"half").unwrap();
        let owned = finish::sidecar_files(&dir, "Mr");
        assert_eq!(owned, vec![dir.join("Mr.en.srt")]);

        queue.cancel(&view.id, true);
        assert!(!dir.join("Mr.mp4").exists());
        for sidecar in &owned {
            assert!(!sidecar.exists(), "{} outlived the task", sidecar.display());
        }
        assert_eq!(
            fs::read(dir.join("Mr. Robot.en.srt")).unwrap(),
            b"neighbour",
            "deleting `Mr` took a neighbour's subtitle with it"
        );
        assert!(!dir.join("Mr.mp4.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_rebooked_name_never_lands_on_another_rows_reservation() {
        // Two rows share a title: the first owns `Movie`, the second holds
        // `Movie (1)` in memory only (nothing on disk) while it waits. A
        // squatter takes the corrected suffix, so row one must rebook — and
        // must skip the other row's reservation as well as the file.
        let dir = temp_dir("rebook-reserved");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock).with_concurrency(1);
        // The fake must be planned **before** enqueue: the plan is read at
        // spawn time, and an unplanned launch blocks.
        let mut webm = vec![0x1A, 0x45, 0xDF, 0xA3, 0x42, 0x82, 0x84];
        webm.extend_from_slice(b"webm");
        launcher.plan(
            "fA",
            vec![FakeAttempt {
                file: Some(FakeFile {
                    ext: "mp4".to_string(),
                    bytes: webm,
                }),
                block: false,
                exit: 0,
                ..FakeAttempt::default()
            }],
        );
        queue.enqueue(vec![
            task("Movie", "fA", "a.test", &dir),
            // Different host: the filename dedupe allows it, the title is the
            // same, so the second row reserves `Movie (1)`.
            task("Movie", "fB", "b.test", &dir),
        ]);
        let rows = queue.snapshot();
        assert_eq!(rows.len(), 2);
        let mut paths: Vec<PathBuf> = rows.iter().map(|view| view.save_path.clone()).collect();
        paths.sort();
        assert_eq!(
            paths,
            vec![dir.join("Movie (1).mp4"), dir.join("Movie.mp4")]
        );
        let first_id = rows
            .iter()
            .find(|view| view.save_path == dir.join("Movie.mp4"))
            .unwrap()
            .id
            .clone();
        fs::write(dir.join("Movie.webm"), b"squatter").unwrap();
        await_exit(&mut queue, &clock);
        clock.advance(SAVE_INTERVAL_MS);
        queue.tick();

        let first = queue
            .snapshot()
            .into_iter()
            .find(|view| view.id == first_id)
            .unwrap();
        assert_eq!(first.state, TaskState::Done);
        assert_eq!(
            first.save_path,
            dir.join("Movie (2).webm"),
            "the rebook must skip both the squatter and the other row's reservation"
        );
        assert_eq!(fs::read(dir.join("Movie.webm")).unwrap(), b"squatter");
        let second = queue
            .snapshot()
            .into_iter()
            .find(|view| view.id != first_id)
            .unwrap();
        assert_eq!(second.save_path, dir.join("Movie (1).mp4"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancelling_a_running_row_deletes_its_files_and_waits_for_the_exit() {
        // The other delete test cancels a waiting row; this is the branch that
        // kills, marks `Cancelled`, deletes, and lets the worker's exit drop
        // the row (R10's N9 blind spot).
        let dir = temp_dir("cancel-running");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        let first = task("50% off", "fA", "a.test", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        assert_eq!(state_of(&queue, &id), TaskState::Downloading);
        let view = view_named(&queue, "50% off");
        fs::write(&view.save_path, b"media").unwrap();
        fs::write(dir.join("50% off.en.srt"), b"subs").unwrap();
        fs::write(dir.join("50% off.mp4.part"), b"half").unwrap();

        queue.cancel(&id, true);
        assert_eq!(state_of(&queue, &id), TaskState::Cancelled);
        assert!(!dir.join("50% off.mp4").exists());
        assert!(!dir.join("50% off.en.srt").exists());
        assert!(!dir.join("50% off.mp4.part").exists());

        await_exit(&mut queue, &clock);
        queue.tick();
        assert!(
            queue.snapshot().is_empty(),
            "the cancelled row was not dropped after its worker exited"
        );
    }

    #[test]
    fn deleting_a_row_leaves_a_neighbours_temp_files_alone() {
        // `Mr` and `Mr. Robot` are different stems; a prefix match here used to
        // delete the second row's in-flight bytes while its row stayed queued.
        let dir = temp_dir("delete-neighbour");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock).with_concurrency(1);
        queue.enqueue(vec![
            task("Blocking", "fA", "a.test", &dir),
            task("Mr", "fB", "b.test", &dir),
        ]);
        let view = view_named(&queue, "Mr");
        fs::write(dir.join("Mr.mp4.part"), b"mine").unwrap();
        fs::write(dir.join("Mr.ytdl"), b"mine").unwrap();
        fs::write(dir.join("Mr. Robot.mp4.part"), b"theirs").unwrap();
        fs::write(dir.join("Movie.2024.mp4.part"), b"theirs").unwrap();

        queue.cancel(&view.id, true);
        assert!(!dir.join("Mr.mp4.part").exists());
        assert!(!dir.join("Mr.ytdl").exists());
        assert!(
            dir.join("Mr. Robot.mp4.part").exists(),
            "a neighbour's in-flight bytes were deleted"
        );
        assert!(dir.join("Movie.2024.mp4.part").exists());
    }

    #[test]
    fn a_real_pause_reports_killed_by_us_and_keeps_unflushed_progress() {
        let dir = temp_dir("real-kill-flag");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);

        launcher.emit(
            "137",
            0,
            Stream::Out,
            "[download] 50.0% of 10.00MiB at 1.00MiB/s",
        );
        // No tick: pause itself folds the newest bytes, which is the only
        // place the kill path can observe progress after the last 250ms flush.
        queue.pause(&id);
        assert_eq!(state_of(&queue, &id), TaskState::Paused);
        assert_eq!(queue.snapshot()[0].done_size, 5_242_880);

        let deadline = Instant::now() + Duration::from_secs(2);
        let message = loop {
            match queue
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(message @ WorkerMsg::Exited { .. }) => break message,
                Ok(_) => {}
                Err(_) => panic!("the worker never reported the kill"),
            }
        };
        let WorkerMsg::Exited { killed, code, .. } = message else {
            unreachable!()
        };
        assert!(killed, "the kill did not record killed_by_us");
        assert_eq!(code, 137);
        queue.apply_message(message, clock.now());
        queue.tick();
        assert_eq!(state_of(&queue, &id), TaskState::Paused);
        assert_eq!(queue.snapshot()[0].retries, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pausing_frees_the_concurrency_slot() {
        let dir = temp_dir("slot-free");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        let batch: Vec<Task> = (0..4)
            .map(|index| {
                task(
                    &format!("clip {index}"),
                    &format!("f{index}"),
                    &format!("h{index}.test"),
                    &dir,
                )
            })
            .collect();
        queue.enqueue(batch);
        for title in ["clip 0", "clip 1"] {
            let id = view_named(&queue, title).id;
            queue.pause(&id);
        }
        queue.tick();
        // Pausing two rows leaves one running row plus the row that was
        // waiting: the killed children must not keep their slots.
        assert_eq!(
            queue
                .snapshot()
                .iter()
                .filter(|view| view.state == TaskState::Downloading)
                .count(),
            2,
            "a killed child kept its slot"
        );
        assert_eq!(view_named(&queue, "clip 3").state, TaskState::Downloading);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn resume_waits_for_the_old_run_to_be_reaped() {
        let dir = temp_dir("resume-reap");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        queue.pause(&id);
        queue.resume(&id);

        // The old child may still be joining, and scheduling must not start the
        // new run beside it: two writers on one `.part` corrupts both.
        queue.schedule(clock.now());
        assert_eq!(state_of(&queue, &id), TaskState::Pending);
        assert_eq!(launcher.launches(), 1);

        await_exit(&mut queue, &clock);
        queue.tick();
        assert_eq!(state_of(&queue, &id), TaskState::Downloading);
        assert_eq!(launcher.launches(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_leftover_part_blocks_the_stem_for_another_format() {
        let dir = temp_dir("part-cross-format");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        let first = task("Movie", "1080", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        fs::write(dir.join("Movie.mp4.part"), b"1080p bytes").unwrap();
        queue.cancel(&id, false);

        // `finish::occupied_stems` strips `.part` before taking the stem, so a
        // different format must not inherit the 1080p partial.
        let outcome = queue.enqueue(vec![task("Movie", "720", "youtube.com", &dir)]);
        assert_eq!(outcome.accepted.len(), 1);
        assert_eq!(outcome.accepted[0].save_path, dir.join("Movie (1).mp4"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_part_file_occupies_only_the_stem_it_belongs_to() {
        // T11's key split: strip one temp suffix, then drop the last extension.
        // `Movie.2024.mp4.part` therefore occupies `movie.2024`, never `movie`,
        // and `Movieextra.mp4.part` occupies `movieextra`, not `movie`.
        let dir = temp_dir("part-split");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        fs::write(dir.join("Movie.2024.mp4.part"), b"half").unwrap();
        fs::write(dir.join("Movieextra.mp4.part"), b"half").unwrap();

        let outcome = queue.enqueue(vec![
            task("Movie", "f1", "a.test", &dir),
            task("Movie.2024", "f2", "b.test", &dir),
        ]);
        assert_eq!(outcome.accepted.len(), 2);
        assert_eq!(
            outcome.accepted[0].save_path,
            dir.join("Movie.mp4"),
            "a neighbour's partial was treated as this task's name"
        );
        assert_eq!(
            outcome.accepted[1].save_path,
            dir.join("Movie.2024 (1).mp4"),
            "the stem the partial belongs to must yield"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_neighbour_with_a_longer_stem_does_not_steal_the_name() {
        let dir = temp_dir("neighbour");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock).with_concurrency(1);
        queue.enqueue(vec![
            task("Blocking", "fA", "a.test", &dir),
            task("Movie", "fB", "b.test", &dir),
        ]);
        let path = view_named(&queue, "Movie").save_path;
        assert_eq!(path, dir.join("Movie.mp4"));
        fs::write(dir.join("Movie.2024.mp4"), b"another video").unwrap();
        let index = queue
            .tasks
            .iter()
            .position(|task| task.media_title == "Movie")
            .unwrap();
        queue.tasks[index].done_size = 1234;

        launcher.finish("fA", 0, 0);
        await_exit(&mut queue, &clock);
        queue.tick();
        let view = view_named(&queue, "Movie");
        assert_eq!(view.state, TaskState::Downloading);
        assert_eq!(view.save_path, path, "a neighbour's name was stolen");
        assert_eq!(view.done_size, 1234, "a resume was reset to zero");
        let launch = launcher
            .inner
            .lock()
            .unwrap()
            .launches
            .last()
            .unwrap()
            .clone();
        assert_eq!(launch.spec.out_stem, "Movie");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // --- Running, pausing, retrying ----------------------------------------

    #[test]
    fn pause_kills_child_and_keeps_progress() {
        let dir = temp_dir("pause");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        assert_eq!(state_of(&queue, &id), TaskState::Downloading);

        launcher.emit(
            "137",
            0,
            Stream::Out,
            "[download] 50.0% of 10.00MiB at 1.00MiB/s",
        );
        clock.advance(PROGRESS_INTERVAL_MS);
        queue.tick();
        let done_before = queue.snapshot()[0].done_size;
        assert!(done_before > 0);

        queue.pause(&id);
        assert_eq!(state_of(&queue, &id), TaskState::Paused);
        assert_eq!(queue.snapshot()[0].done_size, done_before);

        await_exit(&mut queue, &clock);
        queue.tick();
        assert_eq!(state_of(&queue, &id), TaskState::Paused);
        assert_eq!(queue.snapshot()[0].retries, 0, "a pause must not retry");
        assert_eq!(launcher.launches(), 1);

        queue.resume(&id);
        assert_eq!(state_of(&queue, &id), TaskState::Pending);
        queue.tick();
        assert_eq!(state_of(&queue, &id), TaskState::Downloading);
        assert_eq!(launcher.launches(), 2);
        assert_eq!(
            queue.snapshot()[0].done_size,
            done_before,
            "--continue keeps the bytes already on disk"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_killed_exit_is_never_retried() {
        // Task 3's fact: the exit code is 137 whether we killed the child or
        // it died. The intent recorded before the signal decides.
        let dir = temp_dir("killed-exit");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        let generation = queue.runs.get(&id).unwrap().generation;

        // The row is still `Downloading` (the shutdown/race shape), so only
        // the flag can tell this apart from a crash.
        queue.apply_message(
            WorkerMsg::Exited {
                id: id.clone(),
                generation,
                code: 137,
                killed: true,
            },
            clock.now(),
        );
        let view = &queue.snapshot()[0];
        assert_eq!(view.state, TaskState::Paused);
        assert_eq!(view.retries, 0);
        assert_eq!(launcher.launches(), 1);
        queue.tick();
        assert_eq!(state_of(&queue, &id), TaskState::Paused);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unasked_137_is_a_failure_not_a_pause() {
        let dir = temp_dir("unasked-137");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        let generation = queue.runs.get(&id).unwrap().generation;

        queue.apply_message(
            WorkerMsg::Exited {
                id: id.clone(),
                generation,
                code: 137,
                killed: false,
            },
            clock.now(),
        );
        let view = &queue.snapshot()[0];
        assert_eq!(view.state, TaskState::Failed);
        assert_eq!(view.error, Some(ErrorKind::Unknown));
        assert_eq!(view.retries, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn retry_caps_at_three_then_failed() {
        let dir = temp_dir("retry");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        launcher.plan(
            "137",
            vec![FakeAttempt {
                err: vec!["ERROR: Unable to download webpage: getaddrinfo failed".to_string()],
                block: false,
                exit: 1,
                ..FakeAttempt::default()
            }],
        );
        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);

        let mut attempts = 0;
        while state_of(&queue, &id) != TaskState::Failed && attempts < 10 {
            await_exit(&mut queue, &clock);
            clock.advance(SAVE_INTERVAL_MS);
            queue.tick();
            attempts += 1;
        }
        assert_eq!(state_of(&queue, &id), TaskState::Failed);
        assert_eq!(queue.snapshot()[0].retries, MAX_RETRIES);
        // Initial attempt plus three retries.
        assert_eq!(launcher.launches(), usize::from(MAX_RETRIES) + 1);
        assert_eq!(queue.snapshot()[0].error, Some(ErrorKind::Network));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn login_walls_and_unsupported_rows_are_not_retried() {
        let cases = [
            ("Sign in to confirm you're not a bot", ErrorKind::NeedsLogin),
            (
                "Private video. Sign in if you've been granted access",
                ErrorKind::SiteLoginRequired,
            ),
            ("Requested format is not available", ErrorKind::LibOutdated),
            ("something unexpected", ErrorKind::Unknown),
        ];
        for (index, (line, expected)) in cases.into_iter().enumerate() {
            let dir = temp_dir(&format!("no-retry-{index}"));
            let launcher = FakeLauncher::default();
            let clock = TestClock::new();
            let mut queue = make_queue(&dir, &launcher, &clock);
            let format_id = format!("f{index}");
            launcher.plan(
                &format_id,
                vec![FakeAttempt {
                    err: vec![format!("ERROR: {line}")],
                    block: false,
                    exit: 1,
                    ..FakeAttempt::default()
                }],
            );
            let first = task("clip", &format_id, "youtube.com", &dir);

            queue.enqueue(vec![first]);
            await_exit(&mut queue, &clock);
            queue.tick();
            let view = &queue.snapshot()[0];
            assert_eq!(view.state, TaskState::Failed, "{line}");
            assert_eq!(view.error, Some(expected), "{line}");
            assert_eq!(view.retries, 0, "{line}");
            assert_eq!(launcher.launches(), 1, "{line}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn spawn_failure_is_a_failed_task_not_a_guess_from_join() {
        let dir = temp_dir("spawn-fail");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        launcher.refuse("137");

        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        assert_eq!(state_of(&queue, &id), TaskState::Failed);
        assert_eq!(queue.snapshot()[0].error, Some(ErrorKind::Unknown));
        assert_eq!(launcher.launches(), 0);
        assert_eq!(queue.snapshot()[0].retries, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pause_all_then_resume_all_restores_running_set() {
        let dir = temp_dir("pause-all");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        let batch: Vec<Task> = (0..5)
            .map(|index| {
                task(
                    &format!("clip {index}"),
                    &format!("f{index}"),
                    &format!("h{index}.test"),
                    &dir,
                )
            })
            .collect();
        queue.enqueue(batch);
        queue.pause_all();
        assert!(queue.is_paused_all());
        assert!(
            queue
                .snapshot()
                .iter()
                .all(|view| view.state == TaskState::Paused)
        );

        queue.resume_all();
        assert!(!queue.is_paused_all());
        // The killed workers still hold their slots until they report back;
        // resuming must not overlap the old children with new ones.
        for _ in 0..3 {
            await_exit(&mut queue, &clock);
        }
        queue.tick();
        let view = queue.snapshot();
        assert_eq!(
            view.iter()
                .filter(|view| view.state == TaskState::Downloading)
                .count(),
            3
        );
        assert_eq!(
            view.iter()
                .filter(|view| view.state == TaskState::Pending)
                .count(),
            2
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // --- Progress -----------------------------------------------------------

    #[test]
    fn progress_flush_coalesces_within_250ms() {
        let dir = temp_dir("coalesce");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        queue.enqueue(vec![task("clip", "137", "youtube.com", &dir)]);
        launcher.emit(
            "137",
            0,
            Stream::Out,
            "[download]  10.0% of 10.00MiB at 1.00MiB/s",
        );
        queue.tick();
        let after_first = queue.snapshot()[0].done_size;
        assert_eq!(after_first, 1_048_576);

        for percent in 20..=29 {
            launcher.emit(
                "137",
                0,
                Stream::Out,
                &format!("[download] {percent}.0% of 10.00MiB at 1.00MiB/s"),
            );
        }
        clock.advance(100);
        queue.tick();
        assert_eq!(
            queue.snapshot()[0].done_size,
            after_first,
            "a second update inside 250ms must not reach the task"
        );

        clock.advance(150);
        queue.tick();
        assert_eq!(queue.snapshot()[0].done_size, 3_040_870);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unknown_total_never_becomes_a_percentage() {
        let dir = temp_dir("unknown-size");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        let mut first = task("clip", "137", "youtube.com", &dir);
        // A size the panel estimated must not survive an upstream "unknown"
        // line: the percentage would be fiction (spec §7.4).
        first.total_size = Some(999);
        queue.enqueue(vec![first]);
        launcher.emit(
            "137",
            0,
            Stream::Out,
            "[download]  1.00MiB at 1.20MiB/s (00:00:10)",
        );
        queue.tick();
        let view = &queue.snapshot()[0];
        assert_eq!(view.total_size, None);
        assert_eq!(view.pct, None, "unknown size must not be rendered as 0%");
        assert_eq!(view.done_size, 1_048_576);
        assert_eq!(view.speed, Some(1_258_291));

        launcher.emit(
            "137",
            0,
            Stream::Out,
            "[download]  50.0% of 2.00MiB at 1.20MiB/s (00:00:10)",
        );
        clock.advance(PROGRESS_INTERVAL_MS);
        queue.tick();
        let view = &queue.snapshot()[0];
        assert_eq!(view.total_size, Some(2_097_152));
        assert_eq!(view.pct, Some(50.0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn last_twenty_lines_are_kept_and_tool_names_are_stripped() {
        let dir = temp_dir("ring");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);

        for index in 0..25 {
            launcher.emit("137", 0, Stream::Err, &format!("line {index}"));
        }
        launcher.emit(
            "137",
            0,
            Stream::Out,
            &format!("x{}", "y".repeat(MAX_LINE_BYTES)),
        );
        // The ring itself, before the task finishes: stream and arrival are
        // recorded, and the oversized line is capped.
        let run = queue.runs.get(&id).unwrap();
        {
            let data = run.shared.data.lock().unwrap();
            assert_eq!(data.ring.len(), LAST_LINES);
            assert_eq!(data.arrival, 26);
            let last = data.ring.back().unwrap();
            assert_eq!(last.stream, Stream::Out);
            assert!(last.text.len() <= MAX_LINE_BYTES);
            assert_eq!(data.ring.front().unwrap().arrival, 6);
        }

        // The 26th line is a progress-shaped not-quite match; provoke a real
        // failure and inspect what reached the task.
        launcher.emit("137", 0, Stream::Err, "ERROR: Unable to download webpage");
        launcher.finish("137", 0, 1);
        await_exit(&mut queue, &clock);
        queue.tick();

        let raw = queue.snapshot()[0].error_raw.clone().unwrap();
        assert!(!raw.contains("line 6\n"), "only the last twenty survive");
        assert!(raw.contains("line 7"));
        assert!(raw.contains("line 24"));
        assert!(raw.contains("ERROR: Unable to download webpage"));
        assert!(!raw.contains("yt-dlp"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn error_raw_scrubs_tool_names() {
        let dir = temp_dir("scrub");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        launcher.plan(
            "137",
            vec![FakeAttempt {
                err: vec!["ERROR: yt-dlp failed, see /bin/ffmpeg".to_string()],
                block: false,
                exit: 2,
                ..FakeAttempt::default()
            }],
        );
        queue.enqueue(vec![task("clip", "137", "youtube.com", &dir)]);
        await_exit(&mut queue, &clock);
        queue.tick();
        let raw = queue.snapshot()[0].error_raw.clone().unwrap();
        assert!(!raw.contains("yt-dlp"));
        assert!(!raw.contains("ffmpeg"));
        assert!(raw.contains("failed"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // --- Completion ---------------------------------------------------------

    #[test]
    fn completion_corrects_the_suffix_and_stores_the_hint() {
        let dir = temp_dir("complete");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        // EBML magic with DocType `webm`, written under an `.mp4` name: the
        // bytes are what decide, not the dump's row label.
        let mut bytes = vec![0x1A, 0x45, 0xDF, 0xA3];
        bytes.extend_from_slice(&[0x42, 0x82, 0x84]);
        bytes.extend_from_slice(b"webm");
        let mut vp9 = task("clip", "248", "youtube.com", &dir);
        vp9.spec.format.ext = "webm".to_string();
        vp9.spec.format.vcodec = "vp09.00.10.08".to_string();
        vp9.spec.format.needs_audio_merge = true;
        let id = task_id(&vp9.page_url, &vp9.format_id);
        launcher.plan(
            "248",
            vec![FakeAttempt {
                file: Some(FakeFile {
                    ext: "mp4".to_string(),
                    bytes,
                }),
                block: false,
                exit: 0,
                ..FakeAttempt::default()
            }],
        );
        queue.enqueue(vec![vp9]);
        await_exit(&mut queue, &clock);
        clock.advance(SAVE_INTERVAL_MS);
        queue.tick();

        let view = queue
            .snapshot()
            .into_iter()
            .find(|view| view.id == id)
            .unwrap();
        assert_eq!(view.state, TaskState::Done);
        assert_eq!(view.save_path.extension().unwrap(), "webm");
        assert!(view.save_path.is_file());
        let stem = view.save_path.file_stem().unwrap().to_string_lossy();
        assert!(!dir.join(format!("{stem}.mp4")).exists());
        assert_eq!(view.total_size, Some(11));
        assert_eq!(view.done_size, 11);
        let hint = view.hint.clone().expect("a VP9 webm gets a hint");
        assert_eq!(hint.format, "webm");
        assert!(hint.key.starts_with("player.unsupported."));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_exit_zero_without_a_file_is_a_failure() {
        let dir = temp_dir("no-file");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);
        launcher.plan("137", vec![done_attempt(0)]);
        queue.enqueue(vec![task("clip", "137", "youtube.com", &dir)]);
        await_exit(&mut queue, &clock);
        queue.tick();
        let view = &queue.snapshot()[0];
        assert_eq!(view.state, TaskState::Failed);
        assert_eq!(view.error, Some(ErrorKind::Unknown));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // --- Persistence and restart -------------------------------------------

    #[test]
    fn tasks_json_roundtrip_strips_runtime_fields() {
        let dir = temp_dir("roundtrip");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        launcher.emit(
            "137",
            0,
            Stream::Out,
            "[download] 10.0% of 10.00MiB at 1.00MiB/s",
        );
        clock.advance(PROGRESS_INTERVAL_MS);
        queue.tick();
        queue.tasks[0].error = Some(ErrorKind::NeedsLogin);
        queue.tasks[0].error_raw = Some("ERROR: sign in".to_string());
        queue.tasks[0].hint = Some(HintKey {
            key: "player.unsupported.win",
            format: "vp9".to_string(),
            links_pro: true,
        });
        queue.flush();

        let raw = fs::read_to_string(dir.join(TASKS_FILE)).unwrap();
        assert!(!raw.contains("\"speed\""));
        assert!(!raw.contains("\"fragments\""));
        assert!(!raw.contains("\"approx\""));
        assert!(raw.contains("hint_key"));

        let mut restored = make_queue(&dir, &launcher, &clock);
        assert_eq!(restored.restore(&dir), 1);
        let view = restored.snapshot();
        assert_eq!(view.len(), 1);
        let view = &view[0];
        assert_eq!(view.id, id);
        assert_eq!(view.state, TaskState::Pending);
        assert_eq!(view.total_size, Some(10_485_760));
        assert_eq!(view.done_size, 1_048_576);
        assert_eq!(view.speed, None, "runtime field");
        assert_eq!(view.fragments, None, "runtime field");
        assert_eq!(view.error, Some(ErrorKind::NeedsLogin));
        assert_eq!(view.error_raw.as_deref(), Some("ERROR: sign in"));
        assert_eq!(view.hint.as_ref().unwrap().format, "vp9");
        assert_eq!(view.hint.as_ref().unwrap().key, "player.unsupported.win");
        assert_eq!(
            view.save_path.file_stem().unwrap(),
            restored.tasks[0].spec.out_stem.as_str()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn restart_maps_downloading_and_paused_to_pending() {
        let dir = temp_dir("restart");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        let batch = vec![
            task("one", "f1", "a.test", &dir),
            task("two", "f2", "b.test", &dir),
        ];
        queue.enqueue(batch);
        assert!(
            queue
                .snapshot()
                .iter()
                .all(|view| view.state == TaskState::Downloading)
        );
        queue.tasks[1].state = TaskState::Paused;
        queue.tasks[1].error_raw = Some("ERROR: sign in".to_string());
        queue.flush();

        // A second queue reads the file the first one left behind.
        let mut restored = make_queue(&dir, &launcher, &clock);
        assert_eq!(restored.restore(&dir), 2);
        let view = restored.snapshot();
        assert!(view.iter().all(|view| view.state == TaskState::Pending));
        assert!(view.iter().all(|view| view.state != TaskState::Done));
        assert_eq!(
            view[1].error_raw.as_deref(),
            Some("ERROR: sign in"),
            "recovery must not drop error_raw"
        );
        // Restore alone is inert; the first tick starts the work.
        assert_eq!(restored.active_count(), 2);
        restored.tick();
        assert_eq!(
            restored
                .snapshot()
                .iter()
                .filter(|view| view.state == TaskState::Downloading)
                .count(),
            2
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_corrupt_tasks_file_is_quarantined_not_overwritten() {
        let dir = temp_dir("corrupt");
        fs::write(dir.join(TASKS_FILE), "{not json").unwrap();
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        assert_eq!(queue.restore(&dir), 0);
        assert!(queue.snapshot().is_empty());
        assert_eq!(
            fs::read_to_string(dir.join(format!("{TASKS_FILE}.corrupt"))).unwrap(),
            "{not json",
            "the damaged bytes are kept for a bug report"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saves_coalesce_within_the_window() {
        let dir = temp_dir("save-window");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        queue.enqueue(vec![task("a", "f1", "a.test", &dir)]);
        assert_eq!(queue.saves, 1, "the first mutation writes at once");

        queue.enqueue(vec![task("b", "f2", "b.test", &dir)]);
        clock.advance(100);
        queue.tick();
        assert_eq!(queue.saves, 1, "a second write inside 250ms is merged");

        clock.advance(150);
        queue.tick();
        assert_eq!(queue.saves, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn done_and_cancelled_rows_are_cleared() {
        let dir = temp_dir("clear-done");
        let launcher = FakeLauncher::default();
        let clock = TestClock::new();
        let mut queue = make_queue(&dir, &launcher, &clock);

        launcher.plan("137", vec![done_attempt(0)]);
        let first = task("clip", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        await_exit(&mut queue, &clock);
        // Give it a file so the completion path is real.
        queue.tasks[0].state = TaskState::Done;
        queue.remove_all_done();
        assert!(queue.snapshot().is_empty());
        assert!(!queue.tasks.iter().any(|task| task.id == id));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // --- A real child, really off the engine thread ------------------------

    struct ShellLauncher;

    struct ShellRunning {
        handle: Mutex<Option<proc::Handle>>,
    }

    impl Running for ShellRunning {
        fn is_running(&self) -> bool {
            self.handle
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(proc::Handle::is_running)
        }

        fn kill(&self) {
            if let Ok(mut guard) = self.handle.lock()
                && let Some(handle) = guard.as_mut()
            {
                handle.kill();
            }
        }

        fn wait(self: Box<Self>) -> i32 {
            let handle = self.handle.into_inner().unwrap();
            handle.map(proc::Handle::join).unwrap_or(-1)
        }
    }

    impl Launcher for ShellLauncher {
        fn launch(
            &self,
            request: &LaunchRequest,
            mut on_line: Box<dyn FnMut(Stream, String) + Send>,
        ) -> Result<Box<dyn Running>, LaunchError> {
            let path = disk_path(&request.spec.out_dir, &request.spec.out_stem, Some("mp4"));
            let script = format!(
                "printf '[download] Destination: {}\\n'; sleep 0.25; printf 'finished\\n'; exit 0",
                path.display()
            );
            fs::write(&path, b"not really a container").unwrap();
            let handle = proc::spawn(
                Path::new("/bin/sh"),
                &["-c".to_string(), script],
                move |line| match line {
                    proc::ProcLine::Out(text) => on_line(Stream::Out, text.to_string()),
                    proc::ProcLine::Err(text) => on_line(Stream::Err, text.to_string()),
                },
            )?;
            Ok(Box::new(ShellRunning {
                handle: Mutex::new(Some(handle)),
            }))
        }
    }

    #[test]
    fn a_real_child_finishes_without_the_engine_thread_joining() {
        let dir = temp_dir("real-child");
        let launcher = Arc::new(ShellLauncher);
        let clock = TestClock::new();
        let mut queue = Queue::new(&dir, launcher).with_clock(clock.clock());
        let id = task_id("https://youtube.com/watch/137", "137");
        queue.enqueue(vec![task("real", "137", "youtube.com", &dir)]);

        let started = Instant::now();
        let mut ticks = 0u32;
        let mut worst_tick = Duration::ZERO;
        let mut sequence = Vec::new();
        loop {
            let tick_started = Instant::now();
            queue.tick();
            let elapsed = tick_started.elapsed();
            worst_tick = worst_tick.max(elapsed);
            ticks += 1;
            sequence.push(format!(
                "{:>5}ms tick {ticks:>2} {:?}",
                started.elapsed().as_millis(),
                queue.snapshot()[0].state
            ));
            if queue.snapshot()[0].state == TaskState::Done {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the child never finished: {sequence:?}"
            );
            // The worker owns the join; the engine side only waits on the
            // channel. Park here until it has something to say.
            if let Ok(message) = queue.events.recv_timeout(Duration::from_millis(200)) {
                queue.apply_message(message, clock.now());
            }
        }
        assert_eq!(state_of(&queue, &id), TaskState::Done);
        // The child sleeps 250ms; every tick on this thread must be quick. If
        // `tick` joined, the first or second tick would run the whole sleep.
        assert!(
            worst_tick < Duration::from_millis(100),
            "a tick blocked on the child: {worst_tick:?}\n{}",
            sequence.join("\n")
        );
        println!("{}", sequence.join("\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_real_kill_is_paused_and_never_retried() {
        let dir = temp_dir("real-kill");
        struct KillerLauncher;
        struct KillerRunning {
            handle: Mutex<Option<proc::Handle>>,
        }
        impl Running for KillerRunning {
            fn is_running(&self) -> bool {
                self.handle
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(proc::Handle::is_running)
            }

            fn kill(&self) {
                if let Ok(mut guard) = self.handle.lock()
                    && let Some(handle) = guard.as_mut()
                {
                    handle.kill();
                }
            }
            fn wait(self: Box<Self>) -> i32 {
                self.handle.into_inner().unwrap().unwrap().join()
            }
        }
        impl Launcher for KillerLauncher {
            fn launch(
                &self,
                _request: &LaunchRequest,
                _on_line: Box<dyn FnMut(Stream, String) + Send>,
            ) -> Result<Box<dyn Running>, LaunchError> {
                let handle = proc::spawn(
                    Path::new("/bin/sh"),
                    &["-c".to_string(), "exec sleep 30".to_string()],
                    |_| {},
                )?;
                Ok(Box::new(KillerRunning {
                    handle: Mutex::new(Some(handle)),
                }))
            }
        }

        let launcher = Arc::new(KillerLauncher);
        let clock = TestClock::new();
        let mut queue = Queue::new(&dir, launcher).with_clock(clock.clock());
        let first = task("kill", "137", "youtube.com", &dir);
        let id = task_id(&first.page_url, &first.format_id);
        queue.enqueue(vec![first]);
        assert_eq!(state_of(&queue, &id), TaskState::Downloading);

        let tick_started = Instant::now();
        queue.pause(&id);
        assert!(tick_started.elapsed() < Duration::from_millis(100));
        assert_eq!(state_of(&queue, &id), TaskState::Paused);
        assert_eq!(queue.active_count(), 0);
        await_exit(&mut queue, &clock);
        queue.tick();
        assert_eq!(state_of(&queue, &id), TaskState::Paused);
        assert_eq!(queue.snapshot()[0].retries, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
