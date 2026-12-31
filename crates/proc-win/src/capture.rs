use std::{
    io::{self, Read},
    os::windows::io::{AsRawHandle, OwnedHandle},
    process::{ChildStderr, ChildStdout},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_BROKEN_PIPE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{Pipes::PeekNamedPipe, Threading::WaitForSingleObject},
};

const LIMIT: usize = 1024 * 1024;
#[derive(Default, Debug)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub truncated: bool,
}

fn drain(pipe: &mut (impl AsRawHandle + Read), data: &mut Vec<u8>) -> io::Result<(bool, bool)> {
    let mut available = 0;
    // Only this reader consumes the pipe. Read at most the bytes already queued,
    // so a surviving descendant holding a writer cannot delay completion.
    if unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            &mut available,
            ptr::null_mut(),
        )
    } == 0
    {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
            Ok((false, false))
        } else {
            Err(e)
        };
    }
    let received = available != 0;
    let mut buf = [0u8; 8192];
    let mut truncated = false;
    while available > 0 {
        let count = buf.len().min(available as usize);
        let n = pipe.read(&mut buf[..count])?;
        if n == 0 {
            break;
        }
        let keep = (LIMIT - data.len()).min(n);
        data.extend_from_slice(&buf[..keep]);
        truncated |= keep < n;
        available -= n as u32;
    }
    Ok((truncated, received))
}

pub(crate) fn collect(
    process: OwnedHandle,
    stdout: ChildStdout,
    stderr: ChildStderr,
) -> io::Result<Output> {
    pump(process, stdout, stderr, 32)
}
fn pump(
    process: OwnedHandle,
    mut stdout: ChildStdout,
    mut stderr: ChildStderr,
    max_wait_ms: u32,
) -> io::Result<Output> {
    let mut output = Output::default();
    let mut delay = 2;
    loop {
        let wait = unsafe { WaitForSingleObject(process.as_raw_handle(), delay) };
        let (out_cut, out_read) = drain(&mut stdout, &mut output.stdout)?;
        let (err_cut, err_read) = drain(&mut stderr, &mut output.stderr)?;
        output.truncated |= out_cut || err_cut;
        delay = if out_read || err_read {
            2
        } else {
            (delay * 2).min(max_wait_ms)
        };
        match wait {
            WAIT_OBJECT_0 => return Ok(output),
            WAIT_TIMEOUT => {}
            _ => return Err(io::Error::last_os_error()),
        }
    }
}

#[cfg(test)]
mod measurements {
    use super::*;
    use std::{
        env,
        os::windows::{io::AsHandle, process::CommandExt},
        process::{Command, Stdio},
        time::Instant,
    };
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentThread, GetThreadTimes, CREATE_NO_WINDOW},
    };
    fn cycles() -> u64 {
        let mut value = 0;
        assert_ne!(
            unsafe {
                windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime(
                    GetCurrentThread(),
                    &mut value,
                )
            },
            0
        );
        value
    }
    fn cpu_us() -> u64 {
        let mut times = [FILETIME::default(); 4];
        let [start, end, kernel, user] = &mut times;
        assert_ne!(
            unsafe { GetThreadTimes(GetCurrentThread(), start, end, kernel, user) },
            0
        );
        let ticks = |f: &FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        (ticks(kernel) + ticks(user)) / 10
    }
    #[test]
    #[ignore = "manual timing on a quiet Windows host"]
    fn quiet_and_burst() {
        let exe = std::path::PathBuf::from(env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        for limit in [2, 32, 32, 2, 2, 32] {
            let start = Instant::now();
            let mut child=Command::new(&exe).args(["-NoProfile","-NonInteractive","-Command","Start-Sleep -Seconds 2; [Console]::Write(('x' * 1100000)); [Console]::Error.Write('done')"]).creation_flags(CREATE_NO_WINDOW).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            let cpu = cpu_us();
            let before = cycles();
            let result = pump(
                child.as_handle().try_clone_to_owned().unwrap(),
                child.stdout.take().unwrap(),
                child.stderr.take().unwrap(),
                limit,
            )
            .unwrap();
            let spent = cycles() - before;
            let used = cpu_us() - cpu;
            assert!(child.wait().unwrap().success() && result.truncated);
            assert_eq!(result.stdout.len(), super::LIMIT);
            assert_eq!(result.stderr, b"done");
            println!(
                "max_wait_ms={limit} pump_cpu_us={used} cycles={spent} wall_ms={}",
                start.elapsed().as_millis()
            );
        }
    }
}
