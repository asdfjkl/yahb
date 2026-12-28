//! Backup configuration, default exclusions, and pre-flight validation.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::types::{CopyScope, LogMode, RecurseMode, RunMode, Verbosity, VssMode};
use crate::win::fs::{ext_path, full_path, test_hardlink_dir};
use crate::win::sys::{app_data_dir, is_elevated, local_time_now};

const APP_DATA_SUBDIR: &str = "YAHBackup";
const DEFAULT_CONFIG_FILE: &str = "config.json";
const DEFAULT_LOG_FILE: &str = "log.txt";
const LOG_BANNER: &str = "########################################";

pub const DEFAULT_EXCLUDE_DIRS: [&str; 5] = [
    "System Volume Information",
    r"AppData\Local\Temp",
    r"AppData\Local\Microsoft\Windows\INetCache",
    r"C:\Windows",
    "$Recycle.Bin",
];

pub const DEFAULT_EXCLUDE_FILES: [&str; 6] = [
    "hiberfil.sys",
    "pagefile.sys",
    "swapfile.sys",
    "*.~",
    "*.tmp",
    "*.temp",
];

/// Domain configuration shared by CLI (`yahb`) and GUI (`yahbackup`).
#[derive(Debug, Clone)]
pub struct Config {
    pub input_dirs: Vec<PathBuf>,
    pub dest_dir: PathBuf,
    pub recurse: RecurseMode,
    pub scope: CopyScope,
    pub run_mode: RunMode,
    pub vss: VssMode,
    pub verbosity: Verbosity,
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    pub exclude_dirs: Vec<String>,
    pub common_exclude_dirs: Vec<String>,
    pub common_exclude_files: Vec<String>,
    pub log_file: Option<PathBuf>,
    pub log_mode: LogMode,
    pub tee_console: bool,
    pub pause_at_end: bool,
}

impl Config {
    /// Default CLI configuration (`recurse = TopOnly`, no log file).
    pub fn new_cli() -> Self {
        Self::base(RecurseMode::TopOnly, None)
    }

    /// Default GUI configuration (`recurse = Recursive`, `%APPDATA%\YAHBackup\log.txt`).
    pub fn new_gui() -> Self {
        let log = default_log_path().ok();
        Self::base(RecurseMode::Recursive, log)
    }

    fn base(recurse: RecurseMode, log_file: Option<PathBuf>) -> Self {
        Self {
            input_dirs: Vec::new(),
            dest_dir: PathBuf::new(),
            recurse,
            scope: CopyScope::Filtered,
            run_mode: RunMode::Execute,
            vss: VssMode::Disabled,
            verbosity: Verbosity::Normal,
            include_patterns: Vec::new(),
            exclude_patterns: Vec::new(),
            exclude_dirs: Vec::new(),
            common_exclude_dirs: DEFAULT_EXCLUDE_DIRS.iter().map(|s| (*s).to_string()).collect(),
            common_exclude_files: DEFAULT_EXCLUDE_FILES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            log_file,
            log_mode: LogMode::Overwrite,
            tee_console: false,
            pause_at_end: false,
        }
    }
}

/// Returns `%APPDATA%\YAHBackup\config.json`.
pub fn default_config_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join(APP_DATA_SUBDIR).join(DEFAULT_CONFIG_FILE))
}

/// Returns `%APPDATA%\YAHBackup\log.txt`.
pub fn default_log_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join(APP_DATA_SUBDIR).join(DEFAULT_LOG_FILE))
}

/// Structured pre-flight validation errors.
#[derive(Debug)]
pub enum ConfigError {
    NoInputDirs,
    InvalidInputDir(PathBuf),
    InvalidDestDir(PathBuf),
    HardlinkFailed(String),
    AdminRequired,
    LogFileFailed(PathBuf, String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoInputDirs => write!(f, "error: no valid input directory defined"),
            Self::InvalidInputDir(p) => {
                write!(f, "error: {} is not a valid directory", p.display())
            }
            Self::InvalidDestDir(p) => {
                if p.as_os_str().is_empty() {
                    write!(f, "error: no valid output directory defined or directory does not exist")
                } else {
                    write!(
                        f,
                        "error: output directory {} does not exist",
                        p.display()
                    )
                }
            }
            Self::HardlinkFailed(msg) => {
                write!(f, "error: unable to create hardlinks on destination: {msg}")
            }
            Self::AdminRequired => write!(
                f,
                "error: shadow copy /vss requested, but program is not run with admin rights!"
            ),
            Self::LogFileFailed(p, msg) => {
                write!(f, "error: failed opening log file {}: {msg}", p.display())
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// Validated, normalized plan ready for execution by `engine::run_backup`.
pub struct ValidatedPlan {
    pub(crate) abs_input_dirs: Vec<PathBuf>,
    pub(crate) dest_dir: PathBuf,
    pub(crate) config: Config,
    pub(crate) log_writer: Option<BufWriter<File>>,
}

/// Checks input/dest directories, destination hardlink capability, elevation, and log file.
pub fn validate_config(cfg: &Config) -> Result<ValidatedPlan, ConfigError> {
    if cfg.input_dirs.is_empty() {
        return Err(ConfigError::NoInputDirs);
    }

    let mut abs_inputs = Vec::with_capacity(cfg.input_dirs.len());
    for dir in &cfg.input_dirs {
        let abs = full_path(dir).map_err(|_| ConfigError::InvalidInputDir(dir.clone()))?;
        if !ext_path(&abs).is_dir() {
            return Err(ConfigError::InvalidInputDir(dir.clone()));
        }
        abs_inputs.push(abs);
    }

    if cfg.dest_dir.as_os_str().is_empty() {
        return Err(ConfigError::InvalidDestDir(cfg.dest_dir.clone()));
    }

    let abs_dest =
        full_path(&cfg.dest_dir).map_err(|_| ConfigError::InvalidDestDir(cfg.dest_dir.clone()))?;
    if !ext_path(&abs_dest).is_dir() {
        return Err(ConfigError::InvalidDestDir(cfg.dest_dir.clone()));
    }

    test_hardlink_dir(&abs_dest).map_err(|e| ConfigError::HardlinkFailed(e.to_string()))?;

    if cfg.vss == VssMode::Enabled && !is_elevated() {
        return Err(ConfigError::AdminRequired);
    }

    let log_writer = match &cfg.log_file {
        Some(path) if !path.as_os_str().is_empty() => Some(open_log_file(path, cfg.log_mode)?),
        _ => None,
    };

    let mut normalized_cfg = cfg.clone();
    normalized_cfg.dest_dir = abs_dest.clone();

    Ok(ValidatedPlan {
        abs_input_dirs: abs_inputs,
        dest_dir: abs_dest,
        config: normalized_cfg,
        log_writer,
    })
}

fn open_log_file(path: &Path, mode: LogMode) -> Result<BufWriter<File>, ConfigError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ConfigError::LogFileFailed(path.to_path_buf(), e.to_string()))?;
        }
    }

    let mut opts = OpenOptions::new();
    opts.create(true).write(true);
    match mode {
        LogMode::Overwrite => {
            opts.truncate(true);
        }
        LogMode::Append => {
            opts.append(true);
        }
    }

    let file = opts
        .open(path)
        .map_err(|e| ConfigError::LogFileFailed(path.to_path_buf(), e.to_string()))?;

    let mut writer = BufWriter::new(file);
    let stamp = local_time_now().log_stamp();

    writeln!(writer, "{LOG_BANNER}")
        .and_then(|_| writeln!(writer, "# Copying started@ {stamp}"))
        .and_then(|_| writeln!(writer, "{LOG_BANNER}"))
        .and_then(|_| writer.flush())
        .map_err(|e| ConfigError::LogFileFailed(path.to_path_buf(), e.to_string()))?;

    Ok(writer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yahb_cfg_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validate_rejects_empty_inputs() {
        let cfg = Config::new_cli();
        assert!(matches!(validate_config(&cfg), Err(ConfigError::NoInputDirs)));
    }

    #[test]
    fn validate_accepts_valid_dirs_and_writes_log_header() {
        let root = temp_dir("ok");
        let src = root.join("src");
        let dst = root.join("dst");
        let log = root.join("logs").join("run.log");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();

        let mut cfg = Config::new_cli();
        cfg.input_dirs.push(src);
        cfg.dest_dir = dst.clone();
        cfg.log_file = Some(log.clone());

        let plan = validate_config(&cfg).expect("valid config should pass");
        assert_eq!(plan.abs_input_dirs.len(), 1);
        assert_eq!(plan.dest_dir, dst);

        let content = std::fs::read_to_string(&log).unwrap();
        assert!(content.contains("# Copying started@ "));

        let _ = std::fs::remove_dir_all(&root);
    }
}
