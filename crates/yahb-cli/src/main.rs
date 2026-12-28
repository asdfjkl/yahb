//! `yahb.exe` command-line entrypoint.

mod args;
mod output;

use std::io::{self, BufRead};
use std::process::ExitCode;
use std::sync::OnceLock;

use windows::core::BOOL;
use windows::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT};
use yahb_core::{
    init_com_security, run_backup, validate_config, CancelFlag, ComGuard, ComModel, SleepGuard,
};

use crate::args::{parse_args, print_error, print_help, ParseResult};
use crate::output::CliObserver;

static CTRL_CANCEL: OnceLock<CancelFlag> = OnceLock::new();

fn main() -> ExitCode {
    let cfg = match parse_args(std::env::args().skip(1)) {
        ParseResult::ShowHelp => {
            print_help();
            return ExitCode::SUCCESS;
        }
        ParseResult::Error(msg) => {
            print_error(&msg);
            return ExitCode::FAILURE;
        }
        ParseResult::Run(cfg) => cfg,
    };

    let _com = ComGuard::init(ComModel::MultiThreaded);
    let _ = init_com_security();
    let _sleep = SleepGuard::acquire();

    let cancel = CancelFlag::new();
    let _ = CTRL_CANCEL.set(cancel.clone());
    install_ctrl_handler();

    let plan = match validate_config(&cfg) {
        Ok(p) => p,
        Err(e) => {
            print_error(&e.to_string());
            return ExitCode::FAILURE;
        }
    };

    let observer = CliObserver::new(&cfg);
    let stats = run_backup(plan, &observer, &cancel);
    observer.print_elapsed(stats.elapsed);

    if cfg.pause_at_end {
        println!("Press ENTER to exit.");
        let mut line = String::new();
        let _ = io::stdin().lock().read_line(&mut line);
    }

    if stats.aborted {
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn install_ctrl_handler() {
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }
}

unsafe extern "system" fn ctrl_handler(ctrl_type: u32) -> BOOL {
    if ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT {
        if let Some(flag) = CTRL_CANCEL.get() {
            flag.cancel();
            return BOOL(1);
        }
    }
    BOOL(0)
}
