//! O que falta para conversar, item por item, e os avisos do Windows sobre as conversas.

use super::{Commands, Entry, Page, State};
use crate::protocol::{Command, Extension, Setup, Step};

/// Em que pé está um item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stage {
    Done,
    Lacking,
    Working,
    /// Depende de outro.
    Later,
}

/// O que o botão dele faz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Install,
    Update,
    SignIn,
    Retry,
    /// Desiste do que está em andamento neste item.
    Stop(&'static str),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub stage: Stage,
    pub about: String,
    pub act: Option<Act>,
}

impl Item {
    fn new(stage: Stage, about: impl Into<String>, act: Option<Act>) -> Self {
        Self {
            stage,
            about: about.into(),
            act,
        }
    }
}

const PROGRAM: &str = "claude:";
const ACCOUNT: &str = "account:";
const CHECKING: &str = "Verificando";

impl State {
    /// O que há, se algo falta para conversar.
    pub fn lacking(&self) -> Option<&Setup> {
        let setup = self.setup.as_ref().filter(|setup| !setup.is_ready());
        setup.filter(|_| self.selected_model().is_none())
    }

    pub(super) fn set_setup(&mut self, setup: Setup) -> Commands {
        self.looking = false;
        let before = self.setup.replace(setup);
        let is_ready = |setup: &Setup| setup.is_ready();
        if before.as_ref().is_none_or(is_ready) || !self.setup.as_ref().is_some_and(is_ready) {
            return Vec::new();
        }
        // O que foi pedido ao abrir o app falhou por causa do que faltava.
        self.error = None;
        let mut commands = vec![Command::ListConversations];
        self.catalogs.retain(|_, catalog| catalog.is_some());
        commands.extend(self.check_catalog());
        commands
    }

    /// O erro que a tela deve mostrar. Sem o componente, tudo falha, e a página já diz por quê.
    pub fn shown_error(&self) -> Option<&String> {
        let explained = self.page == Page::New
            && self
                .lacking()
                .is_some_and(|setup| matches!(setup.bridge, Step::Failed(_)));
        self.error.as_ref().filter(|_| !explained)
    }

    pub fn program_item(&self) -> Item {
        let known = self.setup.as_ref();
        let ready = known.is_some_and(Setup::has_program);
        if let Some(change) = self.extensions.working(PROGRAM) {
            return match change {
                Extension::InstallClaude => Item::new(
                    Stage::Working,
                    "Instalando, pode levar alguns minutos",
                    Some(Act::Stop(PROGRAM)),
                ),
                _ => Item::new(Stage::Working, "Atualizando, pode levar alguns minutos", None),
            };
        }
        if known.is_none() || (self.looking && !ready) {
            return Item::new(Stage::Working, CHECKING, None);
        }
        let trouble = self.extensions.trouble(PROGRAM).map(str::to_owned);
        let version = known.and_then(|setup| setup.version.as_deref());
        match version {
            None => {
                let about = trouble.unwrap_or_else(|| "Não está instalado".to_owned());
                Item::new(Stage::Lacking, about, Some(Act::Install))
            }
            Some(version) if !ready => {
                let old = || format!("A versão {version} é antiga demais para o app");
                Item::new(Stage::Lacking, trouble.unwrap_or_else(old), Some(Act::Update))
            }
            Some(version) => {
                let about = match version {
                    "" => "Instalado neste computador".to_owned(),
                    version => format!("Versão {version}"),
                };
                Item::new(Stage::Done, trouble.unwrap_or(about), Some(Act::Update))
            }
        }
    }

    pub fn account_item(&self) -> Item {
        let known = self.setup.as_ref();
        match self.extensions.working(ACCOUNT) {
            Some(Extension::SignOut) => return Item::new(Stage::Working, "Saindo", None),
            Some(_) => return Item::new(Stage::Working, "Termine no navegador", Some(Act::Stop(ACCOUNT))),
            None => {}
        }
        if known.is_some_and(|setup| !setup.has_program()) {
            return Item::new(Stage::Later, "Depois do Claude Code", None);
        }
        if let Some(login) = known.and_then(|setup| setup.login.as_ref()) {
            let trouble = self.extensions.trouble(ACCOUNT).map(str::to_owned);
            return Item::new(Stage::Done, trouble.unwrap_or_else(|| login.about.clone()), None);
        }
        if known.is_none() || self.looking {
            return Item::new(Stage::Working, CHECKING, None);
        }
        let trouble = self.extensions.trouble(ACCOUNT);
        if known.is_some_and(|setup| setup.has_key) {
            let about = trouble.unwrap_or("Vale a chave de API salva no app");
            return Item::new(Stage::Done, about, Some(Act::SignIn));
        }
        let about = trouble.unwrap_or("Nenhuma conta conectada");
        Item::new(Stage::Lacking, about, Some(Act::SignIn))
    }

    pub fn bridge_item(&self) -> Item {
        match self.setup.as_ref().map(|setup| &setup.bridge) {
            None => Item::new(Stage::Working, CHECKING, None),
            Some(Step::Ready) => Item::new(Stage::Done, "Pronto", None),
            Some(Step::Failed(reason)) if !self.looking => {
                Item::new(Stage::Lacking, reason, Some(Act::Retry))
            }
            Some(_) => Item::new(Stage::Working, "Baixando da Anthropic, 5,7 MB", None),
        }
    }

    /// Desiste da instalação ou do login.
    pub fn stop_setup(&self, item: &str) -> Commands {
        let item = item.to_owned();
        vec![Command::StopExtending { item }]
    }
}

/// Algo que o Windows avisa, se a janela não estiver à frente. Nada do que foi escrito na conversa vai
/// no aviso: ele aparece também na tela bloqueada.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub session_id: String,
    pub title: String,
    pub text: &'static str,
    /// A voz já está contando.
    pub quiet: bool,
}

impl State {
    pub(super) fn notice(&mut self, session_id: &str, text: &'static str) {
        let Some(conversation) = self.open.get(session_id) else {
            return;
        };
        let quiet = self.talk.is_some() && self.page == Page::Conversation(session_id.to_owned());
        self.notices.push(Notice {
            session_id: session_id.to_owned(),
            title: conversation.item.title.clone(),
            text,
            quiet,
        });
    }

    /// Uma resposta acabou. A que o usuário interrompeu não é novidade para ele.
    pub(super) fn notice_end(&mut self, session_id: &str, ok: bool) {
        let Some(conversation) = self.open.get(session_id) else {
            return;
        };
        let failed = matches!(conversation.entries.last(), Some(Entry::Error(_)));
        if ok && conversation.queue.is_empty() {
            self.notice(session_id, "O Claude terminou");
        } else if !ok && failed {
            self.notice(session_id, "O Claude parou por causa de um erro");
        }
    }
}
