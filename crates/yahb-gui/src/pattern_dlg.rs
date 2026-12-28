//! Modal "Add File Pattern" Win32 dialog matching C# `FilePatternDialog`.

use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetSysColorBrush, SetBkMode, SetTextColor, COLOR_BTNFACE, HBRUSH, HDC, TRANSPARENT,
};
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SendMessageW, SetWindowLongPtrW, SetWindowPos, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, IDC_ARROW, IDCANCEL, IDOK, SWP_NOACTIVATE, SWP_NOZORDER, WM_CLOSE, WM_COMMAND,
    WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_NCCREATE, WM_NCDESTROY, WM_SIZE, WNDCLASSEXW, WS_CAPTION,
    WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU,
};
use yahb_core::validate_pattern;

use crate::dpi::{apply_font_all, scale, window_dpi, UiFont};
use crate::ids::{
    ID_PAT_BTN_CANCEL, ID_PAT_BTN_OK, ID_PAT_EDIT, ID_PAT_LBL_1, ID_PAT_LBL_2, ID_PAT_LBL_3,
    ID_PAT_LBL_4, ID_PAT_LBL_ERR,
};
use crate::win32::{
    app_instance, center_on_parent, create_button, create_def_button, create_edit, create_label,
    get_text, run_modal_loop, set_text, set_visible, wide, DeferLayout, Visibility,
};

const CLASS_NAME: &str = "YAHBackupPatternDlg";
const DLG_W_DIP: i32 = 300;
const DLG_H_DIP: i32 = 210;
const ERR_COLOR_RGB: u32 = 0x0000_00C0; // Crimson red (BGR).

static REGISTERED: OnceLock<()> = OnceLock::new();

struct PatternState {
    dpi: u32,
    font: UiFont,
    lbl1: HWND,
    lbl2: HWND,
    lbl3: HWND,
    lbl4: HWND,
    edit: HWND,
    lbl_err: HWND,
    btn_ok: HWND,
    btn_cancel: HWND,
    result: *mut Option<String>,
}

/// Shows the modal Add File Pattern dialog; returns `Some(pattern)` on OK.
pub fn show_pattern_dlg(owner: HWND) -> Option<String> {
    register_class();

    let dpi = window_dpi(owner);
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
    let ex_style = WS_EX_DLGMODALFRAME;

    let mut rc = RECT {
        left: 0,
        top: 0,
        right: scale(DLG_W_DIP, dpi),
        bottom: scale(DLG_H_DIP, dpi),
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, ex_style, dpi);
    }

    let mut result: Option<String> = None;
    let state = Box::new(PatternState {
        dpi,
        font: UiFont::for_dpi(dpi),
        lbl1: HWND::default(),
        lbl2: HWND::default(),
        lbl3: HWND::default(),
        lbl4: HWND::default(),
        edit: HWND::default(),
        lbl_err: HWND::default(),
        btn_ok: HWND::default(),
        btn_cancel: HWND::default(),
        result: &mut result,
    });

    let class_w = wide(CLASS_NAME);
    let title_w = wide("Add File Pattern");
    let raw_state = Box::into_raw(state);

    let dlg = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            style,
            0,
            0,
            rc.right - rc.left,
            rc.bottom - rc.top,
            Some(owner),
            None,
            Some(app_instance()),
            Some(raw_state.cast()),
        )
    };

    let Ok(dlg) = dlg else {
        unsafe {
            drop(Box::from_raw(raw_state));
        }
        return None;
    };

    center_on_parent(dlg, owner);
    run_modal_loop(dlg, owner);
    result
}

fn register_class() {
    REGISTERED.get_or_init(|| {
        let class_w = wide(CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(pattern_wnd_proc),
            hInstance: app_instance(),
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

unsafe extern "system" fn pattern_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        let state = &mut *(cs.lpCreateParams as *mut PatternState);
        build_controls(hwnd, state);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PatternState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;

    match msg {
        WM_SIZE => {
            layout_dialog(hwnd, state);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            state.dpi = new_dpi;
            state.font = UiFont::for_dpi(new_dpi);
            apply_font_all(hwnd, state.font.handle());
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
            layout_dialog(hwnd, state);
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            let ctrl = HWND(lparam.0 as *mut _);
            if ctrl == state.lbl_err {
                let hdc = HDC(wparam.0 as *mut _);
                SetTextColor(hdc, COLORREF(ERR_COLOR_RGB));
                SetBkMode(hdc, TRANSPARENT);
                return LRESULT(GetSysColorBrush(COLOR_BTNFACE).0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            if id == ID_PAT_BTN_OK || id == IDOK.0 {
                on_ok(hwnd, state);
                return LRESULT(0);
            }
            if id == ID_PAT_BTN_CANCEL || id == IDCANCEL.0 {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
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

fn build_controls(hwnd: HWND, st: &mut PatternState) {
    st.lbl1 = create_label(hwnd, ID_PAT_LBL_1, "Enter a file name pattern.");
    st.lbl2 = create_label(hwnd, ID_PAT_LBL_2, "'*' matches any number of characters.");
    st.lbl3 = create_label(hwnd, ID_PAT_LBL_3, "'?' matches exactly one character.");
    st.lbl4 = create_label(hwnd, ID_PAT_LBL_4, "Pattern:");
    st.edit = create_edit(hwnd, ID_PAT_EDIT, "*.txt");
    st.lbl_err = create_label(hwnd, ID_PAT_LBL_ERR, "");
    st.btn_ok = create_def_button(hwnd, ID_PAT_BTN_OK, "OK");
    st.btn_cancel = create_button(hwnd, ID_PAT_BTN_CANCEL, "Cancel");

    set_visible(st.lbl_err, Visibility::Hide);
    apply_font_all(hwnd, st.font.handle());
    layout_dialog(hwnd, st);

    unsafe {
        let _ = SetFocus(Some(st.edit));
        SendMessageW(st.edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
}

fn layout_dialog(hwnd: HWND, st: &PatternState) {
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() {
        return;
    }

    let d = st.dpi;
    let m = scale(12, d);
    let w = (rc.right - rc.left) - 2 * m;
    let h = rc.bottom - rc.top;
    let lbl_h = scale(18, d);
    let edit_h = scale(24, d);
    let btn_w = scale(78, d);
    let btn_h = scale(26, d);
    let gap = scale(8, d);

    let mut lay = DeferLayout::begin(8);
    lay.place(st.lbl1, m, scale(12, d), w, lbl_h);
    lay.place(st.lbl2, m, scale(38, d), w, lbl_h);
    lay.place(st.lbl3, m, scale(56, d), w, lbl_h);
    lay.place(st.lbl4, m, scale(84, d), w, lbl_h);
    lay.place(st.edit, m, scale(104, d), w, edit_h);
    lay.place(st.lbl_err, m, scale(134, d), w, lbl_h);

    let btn_y = h - m - btn_h;
    let cancel_x = rc.right - m - btn_w;
    let ok_x = cancel_x - gap - btn_w;
    lay.place(st.btn_ok, ok_x, btn_y, btn_w, btn_h);
    lay.place(st.btn_cancel, cancel_x, btn_y, btn_w, btn_h);
}

fn on_ok(hwnd: HWND, st: &mut PatternState) {
    let pattern = get_text(st.edit);
    match validate_pattern(&pattern) {
        Ok(()) => {
            unsafe {
                *st.result = Some(pattern);
                let _ = DestroyWindow(hwnd);
            }
        }
        Err(bad) => {
            let msg = if bad.is_empty() {
                "Pattern cannot be empty.".to_string()
            } else {
                let joined: Vec<String> = bad.into_iter().map(|c| c.to_string()).collect();
                format!("Invalid characters: {}", joined.join(" "))
            };
            set_text(st.lbl_err, &msg);
            set_visible(st.lbl_err, Visibility::Show);
            unsafe {
                let _ = SetFocus(Some(st.edit));
                SendMessageW(st.edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
        }
    }
}
