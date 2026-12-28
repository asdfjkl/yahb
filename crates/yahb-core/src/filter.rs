//! Wildcard matching, directory filtering, and yahb destination path mapping.

use std::io;
use std::path::{Path, PathBuf};

use crate::win::fs::ext_path;

/// Windows invalid filename characters excluding wildcard tokens `*` and `?`.
const INVALID_PATTERN_CHARS: [char; 7] = ['<', '>', ':', '"', '/', '\\', '|'];

/// Case-insensitive wildcard match supporting `*` (0+ chars) and `?` (1 char).
pub fn match_glob(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let p: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();

    let (mut ti, mut pi) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
            continue;
        }

        if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
            continue;
        }

        if let Some(sp) = star_pi {
            star_ti += 1;
            ti = star_ti;
            pi = sp + 1;
            continue;
        }

        return false;
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}

/// Case-insensitive substring check matching C# `OrdinalIgnoreCase`.
pub fn contains_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }

    let h = haystack.to_lowercase();
    let n = needle.to_lowercase();
    h.contains(&n)
}

/// Validates a user-entered file wildcard pattern; returns distinct invalid chars on error.
pub fn validate_pattern(pattern: &str) -> Result<(), Vec<char>> {
    if pattern.trim().is_empty() {
        return Err(Vec::new());
    }

    let mut illegal = Vec::new();
    for ch in pattern.chars() {
        let is_bad = (ch as u32) < 0x20 || INVALID_PATTERN_CHARS.contains(&ch);
        if is_bad && !illegal.contains(&ch) {
            illegal.push(ch);
        }
    }

    if !illegal.is_empty() {
        return Err(illegal);
    }

    Ok(())
}

/// Extracts the Windows path root (`C:\` or `\\server\share\`) and relative tail.
pub(crate) fn split_root(path: &Path) -> Result<(String, String), String> {
    let raw = path.to_string_lossy();
    let norm = raw.replace('/', "\\");

    // Local drive root, e.g. `C:\MyFiles\a.txt` -> root `C:\`, tail `MyFiles\a.txt`.
    let bytes = norm.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        if bytes.len() >= 3 && bytes[2] == b'\\' {
            return Ok((norm[..3].to_string(), norm[3..].to_string()));
        }
        return Ok((format!("{}\\", &norm[..2]), norm[2..].to_string()));
    }

    // UNC root, e.g. `\\server\share\dir\a.txt` -> root `\\server\share\`, tail `dir\a.txt`.
    if let Some(rest) = norm.strip_prefix(r"\\") {
        let mut parts = rest.splitn(3, '\\');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        let tail = parts.next().unwrap_or("");
        if !server.is_empty() && !share.is_empty() {
            return Ok((format!(r"\\{server}\{share}\"), tail.to_string()));
        }
    }

    Err(format!("path has no Windows drive or UNC root: {raw}"))
}

/// Sanitizes a root like `C:\` into `C__` (identical to existing yahb backups).
pub(crate) fn clean_root(root: &str) -> String {
    root.chars()
        .map(|c| match c {
            ':' | '\\' => '_',
            _ => c,
        })
        .collect()
}

/// Maps `C:\MyFiles\todo.txt` -> `C__\MyFiles\todo.txt` (relative to timestamp dir).
pub(crate) fn dest_rel_path(src: &Path) -> Result<PathBuf, String> {
    let (root, tail) = split_root(src)?;
    let clean = clean_root(&root);
    let trimmed = tail.trim_start_matches('\\');

    if trimmed.is_empty() {
        return Ok(PathBuf::from(clean));
    }

    Ok(PathBuf::from(clean).join(trimmed))
}

/// Maps `(F:\Backup, 202612282315, C:\MyFiles\a.txt)` -> `F:\Backup\202612282315\C__\MyFiles\a.txt`.
pub(crate) fn dest_full_path(dest_root: &Path, stamp: &str, src: &Path) -> Result<PathBuf, String> {
    let rel = dest_rel_path(src)?;
    Ok(dest_root.join(stamp).join(rel))
}

/// Finds the latest previous numeric backup directory inside `dest_root`.
pub(crate) fn find_last_dir(dest_root: &Path) -> io::Result<Option<(PathBuf, String)>> {
    let mut best: Option<(PathBuf, String)> = None;

    for entry in std::fs::read_dir(ext_path(dest_root))? {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };

        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !is_dir {
            continue;
        }

        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }

        let replace = match &best {
            None => true,
            Some((_, prev)) => name > *prev,
        };

        if replace {
            best = Some((dest_root.join(&name), name));
        }
    }

    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_case_insensitive_wildcards() {
        assert!(match_glob("Report.TMP", "*.tmp"));
        assert!(match_glob("notes.txt", "note?.txt"));
        assert!(!match_glob("notes1.txt", "note?.txt"));
        assert!(match_glob("hiberfil.sys", "hiberfil.sys"));
        assert!(match_glob("a.b.c.~", "*.~"));
        assert!(match_glob("anything", "*"));
        assert!(!match_glob("abc.txt", "*.exe"));
    }

    #[test]
    fn pattern_validation_allows_wildcards_only() {
        assert!(validate_pattern("*.txt").is_ok());
        assert!(validate_pattern("doc_?.pdf").is_ok());
        assert!(validate_pattern("").is_err());

        let bad = validate_pattern(r"a/b:c|d").unwrap_err();
        assert_eq!(bad, vec!['/', ':', '|']);
    }

    #[test]
    fn dest_path_matches_yahb_layout() {
        let dest = Path::new(r"F:\Backup");
        let src = Path::new(r"C:\MyFiles\sub\todo.txt");
        let full = dest_full_path(dest, "201903011512", src).unwrap();
        assert_eq!(
            full,
            PathBuf::from(r"F:\Backup\201903011512\C__\MyFiles\sub\todo.txt")
        );

        let root_only = dest_full_path(dest, "201903011512", Path::new(r"C:\")).unwrap();
        assert_eq!(root_only, PathBuf::from(r"F:\Backup\201903011512\C__"));

        let unc = dest_full_path(dest, "201903011512", Path::new(r"\\nas\share\a.txt")).unwrap();
        assert_eq!(
            unc,
            PathBuf::from(r"F:\Backup\201903011512\__nas_share_\a.txt")
        );
    }

    #[test]
    fn find_last_dir_picks_highest_digits_only() {
        let dir = std::env::temp_dir().join(format!("yahb_lastdir_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("202501011200")).unwrap();
        std::fs::create_dir_all(dir.join("202612282300")).unwrap();
        std::fs::create_dir_all(dir.join("notes")).unwrap();
        std::fs::write(dir.join("999999999999"), b"file not dir").unwrap();

        let (path, stamp) = find_last_dir(&dir).unwrap().unwrap();
        assert_eq!(stamp, "202612282300");
        assert_eq!(path, dir.join("202612282300"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
