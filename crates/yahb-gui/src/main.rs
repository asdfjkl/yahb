//! `yahbackup.exe` pure Win32 GUI entrypoint.

#![windows_subsystem = "windows"]

mod dpi;
mod ids;
mod main_wnd;
mod options_dlg;
mod pattern_dlg;
mod win32;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, IsDialogMessageW, TranslateMessage, MSG,
};
use yahb_core::{
    init_com_security, is_elevated, load_default_config, save_default_config, ComGuard, ComModel,
    Config, VssMode,
};

use crate::main_wnd::create_main_window;
use crate::win32::{init_common_controls, msg_box, restart_elevated, ElevateResult, MsgKind};

fn main() {
    // UI thread needs STA for Shell COM dialogs; set process-wide COM security once
    // before any COM dialog runs so worker-thread MTA VSS callbacks succeed.
    let _com = ComGuard::init(ComModel::SingleThreaded);
    let _ = init_com_security();
    init_common_controls();

    let mut cfg = load_default_config().unwrap_or_else(|_| Config::new_gui());

    // Mirror C# startup check: elevate immediately if saved config requires VSS.
    if cfg.vss == VssMode::Enabled && !is_elevated() {
        match restart_elevated(HWND::default()) {
            ElevateResult::Launched => return,
            ElevateResult::Cancelled => {
                cfg.vss = VssMode::Disabled;
                let _ = save_default_config(&cfg);
            }
            ElevateResult::Failed(err) => {
                cfg.vss = VssMode::Disabled;
                let _ = save_default_config(&cfg);
                msg_box(
                    HWND::default(),
                    "Elevation Failed",
                    &format!("Could not restart with Administrator rights:\n{err}"),
                    MsgKind::Error,
                );
            }
        }
    }

    let hwnd = match create_main_window(cfg) {
        Ok(h) => h,
        Err(e) => {
            msg_box(HWND::default(), "Startup Error", &e, MsgKind::Error);
            return;
        }
    };

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if unsafe { IsDialogMessageW(hwnd, &msg).as_bool() } {
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
