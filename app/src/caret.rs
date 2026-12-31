//! Cursor e seleção do campo de texto com foco. O windows-reactor o mantém onde estava quando o
//! app troca o texto, o que serve para correções, mas não para completar uma palavra.

use std::ffi::c_void;

type Handle = *mut c_void;
/// O código da tecla e o que vai com ela ao descer e ao subir.
type Key = (usize, isize, isize);
type Visit = unsafe extern "system" fn(Handle, isize) -> i32;

const WM_KEYDOWN: u32 = 0x100;
const WM_KEYUP: u32 = 0x101;
const VK_CONTROL: usize = 0x11;
const VK_END: usize = 0x23;
/// Repetição 1, código da tecla End e o bit de tecla estendida.
const END_DOWN: isize = 0x014F_0001;
const END_UP: isize = 0xC14F_0001;
const VK_A: usize = 0x41;
const A_DOWN: isize = 0x001E_0001;
const A_UP: isize = 0xC01E_0001;
const PRESSED: u8 = 0x80;

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumChildWindows(window: Handle, visit: Visit, data: isize) -> i32;
    fn GetClassNameW(window: Handle, name: *mut u16, length: i32) -> i32;
    fn GetKeyboardState(state: *mut u8) -> i32;
    fn SetKeyboardState(state: *const u8) -> i32;
    fn SendMessageW(window: Handle, message: u32, key: usize, data: isize) -> isize;
}

/// Leva o cursor ao fim do texto, como Ctrl+End. A tecla vai só para a janela
/// informada, então nunca chega a outro programa. Precisa rodar na thread da janela.
pub fn to_end(window: Handle) {
    press_with_control(window, (VK_END, END_DOWN, END_UP));
}

/// Seleciona o texto todo, como Ctrl+A.
pub fn select_all(window: Handle) {
    press_with_control(window, (VK_A, A_DOWN, A_UP));
}

fn press_with_control(window: Handle, key: Key) {
    // SAFETY: os buffers têm os tamanhos que as funções pedem, e `press` segue a
    // assinatura de EnumChildWindows.
    unsafe {
        let mut before = [0; 256];
        if GetKeyboardState(before.as_mut_ptr()) == 0 {
            return;
        }
        let mut control = before;
        control[VK_CONTROL] = PRESSED;
        SetKeyboardState(control.as_ptr());
        EnumChildWindows(window, press, (&raw const key) as isize);
        SetKeyboardState(before.as_ptr());
    }
}

/// # Safety
/// Só para EnumChildWindows, que garante a janela, com o endereço de uma `Key` em `key`.
unsafe extern "system" fn press(window: Handle, key: isize) -> i32 {
    let mut name = [0; 128];
    // SAFETY: o tamanho informado é o do buffer.
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    // A janela filha em que o WinUI recebe o teclado.
    if String::from_utf16_lossy(&name[..length.max(0) as usize]).contains("InputSite") {
        // SAFETY: `press_with_control` mantém a tecla viva; as mensagens não levam ponteiros.
        unsafe {
            let (key, down, up) = *(key as *const Key);
            SendMessageW(window, WM_KEYDOWN, key, down);
            SendMessageW(window, WM_KEYUP, key, up);
        }
    }
    1
}
