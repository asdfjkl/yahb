# YAHB - Yet Another Hardlink-based Backup-tool

YAHB is a deduplicating file copy tool for Windows, intended for backup use. Deduplication works on the file level with NTFS [hardlinks](https://en.wikipedia.org/wiki/Hard_link).

This repository contains both tools sharing a single Rust core library:

* `yahb.exe` — command-line tool
* `yahbackup.exe` — native Win32 GUI (High-DPI aware)

![YAHBackup GUI screenshot](https://raw.githubusercontent.com/asdfjkl/yahb/master/screenshot.png)

## Download & Installation

The latest release is available [HERE](https://github.com/asdfjkl/yahb/releases).

YAHB is also available via [winget](https://en.wikipedia.org/wiki/Windows_Package_Manager). Simply open a command prompt and run

    winget install asdfjkl.YAHB

Or unzip to a folder and run `yahb.exe` (CLI) or `yahbackup.exe` (GUI). Both are standalone single-file executables with no external DLLs.

## Example

Consider the following scenario: you have a folder

    C:\MyFiles

for which you want to create backups. Assume for simplicity that the folder contains only two files:

    C:\MyFiles\movie.avi (huge 600 MB movie file)
    C:\MyFiles\todo.txt  (your todo-list, few kilobytes)

The large `movie.avi` doesn't change. Your `todo.txt` changes almost daily, but is only a few kilobytes. Assume it is March 1st, 2019 at 15:12, and you back up to `F:\Backup`. YAHB copies `C:\MyFiles` as follows:

    F:\Backup\201903011512\C__\MyFiles\movie.avi
    F:\Backup\201903011512\C__\MyFiles\todo.txt

The next day (March 2nd, same time), `todo.txt` has changed, while `movie.avi` has not. YAHB locates the previous backup folder, identifies unchanged files (by creation time, last-write time, and size), and creates NTFS hardlinks:

    F:\Backup\201903021512\C__\MyFiles\movie.avi -> hardlink to F:\Backup\201903011512\C__\MyFiles\movie.avi
    F:\Backup\201903021512\C__\MyFiles\todo.txt

The folder `F:\Backup\201903021512` now takes only a few kilobytes instead of 600 MB, since `movie.avi` is stored once on `F:` with two NTFS hardlinks pointing to it.

Moreover:

* Deleting `F:\Backup\201903011512` keeps `movie.avi` intact in `F:\Backup\201903021512` (and vice versa).
* Every backup folder is a plain 1:1 copy of your files — no proprietary archive format to extract in a disaster.
* Locked/in-use files (open Word/LibreOffice documents, Firefox/Thunderbird profiles, etc.) can still be copied using native [Windows Volume Shadow Copy Service](https://en.wikipedia.org/wiki/Shadow_Copy) (`VSS_BT_COPY`), with no third-party VSS wrapper required.

## Requirements

* 64-bit Windows 10 or Windows 11.
* **Locally attached drives** MUST be NTFS-formatted so hardlinks can be created.
* **Network shares** must expose hardlink creation to Windows APIs (e.g. Samba with [Unix Extensions](https://www.samba.org/samba/docs/current/man-html/smb.conf.5.html#UNIXEXTENSIONS), supported out-of-the-box by most Synology/QNAP NAS devices).
* **Administrator rights** are required only when using Volume Shadow Copy (`/vss` in CLI, or "Copy Currently Opened Files" in `yahbackup.exe`, which prompts via UAC to restart elevated).

## Long Paths

YAHB embeds a `longPathAware` application manifest and uses Win32 extended-length (`\\?\`) paths internally, so local backup paths exceeding 260 characters (`MAX_PATH`) work without modifying the Windows registry. Network share (SMB/Samba) long-path support still depends on the remote server.

## Donate

You can support the development of YAHB by donating via Paypal.

[![paypal](https://www.paypalobjects.com/en_US/DK/i/btn/btn_donateCC_LG.gif)](https://www.paypal.com/donate?hosted_button_id=9K2JDF5YBDZT6)

## Usage (CLI)

Switches are case-insensitive. To use `/vss`, run `yahb.exe` from an elevated command prompt (`Run as Administrator`).

```
YAHB (Yet Another Hardlink-based Backup-Tool)
Version 1.2.0
Copyright (c) 2019 - 2026 Dominik Klein

     Syntax:: yahb.exe /src:<source-dir> /dest:<target-dir> [<options>]

 source-dir:: source directory (i.e. C:\MyFiles)
 target-dir:: target directory (i.e. D:\Backups)

TYPICAL EXAMPLE:

 yahb /src:c:\MyFiles /dest:d:\Backup /r /xf:*.tmp

will copy all files and the directory structure from c:\MyFiles
to d:\Backup\YYYYMMDDHHMM, including all subdirectories. Yahb will
also look for previous backups of c:\MyFiles in d:\Backup, and if
a file has not changed, it will create a hardlink to that location.
Moreover, all files with ending .tmp will be skipped.

OPTIONS

  /src:DIR1;DIR2;...       :: copy source directories DIR1, DIR2, etc.
                              surround directories with spaces by " and separate
                              each directory by ;
  /dest:DIR                :: destination directory
  /copyall                 :: copy ALL files. Otherwise the following directory
                              patterns and file types are excluded:

                              DIRECTORIES:
                              - 'System Volume Information'
                              - 'AppData\Local\Temp'
                              - 'AppData\Local\Microsoft\Windows\INetCache'
                              - 'C:\Windows'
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

  /?                       :: display this help screen
```

## Scripting

Sample `backup.bat` that elevates itself so `/vss` can be used:

```bat
@echo off
REM Check if running as administrator
net session >nul 2>&1
if %errorlevel% neq 0 (
    echo Requesting administrator privileges...
    powershell Start-Process "%~f0" -Verb RunAs
    exit
)
echo Running as administrator!
"C:\Program Files\yahb\yahb.exe" /src:"C:\Myfiles;C:\SomeOtherFiles" /dest:F: /r /vss /pause
```

## Building from Source

Requires Rust (`x86_64-pc-windows-msvc`) and Visual Studio Build Tools ("Desktop development with C++" + Windows SDK).

Build both `yahb.exe` and `yahbackup.exe` in one sweep:

```powershell
cargo build --release --workspace
```

Compiled standalone executables are written to `target\release\yahb.exe` and `target\release\yahbackup.exe`.

To build the Windows setup installer (`target\inno\yahb_setup.exe`) with Inno Setup 6:

```powershell
iscc inno\inno_setup_file.iss
```

Run automated tests (unit + black-box CLI integration tests):

```powershell
cargo test --workspace
```

Run the live VSS locked-file test from an elevated Administrator prompt:

```powershell
cargo test -p yahb-core vss_copies_locked_file -- --ignored --nocapture
```

## License & Acknowledgements

Released under the **GNU General Public License v3** (see `LICENSE`).

GUI application icon (`AppIcon.ico`) from [KDE Oxygen Icons](https://develop.kde.org/frameworks/oxygen-icons), copyright KDE, licensed under GNU LGPL version 3 or later.
