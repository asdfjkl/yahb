//! Win32 control IDs, custom `WM_APP` messages, and resource constants.

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const IDI_APP_ICON: u16 = 1;
pub const BASE_DPI: u32 = 96;

// Custom worker -> UI thread messages posted via `PostMessageW`.
pub const WM_APP_LOG: u32 = WM_APP + 1;
pub const WM_APP_PHASE: u32 = WM_APP + 2;
pub const WM_APP_PROGRESS: u32 = WM_APP + 3;
pub const WM_APP_DONE: u32 = WM_APP + 4;

// Sentinel passed in `WM_APP_PROGRESS` lParam when no ETR is available.
pub const ETR_NONE: isize = -1;

// Main window control IDs.
pub const ID_GRP_SETTINGS: i32 = 100;
pub const ID_BTN_LOAD: i32 = 101;
pub const ID_BTN_SAVE: i32 = 102;
pub const ID_BTN_ABOUT: i32 = 103;

pub const ID_GRP_FOLDERS: i32 = 110;
pub const ID_LB_FOLDERS: i32 = 111;
pub const ID_BTN_ADD_FOLDER: i32 = 112;
pub const ID_BTN_REM_FOLDER: i32 = 113;
pub const ID_BTN_CLR_FOLDER: i32 = 114;

pub const ID_GRP_TARGET: i32 = 120;
pub const ID_EDIT_TARGET: i32 = 121;
pub const ID_BTN_SEL_TARGET: i32 = 122;

pub const ID_CHK_VSS: i32 = 130;
pub const ID_BTN_OPTIONS: i32 = 131;

pub const ID_BTN_START: i32 = 140;
pub const ID_BTN_ABORT: i32 = 141;
pub const ID_PB_PROGRESS: i32 = 142;

pub const ID_GRP_LOG: i32 = 150;
pub const ID_EDIT_LOG: i32 = 151;
pub const ID_STATUS_BAR: i32 = 160;

// Options dialog control IDs.
pub const ID_OPT_GRP_MATCH: i32 = 200;
pub const ID_OPT_LB_MATCH: i32 = 201;
pub const ID_OPT_ADD_MATCH: i32 = 202;
pub const ID_OPT_REM_MATCH: i32 = 203;
pub const ID_OPT_CLR_MATCH: i32 = 204;

pub const ID_OPT_GRP_GEN: i32 = 210;
pub const ID_OPT_CHK_DRY: i32 = 211;
pub const ID_OPT_CHK_SUBDIRS: i32 = 212;
pub const ID_OPT_CHK_VERBOSE: i32 = 213;

pub const ID_OPT_GRP_EXF: i32 = 220;
pub const ID_OPT_LB_EXF: i32 = 221;
pub const ID_OPT_ADD_EXF: i32 = 222;
pub const ID_OPT_REM_EXF: i32 = 223;
pub const ID_OPT_CLR_EXF: i32 = 224;

pub const ID_OPT_GRP_EXD: i32 = 230;
pub const ID_OPT_LB_EXD: i32 = 231;
pub const ID_OPT_ADD_EXD: i32 = 232;
pub const ID_OPT_REM_EXD: i32 = 233;
pub const ID_OPT_CLR_EXD: i32 = 234;

pub const ID_OPT_BTN_DEFAULT: i32 = 240;
pub const ID_OPT_BTN_CANCEL: i32 = 241;
pub const ID_OPT_BTN_OK: i32 = 242;

// Add File Pattern dialog control IDs.
pub const ID_PAT_LBL_1: i32 = 300;
pub const ID_PAT_LBL_2: i32 = 301;
pub const ID_PAT_LBL_3: i32 = 302;
pub const ID_PAT_LBL_4: i32 = 303;
pub const ID_PAT_EDIT: i32 = 304;
pub const ID_PAT_LBL_ERR: i32 = 305;
pub const ID_PAT_BTN_OK: i32 = 306;
pub const ID_PAT_BTN_CANCEL: i32 = 307;
