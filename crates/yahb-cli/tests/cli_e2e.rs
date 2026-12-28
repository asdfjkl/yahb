//! Black-box end-to-end integration tests spawning the compiled `yahb.exe` binary.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, SetFileAttributesW, SetFileTime,
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, OPEN_EXISTING,
};

const YAHB_BIN: &str = env!("CARGO_BIN_EXE_yahb");
const TMP_ROOT: &str = env!("CARGO_TARGET_TMPDIR");

static CASE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NtfsInfo {
    links: u32,
    file_index: u64,
    readonly: bool,
    write_ft: u64,
}

/// Isolated test workspace inside `target/tmp` (outside `AppData\Local\Temp`).
struct JobDir {
    root: PathBuf,
    src: PathBuf,
    dst: PathBuf,
}

impl JobDir {
    fn new(tag: &str) -> Self {
        let seq = CASE_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = PathBuf::from(TMP_ROOT).join(format!("e2e_{tag}_{pid}_{seq}"));
        let _ = std::fs::remove_dir_all(&root);

        let src = root.join("src");
        let dst = root.join("dst");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();

        Self { root, src, dst }
    }
}

impl Drop for JobDir {
    fn drop(&mut self) {
        clear_readonly_tree(&self.root);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn run_yahb(args: &[String]) -> Output {
    Command::new(YAHB_BIN)
        .args(args)
        .output()
        .expect("failed executing yahb.exe")
}

fn to_ext_wide(path: &Path) -> Vec<u16> {
    let raw = path.to_string_lossy().replace('/', "\\");
    let full = if raw.starts_with(r"\\?\") {
        raw
    } else {
        format!(r"\\?\{raw}")
    };
    OsStr::new(&full)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn ntfs_info(path: &Path) -> NtfsInfo {
    let w = to_ext_wide(path);
    let handle = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .unwrap_or_else(|e| panic!("open failed for {}: {e}", path.display()));

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let res = unsafe { GetFileInformationByHandle(handle, &mut info) };
    unsafe {
        let _ = CloseHandle(handle);
    }
    res.expect("GetFileInformationByHandle failed");

    NtfsInfo {
        links: info.nNumberOfLinks,
        file_index: ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64),
        readonly: (info.dwFileAttributes & FILE_ATTRIBUTE_READONLY.0) != 0,
        write_ft: ((info.ftLastWriteTime.dwHighDateTime as u64) << 32)
            | (info.ftLastWriteTime.dwLowDateTime as u64),
    }
}

fn set_readonly(path: &Path) {
    let w = to_ext_wide(path);
    unsafe {
        SetFileAttributesW(PCWSTR(w.as_ptr()), FILE_ATTRIBUTE_READONLY).unwrap();
    }
}

fn clear_readonly_tree(dir: &Path) {
    let ext = PathBuf::from(format!(r"\\?\{}", dir.to_string_lossy()));
    let Ok(entries) = std::fs::read_dir(&ext) else {
        return;
    };

    for entry in entries.flatten() {
        let p = dir.join(entry.file_name());
        let Ok(ft) = entry.file_type() else {
            continue;
        };

        if ft.is_symlink() {
            let _ = std::fs::remove_dir(&p);
            continue;
        }
        if ft.is_dir() {
            clear_readonly_tree(&p);
            continue;
        }
        let w = to_ext_wide(&p);
        unsafe {
            let _ = SetFileAttributesW(PCWSTR(w.as_ptr()), FILE_ATTRIBUTE_NORMAL);
        }
    }
}

/// Shifts a file's last-write FILETIME forward by 10 seconds without changing its size.
fn bump_write_time(path: &Path) {
    let info = ntfs_info(path);
    let new_ticks = info.write_ft + 100_000_000; // +10s in 100ns ticks
    let new_ft = FILETIME {
        dwLowDateTime: new_ticks as u32,
        dwHighDateTime: (new_ticks >> 32) as u32,
    };

    let w = to_ext_wide(path);
    let handle = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            FILE_WRITE_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .unwrap();

    unsafe {
        SetFileTime(handle, None, None, Some(&new_ft)).unwrap();
        let _ = CloseHandle(handle);
    }
}

/// Returns the single numeric backup directory under `dst` (excluding `ignore_name`).
fn find_backup_dir(dst: &Path, ignore_name: Option<&str>) -> PathBuf {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dst)
        .unwrap()
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.bytes().all(|b| b.is_ascii_digit()) && Some(n.as_str()) != ignore_name
        })
        .map(|e| e.path())
        .collect();
    dirs.sort();
    assert_eq!(dirs.len(), 1, "expected 1 backup dir in {}, got {dirs:?}", dst.display());
    dirs.pop().unwrap()
}

/// Maps an absolute source path `C:\a\b.txt` to `<backup_dir>\C__\a\b.txt`.
fn backed_up_path(backup_dir: &Path, src_file: &Path) -> PathBuf {
    let s = src_file.to_string_lossy().replace('/', "\\");
    let drive = &s[..3]; // e.g. `C:\`
    let clean: String = drive
        .chars()
        .map(|c| if c == ':' || c == '\\' { '_' } else { c })
        .collect();
    let tail = &s[3..];
    backup_dir.join(clean).join(tail)
}

fn write_file(path: &Path, data: &[u8]) {
    if let Some(p) = path.parent() {
        let ext = PathBuf::from(format!(r"\\?\{}", p.to_string_lossy()));
        std::fs::create_dir_all(ext).unwrap();
    }
    let ext = PathBuf::from(format!(r"\\?\{}", path.to_string_lossy()));
    std::fs::write(ext, data).unwrap();
}

#[test]
fn non_recursive_vs_recursive() {
    let job = JobDir::new("recurse");
    let top_file = job.src.join("top.txt");
    let sub_file = job.src.join("nested").join("deep.txt");
    write_file(&top_file, b"top");
    write_file(&sub_file, b"deep");

    // Without /r: only top-level file copied.
    let out1 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
    ]);
    assert!(out1.status.success(), "stderr: {}", String::from_utf8_lossy(&out1.stderr));

    let b1 = find_backup_dir(&job.dst, None);
    assert!(backed_up_path(&b1, &top_file).exists());
    assert!(!backed_up_path(&b1, &sub_file).exists());

    // Rename B1, then run with /R (case-insensitive): nested file copied too.
    let b1_old = job.dst.join("202001010000");
    std::fs::rename(&b1, &b1_old).unwrap();

    let out2 = run_yahb(&[
        format!("/SRC:{}", job.src.display()),
        format!("/DEST:{}", job.dst.display()),
        "/R".to_string(),
    ]);
    assert!(out2.status.success());

    let b2 = find_backup_dir(&job.dst, Some("202001010000"));
    assert!(backed_up_path(&b2, &top_file).exists());
    assert!(backed_up_path(&b2, &sub_file).exists());
    assert_eq!(ntfs_info(&backed_up_path(&b2, &top_file)).links, 2);
}

#[test]
fn multi_src_with_spaces() {
    let job = JobDir::new("spaces");
    let dir_a = job.root.join("Folder Alpha");
    let dir_b = job.root.join("Folder Beta");
    let dest = job.root.join("My Backup Target");
    std::fs::create_dir_all(&dest).unwrap();

    let fa = dir_a.join("note a.txt");
    let fb = dir_b.join("sub dir").join("note b.txt");
    write_file(&fa, b"alpha");
    write_file(&fb, b"beta");

    let out = run_yahb(&[
        format!("/src:{};{}", dir_a.display(), dir_b.display()),
        format!("/dest:{}", dest.display()),
        "/r".to_string(),
    ]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    let b = find_backup_dir(&dest, None);
    assert_eq!(std::fs::read(backed_up_path(&b, &fa)).unwrap(), b"alpha");
    assert_eq!(std::fs::read(backed_up_path(&b, &fb)).unwrap(), b"beta");
}

#[test]
fn default_exclusions_and_copyall() {
    let job = JobDir::new("exclusions");
    let keep = job.src.join("keep.txt");
    let excluded_files = [
        job.src.join("hiberfil.sys"),
        job.src.join("pagefile.sys"),
        job.src.join("swapfile.sys"),
        job.src.join("backup.~"),
        job.src.join("scratch.tmp"),
        job.src.join("scratch.temp"),
    ];
    let excluded_dir_files = [
        job.src.join(r"AppData\Local\Temp\t.txt"),
        job.src.join(r"AppData\Local\Microsoft\Windows\INetCache\c.txt"),
        job.src.join(r"$Recycle.Bin\r.txt"),
        job.src.join(r"System Volume Information\s.txt"),
    ];

    write_file(&keep, b"important");
    for f in excluded_files.iter().chain(excluded_dir_files.iter()) {
        write_file(f, b"skip");
    }

    // Run 1: default exclusions active.
    let out1 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        "/r".to_string(),
    ]);
    assert!(out1.status.success());

    let b1 = find_backup_dir(&job.dst, None);
    assert!(backed_up_path(&b1, &keep).exists());
    for f in excluded_files.iter().chain(excluded_dir_files.iter()) {
        assert!(!backed_up_path(&b1, f).exists(), "should be excluded: {}", f.display());
    }

    // Run 2: /copyall overrides all default exclusions.
    let b1_old = job.dst.join("202001010000");
    std::fs::rename(&b1, &b1_old).unwrap();

    let out2 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        "/r".to_string(),
        "/copyall".to_string(),
    ]);
    assert!(out2.status.success());

    let b2 = find_backup_dir(&job.dst, Some("202001010000"));
    assert!(backed_up_path(&b2, &keep).exists());
    for f in excluded_files.iter().chain(excluded_dir_files.iter()) {
        assert!(backed_up_path(&b2, f).exists(), "/copyall should include: {}", f.display());
    }
}

#[test]
fn files_xf_xd_filters() {
    let job = JobDir::new("filters");
    let keep_rs = job.src.join("main.rs");
    let keep_txt = job.src.join("docs").join("readme.txt");
    let skip_xf = job.src.join("secret.txt");
    let skip_ext = job.src.join("photo.png");
    let skip_xd = job.src.join("Build_Out").join("gen.rs");

    for f in [&keep_rs, &keep_txt, &skip_xf, &skip_ext, &skip_xd] {
        write_file(f, b"x");
    }

    let out = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        "/r".to_string(),
        "/files:*.rs;*.txt".to_string(),
        "/xf:secret.*;*.log".to_string(),
        "/xd:build_out;cache".to_string(),
    ]);
    assert!(out.status.success());

    let b = find_backup_dir(&job.dst, None);
    assert!(backed_up_path(&b, &keep_rs).exists());
    assert!(backed_up_path(&b, &keep_txt).exists());
    assert!(!backed_up_path(&b, &skip_xf).exists());
    assert!(!backed_up_path(&b, &skip_ext).exists());
    assert!(!backed_up_path(&b, &skip_xd).exists());
}

#[test]
fn incremental_hardlinks_and_delete() {
    let job = JobDir::new("hardlinks");
    let unchanged = job.src.join("movie.bin");
    let readonly_f = job.src.join("const.txt");
    let edit_size = job.src.join("todo.txt");
    let edit_time = job.src.join("touched.txt");
    let to_delete = job.src.join("old.txt");

    write_file(&unchanged, b"unchanged payload 123456");
    write_file(&readonly_f, b"readonly payload");
    set_readonly(&readonly_f);
    write_file(&edit_size, b"v1");
    write_file(&edit_time, b"abcd");
    write_file(&to_delete, b"gone later");

    // Backup 1.
    let out1 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        "/r".to_string(),
    ]);
    assert!(out1.status.success());

    let b1_raw = find_backup_dir(&job.dst, None);
    let b1 = job.dst.join("202001010000");
    std::fs::rename(&b1_raw, &b1).unwrap();

    // Mutate source between backups.
    write_file(&edit_size, b"v2 longer content");
    bump_write_time(&edit_time); // identical size, newer LastWriteTime
    std::fs::remove_file(&to_delete).unwrap();
    let added = job.src.join("new.txt");
    write_file(&added, b"brand new");

    // Backup 2.
    let out2 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        "/r".to_string(),
    ]);
    assert!(out2.status.success());

    let b2 = find_backup_dir(&job.dst, Some("202001010000"));

    // Unchanged regular file: true NTFS hardlink (same inode, 2 links).
    let b1_unch = ntfs_info(&backed_up_path(&b1, &unchanged));
    let b2_unch = ntfs_info(&backed_up_path(&b2, &unchanged));
    assert_eq!(b1_unch.file_index, b2_unch.file_index);
    assert_eq!(b2_unch.links, 2);

    // Unchanged read-only file: hardlinked and read-only attribute preserved.
    let b1_ro = ntfs_info(&backed_up_path(&b1, &readonly_f));
    let b2_ro = ntfs_info(&backed_up_path(&b2, &readonly_f));
    assert_eq!(b1_ro.file_index, b2_ro.file_index);
    assert_eq!(b2_ro.links, 2);
    assert!(b2_ro.readonly);

    // Size-changed file: distinct copy (different inode, 1 link, new data).
    let b1_sz = ntfs_info(&backed_up_path(&b1, &edit_size));
    let b2_sz = ntfs_info(&backed_up_path(&b2, &edit_size));
    assert_ne!(b1_sz.file_index, b2_sz.file_index);
    assert_eq!(b2_sz.links, 1);
    assert_eq!(std::fs::read(backed_up_path(&b2, &edit_size)).unwrap(), b"v2 longer content");
    assert_eq!(std::fs::read(backed_up_path(&b1, &edit_size)).unwrap(), b"v1");

    // Same-size, timestamp-changed file: distinct copy (different inode, 1 link).
    let b1_tm = ntfs_info(&backed_up_path(&b1, &edit_time));
    let b2_tm = ntfs_info(&backed_up_path(&b2, &edit_time));
    assert_ne!(b1_tm.file_index, b2_tm.file_index);
    assert_eq!(b2_tm.links, 1);

    // New file exists in B2 only; deleted file exists in B1 only.
    assert_eq!(std::fs::read(backed_up_path(&b2, &added)).unwrap(), b"brand new");
    assert!(!backed_up_path(&b2, &to_delete).exists());
    assert_eq!(std::fs::read(backed_up_path(&b1, &to_delete)).unwrap(), b"gone later");

    // Delete Backup 1 completely -> hardlinked files in Backup 2 must remain intact.
    clear_readonly_tree(&b1);
    std::fs::remove_dir_all(&b1).unwrap();
    assert_eq!(
        std::fs::read(backed_up_path(&b2, &unchanged)).unwrap(),
        b"unchanged payload 123456"
    );
    assert_eq!(ntfs_info(&backed_up_path(&b2, &unchanged)).links, 1);
    assert_eq!(
        std::fs::read(backed_up_path(&b2, &readonly_f)).unwrap(),
        b"readonly payload"
    );
    assert_eq!(ntfs_info(&backed_up_path(&b2, &readonly_f)).links, 1);
}

#[test]
fn same_minute_collision_aborts() {
    let job = JobDir::new("collision");
    let f = job.src.join("a.txt");
    write_file(&f, b"v1");

    let out1 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
    ]);
    assert!(out1.status.success());

    let b1 = find_backup_dir(&job.dst, None);
    let stamp = b1.file_name().unwrap().to_string_lossy().into_owned();

    // Add a second file and re-run within the same minute without renaming B1.
    let f2 = job.src.join("b.txt");
    write_file(&f2, b"v2");

    let out2 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
    ]);
    let stdout2 = String::from_utf8_lossy(&out2.stdout);

    // If the wall clock did not cross a minute boundary, collision must abort cleanly.
    let dirs_now = std::fs::read_dir(&job.dst).unwrap().count();
    if dirs_now == 1 {
        assert!(stdout2.contains(&format!("Backup folder {stamp} already exists. Aborting.")));
        assert!(!backed_up_path(&b1, &f2).exists());
    }
}

#[test]
fn skips_ntfs_junction_cycle() {
    let job = JobDir::new("junction");
    let sub = job.src.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let real_file = sub.join("ok.txt");
    write_file(&real_file, b"real");

    // Create an NTFS directory junction creating a cycle: src\sub\loop -> src.
    let loop_link = sub.join("loop");
    let mklink = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &loop_link.to_string_lossy(),
            &job.src.to_string_lossy(),
        ])
        .output()
        .expect("failed running mklink /J");
    assert!(mklink.status.success(), "mklink /J failed: {:?}", mklink);

    let out = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        "/r".to_string(),
        "/verbose".to_string(),
    ]);
    assert!(out.status.success());

    let b = find_backup_dir(&job.dst, None);
    assert!(backed_up_path(&b, &real_file).exists());
    assert!(!backed_up_path(&b, &loop_link).exists());

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("skipping junction/symlink"));
}

#[test]
fn long_path_over_260_hardlinks() {
    let job = JobDir::new("longpath");
    let mut deep = job.src.clone();
    for i in 0..8 {
        deep = deep.join(format!("segment_{i}_abcdefghijklmnopqrstuvwxyz"));
    }
    let deep_file = deep.join("deep_payload_file.txt");
    write_file(&deep_file, b"deep data > 260 chars");
    assert!(deep_file.to_string_lossy().len() > 260);

    // Backup 1 copies >260 char path.
    let out1 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        "/r".to_string(),
    ]);
    assert!(out1.status.success());

    let b1_raw = find_backup_dir(&job.dst, None);
    let b1 = job.dst.join("202001010000");
    std::fs::rename(&b1_raw, &b1).unwrap();

    // Backup 2 hardlinks >260 char path.
    let out2 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        "/r".to_string(),
    ]);
    assert!(out2.status.success());

    let b2 = find_backup_dir(&job.dst, Some("202001010000"));
    let b2_file = backed_up_path(&b2, &deep_file);
    assert!(b2_file.to_string_lossy().len() > 300);
    assert_eq!(ntfs_info(&b2_file).links, 2);
}

#[test]
fn log_overwrite_append_tee_dry_run() {
    let job = JobDir::new("logging");
    let f = job.src.join("a.txt");
    write_file(&f, b"hello");
    let log = job.root.join("yahb.log");

    // 1. /log without /tee: stdout has only Time Required, log gets header + output.
    let out1 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        format!("/log:{}", log.display()),
        "/verbose".to_string(),
    ]);
    assert!(out1.status.success());
    let stdout1 = String::from_utf8_lossy(&out1.stdout);
    assert!(!stdout1.contains(": file copied"));
    let log1 = std::fs::read_to_string(&log).unwrap();
    assert_eq!(log1.matches("# Copying started@ ").count(), 1);
    assert!(log1.contains(": file copied"));

    let b1 = find_backup_dir(&job.dst, None);
    std::fs::rename(&b1, job.dst.join("202001010000")).unwrap();

    // 2. /log again overwrites previous log (still 1 header).
    let out2 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        format!("/log:{}", log.display()),
        "/list".to_string(),
    ]);
    assert!(out2.status.success());
    let log2 = std::fs::read_to_string(&log).unwrap();
    assert_eq!(log2.matches("# Copying started@ ").count(), 1);
    assert!(log2.contains("SIMULATION RUN"));

    // 3. /+log + /tee + /list: appends (2 headers), echoes to stdout, writes no folder.
    let out3 = run_yahb(&[
        format!("/src:{}", job.src.display()),
        format!("/dest:{}", job.dst.display()),
        format!("/+log:{}", log.display()),
        "/tee".to_string(),
        "/list".to_string(),
        "/verbose".to_string(),
    ]);
    assert!(out3.status.success());
    let stdout3 = String::from_utf8_lossy(&out3.stdout);
    assert!(stdout3.contains("creating hardlink"));
    assert!(!stdout3.contains(": file copied"));

    let log3 = std::fs::read_to_string(&log).unwrap();
    assert_eq!(log3.matches("# Copying started@ ").count(), 2);

    // Dry run must not have created a second backup directory.
    let dir_count = std::fs::read_dir(&job.dst).unwrap().count();
    assert_eq!(dir_count, 1);
}

#[test]
fn error_exit_codes_and_help() {
    let help = run_yahb(&["/?".to_string()]);
    assert!(help.status.success());
    let help_out = String::from_utf8_lossy(&help.stdout);
    assert!(help_out.contains("*.tmp"));
    assert!(help_out.contains("*.temp"));

    let bad_flag = run_yahb(&["/bogus".to_string()]);
    assert!(!bad_flag.status.success());

    let removed_id = run_yahb(&[r"/id:C:\dirs.txt".to_string()]);
    assert!(!removed_id.status.success());

    let job = JobDir::new("errors");
    let missing_dest = run_yahb(&[format!("/src:{}", job.src.display())]);
    assert!(!missing_dest.status.success());

    let missing_src = run_yahb(&[
        format!("/src:{}", job.root.join("does_not_exist").display()),
        format!("/dest:{}", job.dst.display()),
    ]);
    assert!(!missing_src.status.success());

    if !yahb_core::is_elevated() {
        let no_admin = run_yahb(&[
            format!("/src:{}", job.src.display()),
            format!("/dest:{}", job.dst.display()),
            "/vss".to_string(),
        ]);
        assert!(!no_admin.status.success());
        let err = String::from_utf8_lossy(&no_admin.stderr);
        assert!(err.contains("admin rights"));
    }
}
