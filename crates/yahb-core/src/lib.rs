//! `yahb-core`: shared backup engine, configuration, filtering, and Win32 drivers.

pub mod config;
pub mod engine;
pub mod filter;
#[cfg(feature = "config-json")]
pub mod json;
pub mod observer;
pub mod types;
pub(crate) mod win;

pub use config::{
    default_config_path, default_log_path, validate_config, Config, ConfigError, ValidatedPlan,
    DEFAULT_EXCLUDE_DIRS, DEFAULT_EXCLUDE_FILES,
};
pub use engine::run_backup;
pub use filter::{contains_ci, match_glob, validate_pattern};
#[cfg(feature = "config-json")]
pub use json::{load_config, load_default_config, save_config, save_default_config};
pub use observer::{BackupObserver, BackupStats, CancelFlag};
pub use types::{
    BackupPhase, ComModel, CopyScope, LocalTime, LogMode, RecurseMode, RunMode, Verbosity, VssMode,
};
pub use win::sys::{
    app_data_dir, init_com_security, is_elevated, local_time_now, ComGuard, SleepGuard,
};
