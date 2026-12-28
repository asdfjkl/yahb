//! C# YAHBackup-compatible JSON configuration persistence (`config-json` feature).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{default_config_path, default_log_path, Config, DEFAULT_EXCLUDE_DIRS, DEFAULT_EXCLUDE_FILES};
use crate::types::{CopyScope, LogMode, RecurseMode, RunMode, Verbosity, VssMode};

/// Wire DTO matching C# `YAHBackup.Config` JSON property names verbatim.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct JsonConfigDto {
    fn_log_file: String,
    overwrite_log_file: bool,
    write_to_log_and_console: bool,
    show_help: bool,
    file_endings: Vec<String>,
    copy_all: bool,
    log_to_file: bool,
    pause_at_end: bool,
    destination_directory: String,
    copy_sub_directories: bool,
    input_directories: Vec<String>,
    abs_input_directories: Vec<String>,
    use_vss: bool,
    file_patterns_to_ignore: Vec<String>,
    directories_to_ignore: Vec<String>,
    dry_run: bool,
    verbose_mode: bool,
    common_dirs_to_ignore: Vec<String>,
    common_file_patterns_to_ignore: Vec<String>,
}

impl Default for JsonConfigDto {
    fn default() -> Self {
        Self {
            fn_log_file: default_log_path()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            overwrite_log_file: true,
            write_to_log_and_console: false,
            show_help: false,
            file_endings: Vec::new(),
            copy_all: false,
            log_to_file: false,
            pause_at_end: false,
            destination_directory: String::new(),
            copy_sub_directories: true,
            input_directories: Vec::new(),
            abs_input_directories: Vec::new(),
            use_vss: false,
            file_patterns_to_ignore: Vec::new(),
            directories_to_ignore: Vec::new(),
            dry_run: false,
            verbose_mode: false,
            common_dirs_to_ignore: DEFAULT_EXCLUDE_DIRS.iter().map(|s| (*s).to_string()).collect(),
            common_file_patterns_to_ignore: DEFAULT_EXCLUDE_FILES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        }
    }
}

impl From<&Config> for JsonConfigDto {
    fn from(cfg: &Config) -> Self {
        Self {
            fn_log_file: cfg
                .log_file
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            overwrite_log_file: cfg.log_mode == LogMode::Overwrite,
            write_to_log_and_console: cfg.tee_console,
            show_help: false,
            file_endings: cfg.include_patterns.clone(),
            copy_all: cfg.scope == CopyScope::CopyAll,
            log_to_file: cfg.log_file.is_some(),
            pause_at_end: cfg.pause_at_end,
            destination_directory: cfg.dest_dir.to_string_lossy().into_owned(),
            copy_sub_directories: cfg.recurse == RecurseMode::Recursive,
            input_directories: cfg
                .input_dirs
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            abs_input_directories: Vec::new(),
            use_vss: cfg.vss == VssMode::Enabled,
            file_patterns_to_ignore: cfg.exclude_patterns.clone(),
            directories_to_ignore: cfg.exclude_dirs.clone(),
            dry_run: cfg.run_mode == RunMode::DryRun,
            verbose_mode: cfg.verbosity == Verbosity::Verbose,
            common_dirs_to_ignore: cfg.common_exclude_dirs.clone(),
            common_file_patterns_to_ignore: cfg.common_exclude_files.clone(),
        }
    }
}

impl From<JsonConfigDto> for Config {
    fn from(dto: JsonConfigDto) -> Self {
        let log_file = if dto.fn_log_file.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(dto.fn_log_file))
        };

        Self {
            input_dirs: dto.input_directories.into_iter().map(PathBuf::from).collect(),
            dest_dir: PathBuf::from(dto.destination_directory),
            recurse: if dto.copy_sub_directories {
                RecurseMode::Recursive
            } else {
                RecurseMode::TopOnly
            },
            scope: if dto.copy_all {
                CopyScope::CopyAll
            } else {
                CopyScope::Filtered
            },
            run_mode: if dto.dry_run {
                RunMode::DryRun
            } else {
                RunMode::Execute
            },
            vss: if dto.use_vss {
                VssMode::Enabled
            } else {
                VssMode::Disabled
            },
            verbosity: if dto.verbose_mode {
                Verbosity::Verbose
            } else {
                Verbosity::Normal
            },
            include_patterns: dto.file_endings,
            exclude_patterns: dto.file_patterns_to_ignore,
            exclude_dirs: dto.directories_to_ignore,
            common_exclude_dirs: dto.common_dirs_to_ignore,
            common_exclude_files: dto.common_file_patterns_to_ignore,
            log_file,
            log_mode: if dto.overwrite_log_file {
                LogMode::Overwrite
            } else {
                LogMode::Append
            },
            tee_console: dto.write_to_log_and_console,
            pause_at_end: dto.pause_at_end,
        }
    }
}

/// Loads a JSON config file produced by C# `YAHBackup` or Rust `yahbackup`.
pub fn load_config(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
    let dto: JsonConfigDto = serde_json::from_str(&text)
        .map_err(|e| format!("failed parsing {}: {e}", path.display()))?;
    Ok(Config::from(dto))
}

/// Saves `cfg` as indented JSON, creating parent directories if missing.
pub fn save_config(cfg: &Config, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating dir {}: {e}", parent.display()))?;
        }
    }

    let dto = JsonConfigDto::from(cfg);
    let json = serde_json::to_string_pretty(&dto)
        .map_err(|e| format!("failed serializing config: {e}"))?;

    std::fs::write(path, json).map_err(|e| format!("failed writing {}: {e}", path.display()))
}

/// Loads `%APPDATA%\YAHBackup\config.json`, or returns GUI defaults if missing.
pub fn load_default_config() -> Result<Config, String> {
    let path = default_config_path()?;
    if !path.exists() {
        return Ok(Config::new_gui());
    }

    load_config(&path)
}

/// Saves `cfg` to `%APPDATA%\YAHBackup\config.json`.
pub fn save_default_config(cfg: &Config) -> Result<(), String> {
    let path = default_config_path()?;
    save_config(cfg, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_csharp_yahbackup_json_fixture() {
        let csharp_json = r#"{
            "fnLogFile": "C:\\Users\\Test\\AppData\\Roaming\\YAHBackup\\log.txt",
            "overwriteLogFile": true,
            "fileEndings": ["*.doc", "*.pdf"],
            "copyAll": false,
            "destinationDirectory": "E:\\Backups",
            "copySubDirectories": true,
            "inputDirectories": ["C:\\My Files", "D:\\Photos"],
            "useVss": true,
            "filePatternsToIgnore": ["*.bak"],
            "directoriesToIgnore": ["node_modules"],
            "dryRun": true,
            "verboseMode": true
        }"#;

        let dto: JsonConfigDto = serde_json::from_str(csharp_json).unwrap();
        let cfg = Config::from(dto);

        assert_eq!(cfg.dest_dir, PathBuf::from(r"E:\Backups"));
        assert_eq!(cfg.input_dirs.len(), 2);
        assert_eq!(cfg.vss, VssMode::Enabled);
        assert_eq!(cfg.run_mode, RunMode::DryRun);
        assert_eq!(cfg.verbosity, Verbosity::Verbose);
        assert_eq!(cfg.include_patterns, vec!["*.doc", "*.pdf"]);
        assert_eq!(cfg.exclude_patterns, vec!["*.bak"]);
        assert_eq!(cfg.exclude_dirs, vec!["node_modules"]);
        assert!(cfg.common_exclude_files.contains(&"*.temp".to_string()));
    }

    #[test]
    fn roundtrips_config_file() {
        let path = std::env::temp_dir().join(format!("yahb_json_{}.json", std::process::id()));
        let mut cfg = Config::new_gui();
        cfg.input_dirs.push(PathBuf::from(r"C:\My Files"));
        cfg.dest_dir = PathBuf::from(r"F:\Backups");
        cfg.vss = VssMode::Enabled;
        cfg.include_patterns.push("*.rs".to_string());

        save_config(&cfg, &path).unwrap();
        let loaded = load_config(&path).unwrap();

        assert_eq!(loaded.input_dirs, cfg.input_dirs);
        assert_eq!(loaded.dest_dir, cfg.dest_dir);
        assert_eq!(loaded.vss, VssMode::Enabled);
        assert_eq!(loaded.include_patterns, vec!["*.rs"]);

        let _ = std::fs::remove_file(&path);
    }
}
