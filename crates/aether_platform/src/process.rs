//! Other programs, which never outlive the reason why they were started.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// How long to wait for the last output of a program that has ended.
const LAST_WORDS: Duration = Duration::from_secs(2);
const PATIENCE: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Exited(ExitStatus),
    /// It ran out of time and was stopped.
    TimedOut,
    /// The caller did not want it any more.
    Cancelled,
}

impl End {
    pub fn success(self) -> bool {
        matches!(self, Self::Exited(status) if status.success())
    }
}

/// A running program. Dropping it stops it together with every program that it has started.
pub struct Process {
    child: Child,
    group: group::Group,
    lines: Receiver<(Stream, String)>,
    status: Option<ExitStatus>,
    is_stopped: bool,
}

impl Process {
    /// Starts a program without a window for its text.
    pub fn start(command: &mut Command) -> std::io::Result<Self> {
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        group::prepare(command);
        let mut child = command.spawn()?;
        let group = match group::Group::of(&child) {
            Ok(group) => group,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let (send, lines) = channel();
        if let Some(out) = child.stdout.take() {
            read_lines(out, Stream::Out, send.clone());
        }
        if let Some(err) = child.stderr.take() {
            read_lines(err, Stream::Err, send);
        }
        Ok(Self { child, group, lines, status: None, is_stopped: false })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// The next line that the program prints, if one comes in time.
    pub fn line(&self, timeout: Duration) -> Option<(Stream, String)> {
        self.lines.recv_timeout(timeout).ok()
    }

    /// How it ended, if it has.
    pub fn status(&mut self) -> Option<ExitStatus> {
        if self.status.is_none() {
            self.status = self.child.try_wait().ok().flatten();
        }
        self.status
    }

    pub fn stop(&mut self) {
        // Later its number may belong to another program.
        if std::mem::replace(&mut self.is_stopped, true) {
            return;
        }
        self.group.stop();
        if self.status().is_none() {
            let _ = self.child.kill();
            // Macs may miss a program that was being started just then. Now that nothing can start
            // more of them, this gets it.
            self.group.wait_for_first();
            self.group.stop();
            self.status = self.child.wait().ok();
        }
    }

    /// Passes on what the program prints until it ends, the time is over or the caller cancels.
    /// Nothing that it started is left then.
    pub fn follow(
        mut self,
        timeout: Duration,
        cancel: &AtomicBool,
        mut hear: impl FnMut(Stream, &str),
    ) -> End {
        let start = Instant::now();
        let end = loop {
            match self.lines.recv_timeout(PATIENCE) {
                Ok((stream, line)) => hear(stream, &line),
                // Everything was read, but the program may still be about to end.
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(PATIENCE),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if let Some(status) = self.status() {
                break End::Exited(status);
            }
            if cancel.load(Ordering::Relaxed) {
                break End::Cancelled;
            }
            if start.elapsed() >= timeout {
                break End::TimedOut;
            }
        };
        self.stop();
        let start = Instant::now();
        while start.elapsed() < LAST_WORDS {
            match self.lines.recv_timeout(PATIENCE) {
                Ok((stream, line)) => hear(stream, &line),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        end
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read_lines(from: impl Read + Send + 'static, stream: Stream, send: Sender<(Stream, String)>) {
    std::thread::spawn(move || {
        let mut from = BufReader::new(from);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            // Programs may print anything, so this cannot rely on UTF-8.
            match from.read_until(b'\n', &mut bytes) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let line = String::from_utf8_lossy(&bytes);
            // Progress bars overwrite their line; only its last state is of interest.
            let line = line.trim_end().rsplit('\r').next().unwrap_or_default();
            if !line.is_empty() && send.send((stream, line.to_owned())).is_err() {
                return;
            }
        }
    });
}

#[cfg(windows)]
mod group {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};

    use windows_sys::Win32::System::JobObjects::*;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    /// A job. Windows ends its programs when it is closed, even if this program crashes.
    pub struct Group(OwnedHandle);

    pub fn prepare(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    impl Group {
        pub fn of(child: &Child) -> std::io::Result<Self> {
            let failed = std::io::Error::last_os_error;
            // SAFETY: both pointers may be null; the result is checked before it is owned.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(failed());
            }
            // SAFETY: the handle is valid and nobody else owns it.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(job) });
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the structure belongs to the class that is named and has the given size,
            // and both handles are open.
            let ok = unsafe {
                SetInformationJobObject(
                    job.0.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                ) != 0
                    && AssignProcessToJobObject(job.0.as_raw_handle(), child.as_raw_handle()) != 0
            };
            // A program that has already ended cannot join.
            if ok || matches!(child_has_ended(child), Some(true)) { Ok(job) } else { Err(failed()) }
        }

        pub fn stop(&self) {
            // SAFETY: the handle is open.
            unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
        }

        /// Jobs do not miss any programs.
        pub fn wait_for_first(&self) {}
    }

    fn child_has_ended(child: &Child) -> Option<bool> {
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        // SAFETY: the handle is open, and this does not wait.
        Some(unsafe { WaitForSingleObject(child.as_raw_handle(), 0) } == 0)
    }
}

#[cfg(unix)]
mod group {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// The process group that is named after its first program.
    pub struct Group(i32);

    pub fn prepare(command: &mut Command) {
        command.process_group(0);
    }

    impl Group {
        pub fn of(child: &Child) -> std::io::Result<Self> {
            i32::try_from(child.id()).map(Self).map_err(std::io::Error::other)
        }

        pub fn stop(&self) {
            // SAFETY: only sends a signal. The group exists as long as one of its programs does.
            unsafe { libc::kill(-self.0, libc::SIGKILL) };
        }

        /// Waits until the first program has ended, but leaves it to be asked for its status. Until
        /// then, its number cannot belong to another one.
        pub fn wait_for_first(&self) {
            let options = libc::WEXITED | libc::WNOWAIT;
            loop {
                // SAFETY: zeros are valid for this structure, which is only written to.
                let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
                // SAFETY: the pointer is valid during the call.
                let result =
                    unsafe { libc::waitid(libc::P_PID, self.0 as libc::id_t, &mut info, options) };
                let error = std::io::Error::last_os_error();
                if result == 0 || error.kind() != std::io::ErrorKind::Interrupted {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Prints a line, starts another program that would run for long, and waits for it.
    fn slow() -> Command {
        let mut command;
        if cfg!(windows) {
            command = Command::new("cmd");
            command.args(["/c", "echo ready& ping -n 60 127.0.0.1"]);
        } else {
            command = Command::new("sh");
            command.args(["-c", "echo ready; sleep 60; echo no"]);
        }
        command
    }

    #[test]
    fn output_and_status_are_passed_on() {
        let mut command = Command::new(env!("CARGO"));
        command.arg("--version");
        let mut lines = Vec::new();
        let end = Process::start(&mut command).unwrap().follow(
            Duration::from_secs(30),
            &AtomicBool::new(false),
            |stream, line| lines.push((stream, line.to_owned())),
        );
        assert!(end.success(), "{end:?}");
        assert!(lines.iter().any(|(s, l)| *s == Stream::Out && l.starts_with("cargo")));
        assert!(Process::start(&mut Command::new("no such program")).is_err());
    }

    #[test]
    fn time_limits_and_cancelling_stop_all_programs() {
        for (timeout, cancel, expected) in [
            (Duration::from_millis(600), false, End::TimedOut),
            (Duration::from_secs(60), true, End::Cancelled),
        ] {
            let start = Instant::now();
            let mut heard = false;
            let process = Process::start(&mut slow()).unwrap();
            let end = process.follow(timeout, &AtomicBool::new(cancel), |_, line| {
                heard |= line == "ready";
            });
            assert_eq!(end, expected);
            assert!(heard || cancel);
            // The second program holds the output open, so this shows that it is gone, too.
            assert!(start.elapsed() < timeout.min(Duration::from_secs(1)) + LAST_WORDS);
        }
    }

    #[test]
    fn stopping_leaves_no_program_behind() {
        // The second program is being started at this moment, so one try would prove little.
        for _ in 0..20 {
            let mut process = Process::start(&mut slow()).unwrap();
            assert_eq!(process.line(Duration::from_secs(10)).unwrap().1, "ready");
            process.stop();
            assert!(process.status().is_some());
            let lines = std::mem::replace(&mut process.lines, channel().1);
            let start = Instant::now();
            while lines.recv_timeout(Duration::from_secs(5)).is_ok() {}
            assert!(start.elapsed() < Duration::from_secs(4), "a program is still running");
        }
    }
}
