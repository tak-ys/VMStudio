use std::{fs::File, os::windows::ffi::OsStrExt};
pub use vmstudio_app::checkpoints::operations::Command;
use vmstudio_app::checkpoints::CheckpointError;
use vmstudio_app::checkpoints::{
    operations::{Environment, Operations},
    Catalog,
};

pub(super) fn open(
    sim: bool,
    codec: &'static dyn vmstudio_domain::backend::BackendCodec,
) -> (Operations, Option<File>) {
    let mut dir = crate::live::app_dir("LOCALAPPDATA").ok();
    let mut sim_lock = None;
    if sim {
        dir = dir.and_then(|p| {
            let p = p.join("simulation");
            std::fs::create_dir_all(&p).ok()?;
            let lock = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .read(true)
                .open(p.join("checkpoints.lock"))
                .ok()?;
            lock.try_lock().ok()?;
            sim_lock = Some(lock);
            Some(p)
        });
    }
    (
        Operations::new(dir.map(|dir| Catalog::new(dir, codec))),
        sim_lock,
    )
}

pub(super) fn environment(version: &str) -> Environment<'_> {
    Environment {
        version,
        free_space,
        now_ms: super::now_ms,
    }
}

pub(super) fn disk_space(
    dir: &std::path::Path,
) -> Result<vmstudio_app::feedback::DiskSpace, CheckpointError> {
    let bytes = free_space(dir)?;
    let drive = if bytes < vmstudio_app::checkpoints::MIN_FREE_BYTES {
        volume_drive(dir)
    } else {
        None
    };
    Ok(vmstudio_app::feedback::DiskSpace { bytes, drive })
}

fn volume_drive(dir: &std::path::Path) -> Option<char> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
    // Resolve junctions first. Mounted directories and UNC volumes may have no drive letter.
    let existing = dir.ancestors().find(|p| p.is_dir())?.canonicalize().ok()?;
    let path: Vec<_> = existing.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut root = vec![0; 32768];
    if unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
        return None;
    }
    let end = root.iter().position(|&c| c == 0)?;
    drive_from_root(&String::from_utf16(&root[..end]).ok()?)
}

fn drive_from_root(root: &str) -> Option<char> {
    let root = root.strip_prefix(r"\\?\").unwrap_or(root);
    match root.as_bytes() {
        [drive, b':', b'\\'] if drive.is_ascii_alphabetic() => {
            Some(char::from(drive.to_ascii_uppercase()))
        }
        _ => None,
    }
}

pub(crate) fn free_space(dir: &std::path::Path) -> Result<u64, CheckpointError> {
    let dir = dir
        .ancestors()
        .find(|p| p.is_dir())
        .ok_or(CheckpointError::UnknownDestination)?;
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0;
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(CheckpointError::UnknownSpace);
    }
    Ok(free)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drive_is_only_reported_for_a_letter_volume_root() {
        assert_eq!(drive_from_root("c:\\"), Some('C'));
        assert_eq!(drive_from_root(r"\\?\D:\"), Some('D'));
        assert_eq!(drive_from_root(r"C:\mount\"), None);
        assert_eq!(drive_from_root(r"\\server\share\"), None);
    }
}
