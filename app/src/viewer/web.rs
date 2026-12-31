//! O controle do Windows que desenha o Visor, o WebView2: abre o que foi pedido e recusa o resto.

use super::{APP, FILES, Look, OFFLINE, ONLINE, PAGE, Shown, reply};
use crate::agent::config::Paths;
use crate::content::Kind;
use crate::markdown::is_site;
use std::cell::{Cell, RefCell};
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
/// `Esc` fecha o Visor também com o foco dentro da página, a menos que ela o use.
const KEYS: &str = r#"if (window === top) addEventListener("keydown", (event) => {
  if (event.key === "Escape" && !event.defaultPrevented && !document.fullscreenElement)
    window.chrome.webview.postMessage("fechar");
});"#;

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
    Close,
}

/// A pasta dos dados: um perfil para os sites e outro, sem rede, para o conteúdo do computador.
fn folder(online: bool) -> PathBuf {
    root().join(if online { "web" } else { "local" })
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

fn prepare(online: bool, look: Look, own_page: bool) {
    let set = |name, value: Option<&std::ffi::OsStr>| {
        // SAFETY: no Windows, mudar o ambiente é seguro com outras threads.
        unsafe {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    };
    set(FOLDER, Some(folder(online).as_os_str()));
    set(ARGUMENTS, Some(if online { ONLINE } else { OFFLINE }.as_ref()));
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
    /// Descartar o timer o cancelaria.
    _timer: Option<ComponentTimer>,
}

struct Open {
    web: WebView,
    _events: Vec<EventRegistration>,
}

#[derive(Clone, PartialEq)]
pub struct WebInput {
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
        prepare(
            input.shown.is_site(),
            input.look,
            !input.shown.is_site() && !is_page,
        );
        Self {
            open: Rc::default(),
            look: Rc::new(Cell::new(input.look)),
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
        let WebInput { shown, on_event, .. } = input.clone();
        windows_webview::webview_result(move |web: Result<WebView, IntegrationError>| {
            forget();
            let failed = match web {
                Ok(web) => match start(&web, &shown, &look, &on_event) {
                    Ok(events) => {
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
    shown: &Shown,
    look: &Rc<Cell<Look>>,
    on_event: &Callback<Happening>,
) -> Result<Vec<EventRegistration>, String> {
    // Com outra pasta, ele também teria outros argumentos, e o conteúdo poderia alcançar a rede.
    let place = web.profile().map_err(|error| error.to_string())?.path();
    let expected = folder(shown.is_site());
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    if !lower(Path::new(&place)).starts_with(&lower(&expected)) {
        return Err("O Visor não abriu no perfil dele, e o conteúdo não foi mostrado".to_owned());
    }
    events(web, shown, look, on_event).map_err(|error| error.to_string())
}

fn events(
    web: &WebView,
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
        if content.allows(&address) {
            DOWNLOADED.set(false);
            event.call(Happening::Loading(address));
            return;
        }
        cancelled.set(Some(navigation.navigation_id()));
        _ = navigation.set_cancel(true);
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
            if content.is_site() {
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
    let event = on_event.clone();
    let title = shown.title();
    events.push(web.on_web_message_received(move |message| {
        match message.try_web_message_as_string().as_deref() {
            Ok(CLOSE) => event.call(Happening::Close),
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

thread_local! {
    /// Um arquivo a baixar encerra a navegação que o pediu.
    static DOWNLOADED: Cell<bool> = const { Cell::new(false) };
}
