//! Core hardlink-based backup engine: scan, filter, deduplicate, copy, and VSS retry.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::config::{Config, ValidatedPlan};
use crate::filter::{
    contains_ci, dest_full_path, dest_rel_path, find_last_dir, match_glob, split_root,
};
use crate::observer::{BackupObserver, BackupStats, CancelFlag};
use crate::types::{
    BackupPhase, CopyOverwrite, CopyScope, FileMeta, RecurseMode, RunMode, Verbosity, VssMode,
};
use crate::win::fs::{
    copy_file, create_dir_all, create_hard_link, ext_path, get_file_meta, is_link_reparse,
    set_file_times, CopyErr,
};
use crate::win::sys::local_time_now;
use crate::win::vss::VssSession;

const SEPARATOR_LINE: &str = "-----------------------------------------------------------------";
const MIN_PROGRESS_MS: u128 = 100;

struct FileTask {
    src: PathBuf,
    rel: PathBuf,
    dst: PathBuf,
}

struct VssTask {
    src: PathBuf,
    dst: PathBuf,
    meta: FileMeta,
}

struct LogSink<'a> {
    writer: Option<BufWriter<File>>,
    obs: &'a dyn BackupObserver,
}

impl<'a> LogSink<'a> {
    fn new(writer: Option<BufWriter<File>>, obs: &'a dyn BackupObserver) -> Self {
        Self { writer, obs }
    }

    fn log(&mut self, msg: &str) {
        if let Some(w) = &mut self.writer {
            let _ = writeln!(w, "{msg}");
        }
        self.obs.on_log(msg);
    }

    fn flush(&mut self) {
        if let Some(w) = &mut self.writer {
            let _ = w.flush();
        }
    }
}

impl Drop for LogSink<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Runs a full backup using the current local wall-clock timestamp (`YYYYMMDDHHMM`).
pub fn run_backup(
    plan: ValidatedPlan,
    obs: &dyn BackupObserver,
    cancel: &CancelFlag,
) -> BackupStats {
    let stamp = local_time_now().backup_stamp();
    run_with_stamp(plan, stamp, obs, cancel)
}

/// Runs a backup with an explicit timestamp string (also used by deterministic tests).
pub(crate) fn run_with_stamp(
    plan: ValidatedPlan,
    stamp: String,
    obs: &dyn BackupObserver,
    cancel: &CancelFlag,
) -> BackupStats {
    let started = Instant::now();
    let mut stats = BackupStats::default();
    let mut sink = LogSink::new(plan.log_writer, obs);

    if plan.config.run_mode == RunMode::DryRun {
        sink.log("SIMULATION RUN: LIST FILES ONLY, DON'T COPY ANYTHING");
    }

    obs.on_phase(BackupPhase::Scanning);

    let dirs = scan_dirs(&plan.abs_input_dirs, &plan.config, &mut sink, &mut stats, cancel);
    if cancel.is_cancelled() {
        return finish_aborted(&mut sink, obs, stats, started);
    }

    let (dest_dirs, files) = scan_files(
        &dirs,
        &plan.dest_dir,
        &stamp,
        &plan.config,
        &mut sink,
        &mut stats,
        cancel,
    );
    if cancel.is_cancelled() {
        return finish_aborted(&mut sink, obs, stats, started);
    }

    sink.log(SEPARATOR_LINE);

    let last_dir = match find_last_dir(&plan.dest_dir) {
        Ok(Some((path, last_stamp))) => {
            sink.log(&format!(
                "identified last backup directory: {}",
                path.display()
            ));
            if last_stamp == stamp {
                sink.log(&format!(
                    "ERR: Backup folder {stamp} already exists. Aborting."
                ));
                sink.log(SEPARATOR_LINE);
                stats.errors += 1;
                stats.elapsed = started.elapsed();
                obs.on_phase(BackupPhase::Done);
                return stats;
            }
            Some(path)
        }
        Ok(None) => {
            sink.log("unable to identify a previous backup location, copying all");
            None
        }
        Err(e) => {
            sink.log(&format!("ERR:{}: {e}", plan.dest_dir.display()));
            sink.log("unable to identify a previous backup location, copying all");
            stats.errors += 1;
            None
        }
    };

    create_dest_dirs(&dest_dirs, &plan.config, &mut sink, &mut stats, cancel);
    if cancel.is_cancelled() {
        return finish_aborted(&mut sink, obs, stats, started);
    }

    obs.on_phase(BackupPhase::Copying);
    let vss_queue = copy_pass(
        &files,
        last_dir.as_deref(),
        &plan.config,
        &mut sink,
        &mut stats,
        obs,
        cancel,
    );

    if cancel.is_cancelled() {
        return finish_aborted(&mut sink, obs, stats, started);
    }

    sink.log("copying files: finished.");

    if plan.config.vss == VssMode::Enabled && !vss_queue.is_empty() {
        obs.on_phase(BackupPhase::ShadowCopy);
        run_vss_sweep(&vss_queue, &mut sink, &mut stats, cancel);
    }

    sink.log(SEPARATOR_LINE);
    sink.flush();

    stats.elapsed = started.elapsed();
    obs.on_phase(BackupPhase::Done);
    stats
}

fn finish_aborted(
    sink: &mut LogSink<'_>,
    obs: &dyn BackupObserver,
    mut stats: BackupStats,
    started: Instant,
) -> BackupStats {
    sink.log("Copy aborted by user.");
    sink.log(SEPARATOR_LINE);
    sink.flush();
    stats.aborted = true;
    stats.elapsed = started.elapsed();
    obs.on_phase(BackupPhase::Done);
    stats
}

fn scan_dirs(
    inputs: &[PathBuf],
    cfg: &Config,
    sink: &mut LogSink<'_>,
    stats: &mut BackupStats,
    cancel: &CancelFlag,
) -> Vec<PathBuf> {
    sink.log("creating list of directories ... ");
    let mut kept = Vec::new();
    let mut stack: Vec<PathBuf> = inputs.iter().rev().cloned().collect();

    while let Some(current) = stack.pop() {
        if cancel.is_cancelled() {
            return kept;
        }

        if is_dir_excluded(&current, cfg) {
            if cfg.verbosity == Verbosity::Verbose {
                sink.log(&format!("{}: skipping", current.display()));
            }
            continue;
        }

        kept.push(current.clone());

        if cfg.recurse != RecurseMode::Recursive {
            continue;
        }

        let entries = match std::fs::read_dir(ext_path(&current)) {
            Ok(rd) => rd,
            Err(e) => {
                sink.log(&format!("ERR:{}:{e}", current.display()));
                stats.errors += 1;
                continue;
            }
        };

        let mut children = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    sink.log(&format!("ERR:{}:{e}", current.display()));
                    stats.errors += 1;
                    continue;
                }
            };

            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };

            let child = current.join(entry.file_name());
            if !ft.is_dir() && !ft.is_symlink() {
                continue;
            }

            // Skip NTFS junctions and directory symlinks to prevent cycles and access errors.
            if is_link_reparse(&child) {
                if cfg.verbosity == Verbosity::Verbose {
                    sink.log(&format!("{}: skipping junction/symlink", child.display()));
                }
                continue;
            }

            if ft.is_dir() {
                children.push(child);
            }
        }

        for child in children.into_iter().rev() {
            stack.push(child);
        }
    }

    sink.log("creating list of directories ... DONE");
    kept
}

fn is_dir_excluded(dir: &Path, cfg: &Config) -> bool {
    let dir_str = dir.to_string_lossy();

    if cfg.scope == CopyScope::Filtered {
        for pat in &cfg.common_exclude_dirs {
            if contains_ci(&dir_str, pat) {
                return true;
            }
        }
    }

    for pat in &cfg.exclude_dirs {
        if !pat.is_empty() && contains_ci(&dir_str, pat) {
            return true;
        }
    }

    false
}

fn scan_files(
    dirs: &[PathBuf],
    dest_root: &Path,
    stamp: &str,
    cfg: &Config,
    sink: &mut LogSink<'_>,
    stats: &mut BackupStats,
    cancel: &CancelFlag,
) -> (Vec<PathBuf>, Vec<FileTask>) {
    sink.log("creating list of files ... ");
    let mut dest_dirs = Vec::with_capacity(dirs.len());
    let mut files = Vec::new();

    for dir in dirs {
        if cancel.is_cancelled() {
            return (dest_dirs, files);
        }

        match dest_full_path(dest_root, stamp, dir) {
            Ok(d) => dest_dirs.push(d),
            Err(e) => {
                sink.log(&format!("ERR:{}: {e}", dir.display()));
                stats.errors += 1;
                continue;
            }
        }

        let entries = match std::fs::read_dir(ext_path(dir)) {
            Ok(rd) => rd,
            Err(e) => {
                sink.log(&format!("ERR:{}: {e}", dir.display()));
                stats.errors += 1;
                continue;
            }
        };

        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    sink.log(&format!("ERR:{}: {e}", dir.display()));
                    stats.errors += 1;
                    continue;
                }
            };

            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if !ft.is_file() {
                continue;
            }

            let file_name = entry.file_name().to_string_lossy().into_owned();
            let src_path = dir.join(entry.file_name());

            if !should_copy_file(&file_name, cfg) {
                if cfg.verbosity == Verbosity::Verbose {
                    sink.log(&format!("{}: skipping", src_path.display()));
                }
                continue;
            }

            let rel = match dest_rel_path(&src_path) {
                Ok(r) => r,
                Err(e) => {
                    sink.log(&format!("ERR:{}: {e}", src_path.display()));
                    stats.errors += 1;
                    continue;
                }
            };

            let dst = dest_root.join(stamp).join(&rel);
            files.push(FileTask {
                src: src_path,
                rel,
                dst,
            });
        }
    }

    sink.log("creating list of files ... DONE");
    (dest_dirs, files)
}

fn should_copy_file(name: &str, cfg: &Config) -> bool {
    if !cfg.include_patterns.is_empty() {
        let matched = cfg.include_patterns.iter().any(|p| match_glob(name, p));
        if !matched {
            return false;
        }
    }

    if cfg.exclude_patterns.iter().any(|p| match_glob(name, p)) {
        return false;
    }

    if cfg.scope == CopyScope::Filtered {
        let excluded = cfg.common_exclude_files.iter().any(|p| match_glob(name, p));
        if excluded {
            return false;
        }
    }

    true
}

fn create_dest_dirs(
    dest_dirs: &[PathBuf],
    cfg: &Config,
    sink: &mut LogSink<'_>,
    stats: &mut BackupStats,
    cancel: &CancelFlag,
) {
    for dir in dest_dirs {
        if cancel.is_cancelled() {
            return;
        }

        if cfg.run_mode == RunMode::Execute {
            if let Err(e) = create_dir_all(dir) {
                sink.log(&format!("ERR:{}: {e}", dir.display()));
                stats.errors += 1;
                continue;
            }
        }

        stats.dirs_created += 1;
        if cfg.verbosity == Verbosity::Verbose {
            sink.log(&format!("{}: created", dir.display()));
        }
    }
}

fn copy_pass(
    files: &[FileTask],
    last_dir: Option<&Path>,
    cfg: &Config,
    sink: &mut LogSink<'_>,
    stats: &mut BackupStats,
    obs: &dyn BackupObserver,
    cancel: &CancelFlag,
) -> Vec<VssTask> {
    let mut vss_queue = Vec::new();
    let total = files.len().max(1);
    let copy_start = Instant::now();
    let mut last_emit = Instant::now();
    let mut last_pct: u8 = 255;

    obs.on_progress(0, None);

    for (idx, task) in files.iter().enumerate() {
        if cancel.is_cancelled() {
            return vss_queue;
        }

        process_file(task, last_dir, cfg, sink, stats, cancel, &mut vss_queue);

        let done = idx + 1;
        let pct = ((done as f64 / total as f64) * 100.0).min(100.0) as u8;
        let elapsed_since = last_emit.elapsed().as_millis();

        if pct != last_pct && (elapsed_since >= MIN_PROGRESS_MS || done == total) {
            let etr = estimate_etr(copy_start.elapsed().as_secs_f64(), done, total);
            obs.on_progress(pct, etr);
            last_pct = pct;
            last_emit = Instant::now();
        }
    }

    obs.on_progress(100, None);
    vss_queue
}

fn process_file(
    task: &FileTask,
    last_dir: Option<&Path>,
    cfg: &Config,
    sink: &mut LogSink<'_>,
    stats: &mut BackupStats,
    cancel: &CancelFlag,
    vss_queue: &mut Vec<VssTask>,
) {
    let src_meta = match get_file_meta(&task.src) {
        Ok(m) => m,
        Err(e) => {
            sink.log(&format!("ERR:{}: {e}", task.src.display()));
            stats.errors += 1;
            return;
        }
    };

    if let Some(prev_root) = last_dir {
        let old_path = prev_root.join(&task.rel);
        if try_hardlink(task, &old_path, &src_meta, cfg, sink, stats) {
            return;
        }
    }

    if cfg.run_mode == RunMode::DryRun {
        stats.files_copied += 1;
        if cfg.verbosity == Verbosity::Verbose {
            sink.log(&format!("{}: file copied", task.src.display()));
        }
        return;
    }

    match copy_file(
        &task.src,
        &task.dst,
        CopyOverwrite::FailIfExists,
        cancel.as_atomic(),
    ) {
        Ok(()) => {
            if let Err(e) = set_file_times(&task.dst, &src_meta) {
                sink.log(&format!(
                    "ERR: {}: failed setting timestamps: {e}",
                    task.src.display()
                ));
                stats.errors += 1;
            }
            stats.files_copied += 1;
            if cfg.verbosity == Verbosity::Verbose {
                sink.log(&format!("{}: file copied", task.src.display()));
            }
        }
        Err(CopyErr::Cancelled) => {}
        Err(CopyErr::SharingOrLock(e)) => {
            if cfg.vss == VssMode::Enabled {
                sink.log(&format!(
                    "ERR:{}: sharing or lock violation, trying later w/ shadow copy",
                    task.src.display()
                ));
                vss_queue.push(VssTask {
                    src: task.src.clone(),
                    dst: task.dst.clone(),
                    meta: src_meta,
                });
            } else {
                sink.log(&format!("ERR:{}: {e}", task.src.display()));
                stats.errors += 1;
            }
        }
        Err(CopyErr::Io(e)) => {
            sink.log(&format!("ERR:{}: {e}", task.src.display()));
            stats.errors += 1;
        }
    }
}

/// Attempts to reuse an unchanged file from the previous backup via NTFS hardlink.
fn try_hardlink(
    task: &FileTask,
    old_path: &Path,
    src_meta: &FileMeta,
    cfg: &Config,
    sink: &mut LogSink<'_>,
    stats: &mut BackupStats,
) -> bool {
    let old_meta = match get_file_meta(old_path) {
        Ok(m) => m,
        Err(_) => return false,
    };

    if !src_meta.matches(&old_meta) {
        return false;
    }

    if cfg.run_mode == RunMode::DryRun {
        stats.files_linked += 1;
        if cfg.verbosity == Verbosity::Verbose {
            sink.log(&format!(
                "{}: creating hardlink to {}",
                task.src.display(),
                old_path.display()
            ));
        }
        return true;
    }

    match create_hard_link(&task.dst, old_path) {
        Ok(()) => {
            stats.files_linked += 1;
            if cfg.verbosity == Verbosity::Verbose {
                sink.log(&format!(
                    "{}: creating hardlink to {}",
                    task.src.display(),
                    old_path.display()
                ));
            }
            true
        }
        Err(e) => {
            sink.log(&format!("ERR:{}: {e}", task.src.display()));
            sink.log(&format!(
                "ERR:{}: unable to create hardlink, copying instead",
                task.src.display()
            ));
            false
        }
    }
}

fn estimate_etr(elapsed_secs: f64, done: usize, total: usize) -> Option<u64> {
    if done == 0 || done >= total || elapsed_secs < 1.0 {
        return None;
    }

    let remaining = (total - done) as f64;
    let secs = (elapsed_secs * (remaining / done as f64)) as u64;
    if secs > 0 {
        Some(secs)
    } else {
        None
    }
}

/// Second sweep: creates one multi-volume VSS snapshot set and copies all locked files.
fn run_vss_sweep(
    queue: &[VssTask],
    sink: &mut LogSink<'_>,
    stats: &mut BackupStats,
    cancel: &CancelFlag,
) {
    let mut volumes = BTreeSet::new();
    for task in queue {
        if let Ok((root, _)) = split_root(&task.src) {
            volumes.insert(root.to_uppercase());
        }
    }

    let vol_list: Vec<String> = volumes.into_iter().collect();
    sink.log("creating VSS shadow copy ...");

    let session = match VssSession::open(&vol_list) {
        Ok(s) => s,
        Err(e) => {
            sink.log(&format!("ERR: VSS snapshot failed: {e}"));
            stats.errors += queue.len();
            return;
        }
    };

    for task in queue {
        if cancel.is_cancelled() {
            sink.log("Copy aborted by user.");
            stats.aborted = true;
            return;
        }

        let snap_src = match session.snap_path(&task.src) {
            Some(p) => p,
            None => {
                sink.log(&format!(
                    "ERR: {}: volume not included in VSS snapshot",
                    task.src.display()
                ));
                stats.errors += 1;
                continue;
            }
        };

        match copy_file(&snap_src, &task.dst, CopyOverwrite::Replace, cancel.as_atomic()) {
            Ok(()) => {
                if let Err(e) = set_file_times(&task.dst, &task.meta) {
                    sink.log(&format!(
                        "ERR: {}: failed setting timestamps after VSS copy: {e}",
                        task.src.display()
                    ));
                }
                stats.files_vss += 1;
                sink.log(&format!("{}: copied snapshot via VSS", task.src.display()));
            }
            Err(CopyErr::Cancelled) => {
                sink.log("Copy aborted by user.");
                stats.aborted = true;
                return;
            }
            Err(CopyErr::SharingOrLock(e)) | Err(CopyErr::Io(e)) => {
                sink.log(&format!("ERR: {}: {e}", task.src.display()));
                stats.errors += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::validate_config;
    use crate::win::fs::hardlink_count;
    use std::sync::Mutex;

    struct VecObserver {
        logs: Mutex<Vec<String>>,
    }

    impl VecObserver {
        fn new() -> Self {
            Self {
                logs: Mutex::new(Vec::new()),
            }
        }
    }

    impl BackupObserver for VecObserver {
        fn on_log(&self, line: &str) {
            self.logs.lock().unwrap().push(line.to_string());
        }

        fn on_phase(&self, _phase: BackupPhase) {}
        fn on_progress(&self, _percent: u8, _etr_secs: Option<u64>) {}
    }

    fn temp_workspace(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("yahb_eng_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("src");
        let dst = root.join("dst");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        (root, src, dst)
    }

    fn test_cfg(src: PathBuf, dst: PathBuf) -> Config {
        let mut cfg = Config::new_cli();
        cfg.input_dirs.push(src);
        cfg.dest_dir = dst;
        // Tests run under %TEMP% (AppData\Local\Temp), which is excluded by default.
        cfg.common_exclude_dirs
            .retain(|d| !d.eq_ignore_ascii_case(r"AppData\Local\Temp"));
        cfg
    }

    #[test]
    fn incremental_backup_hardlinks_unchanged_and_copies_changed() {
        let (root, src, dst) = temp_workspace("inc");
        let sub = src.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(src.join("keep.txt"), b"unchanged content").unwrap();
        std::fs::write(sub.join("edit.txt"), b"v1").unwrap();
        std::fs::write(src.join("skip.tmp"), b"temp").unwrap();
        std::fs::write(src.join("skip2.temp"), b"temp2").unwrap();

        let mut cfg = test_cfg(src.clone(), dst.clone());
        cfg.recurse = RecurseMode::Recursive;
        cfg.verbosity = Verbosity::Verbose;

        let obs = VecObserver::new();
        let cancel = CancelFlag::new();

        // Backup 1: full copy of non-excluded files.
        let plan1 = validate_config(&cfg).unwrap();
        let st1 = run_with_stamp(plan1, "202612281000".to_string(), &obs, &cancel);
        assert_eq!(st1.errors, 0);
        assert_eq!(st1.files_copied, 2);
        assert_eq!(st1.files_linked, 0);

        // Modify one file before Backup 2.
        std::fs::write(sub.join("edit.txt"), b"v2 updated").unwrap();

        // Backup 2: keep.txt hardlinked, edit.txt copied.
        let plan2 = validate_config(&cfg).unwrap();
        let st2 = run_with_stamp(plan2, "202612281001".to_string(), &obs, &cancel);
        assert_eq!(st2.errors, 0);
        assert_eq!(st2.files_linked, 1);
        assert_eq!(st2.files_copied, 1);

        // Verify real NTFS hardlink count on disk.
        let keep_rel = dest_rel_path(&src.join("keep.txt")).unwrap();
        let edit_rel = dest_rel_path(&sub.join("edit.txt")).unwrap();
        let b2_keep = dst.join("202612281001").join(&keep_rel);
        let b2_edit = dst.join("202612281001").join(&edit_rel);

        assert_eq!(hardlink_count(&b2_keep).unwrap(), 2);
        assert_eq!(hardlink_count(&b2_edit).unwrap(), 1);
        assert_eq!(std::fs::read(&b2_edit).unwrap(), b"v2 updated");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn same_minute_collision_aborts_without_creating_dirs() {
        let (root, src, dst) = temp_workspace("collision");
        std::fs::write(src.join("a.txt"), b"data").unwrap();
        std::fs::create_dir_all(dst.join("202612281200")).unwrap();

        let cfg = test_cfg(src, dst.clone());

        let obs = VecObserver::new();
        let cancel = CancelFlag::new();
        let plan = validate_config(&cfg).unwrap();
        let st = run_with_stamp(plan, "202612281200".to_string(), &obs, &cancel);

        assert_eq!(st.errors, 1);
        assert_eq!(st.dirs_created, 0);
        assert_eq!(st.files_copied, 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dry_run_writes_nothing_and_does_not_double_log() {
        let (root, src, dst) = temp_workspace("dry");
        std::fs::write(src.join("a.txt"), b"data").unwrap();

        let mut cfg = test_cfg(src.clone(), dst.clone());
        cfg.verbosity = Verbosity::Verbose;

        let obs1 = VecObserver::new();
        let cancel = CancelFlag::new();
        let plan1 = validate_config(&cfg).unwrap();
        run_with_stamp(plan1, "202612281300".to_string(), &obs1, &cancel);

        cfg.run_mode = RunMode::DryRun;
        let obs2 = VecObserver::new();
        let plan2 = validate_config(&cfg).unwrap();
        let st2 = run_with_stamp(plan2, "202612281301".to_string(), &obs2, &cancel);

        assert_eq!(st2.files_linked, 1);
        assert_eq!(st2.files_copied, 0);
        assert!(!dst.join("202612281301").exists());

        let logs = obs2.logs.lock().unwrap();
        assert!(logs.iter().any(|l| l.contains("creating hardlink")));
        assert!(!logs.iter().any(|l| l.contains(": file copied")));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn exclude_and_include_filters_work() {
        let (root, src, dst) = temp_workspace("filters");
        let skip_dir = src.join("node_modules");
        std::fs::create_dir_all(&skip_dir).unwrap();
        std::fs::write(src.join("good.rs"), b"fn main(){}").unwrap();
        std::fs::write(src.join("ignore.rs"), b"ignored").unwrap();
        std::fs::write(src.join("other.txt"), b"txt").unwrap();
        std::fs::write(skip_dir.join("dep.rs"), b"dep").unwrap();

        let mut cfg = test_cfg(src, dst.clone());
        cfg.recurse = RecurseMode::Recursive;
        cfg.include_patterns.push("*.rs".to_string());
        cfg.exclude_patterns.push("ignore.*".to_string());
        cfg.exclude_dirs.push("node_modules".to_string());

        let obs = VecObserver::new();
        let cancel = CancelFlag::new();
        let plan = validate_config(&cfg).unwrap();
        let st = run_with_stamp(plan, "202612281400".to_string(), &obs, &cancel);

        assert_eq!(st.errors, 0);
        assert_eq!(st.files_copied, 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_all_overrides_common_exclusions() {
        let (root, src, dst) = temp_workspace("copyall");
        std::fs::write(src.join("scratch.tmp"), b"tmp").unwrap();

        // Default filtered config skips %TEMP% (AppData\Local\Temp) and *.tmp.
        let mut filtered = Config::new_cli();
        filtered.input_dirs.push(src.clone());
        filtered.dest_dir = dst.clone();
        let obs = VecObserver::new();
        let cancel = CancelFlag::new();
        let st_filt = run_with_stamp(
            validate_config(&filtered).unwrap(),
            "202612281500".to_string(),
            &obs,
            &cancel,
        );
        assert_eq!(st_filt.files_copied, 0);

        // CopyAll includes both the directory and *.tmp file.
        filtered.scope = CopyScope::CopyAll;
        let st_all = run_with_stamp(
            validate_config(&filtered).unwrap(),
            "202612281501".to_string(),
            &obs,
            &cancel,
        );
        assert_eq!(st_all.files_copied, 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Run manually in an elevated admin shell:
    /// `cargo test -p yahb-core vss_copies_locked_file -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn vss_copies_locked_file() {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            FILE_SHARE_NONE, OPEN_EXISTING,
        };
        use crate::win::fs::to_ext_wide;

        let (root, src, dst) = temp_workspace("vss_live");
        let locked = src.join("locked.dat");
        std::fs::write(&locked, b"exclusively locked payload").unwrap();

        // Hold an exclusive lock (no sharing) so normal CopyFileExW gets ERROR_SHARING_VIOLATION.
        let w = to_ext_wide(&locked);
        let handle = unsafe {
            CreateFileW(
                PCWSTR(w.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .expect("failed acquiring exclusive lock on test file");

        let mut cfg = test_cfg(src, dst.clone());
        cfg.vss = VssMode::Enabled;
        let obs = VecObserver::new();
        let cancel = CancelFlag::new();
        let plan = validate_config(&cfg).expect("must run elevated for VSS test");
        let st = run_with_stamp(plan, "202612281600".to_string(), &obs, &cancel);

        unsafe {
            let _ = CloseHandle(handle);
        }

        assert_eq!(st.errors, 0);
        assert_eq!(st.files_vss, 1);

        let rel = dest_rel_path(&locked).unwrap();
        let copied = dst.join("202612281600").join(rel);
        assert_eq!(std::fs::read(&copied).unwrap(), b"exclusively locked payload");

        let _ = std::fs::remove_dir_all(&root);
    }
}
