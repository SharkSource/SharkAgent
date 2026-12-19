//! Seletor de pastas e de arquivos do Windows (`IFileOpenDialog`).

use std::ffi::c_void;
use std::path::Path;

type Object = *mut c_void;
type Status = i32;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const FILE_OPEN_DIALOG: Guid = Guid(
    0xDC1C_5A9C,
    0xE88A,
    0x4DDE,
    [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
);
const IFILE_OPEN_DIALOG: Guid = Guid(
    0xD57C_7288,
    0xD4AD,
    0x4768,
    [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60],
);
const ISHELL_ITEM: Guid = Guid(
    0x4382_6D1E,
    0xE718,
    0x42EE,
    [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE],
);

// Posições nas tabelas de métodos, fixas por contrato do COM.
const RELEASE: usize = 2;
const DIALOG_SHOW: usize = 3;
const DIALOG_SET_OPTIONS: usize = 9;
const DIALOG_SET_FOLDER: usize = 12;
const DIALOG_SET_TITLE: usize = 17;
const DIALOG_GET_RESULTS: usize = 27;
const ARRAY_GET_COUNT: usize = 7;
const ARRAY_GET_ITEM: usize = 8;
const ITEM_GET_DISPLAY_NAME: usize = 5;

const APARTMENT_THREADED: u32 = 2;
const IN_PROCESS: u32 = 1;
const PICK_FOLDERS: u32 = 0x20;
const FORCE_FILE_SYSTEM: u32 = 0x40;
const ALLOW_MULTIPLE: u32 = 0x200;
const FILE_MUST_EXIST: u32 = 0x1000;
const FILE_SYSTEM_PATH: u32 = 0x8005_8000;

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: Object, model: u32) -> Status;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: Object,
        context: u32,
        interface: *const Guid,
        object: *mut Object,
    ) -> Status;
    fn CoTaskMemFree(memory: Object);
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHCreateItemFromParsingName(
        path: *const u16,
        context: Object,
        interface: *const Guid,
        item: *mut Object,
    ) -> Status;
}

/// Objeto COM, liberado ao sair de escopo.
struct Com(Object);

impl Com {
    /// # Safety
    /// `F` tem de ser a assinatura do método que ocupa a posição `index`.
    unsafe fn method<F: Copy>(&self, index: usize) -> F {
        const { assert!(size_of::<F>() == size_of::<Object>()) }
        // SAFETY: todo objeto COM começa com um ponteiro para a tabela de métodos.
        unsafe {
            let table = *self.0.cast::<*const Object>();
            std::mem::transmute_copy(&*table.add(index))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: `Release` está na posição 2 de todo objeto COM.
        unsafe { self.method::<unsafe extern "system" fn(Object) -> u32>(RELEASE)(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Pasta escolhida; `None` se o usuário cancelar. `owner` é a janela que fica bloqueada.
pub fn folder(owner: isize, start: &str) -> Option<String> {
    pick(owner, start, "Escolher pasta do projeto", PICK_FOLDERS).pop()
}

/// Arquivos escolhidos; nenhum se o usuário cancelar.
pub fn files(owner: isize, start: &str) -> Vec<String> {
    pick(
        owner,
        start,
        "Adicionar arquivos",
        ALLOW_MULTIPLE | FILE_MUST_EXIST,
    )
}

/// Mostra o seletor e espera a escolha. Roda em uma thread própria porque ele exige um
/// apartamento COM que a thread de quem chama pode não ter.
fn pick(owner: isize, start: &str, title: &'static str, options: u32) -> Vec<String> {
    let start = start.to_owned();
    let picker = std::thread::spawn(move || {
        // SAFETY: as chamadas seguem as assinaturas documentadas, e `show` libera
        // todos os objetos antes de `CoUninitialize`.
        unsafe {
            if CoInitializeEx(std::ptr::null_mut(), APARTMENT_THREADED) < 0 {
                return Vec::new();
            }
            let picked = show(owner as Object, &start, title, options);
            CoUninitialize();
            picked
        }
    });
    picker.join().unwrap_or_default()
}

/// # Safety
/// Exige o COM iniciado na thread atual.
unsafe fn show(owner: Object, start: &str, title: &str, options: u32) -> Vec<String> {
    type SetObject = unsafe extern "system" fn(Object, Object) -> Status;
    type SetOptions = unsafe extern "system" fn(Object, u32) -> Status;
    type SetText = unsafe extern "system" fn(Object, *const u16) -> Status;
    type GetObject = unsafe extern "system" fn(Object, *mut Object) -> Status;
    type GetCount = unsafe extern "system" fn(Object, *mut u32) -> Status;
    type GetItem = unsafe extern "system" fn(Object, u32, *mut Object) -> Status;
    type GetName = unsafe extern "system" fn(Object, u32, *mut *mut u16) -> Status;

    // SAFETY: cada posição usada corresponde ao tipo declarado acima, e os textos
    // terminam em zero e vivem até o fim da chamada.
    unsafe {
        let mut object = std::ptr::null_mut();
        let created = CoCreateInstance(
            &FILE_OPEN_DIALOG,
            std::ptr::null_mut(),
            IN_PROCESS,
            &IFILE_OPEN_DIALOG,
            &mut object,
        );
        if created < 0 {
            return Vec::new();
        }
        let dialog = Com(object);
        dialog.method::<SetOptions>(DIALOG_SET_OPTIONS)(dialog.0, options | FORCE_FILE_SYSTEM);
        let title = wide(title);
        dialog.method::<SetText>(DIALOG_SET_TITLE)(dialog.0, title.as_ptr());
        if Path::new(start).is_dir() {
            let path = wide(start);
            let mut folder = std::ptr::null_mut();
            if SHCreateItemFromParsingName(path.as_ptr(), std::ptr::null_mut(), &ISHELL_ITEM, &mut folder)
                >= 0
            {
                let folder = Com(folder);
                dialog.method::<SetObject>(DIALOG_SET_FOLDER)(dialog.0, folder.0);
            }
        }
        // Cancelar também é um status de erro.
        if dialog.method::<SetObject>(DIALOG_SHOW)(dialog.0, owner) < 0 {
            return Vec::new();
        }
        let mut items = std::ptr::null_mut();
        if dialog.method::<GetObject>(DIALOG_GET_RESULTS)(dialog.0, &mut items) < 0 {
            return Vec::new();
        }
        let items = Com(items);
        let mut count = 0;
        items.method::<GetCount>(ARRAY_GET_COUNT)(items.0, &mut count);
        let path = |index| {
            let mut item = std::ptr::null_mut();
            if items.method::<GetItem>(ARRAY_GET_ITEM)(items.0, index, &mut item) < 0 {
                return None;
            }
            let item = Com(item);
            let mut name = std::ptr::null_mut();
            if item.method::<GetName>(ITEM_GET_DISPLAY_NAME)(item.0, FILE_SYSTEM_PATH, &mut name) < 0 {
                return None;
            }
            let length = (0..).take_while(|index| *name.add(*index) != 0).count();
            let path = String::from_utf16_lossy(std::slice::from_raw_parts(name, length));
            CoTaskMemFree(name.cast());
            Some(path)
        };
        (0..count).filter_map(path).collect()
    }
}
