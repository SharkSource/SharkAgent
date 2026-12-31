//! O painel do Visor: as abas dele, o que cada uma mostra e quanto ele ocupa.
//!
//! Cada conversa tem as suas abas. As que não estão à vista continuam vivas, até certo número; a do
//! Claude só é usada quando está na tela.

use super::{Commands, Page, State};
use crate::agent::browser;
use crate::content::Kind;
use crate::protocol::{Command, PageAsk, PageReply, PageState, PageTrouble};
use crate::viewer::Shown;
use crate::viewer::web::{Happening, TabKey};
use reqwest::Url;
use serde_json::{Value, json};

/// Largura do painel e o mínimo que ele deixa para a conversa.
const WIDTH: (f64, f64) = (360.0, 720.0);
const CONVERSATION: f64 = 400.0;
/// Quantas abas ficam vivas. As outras são recarregadas quando voltam à vista.
const AWAKE: usize = 8;
/// Onde se procura o que não é um endereço.
const SEARCH: &str = "https://www.google.com/search";

/// Uma aba.
#[derive(Debug, Clone, PartialEq)]
pub struct Viewer {
    pub shown: Shown,
    /// Outro número, outro controle: nada de um conteúdo passa para o seguinte.
    pub serial: u64,
    /// A conversa em que ela foi aberta.
    owner: Page,
    /// Quando esteve à vista pela última vez: a maior de cada conversa é a que aparece.
    used: u64,
    /// Fechada para poupar memória; volta ao ser escolhida.
    pub asleep: bool,
    /// Um vídeo do conteúdo pediu a tela inteira.
    pub cinema: bool,
    /// Imagem, vídeo e áudio já aparecem na conversa: o Visor só os mostra em tela inteira.
    pub whole: bool,
    /// O título da página, se ela tiver um.
    title: String,
    /// O endereço em que se está, se for um site.
    pub address: String,
    /// O que o usuário escreve no lugar dele.
    pub typed: Option<String>,
    pub loading: bool,
    /// Não há o que mostrar, e o motivo.
    pub problem: Option<String>,
    /// Algo foi recusado, mas o conteúdo continua.
    pub refused: Option<String>,
    /// Quem mexe na página agora, se ela é do navegador do Claude.
    pub driver: Driver,
    /// Já foi a algum endereço.
    begun: bool,
    /// O que foi recusado e o Claude ainda não sabe.
    news: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Driver {
    /// O usuário, sem ninguém para lhe pedir a página.
    User,
    Claude,
    /// O usuário a assumiu enquanto o Claude a usava.
    Taken,
}

/// Algo que só a página aberta na aba `serial` pode fazer.
#[derive(Debug, Clone, PartialEq)]
pub struct Errand {
    pub serial: u64,
    pub task: Task,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Task {
    /// Os sites aonde a do Claude pode ir a partir de agora.
    Allow(Vec<String>),
    Go(String),
    Back,
    Reload,
    /// Um pedido do Claude; a resposta volta ao agente.
    Call {
        session_id: String,
        id: u64,
        method: String,
        params: Value,
    },
}

impl Viewer {
    fn new(shown: Shown, serial: u64, owner: Page) -> Self {
        let problem = match &shown {
            Shown::File { found, .. } if !found.has_view() => Some("O Visor não mostra este tipo de arquivo"),
            _ => None,
        };
        let address = match &shown {
            Shown::Site(address) | Shown::Browser { address, .. } => address.clone(),
            _ => String::new(),
        };
        let mut viewer = Self {
            address,
            loading: false,
            problem: problem.map(str::to_owned),
            serial,
            owner,
            used: serial,
            asleep: false,
            cinema: false,
            whole: matches!(
                &shown,
                Shown::File { found, .. } if matches!(found.kind, Kind::Image | Kind::Video | Kind::Audio)
            ),
            title: String::new(),
            typed: None,
            refused: None,
            driver: Driver::User,
            begun: false,
            news: None,
            shown,
        };
        let plays = matches!(&viewer.shown, Shown::File { found, .. } if found.plays);
        viewer.loading = !plays && viewer.has_page();
        viewer
    }

    /// O mesmo conteúdo, de onde está, em outro controle.
    fn again(&self, serial: u64) -> Self {
        let shown = match &self.shown {
            Shown::Site(_) => Shown::Site(self.address.clone()),
            Shown::Browser { session_id, .. } => Shown::Browser {
                session_id: session_id.clone(),
                address: self.address.clone(),
            },
            other => other.clone(),
        };
        let title = self.title.clone();
        Self {
            title,
            ..Self::new(shown, serial, self.owner.clone())
        }
    }

    /// Uma aba nova, ainda sem endereço.
    pub fn is_blank(&self) -> bool {
        matches!(&self.shown, Shown::Site(address) if address.is_empty())
    }

    /// Precisa de um controle só seu.
    fn has_page(&self) -> bool {
        self.problem.is_none() && !self.is_blank() && self.shown != Shown::Changes
    }

    pub fn fills_screen(&self) -> bool {
        self.cinema || (self.whole && self.problem.is_none())
    }

    /// O nome dela na faixa.
    pub fn name(&self) -> String {
        if self.is_blank() {
            "Nova aba".to_owned()
        } else if !self.title.is_empty() {
            self.title.clone()
        } else if self.shown.is_site() {
            browser::site_of(&self.address).unwrap_or_else(|| self.address.clone())
        } else {
            self.shown.title()
        }
    }

    fn belongs_to(&self, id: &str) -> bool {
        matches!(&self.shown, Shown::Browser { session_id, .. } if session_id == id)
    }
}

/// O endereço que o usuário quis dizer, ou a busca pelo que escreveu.
fn destination(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let word = !text.contains(char::is_whitespace);
    let host = text.split(['/', ':', '?']).next().unwrap_or_default();
    if word && (text.contains("://") || host.contains('.') || host.eq_ignore_ascii_case("localhost")) {
        return browser::address(text).ok().map(String::from);
    }
    let search = Url::parse_with_params(SEARCH, [("q", text)]);
    search.ok().map(String::from)
}

impl State {
    fn next_serial(&mut self) -> u64 {
        self.viewed += 1;
        self.viewed
    }

    /// Mostra o conteúdo em uma aba nova, ou na que já o tem.
    pub fn show_in_viewer(&mut self, shown: Shown) {
        self.tucked = false;
        self.viewers.retain(|viewer| !viewer.whole);
        let path = |shown: &Shown| match shown {
            Shown::File { found, .. } => Some(found.path.clone()),
            _ => None,
        };
        let ours = |viewer: &Viewer| viewer.owner == self.page;
        let same = self.viewers.iter().position(|viewer| {
            let there = match (&viewer.shown, &shown) {
                (Shown::Site(_), Shown::Site(address)) => viewer.address == *address,
                (old @ Shown::File { .. }, new) => path(old) == path(new),
                (old, new) => old == new,
            };
            ours(viewer) && there && viewer.problem.is_none()
        });
        if let Some(at) = same
            && path(&shown).is_none()
        {
            return self.select_tab(self.viewers[at].serial);
        }
        let serial = self.next_serial();
        let viewer = Viewer::new(shown, serial, self.page.clone());
        // Um arquivo pode ter mudado desde então: é lido de novo, na mesma aba.
        if let Some(at) = same {
            self.viewers[at] = viewer;
        } else {
            let current = self.active();
            let at = self
                .viewers
                .iter()
                .position(|viewer| Some(viewer.serial) == current);
            self.viewers
                .insert(at.map_or(self.viewers.len(), |at| at + 1), viewer);
        }
        self.rest();
    }

    /// A aba que esta tela mostraria, mesmo com o painel escondido.
    fn active(&self) -> Option<u64> {
        let ours = self.viewers.iter().filter(|viewer| viewer.owner == self.page);
        ours.max_by_key(|viewer| viewer.used).map(|viewer| viewer.serial)
    }

    /// A aba à vista.
    pub fn viewer(&self) -> Option<&Viewer> {
        let active = self.active().filter(|_| !self.tucked)?;
        self.viewers.iter().find(|viewer| viewer.serial == active)
    }

    fn viewer_mut(&mut self) -> Option<&mut Viewer> {
        let active = self.active().filter(|_| !self.tucked)?;
        self.tab_mut(active)
    }

    fn tab_mut(&mut self, serial: u64) -> Option<&mut Viewer> {
        self.viewers.iter_mut().find(|viewer| viewer.serial == serial)
    }

    /// As abas da conversa na tela. O que ocupa a tela inteira não é uma.
    pub fn tabs(&self) -> impl Iterator<Item = &Viewer> {
        let ours = self.viewers.iter().filter(|viewer| viewer.owner == self.page);
        ours.filter(|viewer| !(viewer.whole && viewer.problem.is_none()))
    }

    pub fn select_tab(&mut self, serial: u64) {
        let used = self.next_serial();
        if let Some(viewer) = self.tab_mut(serial) {
            if viewer.asleep {
                *viewer = viewer.again(used);
            }
            viewer.used = used;
        }
        self.rest();
    }

    /// Adormece as abas que não são vistas há mais tempo, se houver demais.
    fn rest(&mut self) {
        let shown = self.active();
        loop {
            let awake = self.viewers.iter_mut();
            let awake =
                awake.filter(|viewer| !viewer.asleep && !viewer.is_blank() && viewer.shown != Shown::Changes);
            let mut awake: Vec<_> = awake.collect();
            if awake.len() <= AWAKE {
                return;
            }
            awake.retain(|viewer| Some(viewer.serial) != shown && viewer.driver == Driver::User);
            match awake.into_iter().min_by_key(|viewer| viewer.used) {
                Some(viewer) => (viewer.asleep, viewer.loading) = (true, false),
                None => return,
            }
        }
    }

    /// Abre uma aba vazia, à espera de um endereço.
    pub fn new_tab(&mut self) {
        self.show_in_viewer(Shown::Site(String::new()));
    }

    pub fn close_tab(&mut self, serial: u64) {
        self.viewers.retain(|viewer| viewer.serial != serial);
        if self.active().is_none() {
            (self.viewer_full, self.tucked) = (false, false);
        }
        self.refresh_page();
    }

    /// Fecha a aba à vista.
    pub fn close_this_tab(&mut self) {
        if let Some(serial) = self.viewer().map(|viewer| viewer.serial) {
            self.close_tab(serial);
        }
    }

    /// Vai para a aba ao lado, dando a volta nas pontas.
    pub fn next_tab(&mut self, back: bool) {
        let tabs: Vec<_> = self.tabs().map(|viewer| viewer.serial).collect();
        let here = tabs.iter().position(|serial| Some(*serial) == self.active());
        if let Some(at) = here.filter(|_| !self.tucked) {
            let step = if back { tabs.len() - 1 } else { 1 };
            self.select_tab(tabs[(at + step) % tabs.len()]);
        }
    }

    /// Com outra tela à vista, a aba dela pode ter sido adormecida.
    pub(super) fn refresh_page(&mut self) {
        if let Some(serial) = self.active() {
            self.select_tab(serial);
        }
    }

    /// Mostra ou esconde o painel. As abas continuam onde estão.
    pub fn toggle_viewer(&mut self) {
        if self.active().is_none() {
            self.new_tab();
        } else {
            self.tucked = !self.tucked;
        }
    }

    /// Volta à página do Claude, que a espera.
    pub fn show_page(&mut self) {
        self.tucked = false;
        let here = self.current().map(|current| current.item.session_id.clone());
        if let Some(serial) = here.and_then(|id| self.page_of(&id).map(|page| page.serial)) {
            self.select_tab(serial);
        }
    }

    pub fn close_viewers(&mut self) {
        self.viewers.clear();
        (self.viewer_full, self.tucked) = (false, false);
    }

    /// A conversa acabou, e com ela as suas abas.
    pub(super) fn drop_tabs(&mut self, page: &Page) {
        self.viewers.retain(|viewer| viewer.owner != *page);
    }

    /// A conversa nova começou, e as abas abertas nela vão junto.
    pub(super) fn move_tabs(&mut self, session_id: &str) {
        for viewer in &mut self.viewers {
            if viewer.owner == Page::New {
                viewer.owner = Page::Conversation(session_id.to_owned());
            }
        }
    }

    /// O que `Esc` faria no painel; nada em um site, que se fecha pela aba.
    pub fn can_leave_viewer(&self) -> bool {
        self.viewer()
            .is_some_and(|viewer| self.viewer_full || viewer.fills_screen() || !viewer.shown.is_site())
    }

    pub fn leave_viewer(&mut self) {
        let full = self.viewer_full;
        let Some(viewer) = self.viewer_mut() else {
            return;
        };
        if viewer.cinema {
            viewer.cinema = false;
        } else if viewer.whole {
            self.close_this_tab();
        } else if full {
            self.viewer_full = false;
        } else if !viewer.shown.is_site() {
            self.close_this_tab();
        }
    }

    pub fn widen_viewer(&mut self) {
        if let Some(viewer) = self.viewer_mut() {
            // Do cinema também se sai por aqui.
            let cinema = std::mem::take(&mut viewer.cinema);
            self.viewer_full = !(self.viewer_full || cinema);
        }
    }

    /// Carrega de novo o que está à vista.
    pub fn reload_viewer(&mut self) {
        let serial = self.next_serial();
        let Some(viewer) = self.viewer_mut() else {
            return;
        };
        if viewer.problem.is_none() && viewer.shown.is_site() {
            let serial = viewer.serial;
            self.errands.push(Errand {
                serial,
                task: Task::Reload,
            });
        } else {
            *viewer = viewer.again(serial);
        }
    }

    pub fn page_back(&mut self) {
        if let Some(serial) = self.viewer().map(|viewer| viewer.serial) {
            self.errands.push(Errand {
                serial,
                task: Task::Back,
            });
        }
    }

    /// O usuário escreve no endereço; nada desfaz o que ele escreveu.
    pub fn type_address(&mut self, text: Option<String>) {
        if let Some(viewer) = self.viewer_mut() {
            viewer.typed = text.filter(|text| *text != viewer.address);
        }
    }

    /// Vai ao endereço escrito.
    pub fn visit(&mut self) {
        let next = self.next_serial();
        let Some(viewer) = self.viewer_mut() else {
            return;
        };
        let text = viewer.typed.clone().unwrap_or_else(|| viewer.address.clone());
        if viewer.driver == Driver::Claude || text.trim().is_empty() {
            return;
        }
        let Some(address) = destination(&text) else {
            viewer.refused =
                Some("Este endereço não abre aqui. O Visor abre endereços http e https".to_owned());
            return;
        };
        if viewer.is_blank() || viewer.problem.is_some() {
            viewer.address = address;
            if viewer.is_blank() {
                viewer.shown = Shown::Site(viewer.address.clone());
            }
            *viewer = viewer.again(next);
            viewer.title.clear();
        } else {
            let (serial, task) = (viewer.serial, Task::Go(address));
            self.errands.push(Errand { serial, task });
        }
    }

    /// Algo aconteceu na aba `serial`, que pode já não existir. Devolve o endereço de um link a
    /// seguir.
    pub fn viewer_event(&mut self, serial: u64, happening: Happening) -> Option<String> {
        let seen = self.viewer().is_some_and(|viewer| viewer.serial == serial);
        let viewer = self.tab_mut(serial)?;
        match happening {
            Happening::Loading(address) => {
                viewer.loading = true;
                viewer.begun = true;
                viewer.refused = None;
                if viewer.shown.is_site() {
                    viewer.address = address;
                    viewer.typed = None;
                }
            }
            Happening::Loaded => viewer.loading = false,
            Happening::Titled(title, address) if viewer.shown.is_site() => {
                viewer.title = title;
                viewer.address = address;
            }
            Happening::Titled(..) => {}
            Happening::Failed(reason) => {
                viewer.loading = false;
                viewer.cinema = false;
                viewer.problem = Some(reason);
            }
            Happening::Refused(reason) => {
                viewer.news = Some(reason.clone());
                viewer.refused = Some(reason);
            }
            // Uma aba escondida não toma a tela.
            Happening::Full(cinema) => viewer.cinema = cinema && seen,
            Happening::Leave if seen => self.leave_viewer(),
            Happening::Tab(key) if seen => match key {
                TabKey::New => self.new_tab(),
                TabKey::Close => self.close_tab(serial),
                TabKey::Next(back) => self.next_tab(back),
            },
            Happening::Leave | Happening::Tab(_) => {}
            Happening::Follow(address) => return Some(address),
        }
        None
    }

    fn is_on_screen(&self, session_id: &str) -> bool {
        matches!(&self.page, Page::Conversation(id) if id == session_id)
    }

    /// A página que esta conversa abriu.
    fn page_of(&mut self, session_id: &str) -> Option<&mut Viewer> {
        self.viewers
            .iter_mut()
            .find(|viewer| viewer.belongs_to(session_id))
    }

    /// O Claude pede algo à página dele. O que só ela pode fazer entra em `errands`.
    pub(super) fn page_ask(
        &mut self,
        session_id: String,
        id: u64,
        sites: Vec<String>,
        ask: PageAsk,
    ) -> Commands {
        let reply = |reply: PageReply| {
            vec![Command::PageReply {
                session_id: session_id.clone(),
                id,
                reply,
            }]
        };
        let here = self.is_on_screen(&session_id);
        if here {
            // Quando ele volta a usá-la, ela vem à frente. Se depois o usuário olhar outra aba, ele
            // espera.
            let page = self.page_of(&session_id);
            match page.map(|page| (page.serial, page.driver, page.problem.is_some())) {
                Some((serial, _, true)) if matches!(ask, PageAsk::Open(_)) => self.close_tab(serial),
                Some((serial, Driver::User, _)) => {
                    self.tucked = false;
                    self.select_tab(serial);
                }
                _ => {}
            }
        }
        if let PageAsk::Open(address) = &ask
            && here
            && self.page_of(&session_id).is_none()
        {
            self.show_in_viewer(Shown::Browser {
                session_id: session_id.clone(),
                address: address.clone(),
            });
        }
        let seen = here && self.viewer().is_none_or(|viewer| viewer.belongs_to(&session_id));
        let exists = self.page_of(&session_id).is_some();
        let away = !here || (exists && (!seen || self.tucked));
        if let Some(conversation) = self.open.get_mut(&session_id) {
            conversation.wanted = away;
        }
        if away {
            return reply(Err(PageTrouble::Away));
        }
        let Some(page) = self.page_of(&session_id) else {
            return reply(Err(PageTrouble::Closed));
        };
        if page.driver == Driver::Taken {
            return reply(Err(PageTrouble::Held));
        }
        page.driver = Driver::Claude;
        if let Some(problem) = &page.problem {
            return reply(Err(PageTrouble::Failed(problem.clone())));
        }
        let serial = page.serial;
        let (task, replies) = match ask {
            PageAsk::Look => {
                let state = PageState {
                    address: page.address.clone(),
                    loading: page.loading,
                    refused: page.news.take(),
                };
                return reply(Ok(json!(state)));
            }
            // Aberta agora, já vai para lá sozinha.
            PageAsk::Open(address) if !page.begun && page.address == address => {
                (None, reply(Ok(Value::Null)))
            }
            // O controle ainda está abrindo.
            _ if !page.begun => return reply(Err(PageTrouble::Away)),
            PageAsk::Open(address) => {
                page.news = None;
                (Some(Task::Go(address)), reply(Ok(Value::Null)))
            }
            PageAsk::Call { method, params } => {
                let session_id = session_id.clone();
                let call = Task::Call {
                    session_id,
                    id,
                    method,
                    params,
                };
                (Some(call), Vec::new())
            }
        };
        let tasks = [Some(Task::Allow(sites)), task].into_iter().flatten();
        self.errands.extend(tasks.map(|task| Errand { serial, task }));
        replies
    }

    /// Um site pode mudar de endereço sem carregar outra página.
    pub fn page_moved(&mut self, serial: u64, address: String) {
        if let Some(viewer) = self.tab_mut(serial) {
            viewer.address = address;
        }
    }

    /// O usuário assume a página à vista, ou a devolve ao Claude.
    pub fn hold_page(&mut self, held: bool) -> Commands {
        let Some(Shown::Browser { session_id, .. }) = self.viewer().map(|viewer| &viewer.shown) else {
            return Vec::new();
        };
        let session_id = session_id.clone();
        // Se a resposta já acabou, não há a quem devolver: ela fica livre.
        let busy = self.open.get(&session_id).is_some_and(|open| open.busy);
        if let Some(viewer) = self.viewer_mut() {
            viewer.driver = match held {
                true => Driver::Taken,
                false if busy => Driver::Claude,
                false => Driver::User,
            };
        }
        vec![Command::HoldPage { session_id, held }]
    }

    /// A resposta acabou: a página é do usuário até o Claude voltar a usá-la.
    pub(super) fn free_page(&mut self, session_id: &str) {
        if let Some(page) = self.page_of(session_id)
            && page.driver == Driver::Claude
        {
            page.driver = Driver::User;
        }
    }

    /// Uma mensagem do usuário devolve a página que ele assumiu.
    pub(super) fn return_page(&mut self, session_id: &str) -> Commands {
        match self.page_of(session_id) {
            Some(page) if page.driver == Driver::Taken => {
                page.driver = Driver::User;
                vec![Command::HoldPage {
                    session_id: session_id.to_owned(),
                    held: false,
                }]
            }
            _ => Vec::new(),
        }
    }

    /// O Claude espera a página dele voltar à vista.
    pub fn is_page_wanted(&self) -> bool {
        self.current().is_some_and(|conversation| conversation.wanted)
    }

    /// A janela precisa ocupar a tela inteira.
    pub fn is_whole_screen(&self) -> bool {
        self.viewer().is_some_and(Viewer::fills_screen)
    }

    /// Quanto o Visor ocupa de `available`, a largura à direita da lateral; tudo, se for ocupar a
    /// janela ou se não sobrar espaço para a conversa.
    pub fn viewer_width(&self, available: f64) -> Option<f64> {
        let viewer = self.viewer()?;
        let width = (available * 0.45).round().clamp(WIDTH.0, WIDTH.1);
        let beside = !self.viewer_full && !viewer.fills_screen() && available - width >= CONVERSATION;
        Some(if beside { width } else { f64::INFINITY })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::Found;

    fn site(address: &str) -> Shown {
        Shown::Site(address.to_owned())
    }

    fn code(text: &str) -> Shown {
        Shown::Code {
            language: "rs".into(),
            text: text.into(),
        }
    }

    fn names(state: &State) -> Vec<String> {
        state.tabs().map(Viewer::name).collect()
    }

    #[test]
    fn each_content_opens_in_its_tab() {
        let mut state = State::new(r"C:\loja".into());
        state.show_in_viewer(site("https://x.dev/"));
        let first = state.viewer().cloned().unwrap();
        assert!(first.loading);
        state.show_in_viewer(code("fn a() {}"));
        let second = state.viewer().cloned().unwrap();
        assert_ne!(second.serial, first.serial);
        // O que chega de uma não mexe na outra.
        let title = |title: &str| Happening::Titled(title.into(), "https://x.dev/b".into());
        state.viewer_event(first.serial, title("Início"));
        state.viewer_event(first.serial, Happening::Full(true));
        state.viewer_event(first.serial, Happening::Leave);
        assert_eq!(state.viewer(), Some(&second));
        assert_eq!(names(&state), ["Início", "rs"]);
        // Os mesmos endereço e trecho voltam à aba que já os tem.
        state.show_in_viewer(site("https://x.dev/b"));
        assert_eq!(state.viewer().unwrap().serial, first.serial);
        state.show_in_viewer(code("fn a() {}"));
        assert_eq!(state.viewer().unwrap().serial, second.serial);
        // A nova entra ao lado da que estava à vista.
        state.select_tab(first.serial);
        state.show_in_viewer(site("https://y.io"));
        assert_eq!(names(&state), ["Início", "y.io", "rs"]);
        state.next_tab(false);
        state.next_tab(false);
        assert_eq!(state.viewer().unwrap().serial, first.serial, "dá a volta");
        state.next_tab(true);
        assert_eq!(state.viewer().unwrap().serial, second.serial);
        // As teclas apertadas dentro da página; as de uma escondida não valem.
        let key = |key| Happening::Tab(key);
        state.viewer_event(first.serial, key(TabKey::Close));
        assert_eq!(state.tabs().count(), 3);
        state.viewer_event(second.serial, key(TabKey::Next(false)));
        assert_eq!(state.viewer().unwrap().serial, first.serial);
        state.viewer_event(first.serial, key(TabKey::New));
        let blank = state.viewer().unwrap().serial;
        assert_eq!(state.tabs().count(), 4);
        state.viewer_event(blank, key(TabKey::Close));
        assert_eq!(names(&state), ["Início", "y.io", "rs"]);
        // Fechada, volta a que se via antes.
        state.select_tab(first.serial);
        state.select_tab(second.serial);
        state.close_this_tab();
        assert_eq!(state.viewer().unwrap().serial, first.serial);
        let followed = state.viewer_event(first.serial, Happening::Follow("https://z.io".into()));
        assert_eq!(followed.as_deref(), Some("https://z.io"));
    }

    #[test]
    fn each_conversation_has_its_tabs() {
        let conversation = |id: &str| Page::Conversation(id.into());
        let mut state = State::new(r"C:\loja".into());
        state.show_in_viewer(site("https://x.dev"));
        state.move_tabs("s");
        assert!(state.viewer().is_none());
        state.show(conversation("s"));
        assert_eq!(names(&state), ["x.dev"]);
        state.show(conversation("b"));
        assert_eq!(state.viewer_width(1000.0), None);
        state.show_in_viewer(site("https://y.io"));
        state.toggle_viewer();
        assert!(state.viewer().is_none() && state.viewers.len() == 2);
        // Abrir algo mostra o painel de novo.
        state.show_in_viewer(code("a"));
        assert_eq!(names(&state), ["y.io", "rs"]);
        state.show(Page::Settings);
        assert!(state.viewer().is_none());
        state.delete("b".into());
        assert_eq!(state.viewers.len(), 1);
    }

    #[test]
    fn too_many_tabs_sleep_and_wake_where_they_were() {
        let mut state = State::new(r"C:\loja".into());
        for index in 0..AWAKE + 2 {
            state.show_in_viewer(site(&format!("https://{index}.dev")));
        }
        let asleep = |state: &State| state.tabs().filter(|tab| tab.asleep).count();
        assert_eq!((asleep(&state), state.tabs().count()), (2, AWAKE + 2));
        let first = state.tabs().next().cloned().unwrap();
        assert!(first.asleep);
        state.select_tab(first.serial);
        let woken = state.viewer().unwrap();
        assert!(!woken.asleep && woken.serial != first.serial && woken.address == "https://0.dev");
        assert_eq!(asleep(&state), 2);
    }

    #[test]
    fn a_new_tab_goes_where_the_user_writes() {
        let mut state = State::new(r"C:\loja".into());
        state.toggle_viewer();
        assert!(state.viewer().unwrap().is_blank() && !state.viewer().unwrap().loading);
        state.new_tab();
        assert_eq!(names(&state), ["Nova aba"], "uma vazia basta");
        state.visit();
        assert!(state.viewer().unwrap().is_blank());
        state.type_address(Some("localhost:3000/a".into()));
        state.visit();
        let viewer = state.viewer().cloned().unwrap();
        assert_eq!(
            (viewer.address.as_str(), viewer.loading),
            ("http://localhost:3000/a", true)
        );
        // Aberta, a página vai a outro endereço no mesmo controle.
        state.type_address(Some("x.dev".into()));
        state.visit();
        assert_eq!(
            state.errands.pop().unwrap().task,
            Task::Go("https://x.dev/".into())
        );
        assert_eq!(state.viewer().unwrap().serial, viewer.serial);
        state.type_address(Some("file:///C:/a".into()));
        state.visit();
        assert!(state.errands.is_empty() && state.viewer().unwrap().refused.is_some());

        let found = |text: &str| destination(text).unwrap();
        assert_eq!(
            found("preço do dólar"),
            "https://www.google.com/search?q=pre%C3%A7o+do+d%C3%B3lar"
        );
        assert_eq!(found("rust"), "https://www.google.com/search?q=rust");
        assert_eq!(
            found("erro: x.y falhou"),
            "https://www.google.com/search?q=erro%3A+x.y+falhou"
        );
        assert_eq!(found("http://a.b/c d".replace(' ', "").as_str()), "http://a.b/cd");
        assert_eq!(destination("javascript://alert(1)"), None);
        assert_eq!(destination("https://ana:senha@x.dev"), None);
    }

    #[test]
    fn escape_never_closes_a_site() {
        let mut state = State::new(r"C:\loja".into());
        state.show_in_viewer(site("https://x.dev"));
        state.widen_viewer();
        assert!(state.can_leave_viewer());
        state.leave_viewer();
        assert!(!state.viewer_full && !state.can_leave_viewer());
        state.leave_viewer();
        assert_eq!(state.tabs().count(), 1);
        state.show_in_viewer(code("a"));
        state.leave_viewer();
        assert_eq!(names(&state), ["x.dev"]);
    }

    #[test]
    fn a_failed_site_is_tried_again_where_it_stopped() {
        let mut state = State::new(r"C:\loja".into());
        state.show_in_viewer(site("https://x.dev"));
        let serial = state.viewer().unwrap().serial;
        state.viewer_event(serial, Happening::Loading("https://x.dev/a".into()));
        state.viewer_event(serial, Happening::Failed("sem conexão".into()));
        assert!(state.viewer().unwrap().problem.is_some());
        state.reload_viewer();
        let viewer = state.viewer().unwrap();
        assert_eq!(
            (viewer.address.as_str(), &viewer.problem),
            ("https://x.dev/a", &None)
        );
        assert_ne!(viewer.serial, serial);
    }

    #[test]
    fn a_file_the_viewer_cannot_show_says_so() {
        let mut state = State::new(r"C:\loja".into());
        let found = Found {
            path: r"C:\loja\a.docx".into(),
            kind: Kind::Document,
            size: 10,
            plays: false,
        };
        state.show_in_viewer(Shown::File { found, line: None });
        let viewer = state.viewer().unwrap();
        assert!(viewer.problem.is_some() && !viewer.loading);
    }

    #[test]
    fn a_picture_fills_the_screen_and_a_pdf_does_not() {
        let mut state = State::new(r"C:\loja".into());
        let shown = |name: &str, kind| Shown::File {
            found: Found {
                path: format!(r"C:\loja\{name}"),
                kind,
                size: 10,
                plays: false,
            },
            line: None,
        };
        state.show_in_viewer(shown("a.png", Kind::Image));
        assert!(state.is_whole_screen());
        // O aviso de que ela não abriu não precisa da tela inteira.
        let serial = state.viewer().unwrap().serial;
        state.viewer_event(serial, Happening::Failed("x".into()));
        assert!(!state.is_whole_screen());
        // Em tela inteira, a imagem não é uma aba, e a seguinte toma o lugar dela.
        state.show_in_viewer(shown("b.png", Kind::Image));
        assert_eq!((state.viewers.len(), state.tabs().count()), (1, 0));
        state.show_in_viewer(shown("a.pdf", Kind::Pdf));
        state.show_in_viewer(shown("a.pdf", Kind::Pdf));
        assert_eq!(names(&state), ["a.pdf"]);
        assert!(!state.is_whole_screen());
        assert_eq!(state.viewer_width(1000.0), Some(450.0));
    }

    #[test]
    fn leaves_room_for_the_conversation() {
        let mut state = State::new(r"C:\loja".into());
        assert_eq!(state.viewer_width(1000.0), None);
        state.show_in_viewer(site("https://x.dev"));
        assert_eq!(state.viewer_width(1000.0), Some(450.0));
        assert_eq!(state.viewer_width(2000.0), Some(720.0));
        assert_eq!(state.viewer_width(700.0), Some(f64::INFINITY));
        let serial = state.viewer().unwrap().serial;
        state.viewer_event(serial, Happening::Full(true));
        assert_eq!(state.viewer_width(1000.0), Some(f64::INFINITY));
        state.widen_viewer();
        assert_eq!(state.viewer_width(1000.0), Some(450.0));
    }

    /// Uma conversa aberta e na tela.
    fn talking() -> State {
        let mut state = State::new(r"C:\loja".into());
        let item = crate::protocol::ConversationItem {
            session_id: "s".into(),
            ..Default::default()
        };
        state.show(Page::Conversation("s".into()));
        state.event(crate::protocol::Event::History {
            item,
            busy: true,
            entries: Vec::new(),
            status: Default::default(),
        });
        state
    }

    fn asked(state: &mut State, ask: PageAsk) -> Option<PageReply> {
        let commands = state.page_ask("s".into(), 1, vec!["x.dev".into()], ask);
        commands.into_iter().find_map(|command| match command {
            Command::PageReply { reply, .. } => Some(reply),
            _ => None,
        })
    }

    #[test]
    fn claude_only_uses_a_page_the_user_can_see() {
        use super::super::Signal;
        let mut state = talking();
        assert_eq!(asked(&mut state, PageAsk::Look), Some(Err(PageTrouble::Closed)));
        let open = || PageAsk::Open("https://x.dev/".into());
        assert_eq!(asked(&mut state, open()), Some(Ok(Value::Null)));
        assert_eq!(
            state.errands.pop().unwrap().task,
            Task::Allow(vec!["x.dev".into()])
        );
        assert_eq!(state.viewer().unwrap().driver, Driver::Claude);

        // Em outra tela, a página continua viva, mas nada acontece nela.
        let serial = state.viewer().unwrap().serial;
        state.show(Page::Settings);
        assert!(state.viewer().is_none() && state.viewer_width(1000.0).is_none());
        let call = || PageAsk::Call {
            method: "x".into(),
            params: Value::Null,
        };
        assert_eq!(asked(&mut state, call()), Some(Err(PageTrouble::Away)));
        assert!(state.errands.is_empty());
        assert_eq!(state.signal("s"), Signal::Waiting);
        state.show(Page::Conversation("s".into()));
        assert_eq!(state.viewer().unwrap().serial, serial);
        assert_eq!(
            asked(&mut state, call()),
            Some(Err(PageTrouble::Away)),
            "ainda abre"
        );
        state.viewer_event(serial, Happening::Loading("https://x.dev/".into()));
        assert_eq!(asked(&mut state, call()), None);
        assert_eq!(state.signal("s"), Signal::Working);
        assert!(matches!(state.errands.pop().unwrap().task, Task::Call { .. }));

        // Em outra aba, ou com o painel escondido, ele também espera.
        state.show_in_viewer(site("https://y.io"));
        assert_eq!(asked(&mut state, call()), Some(Err(PageTrouble::Away)));
        assert!(state.is_page_wanted());
        state.select_tab(serial);
        state.toggle_viewer();
        assert_eq!(asked(&mut state, call()), Some(Err(PageTrouble::Away)));
        state.toggle_viewer();
        assert_eq!(asked(&mut state, call()), None);
        // Na resposta seguinte, a página dele vem à frente.
        state.next_tab(false);
        state.toggle_viewer();
        state.free_page("s");
        assert_eq!(asked(&mut state, call()), None);
        assert_eq!(state.viewer().unwrap().serial, serial);
        state.close_tab(serial);
        assert_eq!(asked(&mut state, call()), Some(Err(PageTrouble::Closed)));
        assert!(!state.is_page_wanted());
    }

    #[test]
    fn taking_the_page_stops_claude_until_it_is_returned() {
        let mut state = talking();
        asked(&mut state, PageAsk::Open("https://x.dev/".into()));
        state.errands.clear();
        let hold = |held| Command::HoldPage {
            session_id: "s".into(),
            held,
        };
        assert_eq!(state.hold_page(true), [hold(true)]);
        for ask in [PageAsk::Look, PageAsk::Open("https://x.dev/b".into())] {
            assert_eq!(asked(&mut state, ask), Some(Err(PageTrouble::Held)));
        }
        assert!(state.errands.is_empty());
        let end = crate::protocol::Event::TurnEnd {
            session_id: "s".into(),
            ok: true,
        };
        state.event(end.clone());
        assert_eq!(state.viewer().unwrap().driver, Driver::Taken);
        // Escrever ao Claude a devolve.
        assert_eq!(state.return_page("s"), [hold(false)]);
        assert_eq!(state.viewer().unwrap().driver, Driver::User);
        assert!(matches!(asked(&mut state, PageAsk::Look), Some(Ok(_))));
        assert_eq!(state.viewer().unwrap().driver, Driver::Claude);
        state.event(end.clone());
        assert_eq!(state.viewer().unwrap().driver, Driver::User);

        // O botão só a devolve a um Claude que ainda responde.
        state.open.get_mut("s").unwrap().busy = true;
        state.hold_page(true);
        assert_eq!(state.hold_page(false), [hold(false)]);
        assert_eq!(state.viewer().unwrap().driver, Driver::Claude);
        state.hold_page(true);
        state.event(end);
        assert_eq!(state.hold_page(false), [hold(false)]);
        assert_eq!(state.viewer().unwrap().driver, Driver::User);
    }

    #[test]
    fn claude_hears_once_about_what_was_refused() {
        let mut state = talking();
        asked(&mut state, PageAsk::Open("https://x.dev/".into()));
        let serial = state.viewer().unwrap().serial;
        state.viewer_event(serial, Happening::Refused("quis ir a y.io".into()));
        let mut refused = || {
            let state = asked(&mut state, PageAsk::Look).unwrap().unwrap();
            serde_json::from_value::<PageState>(state).unwrap().refused
        };
        assert_eq!(refused().as_deref(), Some("quis ir a y.io"));
        assert_eq!(refused(), None);
        assert!(state.viewer().unwrap().refused.is_some(), "o usuário ainda vê");
    }
}
