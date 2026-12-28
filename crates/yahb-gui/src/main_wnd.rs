//! Main YAHBackup Win32 window: Petzold-style WndProc, High-DPI layout, and async worker bridge.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::thread::{self, JoinHandle};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetSysColor, GetSysColorBrush, SetBkColor, COLOR_BTNFACE, COLOR_WINDOW, HBRUSH, HDC,
};
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
    GetWindowRect, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW,
    CW_USEDEFAULT, GWLP_USERDATA, IDC_ARROW, MINMAXINFO, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW,
    WINDOW_EX_STYLE, WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED,
    WM_GETMINMAXINFO, WM_NCCREATE, WM_NCDESTROY, WM_SIZE, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};
use yahb_core::{
    is_elevated, load_config, run_backup, save_config, save_default_config, validate_config,
    BackupObserver, BackupPhase, CancelFlag, ComGuard, ComModel, Config, SleepGuard, VssMode,
};

use crate::dpi::{apply_font_all, scale, window_dpi, UiFont};
use crate::ids::{
    APP_VERSION, BASE_DPI, ETR_NONE, ID_BTN_ABORT, ID_BTN_ABOUT, ID_BTN_ADD_FOLDER,
    ID_BTN_CLR_FOLDER, ID_BTN_LOAD, ID_BTN_OPTIONS, ID_BTN_REM_FOLDER, ID_BTN_SAVE,
    ID_BTN_SEL_TARGET, ID_BTN_START, ID_CHK_VSS, ID_EDIT_LOG, ID_EDIT_TARGET, ID_GRP_FOLDERS,
    ID_GRP_LOG, ID_GRP_SETTINGS, ID_GRP_TARGET, ID_LB_FOLDERS, ID_PB_PROGRESS, ID_STATUS_BAR,
    WM_APP_DONE, WM_APP_LOG, WM_APP_PHASE, WM_APP_PROGRESS,
};
use crate::options_dlg::show_options_dlg;
use crate::win32::{
    app_instance, append_log, create_button, create_checkbox, create_edit, create_group,
    create_listbox, create_log_edit, create_progress, create_status_bar, get_text, is_checked,
    lb_add, lb_clear, lb_items, lb_refresh_extent, lb_remove_sel, load_app_icon, msg_box,
    open_json_dlg, pick_folder, redraw_all, restart_elevated, save_json_dlg, set_checked,
    set_enabled, set_progress, set_status_text, set_text, wide, CheckState, DeferLayout,
    ElevateResult, EnableState, MsgKind, ProgressMode,
};

const CLASS_NAME: &str = "YAHBackupMainWnd";
const INIT_W_DIP: i32 = 884;
const INIT_H_DIP: i32 = 661;
const MIN_W_DIP: i32 = 700;
const MIN_H_DIP: i32 = 550;

static REGISTERED: OnceLock<()> = OnceLock::new();

struct MainState {
    dpi: u32,
    font: UiFont,
    cfg: Config,
    loading_ui: bool,
    closing_after_abort: bool,
    cancel: Option<CancelFlag>,
    worker: Option<JoinHandle<()>>,
    grp_settings: HWND,
    btn_load: HWND,
    btn_save: HWND,
    btn_about: HWND,
    grp_folders: HWND,
    lb_folders: HWND,
    btn_add: HWND,
    btn_remove: HWND,
    btn_clear: HWND,
    grp_target: HWND,
    edit_target: HWND,
    btn_select: HWND,
    chk_vss: HWND,
    btn_options: HWND,
    btn_start: HWND,
    btn_abort: HWND,
    pb_progress: HWND,
    grp_log: HWND,
    edit_log: HWND,
    status_bar: HWND,
}

/// Bridges core backup callbacks from the worker thread to the UI thread via `PostMessageW`.
struct GuiObserver {
    hwnd_raw: isize,
}

impl GuiObserver {
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd_raw as *mut _)
    }
}

impl BackupObserver for GuiObserver {
    fn on_log(&self, line: &str) {
        let boxed = Box::into_raw(Box::new(line.to_string()));
        let sent = unsafe {
            PostMessageW(
                Some(self.hwnd()),
                WM_APP_LOG,
                WPARAM(0),
                LPARAM(boxed as isize),
            )
        };
        if sent.is_err() {
            unsafe {
                drop(Box::from_raw(boxed));
            }
        }
    }

    fn on_phase(&self, phase: BackupPhase) {
        let code = match phase {
            BackupPhase::Scanning => 0usize,
            BackupPhase::Copying => 1usize,
            BackupPhase::ShadowCopy => 2usize,
            BackupPhase::Done => 3usize,
        };
        unsafe {
            let _ = PostMessageW(Some(self.hwnd()), WM_APP_PHASE, WPARAM(code), LPARAM(0));
        }
    }

    fn on_progress(&self, percent: u8, etr_secs: Option<u64>) {
        let etr = etr_secs.map(|s| s as isize).unwrap_or(ETR_NONE);
        unsafe {
            let _ = PostMessageW(
                Some(self.hwnd()),
                WM_APP_PROGRESS,
                WPARAM(percent as usize),
                LPARAM(etr),
            );
        }
    }
}

/// Creates, scales, populates, and shows the main YAHBackup window.
pub fn create_main_window(cfg: Config) -> Result<HWND, String> {
    register_class();

    // Avoid WS_CLIPCHILDREN: hollow BS_GROUPBOX controls need the parent to erase behind them.
    let style = WS_OVERLAPPEDWINDOW;
    let ex_style = WINDOW_EX_STYLE(0);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: INIT_W_DIP,
        bottom: INIT_H_DIP,
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, ex_style, BASE_DPI);
    }

    let state = Box::new(MainState {
        dpi: BASE_DPI,
        font: UiFont::for_dpi(BASE_DPI),
        cfg,
        loading_ui: false,
        closing_after_abort: false,
        cancel: None,
        worker: None,
        grp_settings: HWND::default(),
        btn_load: HWND::default(),
        btn_save: HWND::default(),
        btn_about: HWND::default(),
        grp_folders: HWND::default(),
        lb_folders: HWND::default(),
        btn_add: HWND::default(),
        btn_remove: HWND::default(),
        btn_clear: HWND::default(),
        grp_target: HWND::default(),
        edit_target: HWND::default(),
        btn_select: HWND::default(),
        chk_vss: HWND::default(),
        btn_options: HWND::default(),
        btn_start: HWND::default(),
        btn_abort: HWND::default(),
        pb_progress: HWND::default(),
        grp_log: HWND::default(),
        edit_log: HWND::default(),
        status_bar: HWND::default(),
    });

    let class_w = wide(CLASS_NAME);
    let title_w = wide("YAHBackup");
    let raw_state = Box::into_raw(state);

    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rc.right - rc.left,
            rc.bottom - rc.top,
            None,
            None,
            Some(app_instance()),
            Some(raw_state.cast()),
        )
    }
    .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

    // Adjust outer frame for actual monitor DPI now that `hwnd` exists.
    let actual_dpi = window_dpi(hwnd);
    if actual_dpi != BASE_DPI {
        let mut dpi_rc = RECT {
            left: 0,
            top: 0,
            right: scale(INIT_W_DIP, actual_dpi),
            bottom: scale(INIT_H_DIP, actual_dpi),
        };
        unsafe {
            let _ = AdjustWindowRectExForDpi(&mut dpi_rc, style, false, ex_style, actual_dpi);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                dpi_rc.right - dpi_rc.left,
                dpi_rc.bottom - dpi_rc.top,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | SWP_NOZORDER
                    | SWP_NOACTIVATE,
            );
        }
    }

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    Ok(hwnd)
}

fn register_class() {
    REGISTERED.get_or_init(|| {
        let hinst = app_instance();
        let icon = load_app_icon(hinst);
        let class_w = wide(CLASS_NAME);

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: hinst,
            hIcon: icon,
            hIconSm: icon,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            hbrBackground: HBRUSH(unsafe { GetSysColorBrush(COLOR_BTNFACE) }.0),
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };

        unsafe {
            RegisterClassExW(&wc);
        }
    });
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        let st = &mut *(cs.lpCreateParams as *mut MainState);
        st.dpi = window_dpi(hwnd);
        st.font = UiFont::for_dpi(st.dpi);
        build_controls(hwnd, st);
        load_cfg_to_ui(st);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut MainState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;

    match msg {
        WM_SIZE => {
            layout_main(hwnd, st);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
            mmi.ptMinTrackSize.x = scale(MIN_W_DIP, st.dpi);
            mmi.ptMinTrackSize.y = scale(MIN_H_DIP, st.dpi);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            st.dpi = new_dpi;
            st.font = UiFont::for_dpi(new_dpi);
            apply_font_all(hwnd, st.font.handle());
            lb_refresh_extent(st.lb_folders, st.font.handle());
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            layout_main(hwnd, st);
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            let ctrl = HWND(lparam.0 as *mut _);
            if ctrl == st.edit_log {
                let hdc = HDC(wparam.0 as *mut _);
                SetBkColor(hdc, COLORREF(GetSysColor(COLOR_WINDOW)));
                return LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            handle_cmd(hwnd, st, id);
            LRESULT(0)
        }
        WM_APP_LOG => {
            let line = Box::from_raw(lparam.0 as *mut String);
            append_log(st.edit_log, &line);
            LRESULT(0)
        }
        WM_APP_PHASE => {
            match wparam.0 {
                0 | 2 => set_progress(st.pb_progress, ProgressMode::Marquee),
                1 => set_progress(st.pb_progress, ProgressMode::Percent(0)),
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_PROGRESS => {
            let pct = (wparam.0.min(100)) as u8;
            set_progress(st.pb_progress, ProgressMode::Percent(pct));
            if lparam.0 >= 0 {
                let s = lparam.0 as u64;
                let h = s / 3600;
                let m = (s / 60) % 60;
                let sec = s % 60;
                set_status_text(
                    st.status_bar,
                    &format!("Estimated Time Remaining: {h:02}:{m:02}:{sec:02}"),
                );
            } else {
                set_status_text(st.status_bar, "");
            }
            LRESULT(0)
        }
        WM_APP_DONE => {
            on_backup_done(hwnd, st);
            LRESULT(0)
        }
        WM_CLOSE => {
            on_close(hwnd, st);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn build_controls(hwnd: HWND, st: &mut MainState) {
    st.grp_settings = create_group(hwnd, ID_GRP_SETTINGS, "Settings");
    st.btn_load = create_button(hwnd, ID_BTN_LOAD, "Load...");
    st.btn_save = create_button(hwnd, ID_BTN_SAVE, "Save...");
    st.btn_about = create_button(hwnd, ID_BTN_ABOUT, "About");

    st.grp_folders = create_group(hwnd, ID_GRP_FOLDERS, "Folders To Save");
    st.lb_folders = create_listbox(hwnd, ID_LB_FOLDERS);
    st.btn_add = create_button(hwnd, ID_BTN_ADD_FOLDER, "Add...");
    st.btn_remove = create_button(hwnd, ID_BTN_REM_FOLDER, "Remove");
    st.btn_clear = create_button(hwnd, ID_BTN_CLR_FOLDER, "Clear");

    st.grp_target = create_group(hwnd, ID_GRP_TARGET, "Target Folder");
    st.edit_target = create_edit(hwnd, ID_EDIT_TARGET, "");
    st.btn_select = create_button(hwnd, ID_BTN_SEL_TARGET, "Select...");

    st.chk_vss = create_checkbox(
        hwnd,
        ID_CHK_VSS,
        "Copy Currently Opened Files (requires Admin rights)",
    );
    st.btn_options = create_button(hwnd, ID_BTN_OPTIONS, "Options");

    st.btn_start = create_button(hwnd, ID_BTN_START, "Start Backup");
    st.btn_abort = create_button(hwnd, ID_BTN_ABORT, "Abort");
    st.pb_progress = create_progress(hwnd, ID_PB_PROGRESS);

    st.grp_log = create_group(hwnd, ID_GRP_LOG, "Log");
    st.edit_log = create_log_edit(hwnd, ID_EDIT_LOG);
    st.status_bar = create_status_bar(hwnd, ID_STATUS_BAR);

    set_enabled(st.btn_abort, EnableState::Disabled);
    set_status_text(st.status_bar, "");
    apply_font_all(hwnd, st.font.handle());
    layout_main(hwnd, st);
}

fn load_cfg_to_ui(st: &mut MainState) {
    st.loading_ui = true;
    let font = st.font.handle();

    lb_clear(st.lb_folders);
    for dir in &st.cfg.input_dirs {
        lb_add(st.lb_folders, &dir.to_string_lossy(), font);
    }

    set_text(st.edit_target, &st.cfg.dest_dir.to_string_lossy());
    set_checked(
        st.chk_vss,
        if st.cfg.vss == VssMode::Enabled {
            CheckState::Checked
        } else {
            CheckState::Unchecked
        },
    );

    st.loading_ui = false;
}

fn sync_ui_to_cfg(st: &mut MainState) {
    st.cfg.input_dirs = lb_items(st.lb_folders)
        .into_iter()
        .map(PathBuf::from)
        .collect();
    st.cfg.dest_dir = PathBuf::from(get_text(st.edit_target).trim());
    st.cfg.vss = if is_checked(st.chk_vss) {
        VssMode::Enabled
    } else {
        VssMode::Disabled
    };
}

fn handle_cmd(hwnd: HWND, st: &mut MainState, id: i32) {
    match id {
        ID_BTN_LOAD => on_load_cfg(hwnd, st),
        ID_BTN_SAVE => on_save_cfg(hwnd, st),
        ID_BTN_ABOUT => on_about(hwnd),
        ID_BTN_ADD_FOLDER => on_add_folder(hwnd, st),
        ID_BTN_REM_FOLDER => {
            lb_remove_sel(st.lb_folders, st.font.handle());
            sync_ui_to_cfg(st);
        }
        ID_BTN_CLR_FOLDER => {
            st.cfg.input_dirs.clear();
            load_cfg_to_ui(st);
        }
        ID_BTN_SEL_TARGET => on_select_target(hwnd, st),
        ID_CHK_VSS => on_vss_toggle(hwnd, st),
        ID_BTN_OPTIONS => {
            sync_ui_to_cfg(st);
            let _ = show_options_dlg(hwnd, &mut st.cfg);
        }
        ID_BTN_START => on_start_backup(hwnd, st),
        ID_BTN_ABORT => on_abort_backup(st),
        _ => {}
    }
}

fn on_load_cfg(hwnd: HWND, st: &mut MainState) {
    let Some(path) = open_json_dlg(hwnd) else {
        return;
    };

    match load_config(&path) {
        Ok(loaded) => {
            st.cfg = loaded;
            load_cfg_to_ui(st);
            msg_box(
                hwnd,
                "Load Config File",
                "Configuration loaded successfully.",
                MsgKind::Info,
            );
            if st.cfg.vss == VssMode::Enabled && !is_elevated() {
                on_vss_toggle(hwnd, st);
            }
        }
        Err(e) => msg_box(
            hwnd,
            "Load Config File Error",
            &format!("Failed to load configuration:\n\n{e}"),
            MsgKind::Error,
        ),
    }
}

fn on_save_cfg(hwnd: HWND, st: &mut MainState) {
    sync_ui_to_cfg(st);
    let Some(path) = save_json_dlg(hwnd) else {
        return;
    };

    match save_config(&st.cfg, &path) {
        Ok(()) => msg_box(
            hwnd,
            "Save Config File",
            "Configuration saved successfully.",
            MsgKind::Info,
        ),
        Err(e) => msg_box(
            hwnd,
            "Save Config File Error",
            &format!("Failed to save configuration:\n\n{e}"),
            MsgKind::Error,
        ),
    }
}

fn on_about(hwnd: HWND) {
    let text = format!(
        "YAHBackup {APP_VERSION}\n\n\
         Copyright (C) 2026 Dominik Klein\n\
         Licensed under GNU GPL v3.\n\n\
         GitHub:\n\
         https://github.com/asdfjkl/yahb\n\n\
         Credits:\n\
         - Application icon: KDE/oxygen-icons"
    );
    msg_box(hwnd, "About", &text, MsgKind::Info);
}

fn on_add_folder(hwnd: HWND, st: &mut MainState) {
    let Some(folder) = pick_folder(hwnd, "Select a folder to save") else {
        return;
    };

    sync_ui_to_cfg(st);
    if !st.cfg.input_dirs.contains(&folder) {
        st.cfg.input_dirs.push(folder);
        load_cfg_to_ui(st);
    }
}

fn on_select_target(hwnd: HWND, st: &mut MainState) {
    let Some(folder) = pick_folder(hwnd, "Select target folder") else {
        return;
    };

    sync_ui_to_cfg(st);
    st.cfg.dest_dir = folder;
    load_cfg_to_ui(st);
}

fn on_vss_toggle(hwnd: HWND, st: &mut MainState) {
    if st.loading_ui || !is_checked(st.chk_vss) || is_elevated() {
        return;
    }

    sync_ui_to_cfg(st);
    st.cfg.vss = VssMode::Enabled;
    let _ = save_default_config(&st.cfg);

    match restart_elevated(hwnd) {
        ElevateResult::Launched => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        ElevateResult::Cancelled => {
            st.cfg.vss = VssMode::Disabled;
            load_cfg_to_ui(st);
            let _ = save_default_config(&st.cfg);
        }
        ElevateResult::Failed(err) => {
            st.cfg.vss = VssMode::Disabled;
            load_cfg_to_ui(st);
            let _ = save_default_config(&st.cfg);
            msg_box(
                hwnd,
                "Elevation Failed",
                &format!("Could not restart with Administrator rights:\n{err}"),
                MsgKind::Error,
            );
        }
    }
}

fn on_start_backup(hwnd: HWND, st: &mut MainState) {
    if st.worker.is_some() {
        return;
    }

    sync_ui_to_cfg(st);
    let plan = match validate_config(&st.cfg) {
        Ok(p) => p,
        Err(e) => {
            msg_box(hwnd, "Error", &e.to_string(), MsgKind::Error);
            return;
        }
    };

    set_text(st.edit_log, "");
    set_status_text(st.status_bar, "");
    set_ui_running(st, EnableState::Disabled);
    set_progress(st.pb_progress, ProgressMode::Marquee);

    let cancel = CancelFlag::new();
    let worker_cancel = cancel.clone();
    let hwnd_raw = hwnd.0 as isize;

    let handle = thread::spawn(move || {
        let _com = ComGuard::init(ComModel::MultiThreaded);
        let _sleep = SleepGuard::acquire();
        let obs = GuiObserver { hwnd_raw };
        let _ = run_backup(plan, &obs, &worker_cancel);
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_DONE, WPARAM(0), LPARAM(0));
        }
    });

    st.cancel = Some(cancel);
    st.worker = Some(handle);
}

fn on_abort_backup(st: &mut MainState) {
    if let Some(cancel) = &st.cancel {
        set_enabled(st.btn_abort, EnableState::Disabled);
        cancel.cancel();
        set_progress(st.pb_progress, ProgressMode::Idle);
    }
}

fn on_backup_done(hwnd: HWND, st: &mut MainState) {
    if let Some(handle) = st.worker.take() {
        let _ = handle.join();
    }
    st.cancel = None;

    set_progress(st.pb_progress, ProgressMode::Percent(100));
    set_ui_running(st, EnableState::Enabled);
    append_log(st.edit_log, "");
    append_log(st.edit_log, "Finished.");
    set_progress(st.pb_progress, ProgressMode::Idle);
    set_status_text(st.status_bar, "");

    if st.closing_after_abort {
        save_and_close(hwnd, st);
    }
}

fn on_close(hwnd: HWND, st: &mut MainState) {
    if st.worker.is_some() {
        st.closing_after_abort = true;
        on_abort_backup(st);
        set_status_text(st.status_bar, "Aborting backup before closing...");
        return;
    }

    save_and_close(hwnd, st);
}

fn save_and_close(hwnd: HWND, st: &mut MainState) {
    sync_ui_to_cfg(st);
    if let Err(e) = save_default_config(&st.cfg) {
        msg_box(
            hwnd,
            "Error",
            &format!("Failed to save configuration:\n{e}"),
            MsgKind::Error,
        );
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

fn set_ui_running(st: &MainState, idle_controls: EnableState) {
    let abort_state = match idle_controls {
        EnableState::Enabled => EnableState::Disabled,
        EnableState::Disabled => EnableState::Enabled,
    };

    for ctrl in [
        st.btn_load,
        st.btn_save,
        st.btn_about,
        st.btn_add,
        st.btn_remove,
        st.btn_clear,
        st.edit_target,
        st.btn_select,
        st.chk_vss,
        st.btn_options,
        st.btn_start,
    ] {
        set_enabled(ctrl, idle_controls);
    }
    set_enabled(st.btn_abort, abort_state);
}

fn layout_main(hwnd: HWND, st: &MainState) {
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() {
        return;
    }

    // Let the status bar auto-dock to the bottom first, then read its actual height.
    unsafe {
        SendMessageW(st.status_bar, WM_SIZE, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    let mut sb_rc = RECT::default();
    let sb_h = if unsafe { GetWindowRect(st.status_bar, &mut sb_rc) }.is_ok() {
        sb_rc.bottom - sb_rc.top
    } else {
        scale(22, st.dpi)
    };

    let d = st.dpi;
    let m = scale(12, d);
    let pad = scale(8, d);
    let gap = scale(6, d);
    let grp_top = scale(20, d);
    let btn_w = scale(78, d);
    let btn_h = scale(25, d);

    let cw = rc.right - rc.left;
    let ch = (rc.bottom - rc.top) - sb_h;
    let full_w = cw - 2 * m;

    let mut lay = DeferLayout::begin(20);
    let mut y = scale(8, d);

    // 1. Settings group.
    let settings_h = grp_top + btn_h + pad;
    lay.place(st.grp_settings, m, y, full_w, settings_h);
    lay.place(st.btn_load, m + pad, y + grp_top, btn_w, btn_h);
    lay.place(st.btn_save, m + pad + btn_w + gap, y + grp_top, btn_w, btn_h);
    let about_w = scale(66, d);
    lay.place(
        st.btn_about,
        m + full_w - pad - about_w,
        y + grp_top,
        about_w,
        btn_h,
    );
    y += settings_h + gap;

    // 2. Folders To Save group (scales smoothly when window grows taller).
    let folders_h = scale(220, d);
    lay.place(st.grp_folders, m, y, full_w, folders_h);
    let fbtn_y = y + folders_h - pad - btn_h;
    let flb_h = (fbtn_y - gap - (y + grp_top)).max(scale(60, d));
    lay.place(st.lb_folders, m + pad, y + grp_top, full_w - 2 * pad, flb_h);
    lay.place(st.btn_add, m + pad, fbtn_y, btn_w, btn_h);
    lay.place(st.btn_remove, m + pad + btn_w + gap, fbtn_y, btn_w, btn_h);
    lay.place(
        st.btn_clear,
        m + pad + 2 * (btn_w + gap),
        fbtn_y,
        btn_w,
        btn_h,
    );
    y += folders_h + gap;

    // 3. Target Folder group.
    let target_h = grp_top + btn_h + pad;
    lay.place(st.grp_target, m, y, full_w, target_h);
    let edit_w = (full_w - 2 * pad - btn_w - gap).max(scale(100, d));
    lay.place(st.edit_target, m + pad, y + grp_top, edit_w, btn_h);
    lay.place(
        st.btn_select,
        m + full_w - pad - btn_w,
        y + grp_top,
        btn_w,
        btn_h,
    );
    y += target_h + gap;

    // 4. VSS checkbox + Options button row.
    let chk_w = (full_w - btn_w - gap - pad).max(scale(200, d));
    lay.place(st.chk_vss, m + pad, y + scale(2, d), chk_w, scale(21, d));
    lay.place(st.btn_options, m + full_w - btn_w, y, btn_w, btn_h);
    y += btn_h + gap;

    // 5. Start Backup + Abort + ProgressBar row.
    let start_w = scale(96, d);
    lay.place(st.btn_start, m + pad, y, start_w, btn_h);
    let abort_x = m + pad + start_w + gap;
    lay.place(st.btn_abort, abort_x, y, btn_w, btn_h);
    let pb_x = abort_x + btn_w + gap;
    let pb_w = (m + full_w - pb_x).max(scale(80, d));
    lay.place(st.pb_progress, pb_x, y, pb_w, btn_h);
    y += btn_h + gap;

    // 6. Log group fills remaining height down to status bar.
    let log_h = (ch - m - y).max(scale(80, d));
    lay.place(st.grp_log, m, y, full_w, log_h);
    lay.place(
        st.edit_log,
        m + pad,
        y + grp_top,
        full_w - 2 * pad,
        (log_h - grp_top - pad).max(scale(40, d)),
    );

    drop(lay);
    redraw_all(hwnd);
}
