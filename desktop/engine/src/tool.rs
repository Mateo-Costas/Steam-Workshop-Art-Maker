//! Running external tools (ffmpeg, gifski, gifsicle, Real-ESRGAN, RIFE...).
//!
//! Same contract as `run_tool` in the Python version: never fails for a
//! non-zero exit code (callers check `code`), and a timeout or a missing
//! executable is reported as code -1. On top of that, a running tool is
//! killed as soon as the job is cancelled, and no console window ever flashes.

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::Task;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default)]
pub struct ToolOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
    pub cancelled: bool,
}

impl ToolOutput {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    fn failed(message: String) -> Self {
        ToolOutput {
            code: -1,
            stdout: String::new(),
            stderr: message,
            cancelled: false,
        }
    }
}

/// Builds a command line from mixed string and path arguments.
#[derive(Default)]
pub struct Args(Vec<OsString>);

impl Args {
    pub fn new() -> Self {
        Args(Vec::new())
    }

    pub fn arg(mut self, value: impl AsRef<OsStr>) -> Self {
        self.0.push(value.as_ref().to_os_string());
        self
    }

    pub fn args<I, S>(mut self, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.0
            .extend(values.into_iter().map(|v| v.as_ref().to_os_string()));
        self
    }

    pub fn push(&mut self, value: impl AsRef<OsStr>) {
        self.0.push(value.as_ref().to_os_string());
    }

    pub fn as_slice(&self) -> &[OsString] {
        &self.0
    }
}

/// A `Command` that never opens a console window on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn spawn_reader<R: Read + Send + 'static>(mut stream: R) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stream.read_to_end(&mut buf);
        buf
    })
}

/// Run `program args...`, capture its output and wait at most `timeout`.
pub fn run(
    program: &Path,
    args: &Args,
    timeout: Duration,
    cwd: Option<&Path>,
    task: Option<&Task>,
) -> ToolOutput {
    let name = program
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut cmd = command(program);
    cmd.args(args.as_slice())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            log::error!("No se pudo ejecutar {name}: {e}");
            return ToolOutput::failed(e.to_string());
        }
    };
    let out_reader = spawn_reader(child.stdout.take().expect("piped stdout"));
    let err_reader = spawn_reader(child.stderr.take().expect("piped stderr"));
    let started = Instant::now();
    let mut cancelled = false;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(e) => {
                log::error!("Error esperando a {name}: {e}");
                break None;
            }
        }
        if task.map(Task::is_cancelled).unwrap_or(false) {
            cancelled = true;
        } else if started.elapsed() >= timeout {
            timed_out = true;
        }
        if cancelled || timed_out {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stdout = String::from_utf8_lossy(&out_reader.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    if timed_out {
        log::error!("Timeout ({}s) ejecutando {name}", timeout.as_secs());
        return ToolOutput {
            code: -1,
            stdout,
            stderr: format!("timeout tras {} s", timeout.as_secs()),
            cancelled,
        };
    }
    let code = status.and_then(|s| s.code()).unwrap_or(-1);
    ToolOutput {
        code,
        stdout,
        stderr,
        cancelled,
    }
}

/// Last `chars` characters of a tool's stderr, for error messages.
pub fn tail(text: &str, chars: usize) -> String {
    let trimmed = text.trim();
    let count = trimmed.chars().count();
    if count <= chars {
        trimmed.to_string()
    } else {
        trimmed.chars().skip(count - chars).collect()
    }
}

/// `tail(text, 300)`, the length used in every error message.
pub fn tail300(text: &str) -> String {
    tail(text, 300)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_program_reports_minus_one() {
        let out = run(
            Path::new("definitely-not-a-real-tool-xyz.exe"),
            &Args::new(),
            Duration::from_secs(5),
            None,
            None,
        );
        assert_eq!(out.code, -1);
        assert!(!out.stderr.is_empty());
    }

    #[test]
    fn tail_keeps_the_end() {
        assert_eq!(tail("  abcdef  ", 3), "def");
        assert_eq!(tail("ñandú", 10), "ñandú");
    }
}
