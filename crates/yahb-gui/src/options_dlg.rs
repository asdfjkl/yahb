//! Modal resizable "Options" Win32 dialog matching C# `OptionsDialog` (High-DPI friendly).

use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetSysColorBrush, COLOR_BTNFACE, HBRUSH};
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SetWindowLongPtrW, SetWindowPos, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA,
    IDC_ARROW, IDCANCEL, IDOK, MINMAXINFO, SWP_NOACTIVATE, SWP_NOZORDER, WM_CLOSE, WM_COMMAND,
    WM_DPICHANGED, WM_GETMINMAXINFO, WM_NCCREATE, WM_NCDESTROY, WM_SIZE, WNDCLASSEXW, WS_CAPTION,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use yahb_core::{Config, RecurseMode, RunMode, Verbosity};

use crate::dpi::{apply_font_all, scale, window_dpi, UiFont};
use crate::ids::{
    ID_OPT_ADD_EXD, ID_OPT_ADD_EXF, ID_OPT_ADD_MATCH, ID_OPT_BTN_CANCEL, ID_OPT_BTN_DEFAULT,
    ID_OPT_BTN_OK, ID_OPT_CHK_DRY, ID_OPT_CHK_SUBDIRS, ID_OPT_CHK_VERBOSE, ID_OPT_CLR_EXD,
    ID_OPT_CLR_EXF, ID_OPT_CLR_MATCH, ID_OPT_GRP_EXD, ID_OPT_GRP_EXF, ID_OPT_GRP_GEN,
    ID_OPT_GRP_MATCH, ID_OPT_LB_EXD, ID_OPT_LB_EXF, ID_OPT_LB_MATCH, ID_OPT_REM_EXD,
    ID_OPT_REM_EXF, ID_OPT_REM_MATCH,
};
use crate::pattern_dlg::show_pattern_dlg;
use crate::win32::{
    app_instance, center_on_parent, create_button, create_checkbox, create_def_button,
    create_group, create_listbox, is_checked, lb_add, lb_clear, lb_items, lb_refresh_extent,
    lb_remove_sel, pick_folder, redraw_all, run_modal_loop, set_checked, wide, CheckState,
    DeferLayout,
};

const CLASS_NAME: &str = "YAHBackupOptionsDlg";
const DLG_W_DIP: i32 = 580;
const DLG_H_DIP: i32 = 600;
const MIN_W_DIP: i32 = 460;
const MIN_H_DIP: i32 = 500;

static REGISTERED: OnceLock<()> = OnceLock::new();

struct OptionsState {
    dpi: u32,
    font: UiFont,
    cfg: *mut Config,
    accepted: *mut bool,
    grp_match: HWND,
    lb_match: HWND,
    btn_add_match: HWND,
    btn_rem_match: HWND,
    btn_clr_match: HWND,
    grp_gen: HWND,
    chk_dry: HWND,
    chk_subdirs: HWND,
    chk_verbose: HWND,
    grp_exf: HWND,
    lb_exf: HWND,
    btn_add_exf: HWND,
    btn_rem_exf: HWND,
    btn_clr_exf: HWND,
    grp_exd: HWND,
    lb_exd: HWND,
    btn_add_exd: HWND,
    btn_rem_exd: HWND,
    btn_clr_exd: HWND,
    btn_default: HWND,
    btn_cancel: HWND,
    btn_ok: HWND,
}

/// Shows the modal Options dialog and mutates `cfg` in place when user clicks OK.
pub fn show_options_dlg(owner: HWND, cfg: &mut Config) -> bool {
    register_class();

    let dpi = window_dpi(owner);
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME;
    let ex_style = windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0);

    let mut rc = RECT {
        left: 0,
        top: 0,
        right: scale(DLG_W_DIP, dpi),
        bottom: scale(DLG_H_DIP, dpi),
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, ex_style, dpi);
    }

    let mut accepted = false;
    let state = Box::new(OptionsState {
        dpi,
        font: UiFont::for_dpi(dpi),
        cfg: cfg as *mut Config,
        accepted: &mut accepted,
        grp_match: HWND::default(),
        lb_match: HWND::default(),
        btn_add_match: HWND::default(),
        btn_rem_match: HWND::default(),
        btn_clr_match: HWND::default(),
        grp_gen: HWND::default(),
        chk_dry: HWND::default(),
        chk_subdirs: HWND::default(),
        chk_verbose: HWND::default(),
        grp_exf: HWND::default(),
        lb_exf: HWND::default(),
        btn_add_exf: HWND::default(),
        btn_rem_exf: HWND::default(),
        btn_clr_exf: HWND::default(),
        grp_exd: HWND::default(),
        lb_exd: HWND::default(),
        btn_add_exd: HWND::default(),
        btn_rem_exd: HWND::default(),
        btn_clr_exd: HWND::default(),
        btn_default: HWND::default(),
        btn_cancel: HWND::default(),
        btn_ok: HWND::default(),
    });

    let class_w = wide(CLASS_NAME);
    let title_w = wide("Options");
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
        return false;
    };

    center_on_parent(dlg, owner);
    run_modal_loop(dlg, owner);
    accepted
}

fn register_class() {
    REGISTERED.get_or_init(|| {
        let class_w = wide(CLASS_NAME);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(options_wnd_proc),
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

unsafe extern "system" fn options_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        let state = &mut *(cs.lpCreateParams as *mut OptionsState);
        build_controls(hwnd, state);
        populate_from_cfg(state, &*state.cfg);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OptionsState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;

    match msg {
        WM_SIZE => {
            layout_options(hwnd, state);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
            mmi.ptMinTrackSize.x = scale(MIN_W_DIP, state.dpi);
            mmi.ptMinTrackSize.y = scale(MIN_H_DIP, state.dpi);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            state.dpi = new_dpi;
            state.font = UiFont::for_dpi(new_dpi);
            apply_font_all(hwnd, state.font.handle());
            lb_refresh_extent(state.lb_match, state.font.handle());
            lb_refresh_extent(state.lb_exf, state.font.handle());
            lb_refresh_extent(state.lb_exd, state.font.handle());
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
            layout_options(hwnd, state);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            handle_cmd(hwnd, state, id);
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

fn build_controls(hwnd: HWND, st: &mut OptionsState) {
    st.grp_match = create_group(hwnd, ID_OPT_GRP_MATCH, "Copy only matching files");
    st.lb_match = create_listbox(hwnd, ID_OPT_LB_MATCH);
    st.btn_add_match = create_button(hwnd, ID_OPT_ADD_MATCH, "Add...");
    st.btn_rem_match = create_button(hwnd, ID_OPT_REM_MATCH, "Remove");
    st.btn_clr_match = create_button(hwnd, ID_OPT_CLR_MATCH, "Clear");

    st.grp_gen = create_group(hwnd, ID_OPT_GRP_GEN, "General Options");
    st.chk_dry = create_checkbox(hwnd, ID_OPT_CHK_DRY, "Don't copy, just list files");
    st.chk_subdirs = create_checkbox(hwnd, ID_OPT_CHK_SUBDIRS, "Include subdirectories");
    st.chk_verbose = create_checkbox(hwnd, ID_OPT_CHK_VERBOSE, "Verbose logging");

    st.grp_exf = create_group(hwnd, ID_OPT_GRP_EXF, "Exclude files containing");
    st.lb_exf = create_listbox(hwnd, ID_OPT_LB_EXF);
    st.btn_add_exf = create_button(hwnd, ID_OPT_ADD_EXF, "Add...");
    st.btn_rem_exf = create_button(hwnd, ID_OPT_REM_EXF, "Remove");
    st.btn_clr_exf = create_button(hwnd, ID_OPT_CLR_EXF, "Clear");

    st.grp_exd = create_group(hwnd, ID_OPT_GRP_EXD, "Exclude directories");
    st.lb_exd = create_listbox(hwnd, ID_OPT_LB_EXD);
    st.btn_add_exd = create_button(hwnd, ID_OPT_ADD_EXD, "Add...");
    st.btn_rem_exd = create_button(hwnd, ID_OPT_REM_EXD, "Remove");
    st.btn_clr_exd = create_button(hwnd, ID_OPT_CLR_EXD, "Clear");

    st.btn_default = create_button(hwnd, ID_OPT_BTN_DEFAULT, "Set Default");
    st.btn_cancel = create_button(hwnd, ID_OPT_BTN_CANCEL, "Cancel");
    st.btn_ok = create_def_button(hwnd, ID_OPT_BTN_OK, "OK");

    apply_font_all(hwnd, st.font.handle());
    layout_options(hwnd, st);
}

fn populate_from_cfg(st: &OptionsState, cfg: &Config) {
    let font = st.font.handle();

    lb_clear(st.lb_match);
    for pat in &cfg.include_patterns {
        lb_add(st.lb_match, pat, font);
    }

    lb_clear(st.lb_exf);
    for pat in &cfg.exclude_patterns {
        lb_add(st.lb_exf, pat, font);
    }

    lb_clear(st.lb_exd);
    for dir in &cfg.exclude_dirs {
        lb_add(st.lb_exd, dir, font);
    }

    set_checked(
        st.chk_dry,
        if cfg.run_mode == RunMode::DryRun {
            CheckState::Checked
        } else {
            CheckState::Unchecked
        },
    );
    set_checked(
        st.chk_subdirs,
        if cfg.recurse == RecurseMode::Recursive {
            CheckState::Checked
        } else {
            CheckState::Unchecked
        },
    );
    set_checked(
        st.chk_verbose,
        if cfg.verbosity == Verbosity::Verbose {
            CheckState::Checked
        } else {
            CheckState::Unchecked
        },
    );
}

fn save_to_cfg(st: &OptionsState, cfg: &mut Config) {
    cfg.include_patterns = lb_items(st.lb_match);
    cfg.exclude_patterns = lb_items(st.lb_exf);
    cfg.exclude_dirs = lb_items(st.lb_exd);
    cfg.run_mode = if is_checked(st.chk_dry) {
        RunMode::DryRun
    } else {
        RunMode::Execute
    };
    cfg.recurse = if is_checked(st.chk_subdirs) {
        RecurseMode::Recursive
    } else {
        RecurseMode::TopOnly
    };
    cfg.verbosity = if is_checked(st.chk_verbose) {
        Verbosity::Verbose
    } else {
        Verbosity::Normal
    };
}

fn handle_cmd(hwnd: HWND, st: &mut OptionsState, id: i32) {
    let font = st.font.handle();

    match id {
        ID_OPT_ADD_MATCH => {
            if let Some(pat) = show_pattern_dlg(hwnd) {
                lb_add(st.lb_match, &pat, font);
            }
        }
        ID_OPT_REM_MATCH => lb_remove_sel(st.lb_match, font),
        ID_OPT_CLR_MATCH => lb_clear(st.lb_match),
        ID_OPT_ADD_EXF => {
            if let Some(pat) = show_pattern_dlg(hwnd) {
                lb_add(st.lb_exf, &pat, font);
            }
        }
        ID_OPT_REM_EXF => lb_remove_sel(st.lb_exf, font),
        ID_OPT_CLR_EXF => lb_clear(st.lb_exf),
        ID_OPT_ADD_EXD => {
            if let Some(dir) = pick_folder(hwnd, "Select a folder to exclude") {
                lb_add(st.lb_exd, &dir.to_string_lossy(), font);
            }
        }
        ID_OPT_REM_EXD => lb_remove_sel(st.lb_exd, font),
        ID_OPT_CLR_EXD => lb_clear(st.lb_exd),
        ID_OPT_BTN_DEFAULT => {
            let defaults = Config::new_gui();
            populate_from_cfg(st, &defaults);
        }
        id if id == ID_OPT_BTN_OK || id == IDOK.0 => {
            let cfg_ptr = st.cfg;
            let acc_ptr = st.accepted;
            unsafe {
                save_to_cfg(st, &mut *cfg_ptr);
                *acc_ptr = true;
                let _ = DestroyWindow(hwnd);
            }
        }
        id if id == ID_OPT_BTN_CANCEL || id == IDCANCEL.0 => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        _ => {}
    }
}

fn layout_options(hwnd: HWND, st: &OptionsState) {
    let mut rc = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() {
        return;
    }

    let d = st.dpi;
    let m = scale(12, d);
    let pad = scale(8, d);
    let gap = scale(8, d);
    let btn_w = scale(78, d);
    let btn_h = scale(25, d);
    let chk_h = scale(20, d);
    let grp_top_pad = scale(20, d);

    let client_w = rc.right - rc.left;
    let client_h = rc.bottom - rc.top;
    let full_w = client_w - 2 * m;

    let gen_h = grp_top_pad + 3 * chk_h + 2 * scale(4, d) + pad;
    let bottom_row_h = btn_h;
    let fixed_h = m + gen_h + 4 * gap + bottom_row_h + m;
    let list_grp_h = ((client_h - fixed_h) / 3).max(scale(110, d));

    let mut lay = DeferLayout::begin(22);
    let mut y = m;

    place_list_group(
        &mut lay,
        m,
        y,
        full_w,
        list_grp_h,
        d,
        st.grp_match,
        st.lb_match,
        st.btn_add_match,
        st.btn_rem_match,
        st.btn_clr_match,
    );
    y += list_grp_h + gap;

    lay.place(st.grp_gen, m, y, full_w, gen_h);
    let chk_x = m + pad;
    let chk_w = full_w - 2 * pad;
    lay.place(st.chk_dry, chk_x, y + grp_top_pad, chk_w, chk_h);
    lay.place(
        st.chk_subdirs,
        chk_x,
        y + grp_top_pad + chk_h + scale(4, d),
        chk_w,
        chk_h,
    );
    lay.place(
        st.chk_verbose,
        chk_x,
        y + grp_top_pad + 2 * (chk_h + scale(4, d)),
        chk_w,
        chk_h,
    );
    y += gen_h + gap;

    place_list_group(
        &mut lay,
        m,
        y,
        full_w,
        list_grp_h,
        d,
        st.grp_exf,
        st.lb_exf,
        st.btn_add_exf,
        st.btn_rem_exf,
        st.btn_clr_exf,
    );
    y += list_grp_h + gap;

    let rem_h = (client_h - m - btn_h - gap - y).max(scale(110, d));
    place_list_group(
        &mut lay,
        m,
        y,
        full_w,
        rem_h,
        d,
        st.grp_exd,
        st.lb_exd,
        st.btn_add_exd,
        st.btn_rem_exd,
        st.btn_clr_exd,
    );

    let btn_y = client_h - m - btn_h;
    lay.place(st.btn_default, m, btn_y, scale(90, d), btn_h);
    let ok_x = client_w - m - btn_w;
    let cancel_x = ok_x - gap - btn_w;
    lay.place(st.btn_cancel, cancel_x, btn_y, btn_w, btn_h);
    lay.place(st.btn_ok, ok_x, btn_y, btn_w, btn_h);

    drop(lay);
    redraw_all(hwnd);
}

#[allow(clippy::too_many_arguments)]
fn place_list_group(
    lay: &mut DeferLayout,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    dpi: u32,
    grp: HWND,
    lb: HWND,
    b_add: HWND,
    b_rem: HWND,
    b_clr: HWND,
) {
    let pad = scale(8, dpi);
    let top = scale(20, dpi);
    let gap = scale(6, dpi);
    let btn_w = scale(76, dpi);
    let btn_h = scale(24, dpi);

    lay.place(grp, x, y, w, h);

    let btn_y = y + h - pad - btn_h;
    let lb_h = (btn_y - gap - (y + top)).max(scale(40, dpi));
    lay.place(lb, x + pad, y + top, w - 2 * pad, lb_h);

    lay.place(b_add, x + pad, btn_y, btn_w, btn_h);
    lay.place(b_rem, x + pad + btn_w + gap, btn_y, btn_w, btn_h);
    lay.place(b_clr, x + pad + 2 * (btn_w + gap), btn_y, btn_w, btn_h);
}
