//! DOS/Windows-style `/switch[:arg;arg]` command-line parser for `yahb`.

use std::path::PathBuf;

use yahb_core::{Config, CopyScope, LogMode, RecurseMode, RunMode, Verbosity, VssMode};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Result of parsing CLI arguments.
#[derive(Debug)]
pub enum ParseResult {
    Run(Config),
    ShowHelp,
    Error(String),
}

/// Parses command-line arguments (excluding argv[0]) into a `Config`.
pub fn parse_args<I, S>(args: I) -> ParseResult
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let items: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    if items.is_empty() {
        return ParseResult::Error("error: no arguments supplied".to_string());
    }

    // Immediate help short-circuit matching C# behavior.
    for arg in &items {
        let lower = arg.to_ascii_lowercase();
        if lower == "/help" || lower == "/?" {
            return ParseResult::ShowHelp;
        }
    }

    let mut cfg = Config::new_cli();

    for raw in &items {
        let Some(body) = raw.strip_prefix('/') else {
            return ParseResult::Error(format!(
                "Command-Line parameter error: unexpected argument '{raw}' (switches must start with '/')."
            ));
        };

        let (name_raw, value_opt) = match body.find(':') {
            Some(pos) => (&body[..pos], Some(&body[pos + 1..])),
            None => (body, None),
        };

        let name = name_raw.to_ascii_lowercase();
        if let Err(msg) = apply_switch(&mut cfg, &name, value_opt) {
            return ParseResult::Error(msg);
        }
    }

    ParseResult::Run(cfg)
}

fn apply_switch(cfg: &mut Config, name: &str, val: Option<&str>) -> Result<(), String> {
    match name {
        "r" => {
            reject_arg(name, val)?;
            cfg.recurse = RecurseMode::Recursive;
        }
        "copyall" => {
            reject_arg(name, val)?;
            cfg.scope = CopyScope::CopyAll;
        }
        "list" => {
            reject_arg(name, val)?;
            cfg.run_mode = RunMode::DryRun;
        }
        "verbose" => {
            reject_arg(name, val)?;
            cfg.verbosity = Verbosity::Verbose;
        }
        "tee" => {
            reject_arg(name, val)?;
            cfg.tee_console = true;
        }
        "vss" => {
            reject_arg(name, val)?;
            cfg.vss = VssMode::Enabled;
        }
        "pause" => {
            reject_arg(name, val)?;
            cfg.pause_at_end = true;
        }
        "dest" => {
            let arg = require_arg(name, val)?;
            cfg.dest_dir = PathBuf::from(arg);
        }
        "log" => {
            let arg = require_arg(name, val)?;
            cfg.log_file = Some(PathBuf::from(arg));
            cfg.log_mode = LogMode::Overwrite;
        }
        "+log" => {
            let arg = require_arg(name, val)?;
            cfg.log_file = Some(PathBuf::from(arg));
            cfg.log_mode = LogMode::Append;
        }
        "src" => {
            for dir in require_list(name, val)? {
                cfg.input_dirs.push(PathBuf::from(dir));
            }
        }
        "files" => {
            for pat in require_list(name, val)? {
                cfg.include_patterns.push(pat);
            }
        }
        "xf" => {
            for pat in require_list(name, val)? {
                cfg.exclude_patterns.push(pat);
            }
        }
        "xd" => {
            for dir in require_list(name, val)? {
                cfg.exclude_dirs.push(dir);
            }
        }
        _ => {
            return Err(format!(
                "Command-Line parameter error: switch '/{name}' not recognized."
            ));
        }
    }

    Ok(())
}

fn reject_arg(name: &str, val: Option<&str>) -> Result<(), String> {
    if val.is_some() {
        return Err(format!(
            "Command-Line parameter error: switch '/{name}' must not take an argument."
        ));
    }
    Ok(())
}

fn require_arg(name: &str, val: Option<&str>) -> Result<String, String> {
    let raw = val.ok_or_else(|| {
        format!("Command-Line parameter error: '/{name}' must be in the form '/{name}:argument'.")
    })?;

    let cleaned = strip_outer_quotes(raw);
    if cleaned.trim().is_empty() {
        return Err(format!(
            "Command-Line parameter error: switch '/{name}' must be followed by an argument."
        ));
    }

    Ok(cleaned.to_string())
}

fn require_list(name: &str, val: Option<&str>) -> Result<Vec<String>, String> {
    let raw = val.ok_or_else(|| {
        format!("Command-Line parameter error: '/{name}' must be in the form '/{name}:argument'.")
    })?;

    let items: Vec<String> = raw
        .split(';')
        .map(|part| part.trim_matches('"'))
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .collect();

    if items.is_empty() {
        return Err(format!(
            "Command-Line parameter error: switch '/{name}' must contain at least one value."
        ));
    }

    Ok(items)
}

fn strip_outer_quotes(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(s)
}

pub fn print_error(msg: &str) {
    eprintln!("An error occurred while processing the command-line arguments:");
    eprintln!("{msg}");
    eprintln!();
    eprintln!("YAHB: Yet Another Hardlink-based Backup-tool");
    eprintln!("Version {VERSION}");
    eprintln!("Copyright (c) 2019 - 2026 Dominik Klein");
    eprintln!("See help (/? or /help) for command-line usage.");
}

pub fn print_help() {
    println!(
        "\
YAHB (Yet Another Hardlink-based Backup-Tool)
Version {VERSION}
Copyright (c) 2019 - 2026 Dominik Klein

     Syntax:: yahb.exe /src:<source-dir> /dest:<target-dir> [<options>]

 source-dir:: source directory (i.e. C:\\MyFiles)
 target-dir:: target directory (i.e. D:\\Backups)

TYPICAL EXAMPLE:

 yahb /src:c:\\MyFiles /dest:d:\\Backup /r /xf:*.tmp

will copy all files and the directory structure from c:\\MyFiles
to d:\\Backup\\YYYYMMDDHHMM, including all subdirectories. Yahb will
also look for previous backups of c:\\MyFiles in d:\\Backup, and if
a file has not changed, it will create a hardlink to that location.
Moreover, all files with ending .tmp will be skipped.

OPTIONS

  /src:DIR1;DIR2;...       :: copy source directories DIR1, DIR2, etc.
                              surround directories with spaces by \" and separate
                              each directory by ;
  /dest:DIR                :: destination directory
  /copyall                 :: copy ALL files. Otherwise the following directory
                              patterns and file types are excluded:

                              DIRECTORIES:
                              - 'System Volume Information'
                              - 'AppData\\Local\\Temp'
                              - 'AppData\\Local\\Microsoft\\Windows\\INetCache'
                              - 'C:\\Windows'
                              - '$Recycle.Bin'

                              FILES AND PLACEHOLDERS:
                              - hiberfil.sys
                              - pagefile.sys
                              - swapfile.sys
                              - *.~
                              - *.tmp
                              - *.temp

  /files:PAT1;PAT2;...     :: copy only files that match the supplied
                              file patterns (like *.exe)

  /help                    :: display this help screen

  /list                    :: do not copy anything, just list all files

  /log:FILENAME            :: write all output (log) to a textfile FILENAME.
                              If FILENAME exists, it will be overwritten

  /+log:FILENAME           :: same as /log:FILENAME, but always append, i.e.
                              do not overwrite FILENAME if it exists.

  /pause                   :: after finishing, wait for the user to press
                              ENTER before closing the program. This
                              prevents a command-prompt from vanishing
                              after finishing if run e.g. by Windows' RUNAS
                              command

  /r                       :: also copy recursively all SUBDIRECTORIES of <source-dir>

  /tee                     :: even if /log:FILENAME or /+log:FILENAME is
                              chosen, still write everything additionally
                              to console output.

  /verbose                 :: by default, only the progress and errors
                              are output to the console/log. In verbose
                              mode, all created files and directories
                              are listed - note that for large copy
                              operations, this frequent output to console
                              will slow down the overall operation

  /vss                     :: If a file is currently in use, and cannot be
                              accessed, try to still copy that file by using
                              Windows' Volume Shadow Copy Service.
                              YOU NEED TO RUN YAHB WITH ELEVATED (ADMIN)
                              RIGHTS FOR THIS TO WORK.

  /xd:DIR1;DIR2;...        :: eXclude directories dir1, dir2, and so forth.
                              I.e. if DIR is provided here, any (full)
                              directory path that contains DIR is skipped

  /xf:PAT1;PAT2;...        :: eXclude files with filename PAT1, PAT2 and so
                              forth. PAT can also be a file pattern like *.tmp

  /?                       :: display this help screen"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_case_insensitive_and_spaced_paths() {
        let res = parse_args([
            r"/SRC:C:\My Files;D:\Work Docs",
            r"/DEST:E:\My Backups",
            "/R",
            "/VSS",
            "/CopyAll",
            "/Verbose",
            "/List",
            "/Tee",
            "/Pause",
            "/FILES:*.rs;*.txt",
            "/XF:*.bak;*.log",
            r"/XD:node_modules;C:\My Files\Skip Me",
            r"/+LOG:C:\Logs\yahb.log",
        ]);

        let ParseResult::Run(cfg) = res else {
            panic!("expected Run");
        };

        assert_eq!(
            cfg.input_dirs,
            vec![PathBuf::from(r"C:\My Files"), PathBuf::from(r"D:\Work Docs")]
        );
        assert_eq!(cfg.dest_dir, PathBuf::from(r"E:\My Backups"));
        assert_eq!(cfg.recurse, RecurseMode::Recursive);
        assert_eq!(cfg.vss, VssMode::Enabled);
        assert_eq!(cfg.scope, CopyScope::CopyAll);
        assert_eq!(cfg.verbosity, Verbosity::Verbose);
        assert_eq!(cfg.run_mode, RunMode::DryRun);
        assert!(cfg.tee_console);
        assert!(cfg.pause_at_end);
        assert_eq!(cfg.include_patterns, vec!["*.rs", "*.txt"]);
        assert_eq!(cfg.exclude_patterns, vec!["*.bak", "*.log"]);
        assert_eq!(cfg.exclude_dirs, vec!["node_modules", r"C:\My Files\Skip Me"]);
        assert_eq!(cfg.log_file, Some(PathBuf::from(r"C:\Logs\yahb.log")));
        assert_eq!(cfg.log_mode, LogMode::Append);
    }

    #[test]
    fn handles_individually_quoted_src_entries() {
        let res = parse_args([
            r#"/src:"C:\Dir One";"D:\Dir Two""#,
            r"/dest:F:\",
        ]);
        let ParseResult::Run(cfg) = res else {
            panic!("expected Run");
        };
        assert_eq!(
            cfg.input_dirs,
            vec![PathBuf::from(r"C:\Dir One"), PathBuf::from(r"D:\Dir Two")]
        );
    }

    #[test]
    fn help_short_circuits_immediately() {
        assert!(matches!(parse_args(["/src:C:\\a", "/?"]), ParseResult::ShowHelp));
        assert!(matches!(parse_args(["/HELP"]), ParseResult::ShowHelp));
    }

    #[test]
    fn rejects_unknown_and_removed_switches() {
        assert!(matches!(parse_args([r"/id:C:\dirs.txt"]), ParseResult::Error(_)));
        assert!(matches!(parse_args(["/unknown"]), ParseResult::Error(_)));
        assert!(matches!(parse_args(["/r:extra"]), ParseResult::Error(_)));
        assert!(matches!(parse_args(["/dest:"]), ParseResult::Error(_)));
        assert!(matches!(parse_args(["bare_arg"]), ParseResult::Error(_)));
    }
}
