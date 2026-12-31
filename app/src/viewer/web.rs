//! O controle do Windows que desenha o Visor, o WebView2: abre o que foi pedido e recusa o resto.

use super::{APP, FILES, Look, OFFLINE, ONLINE, PAGE, Shown, reply};
use crate::agent::browser;
use crate::agent::config::Paths;
use crate::content::Kind;
use crate::markdown::is_site;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use windows_reactor::{
    Callback, Component, ComponentContext, ComponentTimer, IntegrationError, View, ViewContext,
};
use windows_webview::{
    EventRegistration, HostResourceAccessKind, PermissionState, PreferredColorScheme, ProcessFailedKind,
    WebResourceResponse, WebView,
};

/// O controle só recebe a pasta dos dados, os argumentos e o fundo por aqui.
const FOLDER: &str = "WEBVIEW2_USER_DATA_FOLDER";
const ARGUMENTS: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";
const BACKGROUND: &str = "WEBVIEW2_DEFAULT_BACKGROUND_COLOR";

const PATIENCE: Duration = Duration::from_secs(15);

const CLOSE: &str = "fechar";
const FAILED: &str = "falhou";
/// `Esc` vale também com o foco dentro da página, a menos que ela o use, e as teclas das abas valem
/// sempre, como em um navegador.
const KEYS: &str = r#"if (window === top) {
  const send = window.chrome.webview.postMessage.bind(window.chrome.webview);
  addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !event.defaultPrevented && !document.fullscreenElement) send("fechar");
  });
  addEventListener("keydown", (event) => {
    if (!event.isTrusted || !event.ctrlKey || event.altKey) return;
    const name = { t: "nova aba", w: "fechar aba", tab: event.shiftKey ? "aba anterior" : "outra aba" }[event.key.toLowerCase()];
    if (!name || (event.shiftKey && event.key !== "Tab")) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (!event.repeat) send(name);
  }, true);
}"#;
/// `Ctrl`, para o Windows.
const CONTROL: i32 = 0x11;

#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetAsyncKeyState(key: i32) -> i16;
}

/// Uma página também pode mandar essas mensagens: sem a tecla apertada, ela não mexe nas abas.
fn holds_control() -> bool {
    // SAFETY: só pergunta ao Windows por uma tecla.
    unsafe { GetAsyncKeyState(CONTROL) != 0 }
}

/// O que acontece no Visor.
#[derive(Debug, Clone, PartialEq)]
pub enum Happening {
    /// Começou a carregar o endereço.
    Loading(String),
    Loaded,
    /// Não há o que mostrar, e o motivo.
    Failed(String),
    /// Algo foi recusado, mas o conteúdo continua.
    Refused(String),
    /// Um vídeo pediu a tela cheia, ou saiu dela.
    Full(bool),
    /// Um link do conteúdo, que leva para fora dele.
    Follow(String),
    /// O título da página e o endereço dela, que um site muda sem carregar outra.
    Titled(String, String),
    /// `Esc`, que a página não usou.
    Leave,
    /// Uma tecla das abas, apertada dentro da página.
    Tab(TabKey),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TabKey {
    New,
    Close,
    /// A do lado; `true`, a anterior.
    Next(bool),
}

/// A pasta dos dados: um perfil para os sites, um para os que o Claude usa e outro, sem rede, para
/// o conteúdo do computador.
fn folder(shown: &Shown) -> PathBuf {
    root().join(match shown {
        Shown::Site(_) => "web",
        Shown::Browser { .. } => "claude",
        _ => "local",
    })
}

/// Onde ficam os dados do Visor e as imagens baixadas da internet.
pub fn root() -> PathBuf {
    Paths::from_env().providers.with_file_name("viewer")
}

/// Apaga o que os sites guardaram. O Visor precisa estar fechado; os processos dele levam um
/// instante para sair.
pub fn clear() -> std::io::Result<()> {
    let mut tries = 20;
    loop {
        match std::fs::remove_dir_all(root()) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if tries > 0 => tries -= 1,
            result => return result,
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn prepare(shown: &Shown, look: Look, own_page: bool) {
    let set = |name, value: Option<&std::ffi::OsStr>| {
        // SAFETY: no Windows, mudar o ambiente é seguro com outras threads.
        unsafe {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    };
    set(FOLDER, Some(folder(shown).as_os_str()));
    set(
        ARGUMENTS,
        Some(if shown.is_site() { ONLINE } else { OFFLINE }.as_ref()),
    );
    // Um site sem fundo próprio conta com o branco.
    let back = if look.dark { "0xFF202020" } else { "0xFFF3F3F3" };
    set(BACKGROUND, own_page.then_some(back.as_ref()));
}

/// Tira do ambiente o que era só do Visor: os programas que o Claude abrir o herdariam.
pub fn forget() {
    for name in [FOLDER, ARGUMENTS, BACKGROUND] {
        // SAFETY: como em `prepare`.
        unsafe { std::env::remove_var(name) };
    }
}

pub struct Web {
    /// O controle e os avisos registrados nele, que acabam com o componente.
    open: Rc<RefCell<Option<Open>>>,
    look: Rc<Cell<Look>>,
    serial: u64,
    /// Descartar o timer o cancelaria.
    _timer: Option<ComponentTimer>,
}

impl Drop for Web {
    fn drop(&mut self) {
        PAGES.with_borrow_mut(|pages| pages.remove(&self.serial));
    }
}

struct Open {
    web: WebView,
    _events: Vec<EventRegistration>,
}

#[derive(Clone, PartialEq)]
pub struct WebInput {
    /// O número da aba, pelo qual ela é achada depois.
    pub serial: u64,
    pub shown: Shown,
    pub look: Look,
    pub on_event: Callback<Happening>,
}

impl Component for Web {
    /// Outro conteúdo é outro componente: `shown` não muda.
    type Input = WebInput;
    /// Passou o tempo de o controle abrir.
    type Message = ();

    fn create(input: &WebInput, context: &ComponentContext<Self>) -> Self {
        let is_page = matches!(&input.shown, Shown::File { found, .. } if found.kind == Kind::Page);
        prepare(&input.shown, input.look, !input.shown.is_site() && !is_page);
        Self {
            open: Rc::default(),
            look: Rc::new(Cell::new(input.look)),
            serial: input.serial,
            _timer: Some(context.set_timeout(PATIENCE, ())),
        }
    }

    /// Sem uma das bibliotecas dele, o controle não abre nem avisa.
    fn update(&mut self, (): (), context: &ComponentContext<Self>) {
        if self.open.borrow().is_none() {
            forget();
            context
                .input()
                .on_event
                .call(Happening::Failed(MISSING.to_owned()));
        }
    }

    fn input_changed(&mut self, input: &WebInput, _: &ComponentContext<Self>) {
        if self.look.replace(input.look) != input.look
            && let Some(open) = &*self.open.borrow()
        {
            _ = scheme(&open.web, input.look);
            if !input.shown.is_site() {
                _ = open.web.reload();
            }
        }
    }

    fn view(&self, input: &WebInput, _: &mut ViewContext<Self>) -> View {
        let (open, look) = (Rc::clone(&self.open), Rc::clone(&self.look));
        let WebInput {
            serial,
            shown,
            on_event,
            ..
        } = input.clone();
        windows_webview::webview_result(move |web: Result<WebView, IntegrationError>| {
            forget();
            let failed = match web {
                Ok(web) => match start(&web, serial, &shown, &look, &on_event) {
                    Ok(events) => {
                        if shown.is_site() {
                            PAGES.with_borrow_mut(|pages| pages.insert(serial, web.clone()));
                        }
                        let started = web.navigate(&shown.start());
                        open.replace(Some(Open { web, _events: events }));
                        started.err().map(|error| error.to_string())
                    }
                    Err(error) => Some(error),
                },
                Err(IntegrationError::Unavailable) => return,
                Err(IntegrationError::Native(code)) => {
                    crate::agent::log::log(format!("Visor não abriu: erro {code:#010x}"));
                    Some(MISSING.to_owned())
                }
            };
            if let Some(reason) = failed {
                on_event.call(Happening::Failed(reason));
            }
        })
    }
}

const MISSING: &str = "O Visor precisa do WebView2, da Microsoft, que não foi encontrado neste Windows. \
    Instale-o pelo site da Microsoft ou abra o conteúdo fora do app";

fn scheme(web: &WebView, look: Look) -> windows_webview::Result<()> {
    web.profile()?.set_preferred_color_scheme(if look.dark {
        PreferredColorScheme::Dark
    } else {
        PreferredColorScheme::Light
    })
}

/// Prepara o controle antes da primeira página.
fn start(
    web: &WebView,
    serial: u64,
    shown: &Shown,
    look: &Rc<Cell<Look>>,
    on_event: &Callback<Happening>,
) -> Result<Vec<EventRegistration>, String> {
    // Com outra pasta, ele também teria outros argumentos, e o conteúdo poderia alcançar a rede.
    let place = web.profile().map_err(|error| error.to_string())?.path();
    let expected = folder(shown);
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    if !lower(Path::new(&place)).starts_with(&lower(&expected)) {
        return Err("O Visor não abriu no perfil dele, e o conteúdo não foi mostrado".to_owned());
    }
    events(web, serial, shown, look, on_event).map_err(|error| error.to_string())
}

fn events(
    web: &WebView,
    serial: u64,
    shown: &Shown,
    look: &Rc<Cell<Look>>,
    on_event: &Callback<Happening>,
) -> windows_webview::Result<Vec<EventRegistration>> {
    let settings = web.settings()?;
    settings.set_status_bar_enabled(false)?;
    settings.set_dev_tools_enabled(false)?;
    settings.set_host_objects_allowed(false)?;
    settings.set_general_autofill_enabled(false)?;
    settings.set_password_autosave_enabled(false)?;
    // O app diz com as palavras dele o que deu errado.
    settings.set_built_in_error_page_enabled(false)?;
    scheme(web, look.get())?;
    web.add_script_to_execute_on_document_created(KEYS, |_| {})?;
    if let Some(folder) = shown.folder() {
        let host = FILES.trim_start_matches("https://").trim_end_matches('/');
        let folder = folder.to_string_lossy();
        web.set_virtual_host_name_to_folder_mapping(host, &folder, HostResourceAccessKind::DenyCors)?;
    }

    let mut events = Vec::new();
    // A navegação que nós cancelamos também termina, como se tivesse falhado.
    let refused = Rc::new(Cell::new(None));
    if !shown.is_site() {
        for place in [APP, PAGE] {
            let (shown, look) = (shown.clone(), Rc::clone(look));
            events.push(
                web.on_web_resource_requested(&format!("{place}*"), move |request| {
                    Some(match reply(&shown, look.get(), &request.uri()) {
                        Some(reply) => WebResourceResponse::new(reply.body)
                            .content_type(reply.kind)
                            .header("Content-Security-Policy", reply.rules)
                            .header("X-Content-Type-Options", "nosniff")
                            .header("Cache-Control", "no-store"),
                        None => WebResourceResponse::new("").status(404, "Not Found"),
                    })
                })?,
            );
        }
    }
    let (content, event, cancelled) = (shown.clone(), on_event.clone(), Rc::clone(&refused));
    events.push(web.on_navigation_starting(move |navigation| {
        let address = navigation.uri();
        let guarded = content.is_browser() && !lets(serial, &address);
        if content.allows(&address) && !guarded {
            DOWNLOADED.set(false);
            event.call(Happening::Loading(address));
            return;
        }
        cancelled.set(Some(navigation.navigation_id()));
        _ = navigation.set_cancel(true);
        if guarded {
            event.call(Happening::Refused(format!(
                "A página quis ir a {address}, em um site que você ainda não permitiu ao Claude"
            )));
            return;
        }
        if navigation.is_user_initiated() && is_site(&address) {
            event.call(Happening::Follow(address));
        }
    })?);
    let (event, cancelled) = (on_event.clone(), Rc::clone(&refused));
    events.push(web.on_navigation_completed(move |navigation| {
        let ours = cancelled.take() == Some(navigation.navigation_id()) || DOWNLOADED.take();
        event.call(if navigation.is_success() || ours {
            Happening::Loaded
        } else {
            Happening::Failed("Não foi possível abrir a página. Confira o endereço e a conexão".to_owned())
        });
    })?);
    let (content, event, same) = (shown.clone(), on_event.clone(), web.clone());
    events.push(web.on_new_window_requested(move |window| {
        _ = window.set_handled(true);
        let address = window.uri();
        // Sem um clique, é uma janela que ninguém pediu.
        if window.is_user_initiated() && is_site(&address) {
            // A do Claude é uma só, e a janela nova levaria a página para fora do alcance dele.
            if content.is_browser() {
                _ = same.navigate(&address);
            } else {
                event.call(Happening::Follow(address));
            }
        }
    })?);
    events.push(web.on_permission_requested(|request| _ = request.set_state(PermissionState::Deny))?);
    let event = on_event.clone();
    events.push(web.on_download_starting(move |download| {
        _ = download.set_cancel(true);
        _ = download.set_handled(true);
        DOWNLOADED.set(true);
        let reason = "O Visor não baixa arquivos. Para baixar este, abra a página no navegador";
        event.call(Happening::Refused(reason.to_owned()));
    })?);
    let event = on_event.clone();
    events.push(web.on_contains_fullscreen_element_changed(move |full| event.call(Happening::Full(full)))?);
    if shown.is_site() {
        let (event, page) = (on_event.clone(), web.clone());
        events.push(web.on_document_title_changed(move |title| {
            let address = page.source();
            if is_site(&address) {
                event.call(Happening::Titled(title, address));
            }
        })?);
    }
    let event = on_event.clone();
    let title = shown.title();
    events.push(web.on_web_message_received(move |message| {
        match message.try_web_message_as_string().as_deref() {
            Ok(CLOSE) => event.call(Happening::Leave),
            Ok(name @ ("nova aba" | "fechar aba" | "outra aba" | "aba anterior")) if holds_control() => {
                event.call(Happening::Tab(match name {
                    "nova aba" => TabKey::New,
                    "fechar aba" => TabKey::Close,
                    name => TabKey::Next(name == "aba anterior"),
                }));
            }
            Ok(FAILED) => event.call(Happening::Failed(format!(
                "Não foi possível mostrar {title}: o formato não é conhecido ou o arquivo está incompleto"
            ))),
            _ => {}
        }
    })?);
    let event = on_event.clone();
    events.push(web.on_process_failed(move |process| {
        use ProcessFailedKind::{BrowserProcessExited, RenderProcessExited};
        if matches!(process.kind(), BrowserProcessExited | RenderProcessExited) {
            event.call(Happening::Failed("O conteúdo parou de responder".to_owned()));
        }
    })?);
    Ok(events)
}

/// Aonde uma página do Claude pode ir.
#[derive(Default)]
struct Guard {
    sites: Vec<String>,
    /// É ele quem a usa agora; o usuário vai aonde quiser.
    driving: bool,
}

/// Se a página da aba pode ir ao endereço.
fn lets(serial: u64, address: &str) -> bool {
    GUARDS.with_borrow(|guards| {
        guards.get(&serial).is_none_or(|guard| {
            !guard.driving || address == "about:blank" || browser::may_go(address, &guard.sites)
        })
    })
}

/// Diz de quais abas o Claude está usando a página. As que ele não tem mais são esquecidas.
pub fn drive(tabs: impl Iterator<Item = (u64, bool)>) {
    GUARDS.with_borrow_mut(|guards| {
        let mut old = std::mem::take(guards);
        guards.extend(tabs.map(|(serial, driving)| {
            let sites = old.remove(&serial).unwrap_or_default().sites;
            (serial, Guard { sites, driving })
        }));
    });
}

/// Os sites aonde a página da aba pode ir a partir de agora.
pub fn allow(serial: u64, sites: Vec<String>) {
    let guard = Guard { sites, driving: true };
    GUARDS.with_borrow_mut(|guards| guards.insert(serial, guard));
}

fn page(serial: u64) -> Option<WebView> {
    PAGES.with_borrow(|pages| pages.get(&serial).cloned())
}

/// Onde a página da aba está.
pub fn address(serial: u64) -> Option<String> {
    let address = page(serial)?.source();
    is_site(&address).then_some(address)
}

pub fn go(serial: u64, address: &str) {
    if let Some(page) = page(serial) {
        _ = page.navigate(address);
    }
}

pub fn back(serial: u64) {
    if let Some(page) = page(serial) {
        _ = page.go_back();
    }
}

pub fn reload(serial: u64) {
    if let Some(page) = page(serial) {
        _ = page.reload();
    }
}

/// Chama uma função do protocolo de depuração na página da aba.
pub fn call(serial: u64, method: &str, params: &Value, done: impl FnOnce(Result<Value, String>) + 'static) {
    let Some(web) = page(serial) else {
        return done(Err("A página ainda não abriu".to_owned()));
    };
    let done = Rc::new(Cell::new(Some(done)));
    let later = Rc::clone(&done);
    let asked = web.call_dev_tools_protocol_method(method, &params.to_string(), move |answer| {
        let answer = answer.map_err(|error| error.to_string());
        let answer = answer.and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()));
        if let Some(done) = later.take() {
            done(answer);
        }
    });
    if let Err(error) = asked
        && let Some(done) = done.take()
    {
        done(Err(error.to_string()));
    }
}

thread_local! {
    /// Os controles das abas que mostram sites.
    static PAGES: RefCell<HashMap<u64, WebView>> = RefCell::default();
    static GUARDS: RefCell<HashMap<u64, Guard>> = RefCell::default();
    /// Um arquivo a baixar encerra a navegação que o pediu.
    static DOWNLOADED: Cell<bool> = const { Cell::new(false) };
}
