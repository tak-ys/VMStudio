#![cfg(windows)]
mod capture;
mod recovery;
pub use capture::Output;
pub use recovery::{inspect, terminate_verified_suspended, watch_exit};

use std::{
    io,
    os::windows::{
        io::{AsHandle, AsRawHandle},
        process::{ChildExt, CommandExt},
    },
    path::Path,
    process::{Child, Command, Stdio},
    thread::JoinHandle,
    time::Duration,
};
use vmstudio_domain::{
    backend::{ChildState, SpawnError},
    ChildIdentity,
};
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::*,
};

fn start_time(h: HANDLE) -> io::Result<u64> {
    let (mut start, mut end, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // All output slots are writable; the caller owns the process handle for this call.
    if unsafe { GetProcessTimes(h, &mut start, &mut end, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime))
}

pub struct Process {
    child: Child,
    id: ChildIdentity,
    state: ChildState,
    capture: JoinHandle<io::Result<Output>>,
}
impl Process {
    pub fn spawn_command(mut command: Command) -> Result<Self, SpawnError<io::Error>> {
        if !Path::new(command.get_program()).is_absolute() {
            return Err(SpawnError::NoChild(io::Error::new(
                io::ErrorKind::InvalidInput,
                "absolute executable required",
            )));
        }
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()
            .map_err(SpawnError::NoChild)?;
        let setup = (|| {
            let id = ChildIdentity {
                pid: child.id(),
                start_time: start_time(child.as_raw_handle())?,
                main_thread_id: unsafe { GetThreadId(child.main_thread_handle().as_raw_handle()) },
            };
            if id.main_thread_id == 0 {
                return Err(io::Error::last_os_error());
            }
            let handle = child.as_handle().try_clone_to_owned()?;
            let stdout = child.stdout.take().unwrap();
            let stderr = child.stderr.take().unwrap();
            let capture = std::thread::Builder::new()
                .name("smolvm-output".into())
                .spawn(move || capture::collect(handle, stdout, stderr))?;
            Ok((id, capture))
        })();
        match setup {
            Ok((id, capture)) => Ok(Self {
                child,
                id,
                capture,
                state: ChildState::Suspended,
            }),
            Err(e) => {
                if child.kill().and_then(|_| child.wait()).is_ok() {
                    Err(SpawnError::NoChild(e))
                } else {
                    Err(SpawnError::Uncertain(e))
                }
            }
        }
    }
    pub fn id(&self) -> ChildIdentity {
        self.id
    }
    pub fn resume(&mut self) -> io::Result<()> {
        if self.state != ChildState::Suspended {
            return Err(io::Error::other("already resumed"));
        }
        // A fresh CREATE_SUSPENDED child starts with one suspend count.
        let prev = unsafe { ResumeThread(self.child.main_thread_handle().as_raw_handle()) };
        if prev == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        self.state = ChildState::Running;
        if prev != 1 {
            self.state = if prev > 1 {
                recovery::thread_state(self.child.as_raw_handle(), self.id)
                    .unwrap_or(ChildState::Uncertain)
            } else {
                ChildState::Uncertain
            };
            return Err(io::Error::other("unexpected thread suspend count"));
        }
        Ok(())
    }
    pub fn state(&self) -> ChildState {
        self.state
    }
    pub fn resumed(&self) -> bool {
        self.state != ChildState::Suspended
    }
    pub fn terminate_suspended(&mut self) -> io::Result<()> {
        if self.state != ChildState::Suspended {
            return Err(io::Error::other("resume already attempted"));
        }
        self.child.kill()?;
        self.child.wait()?;
        Ok(())
    }
    pub fn exited(&mut self) -> io::Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }
    pub fn output(self) -> io::Result<(i32, Output)> {
        let Self {
            mut child, capture, ..
        } = self;
        let status = child.wait()?;
        let output = capture
            .join()
            .map_err(|_| io::Error::other("output reader stopped"))??;
        Ok((status.code().unwrap_or(-1), output))
    }
    /// For side-effect-free queries only. Mutation timeouts retain their process.
    pub fn query_command(command: Command, timeout: Duration) -> io::Result<(i32, Output)> {
        Self::query(command, timeout, None)
    }
    pub fn query_command_while(
        command: Command,
        timeout: Duration,
        active: impl Fn() -> bool,
    ) -> io::Result<(i32, Output)> {
        Self::query(command, timeout, Some(&active))
    }
    fn query(
        command: Command,
        timeout: Duration,
        active: Option<&dyn Fn() -> bool>,
    ) -> io::Result<(i32, Output)> {
        if active.is_some_and(|f| !f()) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let start = std::time::Instant::now();
        let mut p = Self::spawn_command(command).map_err(SpawnError::cause)?;
        if let Err(e) = p.resume() {
            p.child.kill()?;
            p.child.wait()?;
            return Err(e);
        }
        let error = loop {
            let left = timeout.saturating_sub(start.elapsed());
            let wait = if active.is_some() {
                left.min(Duration::from_millis(80))
            } else {
                left
            };
            let ms = wait.as_millis().min(u128::from(u32::MAX - 1)) as u32;
            match unsafe { WaitForSingleObject(p.child.as_raw_handle(), ms) } {
                WAIT_OBJECT_0 => return p.output(),
                WAIT_TIMEOUT if start.elapsed() >= timeout => break io::ErrorKind::TimedOut.into(),
                WAIT_TIMEOUT if active.is_some_and(|f| !f()) => {
                    break io::ErrorKind::Interrupted.into()
                }
                WAIT_TIMEOUT => (),
                _ => break io::Error::last_os_error(),
            }
        };
        p.child.kill()?;
        p.child.wait()?;
        Err(error)
    }
}
