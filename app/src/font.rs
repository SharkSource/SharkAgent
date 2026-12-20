//! Letra de todo o aplicativo. O windows-reactor só a muda em textos soltos; controles e
//! textos formatados seguem os recursos do WinUI, trocados aqui por um trecho de XAML.

use std::ffi::c_void;
use std::ptr::null_mut;

type Object = *mut c_void;
type Get = unsafe extern "system" fn(Object, *mut Object) -> i32;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

impl Guid {
    const fn new(id: u128) -> Self {
        Self(
            (id >> 96) as u32,
            (id >> 80) as u16,
            (id >> 64) as u16,
            (id as u64).to_be_bytes(),
        )
    }
}

const APPLICATION_STATICS: Guid = Guid::new(0x4e0d09f5_4358_512c_a987_503b52848e95);
const APPLICATION: Guid = Guid::new(0x06a8f4e7_1146_55af_820d_ebd55643b021);
const XAML_READER: Guid = Guid::new(0x82a4cd9e_435e_5aeb_8c4f_300cece45cae);
const DICTIONARY: Guid = Guid::new(0x1b690975_a710_5783_a6e1_15836f6186c2);

/// Posições dos métodos em cada interface; as seis primeiras são comuns a todas.
const QUERY: usize = 0;
const RELEASE: usize = 2;
const CURRENT: usize = 6;
const RESOURCES: usize = 6;
const LOAD: usize = 6;
const MERGED: usize = 8;
const APPEND: usize = 13;
const REMOVE_LAST: usize = 14;

#[link(name = "combase", kind = "raw-dylib")]
unsafe extern "system" {
    fn RoGetActivationFactory(class: Object, id: *const Guid, factory: *mut Object) -> i32;
    fn WindowsCreateString(text: *const u16, length: u32, string: *mut Object) -> i32;
    fn WindowsDeleteString(string: Object) -> i32;
}

/// Um objeto do Windows, liberado ao sair de uso.
struct Com(Object);

impl Com {
    /// # Safety
    /// `slot` precisa ser um método com a assinatura `T` na interface deste objeto.
    unsafe fn method<T>(&self, slot: usize) -> T {
        // SAFETY: todo objeto COM começa com o endereço da sua tabela de métodos.
        unsafe { std::mem::transmute_copy(&*(*self.0.cast::<*const Object>()).add(slot)) }
    }

    fn query(&self, id: &Guid) -> Result<Self, i32> {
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

struct Text(Object);

impl Text {
    fn new(text: &str) -> Result<Self, i32> {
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

fn created(create: impl FnOnce(*mut Object) -> i32) -> Result<Com, i32> {
    let mut object = null_mut();
    match create(&mut object) {
        error if error < 0 => Err(error),
        _ if object.is_null() => Err(0),
        _ => Ok(Com(object)),
    }
}

fn factory(class: &str, id: &Guid) -> Result<Com, i32> {
    let class = Text::new(class)?;
    // SAFETY: os três endereços valem durante a chamada.
    created(|out| unsafe { RoGetActivationFactory(class.0, id, out) })
}

/// Além da letra, tira a borda de cima e o canto redondo da página, que cortariam a aba aberta.
fn xaml(family: &str, size: f64) -> String {
    format!(
        r#"<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
    xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
    <FontFamily x:Key="ContentControlThemeFontFamily">{family}</FontFamily>
    <x:Double x:Key="ControlContentThemeFontSize">{size}</x:Double>
    <Thickness x:Key="NavigationViewContentGridBorderThickness">1,0,0,0</Thickness>
    <CornerRadius x:Key="NavigationViewContentGridCornerRadius">0</CornerRadius>
    <Style TargetType="RichTextBlock"><Setter Property="FontFamily" Value="{family}" /></Style>
</ResourceDictionary>"#
    )
}

/// Troca a letra e o tamanho do que for criado a partir de agora. `again` diz que já
/// houve uma troca, que sai para dar lugar a esta. Precisa rodar na thread da janela.
/// O erro é o código do Windows.
pub fn set(family: &str, size: f64, again: bool) -> Result<(), i32> {
    // SAFETY: cada chamada usa a posição e a assinatura da interface que `factory` ou
    // `query` acabou de confirmar, com endereços válidos durante ela. `MERGED` devolve
    // um `IVector`, e a lista recebe a interface principal do dicionário, como pede.
    unsafe {
        let reader = factory("Microsoft.UI.Xaml.Markup.XamlReader", &XAML_READER)?;
        let text = Text::new(&xaml(family, size))?;
        let fonts = created(|out| {
            reader.method::<unsafe extern "system" fn(Object, Object, *mut Object) -> i32>(LOAD)(
                reader.0, text.0, out,
            )
        })?;
        let fonts = fonts.query(&DICTIONARY)?;

        let statics = factory("Microsoft.UI.Xaml.Application", &APPLICATION_STATICS)?;
        let application = created(|out| statics.method::<Get>(CURRENT)(statics.0, out))?;
        let application = application.query(&APPLICATION)?;
        let resources = created(|out| application.method::<Get>(RESOURCES)(application.0, out))?;
        let resources = resources.query(&DICTIONARY)?;
        let merged = created(|out| resources.method::<Get>(MERGED)(resources.0, out))?;
        if again {
            merged.method::<unsafe extern "system" fn(Object) -> i32>(REMOVE_LAST)(merged.0);
        }
        let result =
            merged.method::<unsafe extern "system" fn(Object, Object) -> i32>(APPEND)(merged.0, fonts.0);
        if result < 0 { Err(result) } else { Ok(()) }
    }
}
