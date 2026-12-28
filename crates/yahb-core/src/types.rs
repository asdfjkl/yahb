//! Core domain types and enums for yahb backup operations.

/// Controls whether directory scanning descends into subdirectories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecurseMode {
    TopOnly,
    Recursive,
}

/// Controls whether default Windows system/temp exclusions are applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyScope {
    Filtered,
    CopyAll,
}

/// Controls whether the backup modifies the filesystem or simulates only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    Execute,
    DryRun,
}

/// Controls Volume Shadow Copy retry for files locked by other processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VssMode {
    Disabled,
    Enabled,
}

/// Controls per-file log detail level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verbosity {
    Normal,
    Verbose,
}

/// Controls whether an existing log file is truncated or appended to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogMode {
    Overwrite,
    Append,
}

/// Controls whether `copy_file` replaces an existing destination file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyOverwrite {
    FailIfExists,
    Replace,
}

/// COM apartment threading model for `ComGuard`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComModel {
    MultiThreaded,
    SingleThreaded,
}

/// High-level execution phase reported to observers (CLI / GUI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupPhase {
    Scanning,
    Copying,
    ShadowCopy,
    Done,
}

/// Local wall-clock timestamp retrieved from Win32 `GetLocalTime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

impl LocalTime {
    /// Backup folder format, e.g. `202612282315`.
    pub fn backup_stamp(&self) -> String {
        format!(
            "{:04}{:02}{:02}{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.minute
        )
    }

    /// Log header format matching C# yahb, e.g. `2026_12_28_23_15_04Z`.
    pub fn log_stamp(&self) -> String {
        format!(
            "{:04}_{:02}_{:02}_{:02}_{:02}_{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// Compact filename suffix for probe files, e.g. `2026_12_28_23_15_04`.
    pub(crate) fn file_stamp(&self) -> String {
        format!(
            "{:04}_{:02}_{:02}_{:02}_{:02}_{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// Exact Win32 file metadata used for change detection and timestamp restoration.
/// Timestamps are raw 64-bit Windows FILETIME ticks (100ns since 1601-01-01 UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileMeta {
    pub creation_ft: u64,
    pub access_ft: u64,
    pub write_ft: u64,
    pub size: u64,
    pub is_readonly: bool,
    pub is_reparse: bool,
}

impl FileMeta {
    /// Matches C# similarity rule: creation time, last write time, and byte size.
    pub(crate) fn matches(&self, other: &FileMeta) -> bool {
        self.creation_ft == other.creation_ft
            && self.write_ft == other.write_ft
            && self.size == other.size
    }
}
