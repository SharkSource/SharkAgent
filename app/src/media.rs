//! Vídeo e áudio dentro da conversa, com o tocador do WinUI, que o windows-reactor não expõe, e a
//! tela inteira. A tela deixa um texto escondido no lugar de cada um (`wanted`), e a passada de
//! `dress.rs` põe o tocador ao lado dele.

use crate::winrt::{Com, Get, Guid, Object, Text, cancel, check, created, factory, repeat};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

const READER_STATICS: Guid = Guid::new(0x82a4cd9e_435e_5aeb_8c4f_300cece45cae);
const PLAYER: Guid = Guid::new(0xc314a38c_780c_558a_98cd_0a8deb467fcf);
const MEDIA_PLAYER: Guid = Guid::new(0x381a83cb_6fff_499b_8d64_2885dfc1249e);
const PANEL: Guid = Guid::new(0x27a1b418_56f3_525e_b883_cefed905eed3);
const UI_ELEMENT: Guid = Guid::new(0xc3c01020_320c_5cf6_9d24_d396bbfa4d8b);
const DEPENDENCY_OBJECT: Guid = Guid::new(0xe7beaee7_160e_50f7_8789_d63463f979fa);
const APP_WINDOW_STATICS: Guid = Guid::new(0x3c315c24_d540_5d72_b518_b226b83627cb);
const APP_WINDOW: Guid = Guid::new(0xcfa788b3_643b_5c5e_ad4e_321d48a82acd);

/// Posições dos métodos em cada interface.
const LOAD: usize = 6;
const PARENT: usize = 12;
const CHILDREN: usize = 6;
const MEDIA: usize = 20;
/// Em um `IMediaPlayer`; uma propriedade é lida na posição informada e gravada na seguinte.
const POSITION: usize = 9;
const STATE: usize = 12;
const CAN_SEEK: usize = 13;
const MUTED: usize = 18;
const VOLUME: usize = 22;
const PLAY: usize = 45;
const PAUSE: usize = 46;
const FROM_ID: usize = 9;
const SET_PRESENTER: usize = 26;
/// Em um `IVector`.
const GET_AT: usize = 6;
const SIZE: usize = 7;
const APPEND: usize = 13;

/// Os estados de quem toca: carregando um trecho ou tocando mesmo.
const PLAYING: [u32; 2] = [2, 3];
/// De quanto em quanto tempo ver se o arquivo já abriu, e quantas vezes.
const PACE: u32 = 50;
const TRIES: u32 = 60;

const DEFAULT: i32 = 0;
const FULL_SCREEN: i32 = 2;

type Set = unsafe extern "system" fn(Object, Object) -> i32;
type SetNumber = unsafe extern "system" fn(Object, i32) -> i32;
type GetNumber = unsafe extern "system" fn(Object, *mut u32) -> i32;
type GetAt = unsafe extern "system" fn(Object, u32, *mut Object) -> i32;
type Act = unsafe extern "system" fn(Object) -> i32;
type Make = unsafe extern "system" fn(Object, Object, *mut Object) -> i32;
type FromId = unsafe extern "system" fn(Object, u64, *mut Object) -> i32;

/// Onde um tocador fica e o tamanho dele.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    Video,
    Audio,
    /// A tela inteira, que continua o que tocava na conversa.
    Screen,
}

/// O que vai da conversa para a tela inteira. Os dois abrem o arquivo, porque o WinUI não passa um
/// que está tocando de um tocador para outro; o que passa é o ponto, o volume e se está tocando.
struct Moved {
    small: Com,
    large: Com,
    now: Now,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Now {
    position: i64,
    playing: bool,
    muted: u8,
    volume: f64,
}

thread_local! {
    static WINDOW: Cell<u64> = const { Cell::new(0) };
    /// O que falta pôr na tela, pelo texto de `mark`.
    static WANTED: RefCell<HashMap<String, (String, Place)>> = RefCell::default();
    /// O tocador da conversa com o arquivo que vai para a tela inteira. A passada chega antes a ele.
    static SMALL: RefCell<Option<Com>> = RefCell::default();
    static MOVED: RefCell<Option<Moved>> = RefCell::default();
    /// O relógio que espera o arquivo abrir na tela inteira, e quantas vezes ele já tocou.
    static OPENING: Cell<Option<(usize, u32)>> = const { Cell::new(None) };
}

/// Guarda a janela do app, que vai para a tela inteira.
pub fn meet(window: Object) {
    WINDOW.set(window as u64);
}

fn mark(path: &str, place: Place) -> String {
    if place == Place::Screen {
        format!("{path}\u{1}")
    } else {
        path.to_owned()
    }
}

/// Pede um tocador, e devolve o texto que precisa estar sozinho em um painel no lugar dele.
pub fn wanted(path: &str, place: Place) -> String {
    let mark = mark(path, place);
    WANTED.with_borrow_mut(|wanted| wanted.insert(mark.clone(), (path.to_owned(), place)));
    crate::dress::links();
    mark
}

pub fn forget() {
    WANTED.take();
    SMALL.take();
}

/// Põe o tocador ao lado de `block`, se o texto dele for o de um lugar pedido.
pub fn place(tree: &Com, block: &Com, text: &str) -> Result<(), i32> {
    let wanted = WANTED.with_borrow(|wanted| wanted.get(text).cloned());
    let expanding = WANTED.with_borrow(|wanted| wanted.contains_key(&mark(text, Place::Screen)));
    if wanted.is_none() && !expanding {
        return Ok(());
    }
    let block = block.query(&DEPENDENCY_OBJECT)?;
    // SAFETY: cada posição é da interface que `factory` ou `query` confirmou, e as listas e os
    // tocadores guardam as suas próprias referências.
    unsafe {
        let parent = created(|out| tree.method::<Make>(PARENT)(tree.0, block.0, out))?;
        let children = children(&parent)?;
        let mut count = 0;
        check(children.method::<GetNumber>(SIZE)(children.0, &mut count))?;
        if count == 2 && expanding {
            let frame = created(|out| children.method::<GetAt>(GET_AT)(children.0, 1, out))?;
            SMALL.set(Some(player(&frame)?));
        }
        let Some((path, place)) = wanted.filter(|_| count == 1) else {
            return Ok(());
        };
        let small = SMALL.take().filter(|_| place == Place::Screen);
        let frame = frame(&path, place)?;
        let element = frame.query(&UI_ELEMENT)?;
        check(children.method::<Set>(APPEND)(children.0, element.0))?;
        if let Some(small) = small {
            let small = media(&small)?;
            let now = Now::read(&small)?;
            check(small.method::<Act>(PAUSE)(small.0))?;
            let large = media(&player(&frame)?)?;
            MOVED.set(Some(Moved { small, large, now }));
            OPENING.set(Some((repeat(PACE, opening), 0)));
        }
        Ok(())
    }
}

/// O que toca em um tocador.
fn media(player: &Com) -> Result<Com, i32> {
    // SAFETY: quem chama passa um IMediaPlayerElement.
    created(|out| unsafe { player.method::<Get>(MEDIA)(player.0, out) })?.query(&MEDIA_PLAYER)
}

fn read<T: Default>(media: &Com, slot: usize) -> Result<T, i32> {
    let mut value = T::default();
    // SAFETY: quem chama passa a posição de uma propriedade do tipo `T` de um IMediaPlayer.
    check(unsafe {
        media.method::<unsafe extern "system" fn(Object, *mut T) -> i32>(slot)(media.0, &mut value)
    })?;
    Ok(value)
}

impl Now {
    fn read(media: &Com) -> Result<Self, i32> {
        Ok(Self {
            position: read(media, POSITION)?,
            playing: PLAYING.contains(&read(media, STATE)?),
            muted: read(media, MUTED)?,
            volume: read(media, VOLUME)?,
        })
    }

    fn apply(self, media: &Com) -> Result<(), i32> {
        // SAFETY: as posições são de IMediaPlayer: um tempo e um volume de 64 bits, e um `bool` do
        // WinRT, que ocupa um byte.
        unsafe {
            check(media.method::<unsafe extern "system" fn(Object, i64) -> i32>(
                POSITION + 1,
            )(media.0, self.position))?;
            check(media
                .method::<unsafe extern "system" fn(Object, u8) -> i32>(MUTED + 1)(
                media.0, self.muted,
            ))?;
            check(media
                .method::<unsafe extern "system" fn(Object, f64) -> i32>(VOLUME + 1)(
                media.0,
                self.volume,
            ))?;
            let act = if self.playing { PLAY } else { PAUSE };
            check(media.method::<Act>(act)(media.0))
        }
    }
}

/// # Safety
/// Só para o Windows, na thread que marcou o relógio.
unsafe extern "system" fn opening(_: Object, _: u32, timer: usize, _: u32) {
    let tries = OPENING.get().filter(|(current, _)| *current == timer);
    let done = MOVED.with_borrow(|moved| {
        let Some(moved) = moved else { return true };
        let ready = read::<u8>(&moved.large, CAN_SEEK).is_ok_and(|can| can != 0);
        // Uma falha só o deixa no começo do arquivo.
        ready && moved.now.apply(&moved.large).is_ok()
    });
    match tries {
        Some((_, tries)) if !done && tries < TRIES => OPENING.set(Some((timer, tries + 1))),
        _ => {
            cancel(timer);
            OPENING.set(None);
        }
    }
}

/// Continua na conversa o que estava na tela inteira.
pub fn bring_back() {
    let Some(moved) = MOVED.take() else { return };
    // Se o arquivo nem chegou a abrir lá, vale o que era antes.
    let now = match OPENING.take() {
        Some((timer, _)) => {
            cancel(timer);
            moved.now
        }
        None => Now::read(&moved.large).unwrap_or(moved.now),
    };
    // SAFETY: a posição é de IMediaPlayer.
    unsafe { moved.large.method::<Act>(PAUSE)(moved.large.0) };
    _ = now.apply(&moved.small);
}

fn children(panel: &Com) -> Result<Com, i32> {
    let panel = panel.query(&PANEL)?;
    // SAFETY: a posição é da interface que `query` confirmou.
    created(|out| unsafe { panel.method::<Get>(CHILDREN)(panel.0, out) })
}

/// O tocador dentro da moldura.
fn player(frame: &Com) -> Result<Com, i32> {
    let inside = children(frame)?;
    // SAFETY: a posição é a de qualquer IVector; fora dele, a chamada devolve um erro.
    created(|out| unsafe { inside.method::<GetAt>(GET_AT)(inside.0, 0, out) })?.query(&PLAYER)
}

fn frame(path: &str, place: Place) -> Result<Com, i32> {
    let reader = factory("Microsoft.UI.Xaml.Markup.XamlReader", &READER_STATICS)?;
    let xaml = Text::new(&xaml(path, place))?;
    // SAFETY: a posição é da interface confirmada.
    created(|out| unsafe { reader.method::<Make>(LOAD)(reader.0, xaml.0, out) })
}

/// Um tocador em uma moldura: a coluna dela encolhe com a conversa e o deixa à esquerda.
fn xaml(path: &str, place: Place) -> String {
    let (column, height) = match place {
        Place::Video => (r#"MaxWidth="480""#, r#"Height="270""#),
        Place::Audio => (r#"MaxWidth="352""#, r#"Height="72""#),
        Place::Screen => ("", ""),
    };
    format!(
        r#"<Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation">
        <Grid.ColumnDefinitions><ColumnDefinition {column}/></Grid.ColumnDefinitions>
        <MediaPlayerElement Source="{}" AutoPlay="False" AreTransportControlsEnabled="True"
        Stretch="Uniform" {height}><MediaPlayerElement.TransportControls><MediaTransportControls
        IsCompact="True" IsZoomButtonVisible="False"/></MediaPlayerElement.TransportControls>
        </MediaPlayerElement></Grid>"#,
        address(path)
    )
}

/// O endereço do arquivo, sem nada que o XML ou um endereço leiam de outro jeito.
fn address(path: &str) -> String {
    let mut address = "file:///".to_owned();
    for byte in path.replace('\\', "/").bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => {
                address.push(char::from(byte));
            }
            _ => address.push_str(&format!("%{byte:02X}")),
        }
    }
    address
}

/// Leva a janela para a tela inteira, ou a devolve ao que era. Uma falha a deixa como está.
pub fn fill_screen(on: bool) {
    let window = factory("Microsoft.UI.Windowing.AppWindow", &APP_WINDOW_STATICS).and_then(|statics| {
        // SAFETY: a posição é da interface confirmada, que recebe o número da janela por valor.
        created(|out| unsafe { statics.method::<FromId>(FROM_ID)(statics.0, WINDOW.get(), out) })
    });
    if let Ok(window) = window.and_then(|window| window.query(&APP_WINDOW)) {
        let kind = if on { FULL_SCREEN } else { DEFAULT };
        // SAFETY: como acima; o tipo é uma enumeração de 32 bits.
        unsafe { window.method::<SetNumber>(SET_PRESENTER)(window.0, kind) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strange_name_stays_inside_the_address() {
        assert_eq!(address(r"C:\a b\ç.mp4"), "file:///C:/a%20b/%C3%A7.mp4");
        let xaml = xaml(r#"C:\x" AutoPlay="True&{<.mp4"#, Place::Video);
        assert!(xaml.contains("file:///C:/x%22%20AutoPlay%3D%22True%26%7B%3C.mp4\""));
        assert_eq!(xaml.matches("AutoPlay=\"").count(), 1);
    }
}
