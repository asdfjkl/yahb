//! Native Windows Volume Shadow Copy Service (VSS) COM requester via `vssapi.dll`.
//!
//! Replaces AlphaVSS and AlphaFS with zero external VSS libraries.
//!
//! Lifecycle:
//!   LoadLibraryW("vssapi.dll") -> CreateVssBackupComponentsInternal
//!     -> InitializeForBackup -> SetContext(BACKUP) -> SetBackupState(VSS_BT_COPY)
//!     -> GatherWriterMetadata -> FreeWriterMetadata
//!     -> StartSnapshotSet -> [IsVolumeSupported + AddToSnapshotSet]*
//!     -> PrepareForBackup -> DoSnapshotSet -> GetSnapshotProperties*
//!     -> (caller copies locked files from \\?\GLOBALROOT\Device\HarddiskVolumeShadowCopyN\...)
//!     -> Drop: BackupComplete -> DeleteSnapshots -> Release -> FreeLibrary

use std::collections::BTreeMap;
use std::ffi::{c_void, OsString};
use std::mem::transmute;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows::core::{BOOL, GUID, HRESULT, IUnknown_Vtbl, Interface, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::Storage::Vss::{
    IVssAsync, VSS_BACKUP_TYPE, VSS_BT_COPY, VSS_CTX_BACKUP, VSS_E_BAD_STATE,
    VSS_OBJECT_SNAPSHOT_SET, VSS_OBJECT_TYPE, VSS_SNAPSHOT_PROP, VSS_S_ASYNC_FINISHED,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::INFINITE;

use crate::filter::split_root;
use crate::types::ComModel;
use crate::win::fs::to_wide;
use crate::win::sys::{init_com_security, ComGuard};

const VSSAPI_DLL: &str = "vssapi.dll";
const FN_CREATE_BACKUP: &[u8] = b"CreateVssBackupComponentsInternal\0";
const FN_FREE_PROPS: &[u8] = b"VssFreeSnapshotPropertiesInternal\0";

type CreateVssFn = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type FreePropsFn = unsafe extern "system" fn(*mut VSS_SNAPSHOT_PROP);
type UnusedSlot = unsafe extern "system" fn();

/// Exact x64 COM vtable layout of `IVssBackupComponents` from Windows SDK `vsbackup.h`.
#[repr(C)]
struct VssBackupVtbl {
    base: IUnknown_Vtbl,
    _get_writer_components_count: UnusedSlot,
    _get_writer_components: UnusedSlot,
    initialize_for_backup: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT,
    set_backup_state: unsafe extern "system" fn(
        *mut c_void,
        bool,
        bool,
        VSS_BACKUP_TYPE,
        bool,
    ) -> HRESULT,
    _initialize_for_restore: UnusedSlot,
    _set_restore_state: UnusedSlot,
    gather_writer_metadata: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    _get_writer_metadata_count: UnusedSlot,
    _get_writer_metadata: UnusedSlot,
    free_writer_metadata: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    _add_component: UnusedSlot,
    prepare_for_backup: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    _abort_backup: UnusedSlot,
    _gather_writer_status: UnusedSlot,
    _get_writer_status_count: UnusedSlot,
    _free_writer_status: UnusedSlot,
    _get_writer_status: UnusedSlot,
    _set_backup_succeeded: UnusedSlot,
    _set_backup_options: UnusedSlot,
    _set_selected_for_restore: UnusedSlot,
    _set_restore_options: UnusedSlot,
    _set_additional_restores: UnusedSlot,
    _set_previous_backup_stamp: UnusedSlot,
    _save_as_xml: UnusedSlot,
    backup_complete: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    _add_alt_location_mapping: UnusedSlot,
    _add_restore_subcomponent: UnusedSlot,
    _set_file_restore_status: UnusedSlot,
    _add_new_target: UnusedSlot,
    _set_ranges_file_path: UnusedSlot,
    _pre_restore: UnusedSlot,
    _post_restore: UnusedSlot,
    set_context: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
    start_snapshot_set: unsafe extern "system" fn(*mut c_void, *mut GUID) -> HRESULT,
    add_to_snapshot_set:
        unsafe extern "system" fn(*mut c_void, *mut u16, GUID, *mut GUID) -> HRESULT,
    do_snapshot_set: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    delete_snapshots: unsafe extern "system" fn(
        *mut c_void,
        GUID,
        VSS_OBJECT_TYPE,
        BOOL,
        *mut i32,
        *mut GUID,
    ) -> HRESULT,
    _import_snapshots: UnusedSlot,
    _break_snapshot_set: UnusedSlot,
    get_snapshot_properties:
        unsafe extern "system" fn(*mut c_void, GUID, *mut VSS_SNAPSHOT_PROP) -> HRESULT,
    _query: UnusedSlot,
    is_volume_supported:
        unsafe extern "system" fn(*mut c_void, GUID, *mut u16, *mut BOOL) -> HRESULT,
}

#[repr(C)]
struct RawVssBackup {
    vtbl: *const VssBackupVtbl,
}

/// Active multi-volume VSS snapshot set; guarantees snapshot deletion on `Drop`.
pub(crate) struct VssSession {
    _com: Option<ComGuard>,
    module: HMODULE,
    free_props: FreePropsFn,
    backup: *mut RawVssBackup,
    set_id: Option<GUID>,
    prepared: bool,
    device_map: BTreeMap<String, String>,
}

impl VssSession {
    /// Creates one shadow copy set covering all supported local volumes in `volumes`.
    pub(crate) fn open(volumes: &[String]) -> Result<Self, String> {
        let com = ComGuard::init(ComModel::MultiThreaded).ok();
        let _ = init_com_security();

        let dll_w = to_wide(std::ffi::OsStr::new(VSSAPI_DLL));
        let module = unsafe { LoadLibraryW(PCWSTR(dll_w.as_ptr())) }
            .map_err(|e| format!("failed loading {VSSAPI_DLL}: {e}"))?;

        let create_sym = unsafe { GetProcAddress(module, PCSTR(FN_CREATE_BACKUP.as_ptr())) };
        let free_sym = unsafe { GetProcAddress(module, PCSTR(FN_FREE_PROPS.as_ptr())) };

        let (create_fn, free_props): (CreateVssFn, FreePropsFn) = match (create_sym, free_sym) {
            (Some(c), Some(f)) => unsafe { (transmute(c), transmute(f)) },
            _ => {
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return Err("vssapi.dll missing required VSS entry points".to_string());
            }
        };

        let mut raw_ptr: *mut c_void = null_mut();
        let hr = unsafe { create_fn(&mut raw_ptr) };
        if hr.is_err() || raw_ptr.is_null() {
            unsafe {
                let _ = FreeLibrary(module);
            }
            return Err(format!("CreateVssBackupComponents failed: {hr:?}"));
        }

        let mut session = Self {
            _com: com,
            module,
            free_props,
            backup: raw_ptr.cast(),
            set_id: None,
            prepared: false,
            device_map: BTreeMap::new(),
        };

        session.init_and_snapshot(volumes)?;
        Ok(session)
    }

    /// Maps a local path (`C:\dir\file.dat`) to its snapshot device path.
    pub(crate) fn snap_path(&self, local_path: &Path) -> Option<PathBuf> {
        let (root, tail) = split_root(local_path).ok()?;
        let device = self.device_map.get(&root.to_uppercase())?;
        let trimmed_dev = device.trim_end_matches('\\');
        let trimmed_tail = tail.trim_start_matches('\\');
        Some(PathBuf::from(format!("{trimmed_dev}\\{trimmed_tail}")))
    }

    fn vtbl(&self) -> &VssBackupVtbl {
        unsafe { &*(*self.backup).vtbl }
    }

    fn raw(&self) -> *mut c_void {
        self.backup.cast()
    }

    fn init_and_snapshot(&mut self, volumes: &[String]) -> Result<(), String> {
        check_hr("InitializeForBackup", unsafe {
            (self.vtbl().initialize_for_backup)(self.raw(), std::ptr::null())
        })?;

        check_hr("SetContext", unsafe {
            (self.vtbl().set_context)(self.raw(), VSS_CTX_BACKUP.0)
        })?;

        // Non-component copy backup: leaves archive markers and log chains intact.
        check_hr("SetBackupState", unsafe {
            (self.vtbl().set_backup_state)(self.raw(), false, false, VSS_BT_COPY, false)
        })?;

        self.run_async("GatherWriterMetadata", |vtbl, raw, out| unsafe {
            (vtbl.gather_writer_metadata)(raw, out)
        })?;

        check_hr("FreeWriterMetadata", unsafe {
            (self.vtbl().free_writer_metadata)(self.raw())
        })?;

        let mut set_id = GUID::zeroed();
        check_hr("StartSnapshotSet", unsafe {
            (self.vtbl().start_snapshot_set)(self.raw(), &mut set_id)
        })?;
        self.set_id = Some(set_id);

        let mut added: Vec<(String, GUID)> = Vec::new();
        for vol in volumes {
            if !is_local_drive_root(vol) {
                continue;
            }

            let mut vol_w = to_wide(std::ffi::OsStr::new(vol));
            let mut supported = BOOL(0);
            check_hr("IsVolumeSupported", unsafe {
                (self.vtbl().is_volume_supported)(
                    self.raw(),
                    GUID::zeroed(),
                    vol_w.as_mut_ptr(),
                    &mut supported,
                )
            })?;

            if !supported.as_bool() {
                continue;
            }

            let mut snap_id = GUID::zeroed();
            check_hr("AddToSnapshotSet", unsafe {
                (self.vtbl().add_to_snapshot_set)(
                    self.raw(),
                    vol_w.as_mut_ptr(),
                    GUID::zeroed(),
                    &mut snap_id,
                )
            })?;

            added.push((vol.to_uppercase(), snap_id));
        }

        if added.is_empty() {
            return Err("no supported local volumes available for VSS snapshot".to_string());
        }

        self.run_async("PrepareForBackup", |vtbl, raw, out| unsafe {
            (vtbl.prepare_for_backup)(raw, out)
        })?;
        self.prepared = true;

        self.run_async("DoSnapshotSet", |vtbl, raw, out| unsafe {
            (vtbl.do_snapshot_set)(raw, out)
        })?;

        for (vol_key, snap_id) in added {
            let device = self.query_device_object(snap_id)?;
            self.device_map.insert(vol_key, device);
        }

        Ok(())
    }

    fn query_device_object(&self, snap_id: GUID) -> Result<String, String> {
        let mut prop = VSS_SNAPSHOT_PROP::default();
        check_hr("GetSnapshotProperties", unsafe {
            (self.vtbl().get_snapshot_properties)(self.raw(), snap_id, &mut prop)
        })?;

        let device = if prop.m_pwszSnapshotDeviceObject.is_null() {
            String::new()
        } else {
            wide_ptr_to_string(prop.m_pwszSnapshotDeviceObject)
        };

        unsafe {
            (self.free_props)(&mut prop);
        }

        if device.is_empty() {
            return Err("VSS snapshot returned empty device object path".to_string());
        }

        Ok(device)
    }

    fn run_async<F>(&self, op: &str, call: F) -> Result<(), String>
    where
        F: FnOnce(&VssBackupVtbl, *mut c_void, *mut *mut c_void) -> HRESULT,
    {
        let mut raw_async: *mut c_void = null_mut();
        check_hr(op, call(self.vtbl(), self.raw(), &mut raw_async))?;

        if raw_async.is_null() {
            return Err(format!("{op} returned null IVssAsync"));
        }

        let async_iface: IVssAsync = unsafe { IVssAsync::from_raw(raw_async) };
        wait_vss_async(op, &async_iface)
    }
}

impl Drop for VssSession {
    fn drop(&mut self) {
        if self.prepared {
            let mut raw_async: *mut c_void = null_mut();
            let hr = unsafe { (self.vtbl().backup_complete)(self.raw(), &mut raw_async) };
            if hr.is_ok() && !raw_async.is_null() {
                let async_iface: IVssAsync = unsafe { IVssAsync::from_raw(raw_async) };
                let _ = wait_vss_async("BackupComplete", &async_iface);
            } else if hr != VSS_E_BAD_STATE {
                // Ignore cleanup failure in Drop so snapshot deletion still proceeds.
            }
        }

        if let Some(set_id) = self.set_id {
            let mut deleted: i32 = 0;
            let mut nondeleted = GUID::zeroed();
            unsafe {
                let _ = (self.vtbl().delete_snapshots)(
                    self.raw(),
                    set_id,
                    VSS_OBJECT_SNAPSHOT_SET,
                    BOOL(1),
                    &mut deleted,
                    &mut nondeleted,
                );
            }
        }

        if !self.backup.is_null() {
            unsafe {
                (self.vtbl().base.Release)(self.raw());
            }
            self.backup = null_mut();
        }

        if !self.module.is_invalid() {
            unsafe {
                let _ = FreeLibrary(self.module);
            }
        }
    }
}

fn wait_vss_async(op: &str, async_iface: &IVssAsync) -> Result<(), String> {
    unsafe { async_iface.Wait(INFINITE) }.map_err(|e| format!("{op} Wait failed: {e}"))?;

    let mut status = HRESULT(0);
    let mut reserved: i32 = 0;
    unsafe { async_iface.QueryStatus(&mut status, &mut reserved) }
        .map_err(|e| format!("{op} QueryStatus failed: {e}"))?;

    if status == VSS_S_ASYNC_FINISHED || status.is_ok() {
        return Ok(());
    }

    Err(format!("{op} async failed: {status:?}"))
}

fn check_hr(op: &str, hr: HRESULT) -> Result<(), String> {
    if hr.is_ok() {
        return Ok(());
    }
    Err(format!("{op} failed: {hr:?}"))
}

fn is_local_drive_root(root: &str) -> bool {
    let b = root.as_bytes();
    b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
}

fn wide_ptr_to_string(ptr: *const u16) -> String {
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        OsString::from_wide(slice).to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vtbl_slot_indices_match_vsbackup_h() {
        // Verify exact pointer offset of key methods against Windows SDK vsbackup.h.
        let ptr_size = std::mem::size_of::<usize>();
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, initialize_for_backup), 5 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, set_backup_state), 6 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, gather_writer_metadata), 9 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, free_writer_metadata), 12 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, prepare_for_backup), 14 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, backup_complete), 27 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, set_context), 35 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, start_snapshot_set), 36 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, add_to_snapshot_set), 37 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, do_snapshot_set), 38 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, delete_snapshots), 39 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, get_snapshot_properties), 42 * ptr_size);
        assert_eq!(std::mem::offset_of!(VssBackupVtbl, is_volume_supported), 44 * ptr_size);
    }

    #[test]
    fn detects_local_drive_roots_only() {
        assert!(is_local_drive_root(r"C:\"));
        assert!(is_local_drive_root(r"d:\"));
        assert!(!is_local_drive_root(r"\\server\share\"));
    }
}
