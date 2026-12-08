#![forbid(unsafe_code)]
//! Asynchronous Flatpak CLI command specifications and live streaming runner
//! for `lazyflat-gpui`.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use serde::{Deserialize, Serialize};

/// Maximum number of log lines retained in the live command log.
pub const MAX_LOG_LINES: usize = 1000;

/// Supported Flatpak CLI actions wired to the GPUI toolbar and search pane.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum FlatpakAction {
    CheckUpdates,
    UpdateAll,
    UpdateSelected(String),
    LaunchApp(String),
    Uninstall(String),
    InspectPermissions(String),
    FlathubSearch(String),
    FlathubInstall(String),
}

/// Concrete CLI invocation built from a `FlatpakAction`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub display: String,
    pub detach: bool,
}

impl FlatpakAction {
    /// Build the exact `flatpak` CLI invocation for this action.
    pub fn build_spec(&self) -> Result<CommandSpec, String> {
        let (args, detach) = match self {
            Self::CheckUpdates => (
                vec![
                    "remote-ls".to_string(),
                    "--updates".to_string(),
                    "--columns=name,application,version,branch,origin".to_string(),
                ],
                false,
            ),
            Self::UpdateAll => (vec!["update".to_string(), "-y".to_string()], false),
            Self::UpdateSelected(id) => {
                let id = validate_non_empty(id, "app ID")?;
                (vec!["update".to_string(), "-y".to_string(), id], false)
            }
            Self::LaunchApp(id) => {
                let id = validate_non_empty(id, "app ID")?;
                (vec!["run".to_string(), id], true)
            }
            Self::Uninstall(id) => {
                let id = validate_non_empty(id, "app ID")?;
                (vec!["uninstall".to_string(), "-y".to_string(), id], false)
            }
            Self::InspectPermissions(id) => {
                let id = validate_non_empty(id, "app ID")?;
                (
                    vec!["info".to_string(), "--show-permissions".to_string(), id],
                    false,
                )
            }
            Self::FlathubSearch(query) => {
                let q = validate_non_empty(query, "search query")?;
                (
                    vec![
                        "search".to_string(),
                        "--columns=name,description,application,version,branch,remotes".to_string(),
                        q,
                    ],
                    false,
                )
            }
            Self::FlathubInstall(id) => {
                let id = validate_non_empty(id, "app ID")?;
                (
                    vec![
                        "install".to_string(),
                        "-y".to_string(),
                        "flathub".to_string(),
                        id,
                    ],
                    false,
                )
            }
        };

        let display = format!("flatpak {}", args.join(" "));
        Ok(CommandSpec {
            program: "flatpak".to_string(),
            args,
            display,
            detach,
        })
    }
}

fn validate_non_empty(val: &str, label: &str) -> Result<String, String> {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        Err(format!("{label} cannot be empty"))
    } else {
        Ok(trimmed.to_string())
    }
}

/// Severity/stream tag for a command log entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    Info,
    Command,
    Stdout,
    Stderr,
}

impl LogKind {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Info => "[INF]",
            Self::Command => "$",
            Self::Stdout => "[OUT]",
            Self::Stderr => "[ERR]",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub kind: LogKind,
    pub text: String,
}

/// Completed background command result ready for state reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedAction {
    pub action: FlatpakAction,
    pub exit_code: i32,
    pub stdout: String,
}

#[derive(Debug, Default)]
struct RunnerBuffer {
    pending_logs: Vec<LogEntry>,
    running: bool,
    completed: Option<CompletedAction>,
}

/// Background streaming command runner for `lazyflat-gpui`.
#[derive(Debug)]
pub struct CommandRunner {
    pub logs: Vec<LogEntry>,
    pub running: bool,
    shared: Arc<Mutex<RunnerBuffer>>,
}

impl Default for CommandRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandRunner {
    pub fn new() -> Self {
        let mut runner = Self {
            logs: Vec::new(),
            running: false,
            shared: Arc::new(Mutex::new(RunnerBuffer::default())),
        };
        runner.push_log(
            LogKind::Info,
            "Lazyflat CLI runner ready. Select an app or click an action above.",
        );
        runner
    }

    pub fn push_log(&mut self, kind: LogKind, text: impl Into<String>) {
        self.logs.push(LogEntry {
            kind,
            text: text.into(),
        });
        if self.logs.len() > MAX_LOG_LINES {
            let excess = self.logs.len() - MAX_LOG_LINES;
            self.logs.drain(0..excess);
        }
    }

    pub fn clear_logs(&mut self) {
        self.logs.clear();
        self.push_log(LogKind::Info, "Command log cleared.");
    }

    /// Start executing a `FlatpakAction` asynchronously in a background thread.
    pub fn start_action(&mut self, action: FlatpakAction) -> Result<String, String> {
        let spec = action.build_spec()?;
        self.start_spec(action, spec)
    }

    /// Start executing an arbitrary `CommandSpec` asynchronously (also used by unit tests).
    pub fn start_spec(
        &mut self,
        action: FlatpakAction,
        spec: CommandSpec,
    ) -> Result<String, String> {
        if self.running {
            return Err("another flatpak action is currently running".to_string());
        }
        self.push_log(LogKind::Command, spec.display.clone());

        if spec.detach {
            return match Command::new(&spec.program)
                .args(&spec.args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(child) => {
                    let msg = format!("Spawned {} (PID {})", spec.display, child.id());
                    self.push_log(LogKind::Info, msg.clone());
                    Ok(msg)
                }
                Err(err) => {
                    let msg = format!("Failed to launch {}: {err}", spec.display);
                    self.push_log(LogKind::Stderr, msg.clone());
                    Err(msg)
                }
            };
        }

        self.running = true;
        if let Ok(mut guard) = self.shared.lock() {
            guard.running = true;
            guard.completed = None;
            guard.pending_logs.clear();
        }

        let shared = Arc::clone(&self.shared);
        let display = spec.display.clone();
        thread::spawn(move || {
            execute_streaming(action, &spec.program, &spec.args, shared);
        });

        Ok(format!("Running: {display}"))
    }

    /// Poll pending log lines and optional completion event from the background thread.
    pub fn poll(&mut self) -> (bool, Option<CompletedAction>) {
        let (drained, running, completed) = {
            let Ok(mut guard) = self.shared.lock() else {
                return (false, None);
            };
            let drained = std::mem::take(&mut guard.pending_logs);
            (drained, guard.running, guard.completed.take())
        };
        let mut changed = false;
        if !drained.is_empty() {
            for entry in drained {
                self.push_log(entry.kind, entry.text);
            }
            changed = true;
        }
        if self.running != running {
            self.running = running;
            changed = true;
        }
        if completed.is_some() {
            changed = true;
        }
        (changed, completed)
    }
}

fn push_shared(shared: &Arc<Mutex<RunnerBuffer>>, kind: LogKind, text: String) {
    if let Ok(mut guard) = shared.lock() {
        guard.pending_logs.push(LogEntry { kind, text });
    }
}

fn execute_streaming(
    action: FlatpakAction,
    program: &str,
    args: &[String],
    shared: Arc<Mutex<RunnerBuffer>>,
) {
    let spawned = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    let mut child = match spawned {
        Ok(c) => c,
        Err(err) => {
            push_shared(
                &shared,
                LogKind::Stderr,
                format!("failed to start '{program}': {err}"),
            );
            if let Ok(mut guard) = shared.lock() {
                guard.running = false;
                guard.completed = Some(CompletedAction {
                    action,
                    exit_code: 127,
                    stdout: String::new(),
                });
            }
            return;
        }
    };

    let stdout_buf = Arc::new(Mutex::new(String::new()));
    let stdout_handle = child.stdout.take().map(|out| {
        let s = Arc::clone(&shared);
        let acc = Arc::clone(&stdout_buf);
        thread::spawn(move || {
            let reader = BufReader::new(out);
            for line in reader.lines().map_while(Result::ok) {
                if let Ok(mut buf) = acc.lock() {
                    buf.push_str(&line);
                    buf.push('\n');
                }
                push_shared(&s, LogKind::Stdout, line);
            }
        })
    });

    let stderr_handle = child.stderr.take().map(|err_pipe| {
        let s = Arc::clone(&shared);
        thread::spawn(move || {
            let reader = BufReader::new(err_pipe);
            for line in reader.lines().map_while(Result::ok) {
                push_shared(&s, LogKind::Stderr, line);
            }
        })
    });

    let exit_code = match child.wait() {
        Ok(status) => status.code().unwrap_or(-1),
        Err(err) => {
            push_shared(&shared, LogKind::Stderr, format!("wait error: {err}"));
            -1
        }
    };

    if let Some(h) = stdout_handle {
        let _ = h.join();
    }
    if let Some(h) = stderr_handle {
        let _ = h.join();
    }

    push_shared(
        &shared,
        LogKind::Info,
        format!("Finished with exit code {exit_code}"),
    );

    let captured_stdout = stdout_buf.lock().map(|g| g.clone()).unwrap_or_default();

    if let Ok(mut guard) = shared.lock() {
        guard.running = false;
        guard.completed = Some(CompletedAction {
            action,
            exit_code,
            stdout: captured_stdout,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn builds_all_flatpak_action_specs() {
        assert_eq!(
            FlatpakAction::CheckUpdates.build_spec().map(|s| s.display),
            Ok(
                "flatpak remote-ls --updates --columns=name,application,version,branch,origin"
                    .to_string()
            )
        );
        assert_eq!(
            FlatpakAction::UpdateAll.build_spec().map(|s| s.display),
            Ok("flatpak update -y".to_string())
        );
        assert_eq!(
            FlatpakAction::UpdateSelected("org.mozilla.firefox".to_string())
                .build_spec()
                .map(|s| s.display),
            Ok("flatpak update -y org.mozilla.firefox".to_string())
        );
        let launch = FlatpakAction::LaunchApp("org.mozilla.firefox".to_string()).build_spec();
        assert!(
            launch
                .as_ref()
                .is_ok_and(|s| s.detach && s.display == "flatpak run org.mozilla.firefox")
        );
        assert_eq!(
            FlatpakAction::Uninstall("org.mozilla.firefox".to_string())
                .build_spec()
                .map(|s| s.display),
            Ok("flatpak uninstall -y org.mozilla.firefox".to_string())
        );
        assert_eq!(
            FlatpakAction::InspectPermissions("org.mozilla.firefox".to_string())
                .build_spec()
                .map(|s| s.display),
            Ok("flatpak info --show-permissions org.mozilla.firefox".to_string())
        );
        assert_eq!(
            FlatpakAction::FlathubSearch("vlc".to_string())
                .build_spec()
                .map(|s| s.display),
            Ok(
                "flatpak search --columns=name,description,application,version,branch,remotes vlc"
                    .to_string()
            )
        );
        assert_eq!(
            FlatpakAction::FlathubInstall("org.videolan.VLC".to_string())
                .build_spec()
                .map(|s| s.display),
            Ok("flatpak install -y flathub org.videolan.VLC".to_string())
        );
        assert!(
            FlatpakAction::FlathubSearch("   ".to_string())
                .build_spec()
                .is_err()
        );
    }

    #[test]
    fn runner_streams_stdout_stderr_and_returns_completion() {
        let mut runner = CommandRunner::default();
        assert_eq!(LogKind::Info.prefix(), "[INF]");
        assert_eq!(LogKind::Command.prefix(), "$");
        assert_eq!(LogKind::Stdout.prefix(), "[OUT]");
        assert_eq!(LogKind::Stderr.prefix(), "[ERR]");

        let spec = CommandSpec {
            program: "/bin/sh".to_string(),
            args: vec![
                "-c".to_string(),
                "echo out_line && echo err_line >&2".to_string(),
            ],
            display: "sh test".to_string(),
            detach: false,
        };
        assert!(
            runner
                .start_spec(FlatpakAction::CheckUpdates, spec.clone())
                .is_ok()
        );
        assert!(
            runner
                .start_spec(FlatpakAction::CheckUpdates, spec)
                .is_err()
        );

        let mut completed = None;
        for _ in 0..100 {
            let (_, done) = runner.poll();
            if done.is_some() {
                completed = done;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }

        let done = completed;
        assert!(
            done.as_ref()
                .is_some_and(|c| c.exit_code == 0 && c.stdout.contains("out_line"))
        );
        assert!(
            runner
                .logs
                .iter()
                .any(|l| l.kind == LogKind::Stderr && l.text.contains("err_line"))
        );

        runner.clear_logs();
        assert_eq!(runner.logs.len(), 1);
    }

    #[test]
    fn runner_handles_missing_binary_and_caps_logs() {
        let mut runner = CommandRunner::new();
        for i in 0..(MAX_LOG_LINES + 10) {
            runner.push_log(LogKind::Stdout, format!("log-{i}"));
        }
        assert_eq!(runner.logs.len(), MAX_LOG_LINES);

        let missing = CommandSpec {
            program: "nonexistent_lazyflat_cmd_xyz".to_string(),
            args: Vec::new(),
            display: "missing".to_string(),
            detach: false,
        };
        assert!(runner.start_spec(FlatpakAction::UpdateAll, missing).is_ok());
        let mut completed = None;
        for _ in 0..100 {
            let (_, done) = runner.poll();
            if done.is_some() {
                completed = done;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(completed.as_ref().is_some_and(|c| c.exit_code == 127));
    }
}
