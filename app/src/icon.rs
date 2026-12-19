//! Ícone da janela, o mesmo que o `build.rs` embute no executável.

use std::ffi::c_void;

type Handle = *mut c_void;

/// O mesmo número usado no `build.rs`.
const ICON_ID: usize = 1;
const IMAGE_ICON: u32 = 1;
const WM_SETICON: u32 = 0x80;
/// Tipo do ícone para `WM_SETICON` e as medidas de sistema (largura e altura) dele.
const SMALL: (usize, i32, i32) = (0, 49, 50);
const BIG: (usize, i32, i32) = (1, 11, 12);

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDpiForWindow(window: Handle) -> u32;
    fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
    fn LoadImageW(module: Handle, name: *const u16, kind: u32, width: i32, height: i32, flags: u32)
    -> Handle;
    fn SendMessageW(window: Handle, message: u32, kind: usize, value: isize) -> isize;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
}

/// Precisa rodar na thread da janela.
pub fn set(window: Handle) {
    // SAFETY: o número do recurso no lugar do nome é previsto por LoadImageW. Os
    // ícones duram tanto quanto a janela, que é a única do programa.
    unsafe {
        let dpi = GetDpiForWindow(window);
        for (kind, width, height) in [SMALL, BIG] {
            let icon = LoadImageW(
                GetModuleHandleW(std::ptr::null()),
                std::ptr::without_provenance(ICON_ID),
                IMAGE_ICON,
                GetSystemMetricsForDpi(width, dpi),
                GetSystemMetricsForDpi(height, dpi),
                0,
            );
            if !icon.is_null() {
                SendMessageW(window, WM_SETICON, kind, icon as isize);
            }
        }
    }
}
