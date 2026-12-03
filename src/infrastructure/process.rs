//! Structured description and execution of external processes.
//!
//! Commands are always a program path plus a list of discrete arguments;
//! nothing is ever passed through a shell, so file names containing spaces,
//! quotes, or shell metacharacters are handled safely.
//!
//! [`run`] executes a [`ProcessSpec`] asynchronously on the Tokio runtime.
//! It must never be awaited on the UI thread.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Where it runs, if not where Cliptera does.
    pub directory: Option<PathBuf>,
}

impl ProcessSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            directory: None,
        }
    }

    pub fn in_directory(mut self, directory: impl Into<PathBuf>) -> Self {
        self.directory = Some(directory.into());
        self
    }

    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_os_string()));
        self
    }

    /// Builds a [`std::process::Command`] without spawning it. Standard
    /// input is closed so a tool can never block waiting for input.
    pub fn to_command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args).stdin(Stdio::null());
        if let Some(directory) = &self.directory {
            command.current_dir(directory);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            // If Cliptera is killed, its tools are told to stop; FFmpeg then
            // closes its file properly instead of recording on unseen.
            // SAFETY: one async-signal-safe system call between fork and exec.
            unsafe {
                command.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Don't flash a console window for each helper process.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
    }

    /// The command as a single line, for logs only. Never executed.
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_os_str())
            .chain(self.args.iter().map(OsString::as_os_str))
            .map(|part| {
                let text = part.to_string_lossy();
                if text.contains(char::is_whitespace) {
                    format!("\"{text}\"")
                } else {
                    text.into_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Captured result of a process that ran to completion.
#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl ProcessOutput {
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProcessError {
    #[error("could not start {program}: {message}")]
    Spawn {
        program: PathBuf,
        kind: io::ErrorKind,
        message: String,
    },
    #[error("{program} did not finish within {} s and was stopped", timeout.as_secs())]
    TimedOut { program: PathBuf, timeout: Duration },
    #[error("error while running {program}: {message}")]
    Io { program: PathBuf, message: String },
}

/// Owns everything a tool starts, so cancellation also stops the downloader
/// helpers it started: the Unix process group, or a Windows job object.
pub(crate) struct ProcessGroup {
    #[cfg(unix)]
    pid: Option<u32>,
    /// Closing it ends every process in it.
    #[cfg(windows)]
    _job: Option<job::Job>,
}
impl ProcessGroup {
    pub(crate) fn new(pid: Option<u32>) -> Self {
        Self {
            #[cfg(unix)]
            pid,
            #[cfg(windows)]
            _job: pid.and_then(job::Job::holding),
        }
    }
}
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid.filter(|pid| *pid > 1) {
            // SAFETY: this group is created for our child, never our own group.
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
            }
        }
    }
}

#[cfg(windows)]
mod job {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    /// A job object that ends the processes in it when it is closed. What a
    /// process in it starts joins it, unless it is already gone.
    pub(crate) struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}

    impl Job {
        /// Puts process `pid` in a new job. `None` if Windows refuses; the
        /// process then runs as it would without one.
        pub(crate) fn holding(pid: u32) -> Option<Self> {
            // SAFETY: every handle is checked before use and closed once; the
            // limits are plain data, zero is valid for each field, and their
            // size is passed along.
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return None;
                }
                let job = Job(handle);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let limited = SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    std::mem::size_of_val(&limits) as u32,
                ) != 0;
                if !limited {
                    tracing::debug!("No job object for process {pid}");
                    return None;
                }
                let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
                if process.is_null() {
                    return None;
                }
                let assigned = AssignProcessToJobObject(job.0, process) != 0;
                CloseHandle(process);
                if !assigned {
                    tracing::debug!("Process {pid} could not join a job object");
                }
                assigned.then_some(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is ours and this is the only place it closes.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Runs `spec` to completion, capturing stdout and stderr. The child is
/// killed if `timeout` elapses or if the returned future is dropped.
pub async fn run(spec: &ProcessSpec, timeout: Duration) -> Result<ProcessOutput, ProcessError> {
    let mut command = tokio::process::Command::from(spec.to_command());
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let child = command.spawn().map_err(|err| ProcessError::Spawn {
        program: spec.program.clone(),
        kind: err.kind(),
        message: err.to_string(),
    })?;

    let _group = ProcessGroup::new(child.id());
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(ProcessOutput {
            status: output.status,
            stdout: output.stdout,
            stderr: output.stderr,
        }),
        Ok(Err(err)) => Err(ProcessError::Io {
            program: spec.program.clone(),
            message: err.to_string(),
        }),
        // Dropping the wait future drops the child, which kills it.
        Err(_) => Err(ProcessError::TimedOut {
            program: spec.program.clone(),
            timeout,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn arguments_are_kept_discrete() {
        let spec = ProcessSpec::new("/usr/bin/tool")
            .arg("-i")
            .arg("my video; rm -rf ~.mp4")
            .args(["-a", "-b"]);
        assert_eq!(spec.args.len(), 4);
        assert_eq!(spec.args[1], OsString::from("my video; rm -rf ~.mp4"));
        let command = spec.to_command();
        assert_eq!(command.get_program(), OsStr::new("/usr/bin/tool"));
        assert_eq!(command.get_args().count(), 4);
        assert_eq!(
            spec.display(),
            "/usr/bin/tool -i \"my video; rm -rf ~.mp4\" -a -b"
        );
    }

    #[test]
    fn missing_program_is_a_spawn_error() {
        let spec = ProcessSpec::new("/definitely/not/a/real/program");
        let err = runtime()
            .block_on(run(&spec, Duration::from_secs(5)))
            .unwrap_err();
        assert!(matches!(
            err,
            ProcessError::Spawn {
                kind: io::ErrorKind::NotFound,
                ..
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn captures_output_and_exit_status() {
        // Arguments are passed verbatim: the `;` is data, not a command separator.
        let spec = ProcessSpec::new("/bin/echo").arg("hello; exit 3");
        let output = runtime()
            .block_on(run(&spec, Duration::from_secs(5)))
            .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "hello; exit 3\n");
    }

    #[cfg(unix)]
    #[test]
    fn slow_processes_time_out() {
        let spec = ProcessSpec::new("/bin/sleep").arg("5");
        let started = std::time::Instant::now();
        let err = runtime()
            .block_on(run(&spec, Duration::from_millis(100)))
            .unwrap_err();
        assert!(matches!(err, ProcessError::TimedOut { .. }));
        assert!(started.elapsed() < Duration::from_secs(4));
    }
}
