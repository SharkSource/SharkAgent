//! Letra de todo o aplicativo. O windows-reactor só a muda em textos soltos; controles e
//! textos formatados seguem os recursos do WinUI, trocados aqui por um trecho de XAML.

use crate::winrt::{Get, Guid, Object, Text, created, factory};

const APPLICATION_STATICS: Guid = Guid::new(0x4e0d09f5_4358_512c_a987_503b52848e95);
const APPLICATION: Guid = Guid::new(0x06a8f4e7_1146_55af_820d_ebd55643b021);
const XAML_READER: Guid = Guid::new(0x82a4cd9e_435e_5aeb_8c4f_300cece45cae);
const DICTIONARY: Guid = Guid::new(0x1b690975_a710_5783_a6e1_15836f6186c2);

/// Posições dos métodos em cada interface.
const CURRENT: usize = 6;
const RESOURCES: usize = 6;
const LOAD: usize = 6;
const MERGED: usize = 8;
const APPEND: usize = 13;
const REMOVE_LAST: usize = 14;

/// Além da letra, tira a borda e o canto redondo da página, que não se emendariam com a aba aberta.
fn xaml(family: &str, size: f64) -> String {
    format!(
        r#"<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
    xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
    <FontFamily x:Key="ContentControlThemeFontFamily">{family}</FontFamily>
    <x:Double x:Key="ControlContentThemeFontSize">{size}</x:Double>
    <Thickness x:Key="NavigationViewContentGridBorderThickness">0</Thickness>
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
