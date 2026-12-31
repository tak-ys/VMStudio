use std::{
    ffi::OsString,
    io, mem,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr,
};
use vmstudio_domain::{backend::ChildState, ChildIdentity};
use windows_sys::Win32::{
    Foundation::*,
    System::{Diagnostics::ProcessSnapshotting::*, Threading::*},
};

struct Snapshot(HPSS);
impl Drop for Snapshot {
    fn drop(&mut self) {
        unsafe {
            PssFreeSnapshot(GetCurrentProcess(), self.0);
        }
    }
}
struct Marker(HPSSWALK);
impl Drop for Marker {
    fn drop(&mut self) {
        unsafe {
            PssWalkMarkerFree(self.0);
        }
    }
}

fn checked(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

pub(crate) fn thread_state(handle: HANDLE, id: ChildIdentity) -> io::Result<ChildState> {
    let mut snap = ptr::null_mut();
    // A read-only snapshot avoids suspending or resuming the thread to inspect it.
    checked(unsafe { PssCaptureSnapshot(handle, PSS_CAPTURE_THREADS, 0, &mut snap) })?;
    let snap = Snapshot(snap);
    let mut marker = ptr::null_mut();
    checked(unsafe { PssWalkMarkerCreate(ptr::null(), &mut marker) })?;
    let marker = Marker(marker);
    loop {
        let mut entry = PSS_THREAD_ENTRY::default();
        let code = unsafe {
            PssWalkSnapshot(
                snap.0,
                PSS_WALK_THREADS,
                marker.0,
                (&mut entry as *mut PSS_THREAD_ENTRY).cast(),
                mem::size_of_val(&entry) as u32,
            )
        };
        if code == ERROR_NO_MORE_ITEMS {
            return Ok(ChildState::Uncertain);
        }
        checked(code)?;
        if entry.ThreadId == id.main_thread_id && entry.ProcessId == id.pid {
            return Ok(if entry.SuspendCount > 0 {
                ChildState::Suspended
            } else {
                ChildState::Running
            });
        }
    }
}

fn verified(exe: &Path, id: ChildIdentity, extra: u32) -> io::Result<Option<OwnedHandle>> {
    let access = PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE | extra;
    let raw = unsafe { OpenProcess(access, 0, id.pid) };
    if raw.is_null() {
        let err = io::Error::last_os_error();
        return if err.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(None)
        } else {
            Err(err)
        };
    }
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    if super::start_time(raw)? != id.start_time {
        return Ok(None);
    }
    match unsafe { WaitForSingleObject(raw, 0) } {
        WAIT_OBJECT_0 => return Ok(None),
        WAIT_TIMEOUT => {}
        _ => return Err(io::Error::last_os_error()),
    }
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(raw, 0, buffer.as_mut_ptr(), &mut len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let actual = PathBuf::from(OsString::from_wide(&buffer[..len as usize]));
    if actual.canonicalize()? != exe.canonicalize()? {
        return Err(io::Error::other("executable identity mismatch"));
    }
    Ok(Some(process))
}

pub fn inspect(exe: &Path, id: ChildIdentity) -> ChildState {
    match verified(exe, id, 0) {
        Ok(None) => ChildState::Gone,
        Ok(Some(p)) => thread_state(p.as_raw_handle(), id).unwrap_or(ChildState::Uncertain),
        Err(_) => ChildState::Uncertain,
    }
}

/// Only for an identity recorded before the durable resume mark. Keep the
/// verified process handle across inspection and termination to avoid PID reuse.
pub fn terminate_verified_suspended(exe: &Path, id: ChildIdentity) -> io::Result<()> {
    let Some(p) = verified(exe, id, PROCESS_TERMINATE)? else {
        return Ok(());
    };
    let h = p.as_raw_handle();
    if thread_state(h, id)? != ChildState::Suspended {
        return Err(io::Error::other("not a verified suspended main thread"));
    }
    if unsafe { TerminateProcess(h, 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { WaitForSingleObject(h, 5000) } != WAIT_OBJECT_0 {
        return Err(io::Error::other("termination unconfirmed"));
    }
    Ok(())
}

/// Reopen the recorded process and wait on that exact kernel object. Absence
/// or PID reuse means the original has already exited.
pub fn watch_exit(
    exe: &Path,
    id: ChildIdentity,
) -> io::Result<std::sync::mpsc::Receiver<io::Result<()>>> {
    let verified = verified(exe, id, 0)?;
    let (send, recv) = std::sync::mpsc::channel();
    if let Some(process) = verified {
        std::thread::Builder::new()
            .name("smolvm-exit".into())
            .spawn(move || {
                let result = match unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) }
                {
                    WAIT_OBJECT_0 => Ok(()),
                    _ => Err(io::Error::last_os_error()),
                };
                let _ = send.send(result);
            })?;
    } else {
        let _ = send.send(Ok(()));
    }
    Ok(recv)
}
