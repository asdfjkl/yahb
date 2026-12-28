//! Win32 filesystem primitives with transparent `\\?\` long-path support.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicI32;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_LOCK_VIOLATION, ERROR_REQUEST_ABORTED, ERROR_SHARING_VIOLATION,
    FILETIME, INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CopyFileExW, CreateDirectoryW, CreateFileW, CreateHardLinkW, DeleteFileW, FindClose,
    FindFirstFileW, GetFileAttributesExW, GetFileAttributesW, GetFullPathNameW,
    SetFileAttributesW, SetFileTime, COPYFILE_FLAGS, COPY_FILE_FAIL_IF_EXISTS,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, GetFileExInfoStandard, INVALID_FILE_ATTRIBUTES, OPEN_EXISTING,
    WIN32_FILE_ATTRIBUTE_DATA, WIN32_FIND_DATAW,
};
use windows::Win32::System::SystemServices::{
    IO_REPARSE_TAG_MOUNT_POINT, IO_REPARSE_TAG_SYMLINK,
};

use crate::types::{CopyOverwrite, FileMeta};
use crate::win::sys::local_time_now;

const EXT_PREFIX: &str = r"\\?\";
const DEVICE_PREFIX: &str = r"\\.\";
const UNC_PREFIX: &str = r"\\";
const EXT_UNC_PREFIX: &str = r"\\?\UNC\";
const COPY_FLAGS_REPLACE: u32 = 0;

/// Structured error returned by `copy_file` so the engine can route locked files to VSS.
#[derive(Debug)]
pub(crate) enum CopyErr {
    SharingOrLock(io::Error),
    Cancelled,
    Io(io::Error),
}

/// Converts any OS string to a null-terminated UTF-16 buffer.
pub(crate) fn to_wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Converts a path into a null-terminated UTF-16 extended-length path (`\\?\...`).
/// Leaves `\\?\...` and `\\.\...` untouched; converts `\\srv\share` -> `\\?\UNC\srv\share`.
pub(crate) fn to_ext_wide(path: &Path) -> Vec<u16> {
    let raw = path.as_os_str().to_string_lossy();

    if raw.starts_with(EXT_PREFIX) || raw.starts_with(DEVICE_PREFIX) {
        return to_wide(path.as_os_str());
    }

    if let Some(unc_tail) = raw.strip_prefix(UNC_PREFIX) {
        let mut ext = OsString::from(EXT_UNC_PREFIX);
        ext.push(unc_tail.replace('/', "\\"));
        return to_wide(&ext);
    }

    let normalized = raw.replace('/', "\\");
    let is_drive_abs = normalized.len() >= 2 && normalized.as_bytes()[1] == b':';
    if is_drive_abs {
        let mut ext = OsString::from(EXT_PREFIX);
        ext.push(&normalized);
        return to_wide(&ext);
    }

    to_wide(path.as_os_str())
}

/// Resolves relative paths to full Windows paths and appends `\` to bare drive roots (`F:`).
pub(crate) fn full_path(path: &Path) -> io::Result<PathBuf> {
    let wide = to_wide(path.as_os_str());
    let needed = unsafe { GetFullPathNameW(PCWSTR(wide.as_ptr()), None, None) };
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }

    let mut buf = vec![0u16; needed as usize];
    let written = unsafe { GetFullPathNameW(PCWSTR(wide.as_ptr()), Some(&mut buf), None) };
    if written == 0 {
        return Err(io::Error::last_os_error());
    }

    let mut s = OsString::from_wide(&buf[..written as usize])
        .to_string_lossy()
        .into_owned();

    if s.ends_with(':') {
        s.push('\\');
    }

    Ok(PathBuf::from(s))
}

/// Returns true if `path` is an NTFS junction or symlink (not e.g. OneDrive cloud reparse).
pub(crate) fn is_link_reparse(path: &Path) -> bool {
    let wide = to_ext_wide(path);
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0 {
        return false;
    }

    let mut find = WIN32_FIND_DATAW::default();
    let handle = match unsafe { FindFirstFileW(PCWSTR(wide.as_ptr()), &mut find) } {
        Ok(h) => h,
        Err(_) => return true,
    };

    unsafe {
        let _ = FindClose(handle);
    }

    let tag = find.dwReserved0;
    tag == IO_REPARSE_TAG_MOUNT_POINT || tag == IO_REPARSE_TAG_SYMLINK
}

/// Returns the NTFS hardlink count for `path` (used in integration tests).
#[cfg(test)]
pub(crate) fn hardlink_count(path: &Path) -> io::Result<u32> {
    use windows::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_READ_ATTRIBUTES,
    };

    let wide = to_ext_wide(path);
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|_| io::Error::last_os_error())?;

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let res = unsafe { GetFileInformationByHandle(handle, &mut info) }
        .map_err(|_| io::Error::last_os_error());

    unsafe {
        let _ = CloseHandle(handle);
    }

    res?;
    Ok(info.nNumberOfLinks)
}

/// Reads exact Win32 timestamps, size, and attributes for a file.
pub(crate) fn get_file_meta(path: &Path) -> io::Result<FileMeta> {
    let wide = to_ext_wide(path);
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();

    unsafe {
        GetFileAttributesExW(
            PCWSTR(wide.as_ptr()),
            GetFileExInfoStandard,
            (&mut data as *mut WIN32_FILE_ATTRIBUTE_DATA).cast(),
        )
    }
    .map_err(|_| io::Error::last_os_error())?;

    Ok(FileMeta {
        creation_ft: ft_to_u64(data.ftCreationTime),
        access_ft: ft_to_u64(data.ftLastAccessTime),
        write_ft: ft_to_u64(data.ftLastWriteTime),
        size: ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64),
        is_readonly: (data.dwFileAttributes & FILE_ATTRIBUTE_READONLY.0) != 0,
        is_reparse: (data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0,
    })
}

/// Creates an NTFS hardlink at `link` pointing to `existing`.
pub(crate) fn create_hard_link(link: &Path, existing: &Path) -> io::Result<()> {
    let link_w = to_ext_wide(link);
    let existing_w = to_ext_wide(existing);

    unsafe { CreateHardLinkW(PCWSTR(link_w.as_ptr()), PCWSTR(existing_w.as_ptr()), None) }
        .map_err(|_| io::Error::last_os_error())
}

/// Copies a file using `CopyFileExW` with cooperative cancellation support.
pub(crate) fn copy_file(
    src: &Path,
    dst: &Path,
    mode: CopyOverwrite,
    cancel: &AtomicI32,
) -> Result<(), CopyErr> {
    let src_w = to_ext_wide(src);
    let dst_w = to_ext_wide(dst);
    let flags = match mode {
        CopyOverwrite::FailIfExists => COPY_FILE_FAIL_IF_EXISTS,
        CopyOverwrite::Replace => COPYFILE_FLAGS(COPY_FLAGS_REPLACE),
    };

    // `CopyFileExW` treats `pbCancel` as a volatile BOOL flag polled across chunks.
    let cancel_ptr = cancel.as_ptr() as *mut windows::core::BOOL;

    let res = unsafe {
        CopyFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            None,
            None,
            Some(cancel_ptr),
            flags,
        )
    };

    if res.is_ok() {
        return Ok(());
    }

    let err = io::Error::last_os_error();
    let code = err.raw_os_error().unwrap_or(0) as u32;

    if code == ERROR_REQUEST_ABORTED.0 {
        return Err(CopyErr::Cancelled);
    }

    if code == ERROR_SHARING_VIOLATION.0 || code == ERROR_LOCK_VIOLATION.0 {
        return Err(CopyErr::SharingOrLock(err));
    }

    Err(CopyErr::Io(err))
}

/// Restores creation, last-access, and last-write timestamps (handling read-only files).
pub(crate) fn set_file_times(path: &Path, meta: &FileMeta) -> io::Result<()> {
    let wide = to_ext_wide(path);
    let orig_attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    let was_readonly =
        orig_attrs != INVALID_FILE_ATTRIBUTES && (orig_attrs & FILE_ATTRIBUTE_READONLY.0) != 0;

    if was_readonly {
        let writable = orig_attrs & !FILE_ATTRIBUTE_READONLY.0;
        let _ = unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(writable)) };
    }

    let write_res = apply_times_handle(&wide, meta);

    if was_readonly {
        let _ = unsafe {
            SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(orig_attrs))
        };
    }

    write_res
}

fn apply_times_handle(wide: &[u16], meta: &FileMeta) -> io::Result<()> {
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_WRITE_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .map_err(|_| io::Error::last_os_error())?;

    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }

    let c_ft = u64_to_ft(meta.creation_ft);
    let a_ft = u64_to_ft(meta.access_ft);
    let w_ft = u64_to_ft(meta.write_ft);

    let res = unsafe { SetFileTime(handle, Some(&c_ft), Some(&a_ft), Some(&w_ft)) }
        .map_err(|_| io::Error::last_os_error());

    unsafe {
        let _ = CloseHandle(handle);
    }

    res
}

/// Creates a directory and all missing parents using extended-length paths (>260 chars safe).
pub(crate) fn create_dir_all(path: &Path) -> io::Result<()> {
    let ext = ext_path(path);
    std::fs::create_dir_all(&ext).or_else(|_| {
        // Fallback single CreateDirectoryW check in case path already exists as a root.
        let wide = to_ext_wide(path);
        let _ = unsafe { CreateDirectoryW(PCWSTR(wide.as_ptr()), None) };
        if ext.is_dir() {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    })
}

/// Returns a `PathBuf` prefixed with `\\?\` when appropriate for `std::fs` calls.
pub(crate) fn ext_path(path: &Path) -> PathBuf {
    let wide = to_ext_wide(path);
    let without_nul = &wide[..wide.len().saturating_sub(1)];
    PathBuf::from(OsString::from_wide(without_nul))
}

/// Verifies that `dest` supports creating NTFS hardlinks (fixing the C# CWD bug).
pub(crate) fn test_hardlink_dir(dest: &Path) -> io::Result<()> {
    let pid = std::process::id();
    let stamp = local_time_now().file_stamp();
    let probe_src = dest.join(format!(".yahb_hl_probe_{pid}_{stamp}.tmp"));
    let probe_lnk = dest.join(format!(".yahb_hl_probe_{pid}_{stamp}.lnk"));

    let _cleanup = ProbeGuard {
        files: [probe_src.clone(), probe_lnk.clone()],
    };

    std::fs::write(ext_path(&probe_src), b"hardlink creation test")?;
    create_hard_link(&probe_lnk, &probe_src)?;
    Ok(())
}

struct ProbeGuard {
    files: [PathBuf; 2],
}

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        for p in &self.files {
            let wide = to_ext_wide(p);
            unsafe {
                let _ = DeleteFileW(PCWSTR(wide.as_ptr()));
            }
        }
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn u64_to_ft(ticks: u64) -> FILETIME {
    FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yahb_fs_test_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ext_wide_handles_drive_unc_and_globalroot() {
        let drive = ext_path(Path::new(r"C:\My Files\a.txt"));
        assert_eq!(drive.to_string_lossy(), r"\\?\C:\My Files\a.txt");

        let unc = ext_path(Path::new(r"\\nas\backup\a.txt"));
        assert_eq!(unc.to_string_lossy(), r"\\?\UNC\nas\backup\a.txt");

        let vss = ext_path(Path::new(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy1\a.txt"));
        assert_eq!(
            vss.to_string_lossy(),
            r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy1\a.txt"
        );
    }

    #[test]
    fn hardlink_copy_and_times_roundtrip() {
        let dir = temp_test_dir("roundtrip");
        test_hardlink_dir(&dir).expect("NTFS temp dir must support hardlinks");

        let src = dir.join("src.txt");
        let dst = dir.join("dst.txt");
        let lnk = dir.join("lnk.txt");
        std::fs::write(&src, b"hello yahb").unwrap();

        let src_meta = get_file_meta(&src).unwrap();
        let cancel = AtomicI32::new(0);
        copy_file(&src, &dst, CopyOverwrite::FailIfExists, &cancel).unwrap();
        set_file_times(&dst, &src_meta).unwrap();

        let dst_meta = get_file_meta(&dst).unwrap();
        assert!(src_meta.matches(&dst_meta));

        create_hard_link(&lnk, &dst).unwrap();
        assert_eq!(std::fs::read(&lnk).unwrap(), b"hello yahb");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_respects_cancel_flag() {
        let dir = temp_test_dir("cancel");
        let src = dir.join("src.bin");
        let dst = dir.join("dst.bin");
        std::fs::write(&src, vec![0u8; 4096]).unwrap();

        let cancel = AtomicI32::new(1);
        let res = copy_file(&src, &dst, CopyOverwrite::FailIfExists, &cancel);
        assert!(matches!(res, Err(CopyErr::Cancelled)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn readonly_file_preserves_times_and_attr() {
        let dir = temp_test_dir("ro");
        let src = dir.join("ro.txt");
        let dst = dir.join("ro_copy.txt");
        std::fs::write(&src, b"readonly").unwrap();

        let src_w = to_ext_wide(&src);
        unsafe {
            SetFileAttributesW(PCWSTR(src_w.as_ptr()), FILE_ATTRIBUTE_READONLY).unwrap();
        }

        let src_meta = get_file_meta(&src).unwrap();
        assert!(src_meta.is_readonly);

        let cancel = AtomicI32::new(0);
        copy_file(&src, &dst, CopyOverwrite::FailIfExists, &cancel).unwrap();
        set_file_times(&dst, &src_meta).unwrap();

        let dst_meta = get_file_meta(&dst).unwrap();
        assert!(dst_meta.is_readonly);
        assert!(src_meta.matches(&dst_meta));

        // Clear read-only so cleanup succeeds.
        for p in [&src, &dst] {
            let w = to_ext_wide(p);
            unsafe {
                let _ = SetFileAttributesW(PCWSTR(w.as_ptr()), FILE_ATTRIBUTE_NORMAL);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_flag_starts_zero() {
        let c = AtomicI32::new(0);
        assert_eq!(c.load(Ordering::Relaxed), 0);
    }
}
