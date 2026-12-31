//! Lado em que os menus abrem. O WinUI os abre para cima do botão, e o windows-reactor
//! não deixa mudar isso: aqui o menu é ajustado quando o botão recebe o foco, o que
//! acontece antes de ele abrir. Os ícones dos itens, que ele também não oferece, entram no
//! mesmo momento.

use crate::winrt::{Com, Get, Guid, Handler, Object, Table, Text, check, created, factory, get, items, text};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::ptr::null_mut;
use windows_reactor::{Key, MenuItem};

const FOCUS_STATICS: Guid = Guid::new(0xe73dce04_e23a_5fb3_96ab_7df04c51dff2);
/// O de `EventHandler<GettingFocusEventArgs>`, calculado pela regra do WinRT.
const FOCUS_HANDLER: Guid = Guid::new(0x19b68d80_e219_5e3f_ac5b_6766fe4188ca);
const CHANGE_HANDLER: Guid = Guid::new(0xf055bb21_219b_5b0c_805d_bcaedae15458);
const DEPENDENCY_OBJECT: Guid = Guid::new(0xe7beaee7_160e_50f7_8789_d63463f979fa);
const BUTTON: Guid = Guid::new(0x216c183d_d07a_5aa5_b8a4_0300a2683e87);
const BUTTON_STATICS: Guid = Guid::new(0x57823d25_b26a_5e0f_94f6_bbae70683dc5);
const FLYOUT_BASE: Guid = Guid::new(0xbb6603bf_744d_5c31_a87d_744394634d77);
const MENU_FLYOUT: Guid = Guid::new(0xf4c77c6c_1fa5_5d85_8559_5d02b7d4e5e7);
const MENU_ITEM: Guid = Guid::new(0x4252df5a_44f9_5ee8_b1cc_53de9aaa4095);
const SUBMENU: Guid = Guid::new(0x6b0688c1_47b0_53b5_b6f9_5ec5d6623b84);
const UI_ELEMENT: Guid = Guid::new(0xc3c01020_320c_5cf6_9d24_d396bbfa4d8b);
const ITEMS_CONTROL: Guid = Guid::new(0xbf1ccb54_83e2_5b98_acbc_736f876c3d35);
/// `IVector<Object>`.
const VECTOR: Guid = Guid::new(0xb32bdca4_5e52_5b27_bc5d_d66a1a268c2a);
const ICON_FACTORY: Guid = Guid::new(0xaa9a24fe_bef8_564a_b200_694cd6f6ba4e);
const FONT_ICON: Guid = Guid::new(0x6eba5ed9_d233_5f5e_91a8_f5134292658a);
const ICON: Guid = Guid::new(0x18f69350_279e_50ea_8d23_138e717ed939);

/// Posições dos métodos em cada interface.
const ON_GETTING_FOCUS: usize = 10;
const NEW_ELEMENT: usize = 7;
const FLYOUT: usize = 6;
const FLYOUT_PROPERTY: usize = 6;
const SET_PLACEMENT: usize = 7;
const SET_CONSTRAINED: usize = 21;
const HIDE: usize = 40;
const WATCH: usize = 11;
const UNWATCH: usize = 12;
const CONTEXT_FLYOUT: usize = 45;
/// A mesma no menu, no submenu e na lista que o mostra.
const ITEMS: usize = 6;
const ITEM_TEXT: usize = 6;
const ITEM_ICON: usize = 12;
const SUBMENU_TEXT: usize = 7;
const SUBMENU_ICON: usize = 9;
const CREATE: usize = 6;
const SET_GLYPH: usize = 7;

const BOTTOM_EDGE_ALIGNED_LEFT: i32 = 7;

type AddHandler = unsafe extern "system" fn(Object, Object, *mut i64) -> i32;
type Watch = unsafe extern "system" fn(Object, Object, Object, *mut i64) -> i32;
type Unwatch = unsafe extern "system" fn(Object, Object, i64) -> i32;
type SetNumber = unsafe extern "system" fn(Object, i32) -> i32;
type Act = unsafe extern "system" fn(Object) -> i32;
type Set = unsafe extern "system" fn(Object, Object) -> i32;
type SetBool = unsafe extern "system" fn(Object, u8) -> i32;

static FOCUSING: Handler = Handler::new(FOCUS_HANDLER, &Table::new(focusing));
static CHANGED: Handler = Handler::new(CHANGE_HANDLER, &Table::new(changed));

thread_local! {
    /// O último botão focado e o registro do aviso nele. Ao fechar o app a referência
    /// não é liberada, porque o WinUI já pode ter saído.
    static WATCHED: Cell<Option<(Object, i64)>> = const { Cell::new(None) };
    /// O painel do último botão focado que tinha um, do mesmo jeito.
    static PANEL: Cell<Option<Object>> = const { Cell::new(None) };
    /// O ícone de cada item, pelo texto dele.
    static ICONS: RefCell<HashMap<String, &'static str>> = RefCell::default();
}

/// Um item de menu com ícone. Se o ícone falhar, fica só o texto.
pub fn item(key: impl Into<Key>, glyph: &'static str, label: &str) -> MenuItem {
    remember(glyph, label);
    MenuItem::item(key, label)
}

pub fn submenu(
    key: impl Into<Key>,
    glyph: &'static str,
    label: &str,
    items: impl IntoIterator<Item = MenuItem>,
) -> MenuItem {
    remember(glyph, label);
    MenuItem::submenu(key, label, items)
}

fn remember(glyph: &'static str, label: &str) {
    ICONS.with_borrow_mut(|icons| {
        if icons.get(label) != Some(&glyph) {
            icons.insert(label.to_owned(), glyph);
        }
    });
}

/// Fecha o painel aberto. Diferente de um menu, ele não se fecha sozinho com um clique dentro.
pub fn close_panel() {
    if let Some(panel) = PANEL.take() {
        let panel = Com(panel);
        // SAFETY: `place` guardou uma referência a um IFlyoutBase, liberada ao fim daqui.
        unsafe { panel.method::<Act>(HIDE)(panel.0) };
    }
}

/// Passa a abrir os menus para baixo, mesmo que saiam da janela. Sem espaço na tela, o
/// WinUI ainda os abre para cima. Precisa rodar na thread da janela, uma vez só. O erro
/// é o código do Windows.
pub fn open_below() -> Result<(), i32> {
    let focus = factory("Microsoft.UI.Xaml.Input.FocusManager", &FOCUS_STATICS)?;
    let mut token = 0;
    // SAFETY: `factory` confirmou a interface, e quem recebe o aviso nunca some.
    let result =
        unsafe { focus.method::<AddHandler>(ON_GETTING_FOCUS)(focus.0, FOCUSING.object(), &mut token) };
    if result < 0 { Err(result) } else { Ok(()) }
}

// Uma falha nos dois avisos só deixa o menu do lado que o WinUI escolheria.

/// # Safety
/// Só para o WinUI, que entrega os argumentos de GettingFocus.
unsafe extern "system" fn focusing(_: Object, _: Object, event: Object) -> i32 {
    // A referência continua sendo de quem chamou.
    let event = ManuallyDrop::new(Com(event));
    // SAFETY: os argumentos chegam como IGettingFocusEventArgs.
    let element = created(|out| unsafe { event.method::<Get>(NEW_ELEMENT)(event.0, out) });
    _ = element.and_then(|element| {
        crate::dress::meet(&element);
        _ = opened(&element);
        let button = element.query(&BUTTON)?;
        // Um botão sem menu agora pode ganhar um enquanto está focado.
        _ = place(&button);
        watch(element.query(&DEPENDENCY_OBJECT)?)
    });
    0
}

/// # Safety
/// Só para o WinUI, que entrega o botão cujo menu mudou.
unsafe extern "system" fn changed(_: Object, button: Object, _: Object) -> i32 {
    let button = ManuallyDrop::new(Com(button));
    _ = button.query(&BUTTON).and_then(|button| place(&button));
    0
}

/// Acompanha o botão focado: quando os itens mudam, o menu dele é trocado por outro.
fn watch(button: Com) -> Result<(), i32> {
    let statics = factory("Microsoft.UI.Xaml.Controls.Button", &BUTTON_STATICS)?;
    // SAFETY: cada posição é da interface que `factory` ou `query` confirmou, e a
    // referência em `WATCHED` é a que um `Com` deixou de liberar.
    unsafe {
        let property = created(|out| statics.method::<Get>(FLYOUT_PROPERTY)(statics.0, out))?;
        if let Some((last, token)) = WATCHED.take() {
            let last = Com(last);
            last.method::<Unwatch>(UNWATCH)(last.0, property.0, token);
        }
        let mut token = 0;
        let result = button.method::<Watch>(WATCH)(button.0, property.0, CHANGED.object(), &mut token);
        if result < 0 {
            return Err(result);
        }
        WATCHED.set(Some((ManuallyDrop::new(button).0, token)));
    }
    Ok(())
}

/// O menu do clique direito não é de um botão: os ícones entram quando a lista dele recebe o foco,
/// ao abrir, ou antes, se o foco for a quem o tem.
fn opened(element: &Com) -> Result<(), i32> {
    if let Ok(list) = element.query(&ITEMS_CONTROL) {
        return adorn(&get(&list, ITEMS)?.query(&VECTOR)?);
    }
    let menu = get(&element.query(&UI_ELEMENT)?, CONTEXT_FLYOUT)?;
    adorn(&get(&menu.query(&MENU_FLYOUT)?, ITEMS)?)
}

/// Põe os ícones nos itens que ainda não têm, também nos dos submenus.
fn adorn(list: &Com) -> Result<(), i32> {
    for entry in items(list) {
        let (entry, name, icon) = if let Ok(entry) = entry.query(&MENU_ITEM) {
            (entry, ITEM_TEXT, ITEM_ICON)
        } else if let Ok(entry) = entry.query(&SUBMENU) {
            adorn(&get(&entry, ITEMS)?)?;
            (entry, SUBMENU_TEXT, SUBMENU_ICON)
        } else {
            continue;
        };
        let name = text(&entry, name)?;
        let glyph = ICONS.with_borrow(|icons| icons.get(&name).copied());
        if let Some(glyph) = glyph.filter(|_| get(&entry, icon).is_err()) {
            let shown = drawn(glyph)?;
            // SAFETY: quem escreve uma propriedade vem logo depois de quem a lê.
            check(unsafe { entry.method::<Set>(icon + 1)(entry.0, shown.0) })?;
        }
    }
    Ok(())
}

/// Um `FontIcon`, na letra de ícones do Windows em uso.
fn drawn(glyph: &str) -> Result<Com, i32> {
    type Create = unsafe extern "system" fn(Object, Object, *mut Object, *mut Object) -> i32;
    let factory = factory("Microsoft.UI.Xaml.Controls.FontIcon", &ICON_FACTORY)?;
    let glyph = Text::new(glyph)?;
    let mut inner = null_mut();
    // SAFETY: cada posição é da interface que `factory` ou `query` confirmou. Sem objeto de fora,
    // o de dentro é o próprio ícone, em uma referência a mais, que é liberada aqui.
    unsafe {
        let icon = created(|out| factory.method::<Create>(CREATE)(factory.0, null_mut(), &mut inner, out))?;
        if !inner.is_null() {
            drop(Com(inner));
        }
        let font = icon.query(&FONT_ICON)?;
        check(font.method::<Set>(SET_GLYPH)(font.0, glyph.0))?;
        font.query(&ICON)
    }
}

/// Os painéis já têm lado, e só precisam poder sair da janela; os menus, dos dois.
fn place(button: &Com) -> Result<(), i32> {
    // SAFETY: cada posição é da interface que `query` confirmou, e um `bool` do WinRT
    // ocupa um byte.
    unsafe {
        let flyout = created(|out| button.method::<Get>(FLYOUT)(button.0, out))?;
        let base = flyout.query(&FLYOUT_BASE)?;
        base.method::<SetBool>(SET_CONSTRAINED)(base.0, 0);
        if flyout.query(&MENU_FLYOUT).is_ok() {
            base.method::<SetNumber>(SET_PLACEMENT)(base.0, BOTTOM_EDGE_ALIGNED_LEFT);
            // Uma falha só deixa os itens sem ícone.
            _ = flyout
                .query(&MENU_FLYOUT)
                .and_then(|menu| adorn(&get(&menu, ITEMS)?));
        } else if let Some(last) = PANEL.replace(Some(ManuallyDrop::new(base).0)) {
            drop(Com(last));
        }
    }
    Ok(())
}
