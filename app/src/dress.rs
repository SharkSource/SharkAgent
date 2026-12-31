//! O que o windows-reactor não sabe pedir ao WinUI em um texto: um link que avisa o app em vez de
//! abrir o navegador, as cores do código, o riscado e os tocadores de `media.rs`. Pouco depois de a tela ser desenhada, este
//! módulo a percorre e completa o que os componentes anotaram aqui.

use crate::highlight::{self, Token};
use crate::media;
use crate::winrt::{
    AGILE, Com, Get, Guid, NO_INTERFACE, Object, UNKNOWN, cancel, check, created, factory, repeat,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};

/// O de `TypedEventHandler<Hyperlink, HyperlinkClickEventArgs>`, calculado pela regra do WinRT.
const CLICK_HANDLER: Guid = Guid::new(0x40bc5de0_8921_5b61_94f6_aa56a0b540ce);
const UI_ELEMENT: Guid = Guid::new(0xc3c01020_320c_5cf6_9d24_d396bbfa4d8b);
const DEPENDENCY_OBJECT: Guid = Guid::new(0xe7beaee7_160e_50f7_8789_d63463f979fa);
const TREE_STATICS: Guid = Guid::new(0x5aece43c_7651_5bb5_855c_2198496e455e);
const TEXT_BLOCK: Guid = Guid::new(0x1ac8d84f_392c_5c7e_83f5_a53e3bf0abb0);
const RICH_TEXT_BLOCK: Guid = Guid::new(0xd766e4db_a684_50b7_a202_c8e91fa26ff3);
const PARAGRAPH: Guid = Guid::new(0x9ed64c77_329d_502f_a257_f58398edab51);
const HYPERLINK: Guid = Guid::new(0xac09bd16_cdfa_54c2_8d03_a474181545b1);
const RUN: Guid = Guid::new(0x1f905239_37cb_590b_9132_3ffb7741906e);
const TEXT_ELEMENT: Guid = Guid::new(0xa122ba22_833f_5220_a47e_6cd507531abe);
const URI: Guid = Guid::new(0x9e365e57_48b2_4160_956f_c7385120bbfc);
const HIGHLIGHTER_FACTORY: Guid = Guid::new(0x69c7311f_c019_5b93_b511_81418543bab7);
const BRUSH_FACTORY: Guid = Guid::new(0x7b559384_4daa_54f4_91ef_33a23fd816ca);
const BRUSH: Guid = Guid::new(0x2de3cb83_1329_5679_88f8_c822bc5442cb);

/// Posições dos métodos em cada interface.
const XAML_ROOT: usize = 109;
const ROOT_CONTENT: usize = 6;
const CHILD: usize = 10;
const CHILD_COUNT: usize = 11;
const BLOCK_TEXT: usize = 26;
const HIGHLIGHTERS: usize = 62;
const BLOCKS: usize = 24;
const INLINES: usize = 6;
const RUN_TEXT: usize = 6;
const NAVIGATE_URI: usize = 6;
const SET_NAVIGATE_URI: usize = 7;
const ON_CLICK: usize = 33;
const SET_DECORATIONS: usize = 26;
const RAW_URI: usize = 16;
const CREATE: usize = 6;
const RANGES: usize = 6;
const SET_FOREGROUND: usize = 8;
const SET_BACKGROUND: usize = 10;
/// Em um `IVector`.
const GET_AT: usize = 6;
const SIZE: usize = 7;
const APPEND: usize = 13;

const STRIKETHROUGH: u32 = 2;

/// Cada trecho colorido custa uma ida ao WinUI; em um código enorme, o resto fica sem cor.
const MAX_TOKENS: usize = 600;
/// A tela pode levar mais de um desenho para ficar pronta.
const PASSES: [u32; 2] = [50, 500];

type Set = unsafe extern "system" fn(Object, Object) -> i32;
type SetNumber = unsafe extern "system" fn(Object, u32) -> i32;
type GetNumber = unsafe extern "system" fn(Object, *mut u32) -> i32;
type GetAt = unsafe extern "system" fn(Object, u32, *mut Object) -> i32;
type AddHandler = unsafe extern "system" fn(Object, Object, *mut i64) -> i32;

struct Code {
    tokens: Vec<(Range<usize>, Token)>,
    dark: bool,
}

thread_local! {
    /// Liberar a referência ao fechar o app não daria certo: o WinUI já pode ter saído.
    static ROOT: Cell<Option<Object>> = const { Cell::new(None) };
    /// O que falta vestir: os códigos, pelo texto, e os riscados, pelos textos do parágrafo.
    static CODES: RefCell<HashMap<String, Code>> = RefCell::default();
    static STRUCK: RefCell<HashMap<String, Vec<usize>>> = RefCell::default();
    /// A passada marcada, em `PASSES`, e o relógio dela.
    static NEXT: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

/// Guarda a raiz da tela, a partir de qualquer elemento dela.
pub fn meet(element: &Com) {
    if ROOT.get().is_some() {
        return;
    }
    // SAFETY: a posição é da interface que `query` confirmou.
    let root = element
        .query(&UI_ELEMENT)
        .and_then(|element| created(|out| unsafe { element.method::<Get>(XAML_ROOT)(element.0, out) }));
    if let Ok(root) = root {
        ROOT.set(Some(std::mem::ManuallyDrop::new(root).0));
        links();
    }
}

/// Há links novos na tela.
pub fn links() {
    match NEXT.get() {
        // A primeira ainda não passou, e já os verá.
        Some((0, _)) => return,
        Some((_, timer)) => cancel(timer),
        None => {}
    }
    schedule(0);
}

/// Há um código novo na tela, que precisa aparecer em um texto igual a `text`.
pub fn code(text: &str, language: &str, dark: bool) {
    let mut tokens = highlight::tokens(text, language);
    tokens.truncate(MAX_TOKENS);
    if !tokens.is_empty() {
        CODES.with_borrow_mut(|codes| codes.insert(text.to_owned(), Code { tokens, dark }));
        links();
    }
}

/// Há um parágrafo novo com trechos riscados: os textos dele, menos os dos links, e quais são.
pub fn struck(texts: &[&str], which: Vec<usize>) {
    if !which.is_empty() {
        STRUCK.with_borrow_mut(|struck| struck.insert(texts.join("\u{1}"), which));
        links();
    }
}

fn schedule(pass: usize) {
    let Some(time) = PASSES.get(pass) else {
        NEXT.set(None);
        CODES.take();
        STRUCK.take();
        media::forget();
        return;
    };
    NEXT.set(Some((pass, repeat(*time, tick))));
}

/// # Safety
/// Só para o Windows, na thread que marcou o relógio.
unsafe extern "system" fn tick(_: Object, _: u32, timer: usize, _: u32) {
    cancel(timer);
    let Some((pass, _)) = NEXT.get().filter(|(_, next)| *next == timer) else {
        return;
    };
    // Uma falha só deixa o texto como o windows-reactor o fez.
    _ = dress();
    schedule(pass + 1);
}

fn dress() -> Result<(), i32> {
    let root = ROOT.get().ok_or(0)?;
    let tree = factory("Microsoft.UI.Xaml.Media.VisualTreeHelper", &TREE_STATICS)?;
    // SAFETY: `meet` guardou uma referência a um IXamlRoot, que continua sendo dele.
    let content = created(|out| unsafe {
        let root = std::mem::ManuallyDrop::new(Com(root));
        root.method::<Get>(ROOT_CONTENT)(root.0, out)
    })?;
    visit(&tree, content.query(&DEPENDENCY_OBJECT)?);
    Ok(())
}

fn visit(tree: &Com, element: Com) {
    if let Ok(block) = element.query(&RICH_TEXT_BLOCK) {
        _ = paragraphs(&block);
        return;
    }
    if let Ok(block) = element.query(&TEXT_BLOCK) {
        if let Ok(content) = text(&block, BLOCK_TEXT) {
            _ = paint(&block, &content);
            if let Err(error) = media::place(tree, &block, &content) {
                crate::agent::log::log(format!("tocador não abriu: erro {error:#010x}"));
            }
        }
        return;
    }
    let mut count = 0;
    // SAFETY: as posições são de IVisualTreeHelperStatics, que recebe um IDependencyObject.
    unsafe {
        tree.method::<unsafe extern "system" fn(Object, Object, *mut i32) -> i32>(CHILD_COUNT)(
            tree.0, element.0, &mut count,
        );
        for index in 0..count {
            let child = created(|out| {
                tree.method::<unsafe extern "system" fn(Object, Object, i32, *mut Object) -> i32>(CHILD)(
                    tree.0, element.0, index, out,
                )
            });
            if let Ok(child) = child.and_then(|child| child.query(&DEPENDENCY_OBJECT)) {
                visit(tree, child);
            }
        }
    }
}

/// Os objetos de um `IVector`.
fn items(list: &Com) -> Vec<Com> {
    let mut size = 0;
    // SAFETY: as posições são as de qualquer IVector de objetos.
    unsafe {
        list.method::<GetNumber>(SIZE)(list.0, &mut size);
        (0..size)
            .filter_map(|index| created(|out| list.method::<GetAt>(GET_AT)(list.0, index, out)).ok())
            .collect()
    }
}

fn get(object: &Com, slot: usize) -> Result<Com, i32> {
    // SAFETY: quem chama passa a posição de uma propriedade da interface do objeto.
    created(|out| unsafe { object.method::<Get>(slot)(object.0, out) })
}

fn text(object: &Com, slot: usize) -> Result<String, i32> {
    let mut text = null_mut();
    // SAFETY: como em `get`, para uma propriedade de texto, que passa a ser nossa.
    let result = unsafe { object.method::<Get>(slot)(object.0, &mut text) };
    let text = crate::winrt::Text(text);
    if result < 0 { Err(result) } else { Ok(text.read()) }
}

fn paragraphs(block: &Com) -> Result<(), i32> {
    for paragraph in items(&get(block, BLOCKS)?) {
        let paragraph = paragraph.query(&PARAGRAPH)?;
        let mut runs = Vec::new();
        for inline in items(&get(&paragraph, INLINES)?) {
            match inline.query(&HYPERLINK) {
                Ok(link) => _ = listen(&link),
                Err(_) => runs.extend(inline.query(&RUN)),
            }
        }
        if STRUCK.with_borrow(HashMap::is_empty) {
            continue;
        }
        let texts: Vec<_> = runs.iter().filter_map(|run| text(run, RUN_TEXT).ok()).collect();
        let which = STRUCK.with_borrow(|struck| struck.get(&texts.join("\u{1}")).cloned());
        for index in which.unwrap_or_default() {
            let run = runs.get(index).ok_or(0)?.query(&TEXT_ELEMENT)?;
            // SAFETY: a posição é de ITextElement, e o valor é uma enumeração de 32 bits.
            check(unsafe { run.method::<SetNumber>(SET_DECORATIONS)(run.0, STRIKETHROUGH) })?;
        }
    }
    Ok(())
}

/// Troca o endereço do link, que o Windows abriria, por um aviso ao app.
fn listen(link: &Com) -> Result<(), i32> {
    // Sem endereço, já foi trocado.
    let uri = get(link, NAVIGATE_URI)?.query(&URI)?;
    let address = text(&uri, RAW_URI)?;
    let handler = Click::create(address);
    let mut token = 0;
    // SAFETY: as posições são de IHyperlink, que guarda a sua própria referência ao aviso.
    unsafe {
        check(link.method::<AddHandler>(ON_CLICK)(link.0, handler.0, &mut token))?;
        check(link.method::<Set>(SET_NAVIGATE_URI)(link.0, null_mut()))
    }
}

/// Quem recebe o clique de um link. Vive enquanto o WinUI guardar uma referência a ele.
#[repr(C)]
struct Click {
    table: &'static Table,
    references: AtomicU32,
    address: String,
}

#[repr(C)]
struct Table {
    query: unsafe extern "system" fn(Object, *const Guid, *mut Object) -> i32,
    add: unsafe extern "system" fn(Object) -> u32,
    release: unsafe extern "system" fn(Object) -> u32,
    invoke: unsafe extern "system" fn(Object, Object, Object) -> i32,
}

impl Click {
    fn create(address: String) -> Com {
        let click = Box::new(Self {
            table: &Table {
                query,
                add,
                release,
                invoke,
            },
            references: AtomicU32::new(1),
            address,
        });
        Com(Box::into_raw(click).cast())
    }
}

/// # Safety
/// Só para o WinUI, que entrega um `Click` e endereços válidos.
unsafe extern "system" fn query(this: Object, id: *const Guid, out: *mut Object) -> i32 {
    // SAFETY: garantido por quem chama.
    unsafe {
        let known = [UNKNOWN, AGILE, CLICK_HANDLER].contains(&*id);
        *out = if known { this } else { null_mut() };
        if known {
            add(this);
            0
        } else {
            NO_INTERFACE
        }
    }
}

/// # Safety
/// `this` precisa ser um `Click` vivo.
unsafe extern "system" fn add(this: Object) -> u32 {
    // SAFETY: garantido por quem chama.
    unsafe { (*this.cast::<Click>()).references.fetch_add(1, Ordering::Relaxed) + 1 }
}

/// # Safety
/// `this` precisa ser um `Click` vivo, que não é mais usado se a contagem chegar a zero.
unsafe extern "system" fn release(this: Object) -> u32 {
    // SAFETY: garantido por quem chama; só a última referência chega ao zero.
    unsafe {
        let left = (*this.cast::<Click>()).references.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(this.cast::<Click>()));
        }
        left
    }
}

/// # Safety
/// Só para o WinUI, que entrega um `Click`.
unsafe extern "system" fn invoke(this: Object, _: Object, _: Object) -> i32 {
    // SAFETY: garantido por quem chama.
    crate::links::open(unsafe { &(*this.cast::<Click>()).address });
    0
}

/// As cores do modelo aprovado, em ARGB.
fn color(token: Token, dark: bool) -> u32 {
    match (token, dark) {
        (Token::Word, true) => 0xff7c_c4ff,
        (Token::Word, false) => 0xff05_50ae,
        (Token::Text, true) => 0xff8f_d694,
        (Token::Text, false) => 0xff0f_7b0f,
        (Token::Number, true) => 0xfff2_b880,
        (Token::Number, false) => 0xff95_3800,
        (Token::Comment, true) => 0xc5ff_ffff,
        (Token::Comment, false) => 0x9e00_0000,
    }
}

fn paint(block: &Com, content: &str) -> Result<(), i32> {
    let Some(code) = CODES.with_borrow_mut(|codes| {
        let code = codes.get(content)?;
        Some(Code {
            tokens: code.tokens.clone(),
            dark: code.dark,
        })
    }) else {
        return Ok(());
    };
    let highlighters = get(block, HIGHLIGHTERS)?;
    let mut painted = 0;
    // SAFETY: a posição é a de qualquer IVector.
    unsafe { highlighters.method::<GetNumber>(SIZE)(highlighters.0, &mut painted) };
    if painted > 0 {
        return Ok(());
    }
    let ranges = wide(content, &code.tokens);
    for token in [Token::Word, Token::Text, Token::Number, Token::Comment] {
        let ranges = ranges.iter().filter(|(kind, ..)| *kind == token);
        let ranges: Vec<_> = ranges.map(|(_, start, length)| (*start, *length)).collect();
        if !ranges.is_empty() {
            let highlighter = highlighter(color(token, code.dark), &ranges)?;
            // SAFETY: a lista guarda a sua própria referência.
            check(unsafe { highlighters.method::<Set>(APPEND)(highlighters.0, highlighter.0) })?;
        }
    }
    Ok(())
}

/// Os trechos com o começo e o tamanho contados como o WinUI conta, em UTF-16.
fn wide(text: &str, tokens: &[(Range<usize>, Token)]) -> Vec<(Token, u32, u32)> {
    let count = |text: &str| text.encode_utf16().count() as u32;
    let (mut at, mut units) = (0, 0);
    let mut ranges = Vec::with_capacity(tokens.len());
    for (range, token) in tokens {
        units += count(&text[at..range.start]);
        let length = count(&text[range.clone()]);
        ranges.push((*token, units, length));
        units += length;
        at = range.end;
    }
    ranges
}

fn highlighter(color: u32, ranges: &[(u32, u32)]) -> Result<Com, i32> {
    let make = factory(
        "Microsoft.UI.Xaml.Documents.TextHighlighter",
        &HIGHLIGHTER_FACTORY,
    )?;
    let mut inner = null_mut();
    // SAFETY: as posições são das interfaces que `factory` e a criação confirmam; `inner` é uma
    // referência só nossa, e um TextRange são dois inteiros de 32 bits, passados juntos.
    unsafe {
        let highlighter =
            created(|out| {
                make.method::<unsafe extern "system" fn(Object, Object, *mut Object, *mut Object) -> i32>(
                    CREATE,
                )(make.0, null_mut(), &mut inner, out)
            })?;
        if !inner.is_null() {
            drop(Com(inner));
        }
        // Sem um fundo transparente, o WinUI põe o amarelo de marca-texto.
        for (slot, color) in [(SET_FOREGROUND, color), (SET_BACKGROUND, 0)] {
            let brush = brush(color)?;
            check(highlighter.method::<Set>(slot)(highlighter.0, brush.0))?;
        }
        let list = get(&highlighter, RANGES)?;
        for (start, length) in ranges {
            let range = u64::from(*start) | u64::from(*length) << 32;
            check(list
                .method::<unsafe extern "system" fn(Object, u64) -> i32>(APPEND)(
                list.0, range,
            ))?;
        }
        Ok(highlighter)
    }
}

fn brush(argb: u32) -> Result<Com, i32> {
    let make = factory("Microsoft.UI.Xaml.Media.SolidColorBrush", &BRUSH_FACTORY)?;
    // Uma cor do Windows são os bytes A, R, G e B, nesta ordem.
    let color = u32::from_le_bytes(argb.to_be_bytes());
    // SAFETY: a posição é da interface confirmada, que recebe a cor por valor.
    created(|out| unsafe {
        make.method::<unsafe extern "system" fn(Object, u32, *mut Object) -> i32>(CREATE)(make.0, color, out)
    })?
    .query(&BRUSH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_count_like_windows() {
        let text = "🦈 let ção";
        let word = text.find("let").unwrap();
        let tokens = [(word..word + 3, Token::Word), (word + 4..text.len(), Token::Text)];
        assert_eq!(wide(text, &tokens), [(Token::Word, 3, 3), (Token::Text, 7, 3)]);
    }

    #[test]
    fn a_click_lives_while_someone_holds_it() {
        let click = Click::create("https://x.dev".into());
        let again = click.query(&CLICK_HANDLER).unwrap();
        assert!(click.query(&TEXT_BLOCK).is_err());
        drop(click);
        // SAFETY: `again` ainda guarda uma referência.
        assert_eq!(unsafe { add(again.0) }, 2);
        assert_eq!(unsafe { release(again.0) }, 1);
    }
}
