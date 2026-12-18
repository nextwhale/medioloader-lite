// SPDX-License-Identifier: GPL-3.0-only
//! Child processes for media metadata and downloads: streaming a child's
//! stdout/stderr line by line, stopping it on request, and collecting a
//! one-shot run under a deadline (spec §7.4, §15-S1).
//!
//! Every child is started in a process group of its own, and killing one
//! kills that group: the media resolver forks the muxing tool, and a paused
//! download must not leave the child's child writing the same `.part`
//! (spec §7.5). A descendant that puts itself in a new group (`setsid`)
//! escapes that, and is the one thing that can keep [`Handle::join`] — or
//! [`run`]'s final drain — waiting.
//!
//! The two reader threads call `on_line` directly, one line at a time, each
//! stream in order. They deliberately do no engine-thread work: the callback
//! must stay cheap and UI-free, and a caller that needs the engine thread
//! posts back there itself (spec §7.4's 250ms progress merging). That keeps
//! this runner usable under plain `cargo test`, where no engine loop is
//! running to execute such a post.
//!
//! Lines are split on `\n` only, so every caller that runs the media resolver
//! must pass `--newline`; without it the progress bar is rewritten in place
//! with bare `\r` and the whole download arrives as one line at EOF — the
//! task would sit at 0% and then jump, with no error (spec §7.3).
//!
//! A stream that fails to read is reported through `log::warn!` (the app
//! initialises `env_logger` in `main`) and ends that stream only; the other
//! one keeps going. Read errors are otherwise indistinguishable from a
//! normal EOF, so the warning is the only trace they leave.

use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How often [`run`] reaps a still-running child while waiting.
const WAIT_POLL: Duration = Duration::from_millis(10);

/// One line a child wrote: stdout or stderr, without the line ending.
/// The text is borrowed for the duration of the [`spawn`] callback only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcLine<'a> {
    Out(&'a str),
    Err(&'a str),
}

/// What a finished [`run`] produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOut {
    /// The exit code, or `128 + signal` when the child was killed on Unix.
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Why a [`run`] produced no output, or a [`spawn`] produced no [`Handle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcError {
    /// The child could not be started. The text is the OS reason only, never
    /// the command path: the bundled binaries' names must not reach the UI
    /// (spec §7.2), and Task 10 puts this text straight into a task's error.
    Spawn(String),
    /// The child was running but its wait status could not be read.
    Wait(String),
    /// The deadline passed and the child's process group was killed.
    Timeout,
}

impl fmt::Display for ProcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(reason) => write!(f, "could not start the child process: {reason}"),
            Self::Wait(reason) => write!(f, "could not read the child's exit status: {reason}"),
            Self::Timeout => f.write_str("the child process ran past its deadline"),
        }
    }
}

impl std::error::Error for ProcError {}

/// A running child whose output lines are delivered to a callback.
///
/// Drop does not stop the child; call [`Handle::kill`] and [`Handle::join`]
/// — that is what a paused or cancelled download does (spec §7.5).
pub struct Handle {
    child: Mutex<Option<Child>>,
    pid: Option<u32>,
    stdout: Option<JoinHandle<()>>,
    stderr: Option<JoinHandle<()>>,
}

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handle")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// Runs `program` to completion, collecting stdout/stderr separately.
///
/// Lines arrive on `\n` only, so the `--newline` precondition in [`spawn`]
/// applies here too.
///
/// Once `timeout` passes, the child's whole process group is killed and the
/// child is reaped before [`ProcError::Timeout`] is returned: no orphan of
/// the child itself is left behind. The deadline bounds the child, not the
/// drain — `run` still waits for both readers to see EOF, so a descendant
/// that left the process group while holding the pipes open can keep `run`
/// past its deadline. Run it from a background task, never on the engine
/// thread.
pub fn run(program: &Path, args: &[String], timeout: Duration) -> Result<RunOut, ProcError> {
    let mut child = command(program, args).spawn().map_err(|error| {
        log::warn!("proc: could not start {}: {error}", program.display());
        ProcError::Spawn(error.to_string())
    })?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let out_reader = thread::spawn(move || read_all("stdout", stdout));
    let err_reader = thread::spawn(move || read_all("stderr", stderr));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(WAIT_POLL),
            Ok(None) => break None,
            Err(error) => {
                log::warn!(
                    "proc: could not read {}'s status: {error}",
                    program.display()
                );
                stop(&mut child);
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(ProcError::Wait(error.to_string()));
            }
        }
    };

    let Some(status) = status else {
        stop(&mut child);
        let _ = out_reader.join();
        let _ = err_reader.join();
        return Err(ProcError::Timeout);
    };

    Ok(RunOut {
        code: exit_code(status),
        stdout: out_reader.join().unwrap_or_default(),
        stderr: err_reader.join().unwrap_or_default(),
    })
}

/// Starts `program` and streams its output lines to `on_line`.
///
/// Lines are split on `\n` only (a trailing `\r` is dropped), so a caller
/// running the media resolver must pass `--newline`; without it the resolver
/// redraws its progress with bare `\r`, nothing is delivered until EOF, and
/// the task sits at 0% with no error (spec §7.3).
///
/// Each stream gets its own reader thread and keeps its own order; lines from
/// stdout and stderr may interleave in any order. `on_line` runs on a reader
/// thread and is serialized by an internal lock, so it must neither block nor
/// touch UI state directly (spec §7.4). A stream that fails to read is logged
/// at warn level and ends that stream; the other one keeps going.
///
/// [`Handle::join`] waits for both readers to see EOF. A descendant that left
/// the process group keeps its end of the pipe open, and [`Handle::kill`]
/// cannot reach it, so `join` can block indefinitely: **never join on the
/// engine thread** — hand the [`Handle`] to a background task.
pub fn spawn(
    program: &Path,
    args: &[String],
    on_line: impl FnMut(ProcLine<'_>) + Send + 'static,
) -> Result<Handle, ProcError> {
    let mut child = command(program, args).spawn().map_err(|error| {
        log::warn!("proc: could not start {}: {error}", program.display());
        ProcError::Spawn(error.to_string())
    })?;

    let pid = child.id();
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let on_line = Arc::new(Mutex::new(on_line));
    let out_reader = read_lines(stdout, false, Arc::clone(&on_line));
    let err_reader = read_lines(stderr, true, on_line);

    Ok(Handle {
        child: Mutex::new(Some(child)),
        pid: Some(pid),
        stdout: Some(out_reader),
        stderr: Some(err_reader),
    })
}

impl Handle {
    /// Asks the child's process group to stop. On Unix the child leads that
    /// group, so the signal also takes the muxing tool it forked, as long as
    /// that tool stayed in the group (spec §7.5: a killed child is a paused
    /// task). Windows goes through `taskkill /F /T`. Nothing is signalled
    /// once the child has been reaped — its pid, and with it the group id, is
    /// then free for reuse — so calling this twice, or after the child exited
    /// on its own, is a no-op.
    pub fn kill(&mut self) {
        let mut guard = self
            .child
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(child) = guard.as_mut() else {
            return;
        };
        if !matches!(child.try_wait(), Ok(None)) {
            // Exited and reaped, or its status could not be read: either way
            // the pgid may already belong to somebody else.
            return;
        }
        kill_child(child);
    }

    /// Whether the child is still alive. Reaps it once it has exited, so
    /// this doubles as the cheap "has it finished?" check.
    pub fn is_running(&self) -> bool {
        let mut guard = self
            .child
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        match guard.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Waits for the child to exit, drains both readers and returns its exit
    /// code (`128 + signal` for a signalled Unix child, `-1` when its status
    /// could not be read — a child that never started is an [`Err`] from
    /// [`spawn`], not a `Handle`).
    ///
    /// Blocking and potentially open-ended: see [`spawn`] for the EOF
    /// condition. Never call it on the engine thread.
    pub fn join(self) -> i32 {
        let child = self
            .child
            .into_inner()
            .unwrap_or_else(|poison| poison.into_inner());
        let code = match child {
            Some(mut child) => child.wait().map(exit_code).unwrap_or_else(|error| {
                log::warn!("proc: could not read the child's status: {error}");
                -1
            }),
            None => -1,
        };
        if let Some(reader) = self.stdout {
            let _ = reader.join();
        }
        if let Some(reader) = self.stderr {
            let _ = reader.join();
        }
        code
    }
}

fn command(program: &Path, args: &[String]) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    set_process_group(&mut command);
    hide_console(&mut command);
    command
}

fn read_all(label: &str, mut stream: impl Read) -> String {
    let mut bytes = Vec::new();
    if let Err(error) = stream.read_to_end(&mut bytes) {
        log::warn!("proc: reading the child's {label} stopped after {error}");
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn read_lines(
    stream: impl Read + Send + 'static,
    is_stderr: bool,
    on_line: Arc<Mutex<impl FnMut(ProcLine<'_>) + Send + 'static>>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match reader.read_until(b'\n', &mut bytes) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) => {
                    log::warn!(
                        "proc: reading the child's {} stopped after {error}",
                        stream_label(is_stderr)
                    );
                    break;
                }
            }
            if bytes.last() == Some(&b'\n') {
                bytes.pop();
            }
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            let text = String::from_utf8_lossy(&bytes);
            let line = if is_stderr {
                ProcLine::Err(&text)
            } else {
                ProcLine::Out(&text)
            };
            on_line.lock().unwrap_or_else(|poison| poison.into_inner())(line);
        }
    })
}

fn stream_label(is_stderr: bool) -> &'static str {
    if is_stderr { "stderr" } else { "stdout" }
}

fn stop(child: &mut Child) {
    kill_child(child);
    let _ = child.wait();
}

fn exit_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    status.code().unwrap_or(-1)
}

/// Stops a child together with everything it forked.
#[cfg(windows)]
fn kill_child(child: &mut Child) {
    let mut command = Command::new("taskkill");
    command.args(["/F", "/T", "/PID", &child.id().to_string()]);
    hide_console(&mut command);
    let _ = command.status();
    let _ = child.kill();
}

/// Stops a child together with everything it forked: [`command`] put it in a
/// process group of its own, so its pid is that group's id and `killpg` also
/// takes the muxing tool it spawned — a plain [`Child::kill`] would leave
/// that grandchild writing the paused task's `.part` (spec §7.5).
///
/// `libc` was already in the tree through the platform crates, so this adds
/// no new licence surface.
#[cfg(unix)]
fn kill_child(child: &mut Child) {
    let pgid = child.id() as i32;
    // SAFETY: the group is one this process created; the caller only gets
    // here while the child is unreaped, so the id cannot be recycled yet.
    let signalled = unsafe { libc::killpg(pgid, libc::SIGKILL) } == 0;
    if !signalled {
        // An empty group (the leader already died) or a refused signal:
        // fall back to the plain child kill.
        let _ = child.kill();
    }
}

#[cfg(not(any(windows, unix)))]
fn kill_child(child: &mut Child) {
    let _ = child.kill();
}

/// Puts a child in its own process group so [`kill_child`] can take the tree.
#[cfg(unix)]
fn set_process_group(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    // `0`: the child becomes the group leader, so its pid is its group id.
    command.process_group(0);
}

#[cfg(not(unix))]
fn set_process_group(_command: &mut Command) {}

#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_command: &mut Command) {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn sh() -> &'static Path {
        Path::new("/bin/sh")
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    /// A temp file name this test run can hand a pid back through.
    fn pid_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "medioloader-proc-{}-{name}.pid",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    /// The process group id of `pid`, or `None` when it is gone.
    fn pgid_of(pid: &str) -> Option<u32> {
        let output = std::process::Command::new("ps")
            .args(["-o", "pgid=", "-p", pid])
            .stderr(std::process::Stdio::null())
            .output()
            .expect("ps runs");
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout).trim().parse().ok()
    }

    /// Whether some process still answers to `pid`.
    fn pid_alive(pid: &str) -> bool {
        pgid_of(pid).is_some()
    }

    /// The pid a script wrote into `path`, waiting up to `within`.
    fn wait_for_pid(path: &Path, within: Duration) -> String {
        let deadline = Instant::now() + within;
        loop {
            let pid = std::fs::read_to_string(path)
                .unwrap_or_default()
                .trim()
                .to_owned();
            if !pid.is_empty() {
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "{} never held a pid within {within:?}",
                path.display()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Kills whatever a test started, including on its panic path.
    struct Guard {
        group: Option<u32>,
        pid: Option<u32>,
        file: Option<PathBuf>,
    }

    impl Guard {
        fn for_handle(handle: &Handle) -> Self {
            Self {
                group: handle.pid,
                pid: None,
                file: None,
            }
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: only ids this test spawned are signalled.
            unsafe {
                if let Some(group) = self.group {
                    libc::killpg(group as i32, libc::SIGKILL);
                }
                if let Some(pid) = self.pid {
                    libc::kill(pid as i32, libc::SIGKILL);
                }
            }
            if let Some(file) = &self.file {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    #[test]
    fn spawn_streams_two_hundred_lines_in_order() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let handle = spawn(
            sh(),
            &args(&[
                "-c",
                "i=0; while [ $i -lt 200 ]; do echo $i; i=$((i+1)); done",
            ]),
            move |line| {
                if let ProcLine::Out(text) = line {
                    sink.lock().unwrap().push(text.to_owned());
                }
            },
        )
        .unwrap();
        assert_eq!(handle.join(), 0);
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 200);
        for (expected, actual) in lines.iter().enumerate() {
            assert_eq!(actual, &expected.to_string());
        }
    }

    #[test]
    fn kill_then_join_returns_within_a_second_with_nonzero_code() {
        let mut handle = spawn(sh(), &args(&["-c", "exec sleep 30"]), |_| {}).unwrap();
        assert!(handle.is_running());
        handle.kill();
        // A second kill must be a no-op rather than a panic.
        handle.kill();
        let started = Instant::now();
        let code = handle.join();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "join took {:?}",
            started.elapsed()
        );
        assert_ne!(code, 0);
    }

    #[test]
    fn kill_takes_the_whole_process_group() {
        // The shape of a real download: the resolver forks the muxing tool,
        // and both write to the same `.part`, so a paused task must not leave
        // a grandchild behind (spec §7.3, §7.5).
        let file = pid_file("group");
        let script = format!("sleep 300 & echo $! > '{}'; wait", file.display());
        let mut handle = spawn(sh(), &args(&["-c", &script]), |_| {}).unwrap();
        let mut guard = Guard::for_handle(&handle);
        guard.file = Some(file.clone());
        let grandchild = wait_for_pid(&file, Duration::from_secs(5));
        guard.pid = Some(grandchild.parse().expect("a numeric pid"));
        assert!(pid_alive(&grandchild), "grandchild {grandchild} never ran");
        // The child leads its own group and the background job inherited it;
        // that shared group id is the mechanism `kill_child` signals.
        assert_eq!(
            pgid_of(&grandchild),
            handle.pid,
            "the grandchild left the child's process group"
        );
        handle.kill();
        let deadline = Instant::now() + Duration::from_secs(2);
        while pid_alive(&grandchild) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !pid_alive(&grandchild),
            "grandchild {grandchild} survived kill()"
        );
        assert_ne!(handle.join(), 0);
    }

    #[test]
    fn kill_after_reap_leaves_the_group_alone() {
        // Once reaped, the pid — and with it the group id — is free for
        // reuse, so `kill` must refuse to signal it; the grandchild left in
        // the group survives and is cleaned up by the guard. This is also
        // the shape the join docs warn about: the readers see EOF only when
        // that survivor lets go of the pipe.
        let file = pid_file("reaped");
        let script = format!("sleep 30 & echo $! > '{}'; exit 0", file.display());
        let mut handle = spawn(sh(), &args(&["-c", &script]), |_| {}).unwrap();
        let mut guard = Guard::for_handle(&handle);
        guard.group = None; // `kill` is under test; do not mask it on drop
        guard.file = Some(file.clone());
        let grandchild = wait_for_pid(&file, Duration::from_secs(5));
        let grandchild_pid: i32 = grandchild.parse().expect("a numeric pid");
        guard.pid = Some(grandchild_pid as u32);
        let deadline = Instant::now() + Duration::from_secs(2);
        while handle.is_running() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!handle.is_running(), "the child was never reaped");
        handle.kill();
        assert!(
            pid_alive(&grandchild),
            "kill() signalled a group after its child was reaped"
        );
        // Release the pipe the survivor holds, then let join drain it.
        // SAFETY: the pid is this test's own grandchild.
        unsafe { libc::kill(grandchild_pid, libc::SIGKILL) };
        assert_eq!(handle.join(), 0);
    }

    #[test]
    fn run_times_out_and_leaves_no_child_behind() {
        let file = pid_file("run-timeout");
        let script = format!("echo $$ > '{}'; exec sleep 30", file.display());
        let error = run(sh(), &args(&["-c", &script]), Duration::from_millis(300)).unwrap_err();
        assert_eq!(error, ProcError::Timeout);
        let pid = wait_for_pid(&file, Duration::from_secs(2));
        let _ = std::fs::remove_file(&file);
        assert!(!pid_alive(&pid), "child {pid} is still alive");
    }

    #[test]
    fn stdout_and_stderr_land_in_their_own_variant() {
        let out = Arc::new(Mutex::new(Vec::new()));
        let err = Arc::new(Mutex::new(Vec::new()));
        let (out_sink, err_sink) = (Arc::clone(&out), Arc::clone(&err));
        let handle = spawn(
            sh(),
            &args(&["-c", "printf 'o1\\no2\\n'; printf 'e1\\ne2\\n' >&2"]),
            move |line| match line {
                ProcLine::Out(text) => out_sink.lock().unwrap().push(text.to_owned()),
                ProcLine::Err(text) => err_sink.lock().unwrap().push(text.to_owned()),
            },
        )
        .unwrap();
        assert_eq!(handle.join(), 0);
        assert_eq!(*out.lock().unwrap(), vec!["o1", "o2"]);
        assert_eq!(*err.lock().unwrap(), vec!["e1", "e2"]);
    }

    #[test]
    fn carriage_returns_are_trimmed_from_line_ends() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let handle = spawn(
            sh(),
            &args(&["-c", "printf 'a\\r\\nb\\r\\n'"]),
            move |line| {
                if let ProcLine::Out(text) = line {
                    sink.lock().unwrap().push(text.to_owned());
                }
            },
        )
        .unwrap();
        assert_eq!(handle.join(), 0);
        assert_eq!(*lines.lock().unwrap(), vec!["a", "b"]);
    }

    #[test]
    fn join_after_is_running_reaped_still_reports_the_code() {
        let handle = spawn(sh(), &args(&["-c", "exit 0"]), |_| {}).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while handle.is_running() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(handle.join(), 0);
    }

    #[test]
    fn run_collects_output_and_exit_code() {
        let out = run(
            sh(),
            &args(&["-c", "printf 'hello\\n'; printf 'oops\\n' >&2; exit 3"]),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(out.code, 3);
        assert_eq!(out.stdout, "hello\n");
        assert_eq!(out.stderr, "oops\n");
    }

    #[test]
    fn run_reports_spawn_failure_without_leaking_the_path() {
        let error = run(
            Path::new("/nonexistent/medioloader-proc-test"),
            &[],
            Duration::from_secs(1),
        )
        .unwrap_err();
        let ProcError::Spawn(reason) = &error else {
            panic!("run must report Spawn, got {error:?}");
        };
        assert!(!reason.contains('/'), "the reason leaked a path: {reason}");
        assert!(
            !reason.contains("medioloader-proc-test"),
            "the reason leaked the binary name: {reason}"
        );
    }

    #[test]
    fn spawn_reports_a_child_that_never_started() {
        let error = spawn(Path::new("/nonexistent/medioloader-proc-test"), &[], |_| {})
            .expect_err("a missing binary cannot yield a Handle");
        let ProcError::Spawn(reason) = &error else {
            panic!("spawn must report Spawn, got {error:?}");
        };
        assert!(!reason.contains('/'), "the reason leaked a path: {reason}");
        assert!(
            !reason.contains("medioloader-proc-test"),
            "the reason leaked the binary name: {reason}"
        );
    }

    #[test]
    #[ignore = "needs build/bin/qjs-darwin-* from scripts/fetch-components.sh"]
    fn bundled_qjs_evaluates_one_plus_one() {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x86_64"
        };
        let qjs =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("build/bin/qjs-darwin-{arch}"));
        let out = run(&qjs, &args(&["-e", "print(1+1)"]), Duration::from_secs(10))
            .expect("the bundled script engine runs");
        assert_eq!(out.code, 0);
        assert_eq!(out.stdout.trim(), "2");
    }
}
