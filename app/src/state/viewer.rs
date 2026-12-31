//! O painel do Visor: o que ele mostra e quanto ocupa.

use super::{Commands, Page, State};
use crate::content::Kind;
use crate::protocol::{Command, PageAsk, PageReply, PageState, PageTrouble};
use crate::viewer::Shown;
use crate::viewer::web::Happening;
use serde_json::{Value, json};

/// Largura do painel e o mínimo que ele deixa para a conversa.
const WIDTH: (f64, f64) = (360.0, 720.0);
const CONVERSATION: f64 = 400.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Viewer {
    pub shown: Shown,
    /// Outro número, outro controle: nada de um conteúdo passa para o seguinte.
    pub serial: u64,
    /// Ocupa a janela, por escolha do usuário.
    pub full: bool,
    /// Um vídeo do conteúdo pediu a tela inteira.
    pub cinema: bool,
    /// Imagem, vídeo e áudio já aparecem na conversa: o Visor só os mostra em tela inteira.
    pub whole: bool,
    /// O endereço em que se está, se for um site.
    pub address: String,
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

/// Algo que só a página aberta pode fazer; a resposta volta ao agente.
#[derive(Debug, Clone, PartialEq)]
pub struct Errand {
    pub session_id: String,
    pub id: u64,
    pub sites: Vec<String>,
    pub task: Task,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Task {
    /// Só atualiza os sites permitidos.
    Allow,
    Go(String),
    Call {
        method: String,
        params: Value,
    },
}

impl State {
    pub fn show_in_viewer(&mut self, shown: Shown) {
        let old = self.viewer.take();
        self.viewed += 1;
        let problem = match &shown {
            Shown::File { found, .. } if !found.has_view() => Some("O Visor não mostra este tipo de arquivo"),
            _ => None,
        };
        self.viewer = Some(Viewer {
            address: match &shown {
                Shown::Site(address) | Shown::Browser { address, .. } => address.clone(),
                _ => String::new(),
            },
            loading: problem.is_none() && !matches!(&shown, Shown::File { found, .. } if found.plays),
            problem: problem.map(str::to_owned),
            serial: self.viewed,
            // Quem ocupou a janela com um conteúdo quer ver assim também o seguinte.
            full: old.is_some_and(|old| old.full && !old.whole),
            cinema: false,
            whole: matches!(
                &shown,
                Shown::File { found, .. } if matches!(found.kind, Kind::Image | Kind::Video | Kind::Audio)
            ),
            refused: None,
            driver: Driver::User,
            begun: false,
            news: None,
            shown,
        });
    }

    pub fn close_viewer(&mut self) {
        self.viewer = None;
    }

    pub fn widen_viewer(&mut self) {
        if let Some(viewer) = &mut self.viewer {
            // Do cinema também se sai por aqui.
            viewer.full = !(viewer.full || viewer.cinema);
            viewer.cinema = false;
        }
    }

    /// Tenta de novo o mesmo conteúdo.
    pub fn reload_viewer(&mut self) {
        if let Some(viewer) = &self.viewer {
            let shown = match &viewer.shown {
                Shown::Site(_) => Shown::Site(viewer.address.clone()),
                Shown::Browser { session_id, .. } => Shown::Browser {
                    session_id: session_id.clone(),
                    address: viewer.address.clone(),
                },
                other => other.clone(),
            };
            self.show_in_viewer(shown);
        }
    }

    /// Algo aconteceu no Visor de número `serial`, que pode já ser outro. Devolve o endereço de um
    /// link a seguir.
    pub fn viewer_event(&mut self, serial: u64, happening: Happening) -> Option<String> {
        let viewer = self.viewer.as_mut().filter(|viewer| viewer.serial == serial)?;
        match happening {
            Happening::Loading(address) => {
                viewer.loading = true;
                viewer.begun = true;
                viewer.refused = None;
                if viewer.shown.is_site() {
                    viewer.address = address;
                }
            }
            Happening::Loaded => viewer.loading = false,
            Happening::Failed(reason) => {
                viewer.loading = false;
                viewer.cinema = false;
                viewer.problem = Some(reason);
            }
            Happening::Refused(reason) => {
                viewer.news = Some(reason.clone());
                viewer.refused = Some(reason);
            }
            Happening::Full(cinema) => viewer.cinema = cinema,
            Happening::Close => self.viewer = None,
            Happening::Follow(address) => return Some(address),
        }
        None
    }

    /// O Visor, se estiver à vista. A página do Claude continua viva, mas escondida, enquanto o
    /// usuário olha outra tela.
    pub fn shown_viewer(&self) -> Option<&Viewer> {
        self.viewer.as_ref().filter(|viewer| match &viewer.shown {
            Shown::Browser { session_id, .. } => self.is_on_screen(session_id),
            _ => true,
        })
    }

    fn is_on_screen(&self, session_id: &str) -> bool {
        matches!(&self.page, Page::Conversation(id) if id == session_id)
    }

    /// A página que esta conversa abriu.
    fn page_of(&mut self, session_id: &str) -> Option<&mut Viewer> {
        self.viewer.as_mut().filter(
            |viewer| matches!(&viewer.shown, Shown::Browser { session_id: owner, .. } if owner == session_id),
        )
    }

    /// Tira a página do Claude se a conversa dela saiu das abas.
    pub(super) fn drop_page(&mut self, page: &Page) {
        if let Page::Conversation(session_id) = page
            && self.page_of(session_id).is_some()
        {
            self.viewer = None;
        }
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
        if let Some(conversation) = self.open.get_mut(&session_id) {
            conversation.wanted = !here;
        }
        if !here {
            return reply(Err(PageTrouble::Away));
        }
        if let PageAsk::Open(address) = &ask
            && self
                .page_of(&session_id)
                .is_none_or(|page| page.problem.is_some())
        {
            self.show_in_viewer(Shown::Browser {
                session_id: session_id.clone(),
                address: address.clone(),
            });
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
        let task = match ask {
            PageAsk::Look => {
                let state = PageState {
                    address: page.address.clone(),
                    loading: page.loading,
                    refused: page.news.take(),
                };
                return reply(Ok(json!(state)));
            }
            PageAsk::Open(address) => {
                page.news = None;
                // Aberta agora, já vai para lá sozinha.
                if page.address == address && !page.begun {
                    Task::Allow
                } else {
                    Task::Go(address)
                }
            }
            PageAsk::Call { method, params } => Task::Call { method, params },
        };
        let replies = match task {
            Task::Call { .. } => Vec::new(),
            _ => reply(Ok(Value::Null)),
        };
        self.errands.push(Errand {
            session_id,
            id,
            sites,
            task,
        });
        replies
    }

    /// Um site pode mudar de endereço sem carregar outra página.
    pub fn page_moved(&mut self, address: String) {
        if let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.shown.is_browser()) {
            viewer.address = address;
        }
    }

    /// O usuário assume a página, ou a devolve ao Claude.
    pub fn hold_page(&mut self, held: bool) -> Commands {
        let Some(viewer) = &mut self.viewer else {
            return Vec::new();
        };
        let Shown::Browser { session_id, .. } = &viewer.shown else {
            return Vec::new();
        };
        viewer.driver = if held { Driver::Taken } else { Driver::Claude };
        vec![Command::HoldPage {
            session_id: session_id.clone(),
            held,
        }]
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
                let commands = self.hold_page(false);
                self.free_page(session_id);
                commands
            }
            _ => Vec::new(),
        }
    }

    /// A janela precisa ocupar a tela inteira.
    pub fn is_whole_screen(&self) -> bool {
        let viewer = self.shown_viewer();
        viewer.is_some_and(|viewer| viewer.cinema || (viewer.whole && viewer.problem.is_none()))
    }

    /// Quanto o Visor ocupa de `available`, a largura à direita da lateral; tudo, se for ocupar a
    /// janela ou se não sobrar espaço para a conversa.
    pub fn viewer_width(&self, available: f64) -> Option<f64> {
        let viewer = self.shown_viewer()?;
        let width = (available * 0.45).round().clamp(WIDTH.0, WIDTH.1);
        let beside = !viewer.full && !self.is_whole_screen() && available - width >= CONVERSATION;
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

    #[test]
    fn shows_one_thing_at_a_time() {
        let mut state = State::new(r"C:\loja".into());
        state.show_in_viewer(site("https://x.dev"));
        let first = state.viewer.clone().unwrap();
        assert!(first.loading);
        state.widen_viewer();
        state.show_in_viewer(Shown::Code {
            language: "rs".into(),
            text: "fn a() {}".into(),
        });
        let second = state.viewer.clone().unwrap();
        assert!(second.serial != first.serial && second.full);
        // O que ainda chega do primeiro não mexe no segundo.
        state.viewer_event(first.serial, Happening::Failed("x".into()));
        state.viewer_event(first.serial, Happening::Close);
        assert_eq!(state.viewer, Some(second.clone()));
        state.viewer_event(second.serial, Happening::Loaded);
        assert!(!state.viewer.as_ref().unwrap().loading);
        let followed = state.viewer_event(second.serial, Happening::Follow("https://y.io".into()));
        assert_eq!(followed.as_deref(), Some("https://y.io"));
        state.show(super::super::Page::Settings);
        assert_eq!(state.viewer, None);
    }

    #[test]
    fn a_failed_site_is_tried_again_where_it_stopped() {
        let mut state = State::new(r"C:\loja".into());
        state.show_in_viewer(site("https://x.dev"));
        let serial = state.viewer.as_ref().unwrap().serial;
        state.viewer_event(serial, Happening::Loading("https://x.dev/a".into()));
        state.viewer_event(serial, Happening::Failed("sem conexão".into()));
        assert!(state.viewer.as_ref().unwrap().problem.is_some());
        state.reload_viewer();
        let viewer = state.viewer.as_ref().unwrap();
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
        let viewer = state.viewer.as_ref().unwrap();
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
        let serial = state.viewer.as_ref().unwrap().serial;
        state.viewer_event(serial, Happening::Failed("x".into()));
        assert!(!state.is_whole_screen());
        state.show_in_viewer(shown("a.pdf", Kind::Pdf));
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
        let serial = state.viewer.as_ref().unwrap().serial;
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
        assert_eq!(state.errands.pop().unwrap().task, Task::Allow);
        assert_eq!(state.shown_viewer().unwrap().driver, Driver::Claude);

        // Em outra tela, a página continua viva, mas nada acontece nela.
        let serial = state.viewer.as_ref().unwrap().serial;
        state.show(Page::Settings);
        assert!(state.shown_viewer().is_none() && state.viewer_width(1000.0).is_none());
        let call = || PageAsk::Call {
            method: "x".into(),
            params: Value::Null,
        };
        assert_eq!(asked(&mut state, call()), Some(Err(PageTrouble::Away)));
        assert!(state.errands.is_empty());
        assert_eq!(state.signal("s"), Signal::Waiting);
        state.show(Page::Conversation("s".into()));
        assert_eq!(state.shown_viewer().unwrap().serial, serial);
        assert_eq!(asked(&mut state, call()), None);
        assert_eq!(state.signal("s"), Signal::Working);
        assert_eq!(state.errands.pop().unwrap().sites, ["x.dev"]);

        // O usuário a troca por outro conteúdo, e ela acaba.
        state.show_in_viewer(site("https://y.io"));
        assert_eq!(asked(&mut state, call()), Some(Err(PageTrouble::Closed)));
        asked(&mut state, open());
        state.close_tab(&Page::Conversation("s".into()));
        assert_eq!(state.viewer, None);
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
        assert_eq!(state.viewer.as_ref().unwrap().driver, Driver::Taken);
        // Escrever ao Claude a devolve.
        assert_eq!(state.return_page("s"), [hold(false)]);
        assert_eq!(state.viewer.as_ref().unwrap().driver, Driver::User);
        assert!(matches!(asked(&mut state, PageAsk::Look), Some(Ok(_))));
        assert_eq!(state.viewer.as_ref().unwrap().driver, Driver::Claude);
        state.event(end);
        assert_eq!(state.viewer.as_ref().unwrap().driver, Driver::User);
    }

    #[test]
    fn claude_hears_once_about_what_was_refused() {
        let mut state = talking();
        asked(&mut state, PageAsk::Open("https://x.dev/".into()));
        let serial = state.viewer.as_ref().unwrap().serial;
        state.viewer_event(serial, Happening::Refused("quis ir a y.io".into()));
        let mut refused = || {
            let state = asked(&mut state, PageAsk::Look).unwrap().unwrap();
            serde_json::from_value::<PageState>(state).unwrap().refused
        };
        assert_eq!(refused().as_deref(), Some("quis ir a y.io"));
        assert_eq!(refused(), None);
        assert!(
            state.viewer.as_ref().unwrap().refused.is_some(),
            "o usuário ainda vê"
        );
    }
}
