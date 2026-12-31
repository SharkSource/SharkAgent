//! Avisos do Windows sobre as conversas. Só aparecem com a janela fora de foco, e um clique neles abre
//! a conversa. Nenhum tem botões: um pedido só se responde no cartão, que mostra tudo.

use crate::agent::log::log;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use windows::core::{Error, HSTRING, Result};

/// Como o Windows chama o app nos avisos. O instalador o apaga na desinstalação.
const ID: &str = "SharkSource.SharkAgent";
const ICON: &[u8] = include_bytes!("../assets/shark.png");

thread_local! {
    static NOTIFIER: RefCell<Option<ToastNotifier>> = const { RefCell::new(None) };
    /// Os que estão na tela, por conversa: sem eles, o clique não chegaria.
    static SHOWN: RefCell<HashMap<String, ToastNotification>> = RefCell::default();
}

/// O usuário está em uma janela do app, inclusive a de escolher um arquivo.
pub fn is_in_front() -> bool {
    let mut process = 0;
    // SAFETY: sem janela à frente, o número do processo fica em zero.
    unsafe {
        let window = GetForegroundWindow();
        GetWindowThreadProcessId(window, Some(&mut process));
        // Minimizada, ela continua a da frente até o usuário ir a outra.
        process == GetCurrentProcessId() && !IsIconic(window).as_bool()
    }
}

/// Põe a janela à frente, depois de um clique em um aviso.
pub fn bring(window: isize) {
    let window = HWND(window as *mut c_void);
    // SAFETY: a janela é a do app, que ainda está aberta, e quem chama é a thread dela.
    unsafe {
        if IsIconic(window).as_bool() {
            _ = ShowWindow(window, SW_RESTORE);
        }
        _ = SetForegroundWindow(window);
    }
}

/// Um aviso novo toma o lugar do que a mesma conversa já tinha. `clicked` é chamado em outra thread.
pub fn show(conversation: &str, title: &str, text: &str, quiet: bool, clicked: impl Fn() + Send + 'static) {
    if let Err(error) = try_show(conversation, title, text, quiet, clicked) {
        log(format!("aviso do Windows não mostrado: {error}"));
    }
}

fn try_show(
    conversation: &str,
    title: &str,
    text: &str,
    quiet: bool,
    clicked: impl Fn() + Send + 'static,
) -> Result<()> {
    let content = XmlDocument::new()?;
    content.LoadXml(&HSTRING::from(xml(title, text, quiet)))?;
    let toast = ToastNotification::CreateToastNotification(&content)?;
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        clicked();
        Ok(())
    }))?;
    remove(conversation);
    with_notifier(|notifier| notifier.Show(&toast))?;
    SHOWN.with_borrow_mut(|shown| shown.insert(conversation.to_owned(), toast));
    Ok(())
}

/// O usuário, ou a empresa, desligou os avisos no próprio Windows.
pub fn is_blocked() -> bool {
    with_notifier(ToastNotifier::Setting).is_ok_and(|setting| setting != NotificationSetting::Enabled)
}

fn with_notifier<T>(act: impl FnOnce(&ToastNotifier) -> Result<T>) -> Result<T> {
    NOTIFIER.with_borrow_mut(|kept| {
        let notifier = match kept.take() {
            Some(notifier) => notifier,
            None => connect()?,
        };
        act(kept.insert(notifier))
    })
}

/// Tira o aviso de uma conversa que o usuário já está vendo.
pub fn remove(conversation: &str) {
    if let Some(toast) = SHOWN.with_borrow_mut(|shown| shown.remove(conversation)) {
        NOTIFIER.with_borrow(|notifier| {
            // Se ele já saiu da tela, não há o que fazer.
            _ = notifier.as_ref().map(|notifier| notifier.Hide(&toast));
        });
    }
}

/// Com o app fechado, um clique em um aviso não faria nada.
pub fn clear() {
    let shown: Vec<_> = SHOWN.with_borrow(|shown| shown.keys().cloned().collect());
    shown.iter().for_each(|conversation| remove(conversation));
    // Solto só no fim do processo, ele o travaria.
    NOTIFIER.take();
}

fn connect() -> Result<ToastNotifier> {
    if crate::update::is_from_store() {
        // O pacote da loja já diz quem é o app.
        return ToastNotificationManager::CreateToastNotifier();
    }
    let icon = crate::agent::config::Paths::from_env()
        .providers
        .with_file_name("shark.png");
    if !std::fs::read(&icon).is_ok_and(|content| content == ICON) {
        _ = crate::agent::disk::replace(&icon, ICON);
    }
    set("DisplayName", "SharkAgent")?;
    set("IconUri", &icon.display().to_string())?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(ID))
}

/// O nome e o ícone do app nos avisos, só para este usuário do Windows.
fn set(name: &str, value: &str) -> Result<()> {
    let key = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{ID}"));
    let value: Vec<u16> = value.encode_utf16().chain([0]).collect();
    // SAFETY: `value` termina em zero e vive até o fim da chamada, com o tamanho certo em bytes.
    let result = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            &HSTRING::from(name),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() * 2) as u32,
        )
    };
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(Error::from(result))
    }
}

fn xml(title: &str, text: &str, quiet: bool) -> String {
    let sound = if quiet { "<audio silent=\"true\"/>" } else { "" };
    format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text hint-maxLines=\"1\">{}</text><text>{}</text></binding></visual>{sound}</toast>",
        escape(title),
        escape(text)
    )
}

/// O título vem do que o usuário ou o Claude escreveu.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            // Um XML não aceita os outros sinais de controle.
            letter if letter.is_control() => escaped.push(' '),
            letter => escaped.push(letter),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_never_becomes_part_of_the_notice() {
        let title = "a</text></binding></visual><actions><action content=\"Permitir\"/></actions>\u{1}&";
        let content = XmlDocument::new().unwrap();
        content
            .LoadXml(&HSTRING::from(xml(title, "O Claude terminou", true)))
            .unwrap();
        let count = |tag: &str| {
            let found = content.GetElementsByTagName(&HSTRING::from(tag)).unwrap();
            found.Length().unwrap()
        };
        assert_eq!((count("text"), count("action"), count("audio")), (2, 0, 1));
    }
}
