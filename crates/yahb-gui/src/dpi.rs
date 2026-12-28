//! High-DPI scaling helpers and native DPI-aware Segoe UI font management.

use std::mem::size_of;

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, GetStockObject, DEFAULT_GUI_FONT, HFONT, HGDIOBJ,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, SendMessageW, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, WM_SETFONT,
};

use crate::ids::BASE_DPI;

/// Converts 96-DPI logical units (`dip`) to physical pixels at `dpi`.
pub fn scale(dip: i32, dpi: u32) -> i32 {
    let scaled = (dip as i64 * dpi as i64) + (BASE_DPI as i64 / 2);
    (scaled / BASE_DPI as i64) as i32
}

/// Returns the active DPI for `hwnd`, falling back to 96 DPI.
pub fn window_dpi(hwnd: HWND) -> u32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        BASE_DPI
    } else {
        dpi
    }
}

/// RAII wrapper owning a DPI-scaled GDI `HFONT`.
pub struct UiFont {
    handle: HFONT,
    owned: bool,
}

impl UiFont {
    /// Creates the system message font (Segoe UI) natively scaled for `dpi`.
    pub fn for_dpi(dpi: u32) -> Self {
        let mut ncm = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };

        let ok = unsafe {
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                ncm.cbSize,
                Some((&mut ncm as *mut NONCLIENTMETRICSW).cast()),
                0,
                dpi,
            )
        };

        if ok.is_ok() {
            let font = unsafe { CreateFontIndirectW(&ncm.lfMessageFont) };
            if !font.is_invalid() {
                return Self {
                    handle: font,
                    owned: true,
                };
            }
        }

        let fallback = HFONT(unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0);
        Self {
            handle: fallback,
            owned: false,
        }
    }

    pub fn handle(&self) -> HFONT {
        self.handle
    }
}

impl Drop for UiFont {
    fn drop(&mut self) {
        if self.owned && !self.handle.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.handle.0));
            }
        }
    }
}

/// Applies `font` to every direct and nested child control under `parent`.
pub fn apply_font_all(parent: HWND, font: HFONT) {
    unsafe {
        let _ = EnumChildWindows(Some(parent), Some(set_child_font), LPARAM(font.0 as isize));
    }
}

unsafe extern "system" fn set_child_font(child: HWND, lparam: LPARAM) -> BOOL {
    SendMessageW(child, WM_SETFONT, Some(WPARAM(lparam.0 as usize)), Some(LPARAM(1)));
    BOOL(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_matches_standard_windows_dpi_steps() {
        assert_eq!(scale(100, 96), 100);
        assert_eq!(scale(100, 120), 125);
        assert_eq!(scale(100, 144), 150);
        assert_eq!(scale(100, 192), 200);
    }
}
