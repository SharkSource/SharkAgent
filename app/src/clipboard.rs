//! Copia texto para a área de transferência do Windows.

use std::ffi::c_void;

type Handle = *mut c_void;

const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 2;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetActiveWindow() -> Handle;
    fn OpenClipboard(window: Handle) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, memory: Handle) -> Handle;
    fn CloseClipboard() -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> Handle;
    fn GlobalLock(memory: Handle) -> Handle;
    fn GlobalUnlock(memory: Handle) -> i32;
    fn GlobalFree(memory: Handle) -> Handle;
}

/// O texto pode já vir de um arquivo do Windows.
fn with_windows_breaks(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Precisa rodar na thread da janela. Retorna `false` se outro programa estiver
/// usando a área de transferência; nesse caso ela fica como estava.
pub fn copy(text: &str) -> bool {
    let text = with_windows_breaks(text);
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: `memory` tem exatamente o tamanho de `text` e fica travada durante
    // a cópia. Se SetClipboardData der certo, a memória passa a ser do Windows;
    // se não, ela é liberada aqui.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, size_of_val(text.as_slice()));
        if memory.is_null() {
            return false;
        }
        let target = GlobalLock(memory).cast::<u16>();
        if !target.is_null() {
            target.copy_from_nonoverlapping(text.as_ptr(), text.len());
            GlobalUnlock(memory);
            if OpenClipboard(GetActiveWindow()) != 0 {
                let copied = EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT, memory).is_null();
                CloseClipboard();
                if copied {
                    return true;
                }
            }
        }
        GlobalFree(memory);
        false
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn line_breaks_are_not_doubled() {
        assert_eq!(super::with_windows_breaks("a\r\nb\nc"), "a\r\nb\r\nc");
    }
}
