//! O mínimo para falar com o WinUI sem passar pelo windows-reactor, que não expõe os
//! objetos nativos.

use std::ffi::c_void;
use std::ptr::null_mut;

pub type Object = *mut c_void;
/// Lê uma propriedade que é um objeto.
pub type Get = unsafe extern "system" fn(Object, *mut Object) -> i32;

#[derive(Clone, Copy, PartialEq)]
#[repr(C)]
pub struct Guid(u32, u16, u16, [u8; 8]);

impl Guid {
    pub const fn new(id: u128) -> Self {
        Self(
            (id >> 96) as u32,
            (id >> 80) as u16,
            (id >> 64) as u16,
            (id as u64).to_be_bytes(),
        )
    }
}

pub const UNKNOWN: Guid = Guid::new(0x00000000_0000_0000_c000_000000000046);
pub const AGILE: Guid = Guid::new(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
pub const NO_INTERFACE: i32 = 0x8000_4002_u32 as i32;

/// Posições comuns a todas as interfaces, que ocupam as seis primeiras.
const QUERY: usize = 0;
const RELEASE: usize = 2;

#[link(name = "combase", kind = "raw-dylib")]
unsafe extern "system" {
    fn RoGetActivationFactory(class: Object, id: *const Guid, factory: *mut Object) -> i32;
    fn WindowsCreateString(text: *const u16, length: u32, string: *mut Object) -> i32;
    fn WindowsDeleteString(string: Object) -> i32;
    fn WindowsGetStringRawBuffer(string: Object, length: *mut u32) -> *const u16;
}

type Tick = unsafe extern "system" fn(Object, u32, usize, u32);

#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "system" {
    fn SetTimer(window: Object, id: usize, time: u32, tick: Tick) -> usize;
    fn KillTimer(window: Object, id: usize) -> i32;
}

/// Chama `tick` nesta mesma thread, pela fila de mensagens da janela, a cada `time` milésimos, até
/// `cancel`. Devolve o número do relógio.
pub fn repeat(time: u32, tick: Tick) -> usize {
    // SAFETY: sem uma janela, o relógio é só desta thread, e `tick` nunca some.
    unsafe { SetTimer(null_mut(), 0, time, tick) }
}

pub fn cancel(timer: usize) {
    // SAFETY: um número que não existe mais é ignorado.
    unsafe { KillTimer(null_mut(), timer) };
}

/// Um objeto do Windows, liberado ao sair de uso.
pub struct Com(pub Object);

impl Com {
    /// # Safety
    /// `slot` precisa ser um método com a assinatura `T` na interface deste objeto.
    pub unsafe fn method<T>(&self, slot: usize) -> T {
        // SAFETY: todo objeto COM começa com o endereço da sua tabela de métodos.
        unsafe { std::mem::transmute_copy(&*(*self.0.cast::<*const Object>()).add(slot)) }
    }

    pub fn query(&self, id: &Guid) -> Result<Self, i32> {
        created(|out| {
            // SAFETY: QueryInterface é o primeiro método de qualquer objeto COM.
            unsafe {
                self.method::<unsafe extern "system" fn(Object, *const Guid, *mut Object) -> i32>(QUERY)(
                    self.0, id, out,
                )
            }
        })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: Release é comum a todos, e cada `Com` guarda uma referência só sua.
        unsafe { self.method::<unsafe extern "system" fn(Object) -> u32>(RELEASE)(self.0) };
    }
}

pub struct Text(pub Object);

impl Text {
    pub fn new(text: &str) -> Result<Self, i32> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut string = null_mut();
        // SAFETY: o tamanho informado é o do texto, que o Windows copia.
        let result = unsafe { WindowsCreateString(wide.as_ptr(), wide.len() as u32, &mut string) };
        if result < 0 { Err(result) } else { Ok(Self(string)) }
    }

    pub fn read(&self) -> String {
        let mut length = 0;
        // SAFETY: o texto vale enquanto `self` existir; um vazio é nulo e tem tamanho zero.
        unsafe {
            let start = WindowsGetStringRawBuffer(self.0, &mut length);
            if length == 0 {
                return String::new();
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(start, length as usize))
        }
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        // SAFETY: criado por WindowsCreateString e apagado uma vez só.
        unsafe { WindowsDeleteString(self.0) };
    }
}

/// O objeto que `create` deixa no endereço recebido.
pub fn created(create: impl FnOnce(*mut Object) -> i32) -> Result<Com, i32> {
    let mut object = null_mut();
    match create(&mut object) {
        error if error < 0 => Err(error),
        _ if object.is_null() => Err(0),
        _ => Ok(Com(object)),
    }
}

pub fn factory(class: &str, id: &Guid) -> Result<Com, i32> {
    let class = Text::new(class)?;
    // SAFETY: os três endereços valem durante a chamada.
    created(|out| unsafe { RoGetActivationFactory(class.0, id, out) })
}

pub fn check(result: i32) -> Result<(), i32> {
    if result < 0 { Err(result) } else { Ok(()) }
}

type GetNumber = unsafe extern "system" fn(Object, *mut u32) -> i32;
type GetAt = unsafe extern "system" fn(Object, u32, *mut Object) -> i32;

/// Posições de qualquer `IVector`.
const GET_AT: usize = 6;
const SIZE: usize = 7;

/// Os objetos de um `IVector`.
pub fn items(list: &Com) -> Vec<Com> {
    let mut size = 0;
    // SAFETY: as posições são as de qualquer IVector de objetos.
    unsafe {
        list.method::<GetNumber>(SIZE)(list.0, &mut size);
        (0..size)
            .filter_map(|index| created(|out| list.method::<GetAt>(GET_AT)(list.0, index, out)).ok())
            .collect()
    }
}

pub fn get(object: &Com, slot: usize) -> Result<Com, i32> {
    // SAFETY: quem chama passa a posição de uma propriedade da interface do objeto.
    created(|out| unsafe { object.method::<Get>(slot)(object.0, out) })
}

pub fn text(object: &Com, slot: usize) -> Result<String, i32> {
    let mut text = null_mut();
    // SAFETY: como em `get`, para uma propriedade de texto, que passa a ser nossa.
    let result = unsafe { object.method::<Get>(slot)(object.0, &mut text) };
    let text = Text(text);
    if result < 0 { Err(result) } else { Ok(text.read()) }
}

type Invoke = unsafe extern "system" fn(Object, Object, Object) -> i32;

#[repr(C)]
pub struct Table {
    query: unsafe extern "system" fn(Object, *const Guid, *mut Object) -> i32,
    add: unsafe extern "system" fn(Object) -> u32,
    release: unsafe extern "system" fn(Object) -> u32,
    invoke: Invoke,
}

impl Table {
    pub const fn new(invoke: Invoke) -> Self {
        Self {
            query,
            add: count,
            release: count,
            invoke,
        }
    }
}

/// Quem recebe um aviso do WinUI. Só para os que são fixos: não conta referências.
#[repr(C)]
pub struct Handler {
    table: &'static Table,
    id: Guid,
}

impl Handler {
    pub const fn new(id: Guid, table: &'static Table) -> Self {
        Self { table, id }
    }

    pub fn object(&'static self) -> Object {
        std::ptr::from_ref(self).cast_mut().cast()
    }
}

/// # Safety
/// Só para o WinUI, que entrega um `Handler` e endereços válidos.
unsafe extern "system" fn query(this: Object, id: *const Guid, out: *mut Object) -> i32 {
    // SAFETY: garantido por quem chama.
    unsafe {
        let known = [UNKNOWN, AGILE, (*this.cast::<Handler>()).id].contains(&*id);
        *out = if known { this } else { null_mut() };
        if known { 0 } else { NO_INTERFACE }
    }
}

/// # Safety
/// Não usa o endereço.
unsafe extern "system" fn count(_: Object) -> u32 {
    1
}
