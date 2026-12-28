//! Console observer implementing yahb's progress bar, ETR, and tee/log output.

use std::io::{self, Write};
use std::sync::Mutex;
use std::time::Duration;

use yahb_core::{BackupObserver, BackupPhase, Config, Verbosity};

const BAR_SLOTS: usize = 10;
const BAR_FILL: char = '#';
const BAR_EMPTY: char = ' ';
const ETR_MIN_DISPLAY_SECS: u64 = 10;

/// Console output sink for `yahb.exe`.
pub struct CliObserver {
    print_console: bool,
    verbosity: Verbosity,
    bar_active: Mutex<bool>,
}

impl CliObserver {
    pub fn new(cfg: &Config) -> Self {
        let print_console = cfg.log_file.is_none() || cfg.tee_console;
        Self {
            print_console,
            verbosity: cfg.verbosity,
            bar_active: Mutex::new(false),
        }
    }

    /// Prints elapsed duration matching C# `Time Required: HH:MM:SS.cc`.
    pub fn print_elapsed(&self, elapsed: Duration) {
        self.clear_bar_line();
        let secs = elapsed.as_secs();
        let hours = secs / 3600;
        let mins = (secs / 60) % 60;
        let rem_secs = secs % 60;
        let centis = elapsed.subsec_millis() / 10;
        println!("Time Required: {hours:02}:{mins:02}:{rem_secs:02}.{centis:02}");
    }

    fn clear_bar_line(&self) {
        let mut active = self.bar_active.lock().unwrap();
        if *active {
            println!();
            *active = false;
        }
    }
}

impl BackupObserver for CliObserver {
    fn on_log(&self, line: &str) {
        if !self.print_console {
            return;
        }

        self.clear_bar_line();
        println!("{line}");
    }

    fn on_phase(&self, phase: BackupPhase) {
        if phase == BackupPhase::ShadowCopy || phase == BackupPhase::Done {
            self.clear_bar_line();
        }
    }

    fn on_progress(&self, percent: u8, etr_secs: Option<u64>) {
        if !self.print_console || self.verbosity == Verbosity::Verbose {
            return;
        }

        let filled = ((percent as f32 / 10.0) + 0.5) as usize;
        let filled = filled.min(BAR_SLOTS);
        let mut bar = String::with_capacity(BAR_SLOTS);
        for i in 0..BAR_SLOTS {
            bar.push(if i < filled { BAR_FILL } else { BAR_EMPTY });
        }

        let etr = match etr_secs {
            Some(s) if s > ETR_MIN_DISPLAY_SECS => {
                let h = s / 3600;
                let m = (s / 60) % 60;
                let sec = s % 60;
                format!(" ETR: {h:02}:{m:02}:{sec:02}")
            }
            _ => "              ".to_string(),
        };

        let mut active = self.bar_active.lock().unwrap();
        print!("\rcopying files: [{bar}] {percent:3}%{etr}");
        let _ = io::stdout().flush();
        *active = true;

        if percent >= 100 {
            println!();
            *active = false;
        }
    }
}
