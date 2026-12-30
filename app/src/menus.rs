//! Lado em que os menus abrem. O WinUI os abre para cima do botão, e o windows-reactor
//! não deixa mudar isso: aqui o menu é ajustado quando o botão recebe o foco, o que
//! acontece antes de ele abrir.

use crate::winrt::{Com, Get, Guid, Object, created, factory};
use std::cell::Cell;
use std::mem::ManuallyDrop;

const UNKNOWN: Guid = Guid::new(0x00000000_0000_0000_c000_000000000046);
const AGILE: Guid = Guid::new(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
const FOCUS_STATICS: Guid = Guid::new(0xe73dce04_e23a_5fb3_96ab_7df04c51dff2);
/// O de `EventHandler<GettingFocusEventArgs>`, calculado pela regra do WinRT.
const FOCUS_HANDLER: Guid = Guid::new(0x19b68d80_e219_5e3f_ac5b_6766fe4188ca);
const CHANGE_HANDLER: Guid = Guid::new(0xf055bb21_219b_5b0c_805d_bcaedae15458);
const DEPENDENCY_OBJECT: Guid = Guid::new(0xe7beaee7_160e_50f7_8789_d63463f979fa);
const BUTTON: Guid = Guid::new(0x216c183d_d07a_5aa5_b8a4_0300a2683e87);
const BUTTON_STATICS: Guid = Guid::new(0x57823d25_b26a_5e0f_94f6_bbae70683dc5);
const FLYOUT_BASE: Guid = Guid::new(0xbb6603bf_744d_5c31_a87d_744394634d77);
const MENU_FLYOUT: Guid = Guid::new(0xf4c77c6c_1fa5_5d85_8559_5d02b7d4e5e7);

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

const BOTTOM_EDGE_ALIGNED_LEFT: i32 = 7;
const NO_INTERFACE: i32 = 0x8000_4002_u32 as i32;

type AddHandler = unsafe extern "system" fn(Object, Object, *mut i64) -> i32;
type Watch = unsafe extern "system" fn(Object, Object, Object, *mut i64) -> i32;
type Unwatch = unsafe extern "system" fn(Object, Object, i64) -> i32;
type SetNumber = unsafe extern "system" fn(Object, i32) -> i32;
type Act = unsafe extern "system" fn(Object) -> i32;
type SetBool = unsafe extern "system" fn(Object, u8) -> i32;

#[repr(C)]
struct Table {
    query: unsafe extern "system" fn(Object, *const Guid, *mut Object) -> i32,
    add: unsafe extern "system" fn(Object) -> u32,
    release: unsafe extern "system" fn(Object) -> u32,
    invoke: unsafe extern "system" fn(Object, Object, Object) -> i32,
}

/// Quem recebe um aviso do WinUI. Os dois daqui são fixos, então não contam referências.
#[repr(C)]
struct Handler {
    table: &'static Table,
    id: Guid,
}

impl Handler {
    fn object(&'static self) -> Object {
        std::ptr::from_ref(self).cast_mut().cast()
    }
}

static FOCUSING: Handler = Handler {
    table: &Table {
        query,
        add: count,
        release: count,
        invoke: focusing,
    },
    id: FOCUS_HANDLER,
};
static CHANGED: Handler = Handler {
    table: &Table {
        query,
        add: count,
        release: count,
        invoke: changed,
    },
    id: CHANGE_HANDLER,
};

thread_local! {
    /// O último botão focado e o registro do aviso nele. Ao fechar o app a referência
    /// não é liberada, porque o WinUI já pode ter saído.
    static WATCHED: Cell<Option<(Object, i64)>> = const { Cell::new(None) };
    /// O painel do último botão focado que tinha um, do mesmo jeito.
    static PANEL: Cell<Option<Object>> = const { Cell::new(None) };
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

/// # Safety
/// Só para o WinUI, que entrega um `Handler` e endereços válidos.
unsafe extern "system" fn query(this: Object, id: *const Guid, out: *mut Object) -> i32 {
    // SAFETY: garantido por quem chama.
    unsafe {
        let known = [UNKNOWN, AGILE, (*this.cast::<Handler>()).id].contains(&*id);
        *out = if known { this } else { std::ptr::null_mut() };
        if known { 0 } else { NO_INTERFACE }
    }
}

/// # Safety
/// Não usa o endereço.
unsafe extern "system" fn count(_: Object) -> u32 {
    1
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
        } else if let Some(last) = PANEL.replace(Some(ManuallyDrop::new(base).0)) {
            drop(Com(last));
        }
    }
    Ok(())
}
