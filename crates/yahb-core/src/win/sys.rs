//! Win32 system services: elevation check, sleep guard, local time, COM, AppData.

use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{CloseHandle, HANDLE, RPC_E_TOO_LATE, S_FALSE};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoInitializeSecurity, CoTaskMemFree, CoUninitialize,
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use crate::types::{ComModel, LocalTime};

/// Returns true if the current process runs with an elevated (admin) UAC token.
pub fn is_elevated() -> bool {
    let mut token = HANDLE::default();
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened.is_err() {
        return false;
    }

    let mut elev = TOKEN_ELEVATION::default();
    let mut ret_len: u32 = 0;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elev as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    };

    unsafe {
        let _ = CloseHandle(token);
    }

    ok.is_ok() && elev.TokenIsElevated != 0
}

/// RAII guard preventing Windows idle sleep during a backup run.
pub struct SleepGuard;

impl SleepGuard {
    pub fn acquire() -> Self {
        unsafe {
            let _ = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
        }
        Self
    }
}

impl Drop for SleepGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

/// Returns the current local wall-clock time via Win32 `GetLocalTime`.
pub fn local_time_now() -> LocalTime {
    let st = unsafe { GetLocalTime() };
    LocalTime {
        year: st.wYear,
        month: st.wMonth,
        day: st.wDay,
        hour: st.wHour,
        minute: st.wMinute,
        second: st.wSecond,
    }
}

/// Returns `%APPDATA%` (Roaming AppData directory).
pub fn app_data_dir() -> Result<PathBuf, String> {
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None) }
        .map_err(|e| format!("failed to locate Roaming AppData: {e}"))?;

    let slice = unsafe { raw.as_wide() };
    let path = PathBuf::from(OsString::from_wide(slice));

    unsafe {
        CoTaskMemFree(Some(raw.as_ptr().cast()));
    }

    Ok(path)
}

/// RAII COM apartment guard; uninitializes COM only when initialization succeeded.
pub struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub fn init(model: ComModel) -> Result<Self, String> {
        let flags = match model {
            ComModel::MultiThreaded => COINIT_MULTITHREADED,
            ComModel::SingleThreaded => COINIT_APARTMENTTHREADED,
        };

        let hr = unsafe { CoInitializeEx(None, flags) };
        if hr.is_ok() || hr == S_FALSE {
            return Ok(Self {
                should_uninit: true,
            });
        }

        Err(format!("CoInitializeEx failed: {hr:?}"))
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Configures process-wide COM security once so VSS writers can call back into
/// this process while Shell dialogs (IFileOpenDialog) continue to work.
pub fn init_com_security() -> Result<(), String> {
    let res = unsafe {
        CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None,
        )
    };

    match res {
        Ok(()) => Ok(()),
        Err(e) if e.code() == RPC_E_TOO_LATE => Ok(()),
        Err(e) => Err(format!("CoInitializeSecurity failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_formats_cleanly() {
        let now = local_time_now();
        assert!(now.year >= 2024);
        assert_eq!(now.backup_stamp().len(), 12);
        assert_eq!(now.log_stamp().len(), 20);
    }

    #[test]
    fn app_data_resolves() {
        let dir = app_data_dir().expect("AppData should resolve on Windows");
        assert!(dir.is_absolute());
    }
}
