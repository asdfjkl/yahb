//! Low-level Win32 UI abstraction layer: controls, layouts, Shell dialogs, UAC elevation.

use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HINSTANCE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetTextExtentPoint32W, RedrawWindow, ReleaseDC, SelectObject, HFONT, HGDIOBJ,
    RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, BST_CHECKED, BST_UNCHECKED, EM_REPLACESEL, EM_SETLIMITTEXT, EM_SETSEL,
    ICC_BAR_CLASSES, ICC_PROGRESS_CLASS, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
    PBM_SETMARQUEE, PBM_SETPOS, PBM_SETRANGE32, PBS_MARQUEE, PROGRESS_CLASSW, SBARS_SIZEGRIP,
    SB_SETTEXTW, STATUSCLASSNAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog, ShellExecuteExW,
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, SHELLEXECUTEINFOW, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CreateWindowExW, DeferWindowPos, DispatchMessageW, EndDeferWindowPos,
    GetMessageW, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    IsDialogMessageW, IsWindow, LoadIconW, MessageBoxW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage,
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_GROUPBOX, BS_PUSHBUTTON,
    ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, GWL_STYLE, HDWP, HICON, HMENU,
    HWND_TOP, LBS_EXTENDEDSEL, LBS_NOINTEGRALHEIGHT, LB_ADDSTRING, LB_DELETESTRING, LB_GETCOUNT,
    LB_GETSELCOUNT, LB_GETSELITEMS, LB_GETTEXT, LB_GETTEXTLEN, LB_RESETCONTENT,
    LB_SETHORIZONTALEXTENT, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MSG,
    SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNORMAL,
    WINDOW_EX_STYLE, WINDOW_STYLE, WS_BORDER, WS_CHILD, WS_EX_CLIENTEDGE, WS_EX_TRANSPARENT,
    WS_HSCROLL, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::ids::IDI_APP_ICON;

const MARQUEE_INTERVAL_MS: isize = 30;
const LOG_EDIT_MAX_CHARS: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Checked,
    Unchecked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnableState {
    Enabled,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Show,
    Hide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressMode {
    Idle,
    Marquee,
    Percent(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsgKind {
    Info,
    Error,
}

#[derive(Debug)]
pub enum ElevateResult {
    Launched,
    Cancelled,
    Failed(String),
}

/// Encodes a Rust string into null-terminated UTF-16.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn app_instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }
        .map(HINSTANCE::from)
        .unwrap_or_default()
}

pub fn init_common_controls() {
    let icc = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_STANDARD_CLASSES | ICC_PROGRESS_CLASS | ICC_BAR_CLASSES,
    };
    unsafe {
        let _ = InitCommonControlsEx(&icc);
    }
}

pub fn load_app_icon(hinst: HINSTANCE) -> HICON {
    unsafe { LoadIconW(Some(hinst), PCWSTR(IDI_APP_ICON as usize as *const u16)) }
        .unwrap_or_default()
}

pub fn create_group(parent: HWND, id: i32, text: &str) -> HWND {
    create_ctrl(
        parent,
        id,
        "BUTTON",
        text,
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(BS_GROUPBOX as u32),
        WS_EX_TRANSPARENT,
    )
}

pub fn create_button(parent: HWND, id: i32, text: &str) -> HWND {
    create_ctrl(
        parent,
        id,
        "BUTTON",
        text,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
    )
}

pub fn create_def_button(parent: HWND, id: i32, text: &str) -> HWND {
    create_ctrl(
        parent,
        id,
        "BUTTON",
        text,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
    )
}

pub fn create_checkbox(parent: HWND, id: i32, text: &str) -> HWND {
    create_ctrl(
        parent,
        id,
        "BUTTON",
        text,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
        WINDOW_EX_STYLE(0),
    )
}

pub fn create_label(parent: HWND, id: i32, text: &str) -> HWND {
    create_ctrl(
        parent,
        id,
        "STATIC",
        text,
        WS_CHILD | WS_VISIBLE,
        WINDOW_EX_STYLE(0),
    )
}

pub fn create_edit(parent: HWND, id: i32, text: &str) -> HWND {
    create_ctrl(
        parent,
        id,
        "EDIT",
        text,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
        WS_EX_CLIENTEDGE,
    )
}

pub fn create_log_edit(parent: HWND, id: i32) -> HWND {
    let hwnd = create_ctrl(
        parent,
        id,
        "EDIT",
        "",
        WS_CHILD
            | WS_VISIBLE
            | WS_VSCROLL
            | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32),
        WS_EX_CLIENTEDGE,
    );
    unsafe {
        SendMessageW(
            hwnd,
            EM_SETLIMITTEXT,
            Some(WPARAM(LOG_EDIT_MAX_CHARS)),
            Some(LPARAM(0)),
        );
    }
    hwnd
}

pub fn create_listbox(parent: HWND, id: i32) -> HWND {
    create_ctrl(
        parent,
        id,
        "LISTBOX",
        "",
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WS_BORDER
            | WS_VSCROLL
            | WS_HSCROLL
            | WINDOW_STYLE((LBS_EXTENDEDSEL | LBS_NOINTEGRALHEIGHT) as u32),
        WS_EX_CLIENTEDGE,
    )
}

pub fn create_progress(parent: HWND, id: i32) -> HWND {
    let class_w = PROGRESS_CLASSW;
    let empty_w = wide("");
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_w,
            PCWSTR(empty_w.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            0,
            0,
            Some(parent),
            Some(HMENU(id as isize as *mut _)),
            Some(app_instance()),
            None,
        )
    }
    .unwrap_or_default();

    unsafe {
        SendMessageW(hwnd, PBM_SETRANGE32, Some(WPARAM(0)), Some(LPARAM(100)));
    }
    hwnd
}

pub fn create_status_bar(parent: HWND, id: i32) -> HWND {
    let class_w = STATUSCLASSNAMEW;
    let empty_w = wide("");
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_w,
            PCWSTR(empty_w.as_ptr()),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(SBARS_SIZEGRIP),
            0,
            0,
            0,
            0,
            Some(parent),
            Some(HMENU(id as isize as *mut _)),
            Some(app_instance()),
            None,
        )
    }
    .unwrap_or_default()
}

fn create_ctrl(
    parent: HWND,
    id: i32,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
) -> HWND {
    let class_w = wide(class);
    let text_w = wide(text);
    unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(text_w.as_ptr()),
            style,
            0,
            0,
            0,
            0,
            Some(parent),
            Some(HMENU(id as isize as *mut _)),
            Some(app_instance()),
            None,
        )
    }
    .unwrap_or_default()
}

/// Flicker-free batched control positioning wrapper around `DeferWindowPos`.
pub struct DeferLayout {
    hdwp: Option<HDWP>,
}

impl DeferLayout {
    pub fn begin(count: i32) -> Self {
        let hdwp = unsafe { BeginDeferWindowPos(count) }.ok();
        Self { hdwp }
    }

    pub fn place(&mut self, hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS;
        if let Some(hdwp) = self.hdwp {
            self.hdwp = unsafe { DeferWindowPos(hdwp, hwnd, None, x, y, w, h, flags) }.ok();
            return;
        }
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), x, y, w, h, flags);
        }
    }
}

/// Forces clean background erase and repaint of `hwnd` and all child controls after layout.
pub fn redraw_all(hwnd: HWND) {
    unsafe {
        let _ = RedrawWindow(
            Some(hwnd),
            None,
            None,
            RDW_ERASE | RDW_INVALIDATE | RDW_ALLCHILDREN,
        );
    }
}

impl Drop for DeferLayout {
    fn drop(&mut self) {
        if let Some(hdwp) = self.hdwp.take() {
            unsafe {
                let _ = EndDeferWindowPos(hdwp);
            }
        }
    }
}

pub fn get_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }

    let mut buf = vec![0u16; (len + 1) as usize];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..copied as usize])
}

pub fn set_text(hwnd: HWND, text: &str) {
    let w = wide(text);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

pub fn append_log(hwnd: HWND, line: &str) {
    let len = unsafe { GetWindowTextLengthW(hwnd) } as usize;
    let mut text = String::with_capacity(line.len() + 2);
    text.push_str(line);
    text.push_str("\r\n");
    let w = wide(&text);

    unsafe {
        SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(len)), Some(LPARAM(len as isize)));
        SendMessageW(
            hwnd,
            EM_REPLACESEL,
            Some(WPARAM(0)),
            Some(LPARAM(w.as_ptr() as isize)),
        );
    }
}

pub fn lb_clear(hwnd: HWND) {
    unsafe {
        SendMessageW(hwnd, LB_RESETCONTENT, None, None);
        SendMessageW(hwnd, LB_SETHORIZONTALEXTENT, Some(WPARAM(0)), None);
    }
}

pub fn lb_add(hwnd: HWND, text: &str, font: HFONT) {
    let w = wide(text);
    unsafe {
        SendMessageW(
            hwnd,
            LB_ADDSTRING,
            None,
            Some(LPARAM(w.as_ptr() as isize)),
        );
    }
    lb_refresh_extent(hwnd, font);
}

pub fn lb_items(hwnd: HWND) -> Vec<String> {
    let count = unsafe { SendMessageW(hwnd, LB_GETCOUNT, None, None) }.0;
    if count <= 0 {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let len = unsafe { SendMessageW(hwnd, LB_GETTEXTLEN, Some(WPARAM(idx as usize)), None) }.0;
        if len < 0 {
            continue;
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let got = unsafe {
            SendMessageW(
                hwnd,
                LB_GETTEXT,
                Some(WPARAM(idx as usize)),
                Some(LPARAM(buf.as_mut_ptr() as isize)),
            )
        }
        .0;
        if got >= 0 {
            out.push(String::from_utf16_lossy(&buf[..got as usize]));
        }
    }
    out
}

pub fn lb_remove_sel(hwnd: HWND, font: HFONT) {
    let sel_count = unsafe { SendMessageW(hwnd, LB_GETSELCOUNT, None, None) }.0;
    if sel_count <= 0 {
        return;
    }

    let mut indices = vec![0i32; sel_count as usize];
    let got = unsafe {
        SendMessageW(
            hwnd,
            LB_GETSELITEMS,
            Some(WPARAM(sel_count as usize)),
            Some(LPARAM(indices.as_mut_ptr() as isize)),
        )
    }
    .0;

    for &idx in indices[..got.max(0) as usize].iter().rev() {
        unsafe {
            SendMessageW(hwnd, LB_DELETESTRING, Some(WPARAM(idx as usize)), None);
        }
    }
    lb_refresh_extent(hwnd, font);
}

/// Computes horizontal scrollbar extent for long paths inside a ListBox.
pub fn lb_refresh_extent(hwnd: HWND, font: HFONT) {
    let items = lb_items(hwnd);
    if items.is_empty() {
        unsafe {
            SendMessageW(hwnd, LB_SETHORIZONTALEXTENT, Some(WPARAM(0)), None);
        }
        return;
    }

    let hdc = unsafe { GetDC(Some(hwnd)) };
    if hdc.is_invalid() {
        return;
    }

    let prev = unsafe { SelectObject(hdc, HGDIOBJ(font.0)) };
    let mut max_w = 0i32;
    let mut sz = windows::Win32::Foundation::SIZE::default();

    for item in &items {
        let u16s: Vec<u16> = item.encode_utf16().collect();
        unsafe {
            if GetTextExtentPoint32W(hdc, &u16s, &mut sz).as_bool() && sz.cx > max_w {
                max_w = sz.cx;
            }
        }
    }

    unsafe {
        SelectObject(hdc, prev);
        ReleaseDC(Some(hwnd), hdc);
        SendMessageW(
            hwnd,
            LB_SETHORIZONTALEXTENT,
            Some(WPARAM((max_w + 16).max(0) as usize)),
            None,
        );
    }
}

pub fn is_checked(hwnd: HWND) -> bool {
    let state = unsafe { SendMessageW(hwnd, BM_GETCHECK, None, None) }.0 as u32;
    state == BST_CHECKED.0
}

pub fn set_checked(hwnd: HWND, state: CheckState) {
    let val = match state {
        CheckState::Checked => BST_CHECKED.0,
        CheckState::Unchecked => BST_UNCHECKED.0,
    };
    unsafe {
        SendMessageW(hwnd, BM_SETCHECK, Some(WPARAM(val as usize)), None);
    }
}

pub fn set_enabled(hwnd: HWND, state: EnableState) {
    let on = state == EnableState::Enabled;
    unsafe {
        let _ = EnableWindow(hwnd, on);
    }
}

pub fn set_visible(hwnd: HWND, vis: Visibility) {
    let cmd = match vis {
        Visibility::Show => SW_SHOW,
        Visibility::Hide => SW_HIDE,
    };
    unsafe {
        let _ = ShowWindow(hwnd, cmd);
    }
}

pub fn set_progress(hwnd: HWND, mode: ProgressMode) {
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    match mode {
        ProgressMode::Marquee => {
            if (style & PBS_MARQUEE) == 0 {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWL_STYLE, (style | PBS_MARQUEE) as isize);
                }
            }
            unsafe {
                SendMessageW(
                    hwnd,
                    PBM_SETMARQUEE,
                    Some(WPARAM(1)),
                    Some(LPARAM(MARQUEE_INTERVAL_MS)),
                );
            }
        }
        ProgressMode::Idle => {
            if (style & PBS_MARQUEE) != 0 {
                unsafe {
                    SendMessageW(hwnd, PBM_SETMARQUEE, Some(WPARAM(0)), Some(LPARAM(0)));
                    SetWindowLongPtrW(hwnd, GWL_STYLE, (style & !PBS_MARQUEE) as isize);
                }
            }
            unsafe {
                SendMessageW(hwnd, PBM_SETPOS, Some(WPARAM(0)), None);
            }
        }
        ProgressMode::Percent(pct) => {
            if (style & PBS_MARQUEE) != 0 {
                unsafe {
                    SendMessageW(hwnd, PBM_SETMARQUEE, Some(WPARAM(0)), Some(LPARAM(0)));
                    SetWindowLongPtrW(hwnd, GWL_STYLE, (style & !PBS_MARQUEE) as isize);
                }
            }
            unsafe {
                SendMessageW(hwnd, PBM_SETPOS, Some(WPARAM(pct.min(100) as usize)), None);
            }
        }
    }
}

pub fn set_status_text(hwnd: HWND, text: &str) {
    let w = wide(text);
    unsafe {
        SendMessageW(hwnd, SB_SETTEXTW, Some(WPARAM(0)), Some(LPARAM(w.as_ptr() as isize)));
    }
}

pub fn msg_box(owner: HWND, title: &str, text: &str, kind: MsgKind) {
    let icon = match kind {
        MsgKind::Info => MB_ICONINFORMATION,
        MsgKind::Error => MB_ICONERROR,
    };
    let t = wide(title);
    let m = wide(text);
    unsafe {
        MessageBoxW(
            Some(owner),
            PCWSTR(m.as_ptr()),
            PCWSTR(t.as_ptr()),
            MB_OK | icon,
        );
    }
}

/// Modern Explorer folder picker via COM `IFileOpenDialog` (`FOS_PICKFOLDERS`).
pub fn pick_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    let dlg: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

    let opts = unsafe { dlg.GetOptions() }.ok()?;
    unsafe {
        let _ = dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        let title_w = wide(title);
        let _ = dlg.SetTitle(PCWSTR(title_w.as_ptr()));
        dlg.Show(Some(owner)).ok()?;
    }

    let item = unsafe { dlg.GetResult() }.ok()?;
    shell_item_path(&item)
}

/// Opens a `.json` config file via COM `IFileOpenDialog`.
pub fn open_json_dlg(owner: HWND) -> Option<PathBuf> {
    let dlg: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

    let title_w = wide("Load Config File (.json)");
    let name_w = wide("JSON Config Files (*.json)");
    let spec_w = wide("*.json");
    let ext_w = wide("json");
    let filter = [COMDLG_FILTERSPEC {
        pszName: PCWSTR(name_w.as_ptr()),
        pszSpec: PCWSTR(spec_w.as_ptr()),
    }];

    unsafe {
        let opts = dlg.GetOptions().ok()?;
        let _ = dlg.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
        let _ = dlg.SetTitle(PCWSTR(title_w.as_ptr()));
        let _ = dlg.SetFileTypes(&filter);
        let _ = dlg.SetDefaultExtension(PCWSTR(ext_w.as_ptr()));
        dlg.Show(Some(owner)).ok()?;
    }

    let item = unsafe { dlg.GetResult() }.ok()?;
    shell_item_path(&item)
}

/// Picks a `.json` save destination via COM `IFileSaveDialog`.
pub fn save_json_dlg(owner: HWND) -> Option<PathBuf> {
    let dlg: IFileSaveDialog =
        unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

    let title_w = wide("Save Config File (.json)");
    let name_w = wide("JSON Config Files (*.json)");
    let spec_w = wide("*.json");
    let ext_w = wide("json");
    let filter = [COMDLG_FILTERSPEC {
        pszName: PCWSTR(name_w.as_ptr()),
        pszSpec: PCWSTR(spec_w.as_ptr()),
    }];

    unsafe {
        let opts = dlg.GetOptions().ok()?;
        let _ = dlg.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT);
        let _ = dlg.SetTitle(PCWSTR(title_w.as_ptr()));
        let _ = dlg.SetFileTypes(&filter);
        let _ = dlg.SetDefaultExtension(PCWSTR(ext_w.as_ptr()));
        dlg.Show(Some(owner)).ok()?;
    }

    let item = unsafe { dlg.GetResult() }.ok()?;
    shell_item_path(&item)
}

fn shell_item_path(item: &windows::Win32::UI::Shell::IShellItem) -> Option<PathBuf> {
    let raw: PWSTR = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    if raw.is_null() {
        return None;
    }

    let slice = unsafe { raw.as_wide() };
    let path = PathBuf::from(OsString::from_wide(slice));
    unsafe {
        CoTaskMemFree(Some(raw.0.cast()));
    }
    Some(path)
}

/// Respawns the current executable elevated via UAC `"runas"`.
pub fn restart_elevated(owner: HWND) -> ElevateResult {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return ElevateResult::Failed(e.to_string()),
    };

    let verb_w = wide("runas");
    let file_w: Vec<u16> = exe.as_os_str().encode_wide().chain(std::iter::once(0)).collect();

    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        hwnd: owner,
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(file_w.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    if unsafe { ShellExecuteExW(&mut info) }.is_ok() {
        return ElevateResult::Launched;
    }

    let err = std::io::Error::last_os_error();
    if err.raw_os_error().unwrap_or(0) as u32 == ERROR_CANCELLED.0 {
        return ElevateResult::Cancelled;
    }

    ElevateResult::Failed(err.to_string())
}

/// Centers `hwnd` over `owner` keeping its current size.
pub fn center_on_parent(hwnd: HWND, owner: HWND) {
    let mut orect = RECT::default();
    let mut wrect = RECT::default();
    unsafe {
        if GetWindowRect(owner, &mut orect).is_err() || GetWindowRect(hwnd, &mut wrect).is_err() {
            return;
        }
    }

    let ow = orect.right - orect.left;
    let oh = orect.bottom - orect.top;
    let ww = wrect.right - wrect.left;
    let wh = wrect.bottom - wrect.top;

    let x = (orect.left + (ow - ww) / 2).max(0);
    let y = (orect.top + (oh - wh) / 2).max(0);

    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Runs a Petzold-style modal loop disabling `owner` until `dialog` is destroyed.
pub fn run_modal_loop(dialog: HWND, owner: HWND) {
    unsafe {
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(dialog, SW_SHOW);
    }

    let mut msg = MSG::default();
    while unsafe { IsWindow(Some(dialog)).as_bool() } {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
        if ret <= 0 {
            break;
        }

        if unsafe { IsDialogMessageW(dialog, &msg).as_bool() } {
            continue;
        }

        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        let _ = EnableWindow(owner, true);
        let _ = SetForegroundWindow(owner);
        let _ = SetFocus(Some(owner));
    }
}
