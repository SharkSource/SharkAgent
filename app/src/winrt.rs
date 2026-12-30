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

/// Posições comuns a todas as interfaces, que ocupam as seis primeiras.
const QUERY: usize = 0;
const RELEASE: usize = 2;

#[link(name = "combase", kind = "raw-dylib")]
unsafe extern "system" {
    fn RoGetActivationFactory(class: Object, id: *const Guid, factory: *mut Object) -> i32;
    fn WindowsCreateString(text: *const u16, length: u32, string: *mut Object) -> i32;
    fn WindowsDeleteString(string: Object) -> i32;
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
