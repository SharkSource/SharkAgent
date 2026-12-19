//! Console para o modo `--console` quando o executável é do subsistema "windows".

use std::ffi::c_void;

const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const FILE_TYPE_UNKNOWN: u32 = 0;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn AllocConsole() -> i32;
    fn GetStdHandle(id: u32) -> *mut c_void;
    fn GetFileType(handle: *mut c_void) -> u32;
}

/// Abre uma janela de console se o processo não tiver entrada utilizável
/// (terminal, arquivo ou pipe).
pub fn ensure_console() {
    // SAFETY: funções sem requisitos de memória; GetFileType aceita handles inválidos.
    unsafe {
        if GetFileType(GetStdHandle(STD_INPUT_HANDLE)) == FILE_TYPE_UNKNOWN {
            AllocConsole();
        }
    }
}
