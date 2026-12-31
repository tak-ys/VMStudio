#![cfg(windows)]
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use vmstudio_domain::backend::ChildState;
use vmstudio_proc_win::{inspect, terminate_verified_suspended, watch_exit, Process};
fn powershell() -> PathBuf {
    PathBuf::from(env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe")
}
fn shell(exe: &Path, script: &str) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    cmd
}

#[test]
fn suspended_identity_and_recovered_wait() {
    let exe = powershell();
    let mut p = Process::spawn_command(shell(
        &exe,
        "Start-Sleep -Milliseconds 800; [Console]::Write('ready')",
    ))
    .unwrap();
    let id = p.id();
    let result = || {
        assert_eq!(inspect(&exe, id), ChildState::Suspended);
        let mut wrong = id;
        wrong.start_time += 1;
        assert_eq!(inspect(&exe, wrong), ChildState::Gone);
        let watch = watch_exit(&exe, id).unwrap();
        p.resume().unwrap();
        assert_eq!(inspect(&exe, id), ChildState::Running);
        assert!(terminate_verified_suspended(&exe, id).is_err());
        watch
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap();
    };
    let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(result));
    if let Err(e) = checked {
        if !p.resumed() {
            p.terminate_suspended().unwrap();
        }
        std::panic::resume_unwind(e);
    }
    let (code, out) = p.output().unwrap();
    assert_eq!(code, 0);
    assert_eq!(out.stdout, b"ready");
}
#[test]
fn can_recover_a_never_resumed_child() {
    let exe = powershell();
    let mut p = Process::spawn_command(shell(&exe, "exit 9")).unwrap();
    if let Err(e) = terminate_verified_suspended(&exe, p.id()) {
        p.terminate_suspended().unwrap();
        panic!("{e}");
    }
    assert!(p.exited().unwrap());
}
#[test]
fn output_is_bounded_and_wait_uses_parent_exit() {
    let exe = powershell();
    let (code, out) = Process::query_command(
        shell(
            &exe,
            "[Console]::Out.Write(('x' * 1100000)); [Console]::Error.Write('err')",
        ),
        Duration::from_secs(20),
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(out.stdout.len(), 1024 * 1024);
    assert!(out.truncated);
    assert_eq!(out.stderr, b"err");
    let start = Instant::now();
    // This finite-lived descendant inherits both writers from the parent.
    let (code,out)=Process::query_command(shell(&exe, "Start-Process -NoNewWindow -FilePath powershell.exe -ArgumentList '-NoProfile -Command Start-Sleep -Seconds 8'; [Console]::Write('parent')"),Duration::from_secs(6)).unwrap();
    assert_eq!(code, 0);
    assert_eq!(out.stdout, b"parent");
    assert!(start.elapsed() < Duration::from_secs(7));
}

#[test]
fn extra_suspend_count_is_not_reported_as_running() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use vmstudio_domain::backend::SpawnError;
    use windows_sys::Win32::System::Threading::{OpenThread, SuspendThread, THREAD_SUSPEND_RESUME};
    let exe = powershell();
    assert!(matches!(
        Process::spawn_command(Command::new(
            exe.with_file_name("vmstudio-absent-probe.exe")
        )),
        Err(SpawnError::NoChild(_))
    ));
    let mut child = Process::spawn_command(shell(&exe, "exit")).unwrap();
    let raw = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, child.id().main_thread_id) };
    if raw.is_null() {
        child.terminate_suspended().unwrap();
        panic!("open test thread");
    }
    let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
    assert_eq!(unsafe { SuspendThread(thread.as_raw_handle()) }, 1);
    assert!(child.resume().is_err());
    let observed = child.state();
    child.terminate_suspended().unwrap();
    assert_eq!(observed, ChildState::Suspended);
}

#[test]
fn cancelled_and_timed_out_queries_stop_the_child() {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    let exe = powershell();
    for cancel in [false, true] {
        let marker = std::env::temp_dir().join(format!(
            "vmstudio-query-{}-{cancel}.pid",
            std::process::id()
        ));
        let mut cmd=shell(&exe,"[IO.File]::WriteAllText($env:VMSTUDIO_QUERY_PID,[string]$PID); Start-Sleep -Seconds 30");
        cmd.env("VMSTUDIO_QUERY_PID", &marker);
        let result = Process::query_command_while(cmd, Duration::from_secs(5), || {
            !cancel || !marker.exists()
        });
        let kind = result.expect_err("query should stop").kind();
        assert_eq!(
            kind,
            if cancel {
                std::io::ErrorKind::Interrupted
            } else {
                std::io::ErrorKind::TimedOut
            }
        );
        let pid = std::fs::read_to_string(&marker).unwrap().parse().unwrap();
        std::fs::remove_file(marker).unwrap();
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if !raw.is_null() {
            let _handle = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(raw) };
            assert_eq!(
                unsafe { WaitForSingleObject(raw, 0) },
                windows_sys::Win32::Foundation::WAIT_OBJECT_0
            );
        }
    }
}
