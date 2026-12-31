//! Estado da interface, sem nada de WinUI: recebe eventos do agente e ações do
//! usuário e devolve os comandos a enviar.

mod account;
mod back;
mod changes;
mod commands;
mod conversation;
mod decision;
mod draft;
mod extensions;
mod old;
mod places;
mod rules;
mod setup;
mod speech;
#[cfg(test)]
mod tests;
mod viewer;

use crate::adding::Adding;
use crate::agent::rules::RuleForm;
use crate::agent::servers::ServerForm;
use crate::protocol::{
    Account, Catalog, Command, ConversationItem, Event, Extension, ExtraFolder, FolderTrust, HistoryEntry,
    ItemChange, Limit, Mode, Plugin, Setup, Status, replaces,
};
use crate::settings::ProjectMark;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

pub use account::remaining;
pub use back::{Back, Part};
pub use changes::Changed;
use changes::FolderChanges;
pub use commands::style_name;
pub use conversation::{Conversation, Entry, Helper, Said, Signal, Step};
use conversation::{INTERRUPTED, shown};
pub use decision::{Form, Kind, MODES, Permission, Reply, Row, place_name};
use draft::{Cited, append, cited, title};
pub use draft::{Draft, File, Kind as ChoiceKind, Mention};
pub use extensions::Extensions;
pub use old::joined;
pub use places::{MAX_FOLDERS, Places, Project, ProjectChange, Target, folder_name, same_folder, short_path};
pub use rules::{Unsaved, Writing};
pub use setup::{Act, Item, Notice, Stage};
pub use speech::{Dictation, Reading, Talk};
pub use viewer::{Driver, Errand, Task as PageTask, Viewer};

#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    /// Conversa ainda não iniciada, na pasta `State::work_dir`.
    New,
    Conversation(String),
    Search,
    Projects,
    Skills,
    Plugins,
    /// Subagentes.
    Agents,
    /// Servidores MCP.
    Servers,
    /// Regras de permissão, pastas extras e hooks.
    Rules,
    /// Os `CLAUDE.md` e as anotações do Claude.
    Memory,
    /// O editor de um desses textos.
    Write,
    /// Procurar plugins para instalar.
    Store,
    /// O que uma versão 1.x deixou.
    Old,
    /// Adicionar skills; veja `crate::adding`.
    Add,
    /// A seção geral dos ajustes.
    Settings,
    /// O Claude Code e a chave de API.
    Account,
}

impl Page {
    /// As seções dos ajustes, na ordem em que aparecem.
    pub const SECTIONS: [(Self, &'static str); 8] = [
        (Self::Settings, "Geral"),
        (Self::Account, "Conta"),
        (Self::Skills, "Skills"),
        (Self::Plugins, "Plugins"),
        (Self::Agents, "Agentes"),
        (Self::Servers, "MCP"),
        (Self::Rules, "Permissões"),
        (Self::Memory, "Memória"),
    ];

    pub fn is_section(&self) -> bool {
        Self::SECTIONS.iter().any(|(page, _)| page == self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Link {
    Connecting,
    Ready,
    /// O agente terminou.
    Dead,
}

/// Diálogo aberto sobre a janela.
#[derive(Clone, PartialEq)]
pub enum Dialog {
    Delete {
        session_id: String,
        title: String,
        /// Trabalha em uma cópia separada do projeto.
        copy: bool,
    },
    Rename {
        target: Target,
        title: String,
    },
    /// Seção nova, para pôr a conversa ou o projeto nela.
    Section {
        target: Target,
        name: String,
    },
    DeleteProject {
        folder: String,
        name: String,
        conversations: usize,
    },
    /// Chave de API recém-digitada. Por causa dela, este tipo não tem `Debug`.
    Key(String),
    RemoveKey,
    /// Rodar o instalador oficial do Claude Code.
    Install,
    /// Apaga uma skill ou um agente, ou remove um plugin, uma loja ou um servidor, com o nome a
    /// mostrar.
    Remove {
        change: Extension,
        name: String,
    },
    /// O que um plugin traz; `arrived` se ele acabou de ser instalado.
    Plugin {
        plugin: Plugin,
        arrived: bool,
    },
    /// Endereço de uma loja nova.
    Store(String),
    Server(ServerForm),
    Rule(RuleForm),
    /// Uma pasta de fora do projeto, e onde ela vale.
    Folder(ExtraFolder),
    /// Abrir outro arquivo perderia o que foi escrito.
    Discard {
        file: String,
        name: String,
    },
    Back(Back),
    /// O que ocupa o contexto e os limites do plano.
    Context,
}

impl Dialog {
    /// O que ele propõe não dá para desfazer.
    pub fn is_final(&self) -> bool {
        match self {
            Self::Delete { .. }
            | Self::DeleteProject { .. }
            | Self::RemoveKey
            | Self::Remove { .. }
            | Self::Discard { .. }
            | Self::Back(_) => true,
            Self::Rename { .. }
            | Self::Section { .. }
            | Self::Key(_)
            | Self::Install
            | Self::Plugin { .. }
            | Self::Store(_)
            | Self::Server(_)
            | Self::Rule(_)
            | Self::Folder(_)
            | Self::Context => false,
        }
    }
}

pub struct State {
    pub link: Link,
    pub page: Page,
    pub account: Account,
    /// Modelo da próxima conversa, pela posição em `account`.
    pub model: Option<usize>,
    pub list: Vec<ConversationItem>,
    /// Escolhas do usuário para os projetos, salvas nas preferências.
    pub marks: Vec<ProjectMark>,
    pub open: HashMap<String, Conversation>,
    pub extensions: Extensions,
    /// O texto aberto no editor, também enquanto a tela é outra, se não foi salvo.
    pub writing: Option<Writing>,
    /// O que cada pasta traz e se o usuário confia nela, por `folder_key`.
    trusts: HashMap<String, FolderTrust>,
    /// O que o Claude Code oferece em cada pasta, por `folder_key`; vazio enquanto ele não responde.
    catalogs: HashMap<String, Option<Catalog>>,
    /// Os arquivos da última pasta em que se citou um.
    files: Option<(String, Vec<Cited>)>,
    /// Adição em andamento, mesmo com outra página na tela.
    pub adding: Option<Adding>,
    /// Número da última adição pedida ao agente.
    pub tickets: u64,
    /// Pasta das próximas conversas.
    pub work_dir: String,
    /// Mensagem da conversa nova.
    pub draft: Draft,
    pub mention: Option<Mention>,
    /// O usuário fechou a lista; ela só volta quando ele escrever mais.
    dismissed: bool,
    /// Primeira mensagem, guardada enquanto a sessão inicia.
    pub starting: Option<Draft>,
    pub error: Option<String>,
    /// Algo que deu certo e não aparece em outro lugar da tela.
    pub done: Option<String>,
    pub dialog: Option<Dialog>,
    /// Esperando o Claude Code dizer se está pronto.
    pub checking: bool,
    /// O que há do que o app precisa para conversar; nada, até a primeira resposta.
    pub setup: Option<Setup>,
    /// O que está em `setup` pode já não valer.
    looking: bool,
    /// Modelo da última vez, escolhido quando a lista chegar.
    pub preferred: String,
    /// Esforço das próximas conversas; nenhum, o padrão do modelo.
    pub effort: Option<String>,
    /// Estilo e modo rápido da próxima conversa, e só dela.
    pub style: Option<String>,
    pub fast: bool,
    /// Trabalhar em uma cópia do projeto; também só da próxima.
    apart: bool,
    /// A cópia que o agente fez para ela.
    copied: Option<String>,
    /// Modo das próximas conversas.
    pub mode: Mode,
    /// O usuário ligou "Sem perguntas" nos ajustes.
    pub can_unask: bool,
    /// Limites de uso do plano; nada, até o Claude Code os informar.
    pub limits: Option<Vec<Limit>>,
    limits_asked: Option<Instant>,
    /// Texto da página de busca.
    pub query: String,
    /// O modelo de voz está neste computador.
    pub has_voice: bool,
    /// Ler em voz alta cada resposta que termina na tela.
    pub read_aloud: bool,
    pub reading: Option<Reading>,
    /// O modelo de ditado está neste computador.
    pub has_dictation: bool,
    pub dictation: Dictation,
    /// Onde o ditado começou, e para onde vai o texto.
    dictating_on: Page,
    pub talk: Option<Talk>,
    /// Conversa interrompida pela voz: ao parar, recebe a mensagem que está na caixa.
    cut: Option<String>,
    /// As abas do Visor, de todas as conversas.
    pub viewers: Vec<Viewer>,
    /// O Visor ocupa a janela, por escolha do usuário.
    pub viewer_full: bool,
    /// O painel está escondido, com as abas dele.
    pub tucked: bool,
    /// O que as páginas abertas precisam fazer; a janela esvazia.
    pub errands: Vec<Errand>,
    /// O que o Windows deve avisar; a janela esvazia.
    pub notices: Vec<Notice>,
    /// O Windows não os mostra.
    pub notices_blocked: bool,
    /// A aba das alterações mostra tudo o que mudou na pasta, e não só nesta conversa.
    pub whole_folder: bool,
    folder_changes: Option<FolderChanges>,
    /// Os arquivos com as linhas à vista, na aba das alterações.
    pub unfolded: HashSet<String>,
    /// Quantos conteúdos o Visor já abriu.
    viewed: u64,
}

pub type Commands = Vec<Command>;

impl State {
    pub fn new(work_dir: String) -> Self {
        Self {
            link: Link::Connecting,
            page: Page::New,
            account: Account::default(),
            model: None,
            list: Vec::new(),
            marks: Vec::new(),
            open: HashMap::new(),
            extensions: Extensions::default(),
            writing: None,
            trusts: HashMap::new(),
            catalogs: HashMap::new(),
            files: None,
            adding: None,
            tickets: 0,
            work_dir,
            draft: Draft::default(),
            mention: None,
            dismissed: false,
            starting: None,
            error: None,
            done: None,
            dialog: None,
            checking: false,
            setup: None,
            looking: false,
            preferred: String::new(),
            effort: None,
            style: None,
            fast: false,
            apart: false,
            copied: None,
            mode: Mode::Manual,
            can_unask: false,
            limits: None,
            limits_asked: None,
            query: String::new(),
            has_voice: false,
            read_aloud: false,
            reading: None,
            has_dictation: false,
            dictation: Dictation::Off,
            dictating_on: Page::New,
            talk: None,
            cut: None,
            viewers: Vec::new(),
            viewer_full: false,
            tucked: false,
            errands: Vec::new(),
            notices: Vec::new(),
            notices_blocked: false,
            whole_folder: false,
            folder_changes: None,
            unfolded: HashSet::new(),
            viewed: 0,
        }
    }

    pub fn current(&self) -> Option<&Conversation> {
        match &self.page {
            Page::Conversation(id) => self.open.get(id),
            _ => None,
        }
    }

    fn current_mut(&mut self) -> Option<&mut Conversation> {
        match &self.page {
            Page::Conversation(id) => self.open.get_mut(id),
            _ => None,
        }
    }

    pub fn can_send(&self) -> bool {
        if self.link != Link::Ready || self.dictation != Dictation::Off {
            return false;
        }
        match &self.page {
            Page::New => self.starting.is_none() && !self.draft.is_empty() && self.selected_model().is_some(),
            Page::Conversation(_) => self
                .current()
                .is_some_and(|c| c.can_write() && !c.draft.is_empty()),
            _ => false,
        }
    }

    /// Há onde escrever nesta tela.
    pub fn has_box(&self) -> bool {
        match &self.page {
            Page::New => self.lacking().is_none(),
            Page::Conversation(_) => self.current().is_none_or(Conversation::can_write),
            _ => false,
        }
    }

    // Ações do usuário

    pub fn show(&mut self, page: Page) -> Commands {
        self.dialog = None;
        self.error = None;
        self.done = None;
        self.mention = None;
        if page != Page::Search {
            self.query.clear();
        }
        if page != self.page {
            // O botão de parar ficaria fora da tela.
            self.reading = None;
            self.cancel_dictation();
            self.talk = None;
            // As abas ficam, escondidas, até a conversa delas voltar.
            self.viewers.retain(|viewer| !viewer.whole);
        }
        if page != Page::Write && self.unsaved().is_none() {
            self.writing = None;
        }
        self.page = page;
        self.unfolded.clear();
        self.refresh_page();
        let mut commands = self.show_page_of();
        commands.extend(self.ask_changes());
        commands
    }

    /// O que a página atual pede ao agente ao aparecer.
    fn show_page_of(&mut self) -> Commands {
        match &self.page {
            Page::Conversation(session_id) => {
                let session_id = session_id.clone();
                let mut commands = vec![Command::OpenConversation {
                    session_id: session_id.clone(),
                }];
                if self.find(&session_id).is_some_and(|item| item.unread) {
                    commands.extend(self.change(session_id, ItemChange::Unread(false)));
                }
                commands
            }
            Page::Skills
            | Page::Plugins
            | Page::Agents
            | Page::Servers
            | Page::Rules
            | Page::Memory
            | Page::Store => self.list_extensions(),
            Page::Account => self.check_account(),
            Page::New => {
                let mut commands = self.check_limits();
                // Ela pode ter mudado desde a última vez.
                commands.push(Command::CheckFolder {
                    work_dir: self.work_dir.clone(),
                });
                commands
            }
            Page::Old => {
                self.extensions.old.seen = true;
                vec![Command::ListOld]
            }
            Page::Search | Page::Projects | Page::Add | Page::Write | Page::Settings => Vec::new(),
        }
    }

    /// Abre a tela de conversa nova. Sem pasta, usa a da conversa aberta.
    pub fn new_conversation(&mut self, work_dir: Option<String>) -> Commands {
        let current = self.current().map(|c| c.item.project().to_owned());
        let work_dir = work_dir.or(current).unwrap_or_else(|| self.work_dir.clone());
        if !same_folder(&work_dir, &self.work_dir) {
            self.leave_folder();
            // `show` pergunta pela confiança nela.
            self.work_dir = work_dir;
        }
        self.show(Page::New)
    }

    /// A conversa foi arquivada ou excluída: se estava na tela, dá lugar a uma nova.
    pub(super) fn drop_conversation(&mut self, session_id: &str) -> Commands {
        let page = Page::Conversation(session_id.to_owned());
        self.drop_tabs(&page);
        if self.page == page {
            self.new_conversation(None)
        } else {
            Vec::new()
        }
    }

    // Eventos do agente

    pub fn event(&mut self, event: Event) -> Commands {
        match event {
            Event::Ready => {
                self.link = Link::Ready;
                let mut commands = self.check_account();
                commands.extend([
                    Command::ListConversations,
                    Command::ListOld,
                    Command::CheckFolder {
                        work_dir: self.work_dir.clone(),
                    },
                ]);
                return commands;
            }
            Event::Setup { setup } => return self.set_setup(setup),
            Event::Account { account } => {
                self.set_account(account);
                return self.check_limits();
            }
            Event::Conversations { items } => {
                let mut commands = Vec::new();
                for item in &items {
                    if let Some(conversation) = self.open.get_mut(&item.session_id) {
                        // O que foi dito no terminal ainda não está nesta tela.
                        conversation.outdated |= conversation.item.outside && !item.outside;
                        conversation.item = item.clone();
                        let shown = self.page == Page::Conversation(item.session_id.clone());
                        if conversation.outdated && shown {
                            commands.push(Command::OpenConversation {
                                session_id: item.session_id.clone(),
                            });
                        }
                    }
                }
                self.list = items;
                return commands;
            }
            event @ (Event::Extensions { .. }
            | Event::Servers { .. }
            | Event::Rules { .. }
            | Event::Memory { .. }
            | Event::Old { .. }
            | Event::Store { .. }
            | Event::Extended { .. }) => return self.extensions_event(event),
            Event::Catalog { work_dir, catalog } => self.set_catalog(&work_dir, catalog),
            Event::Files { work_dir, files } => {
                self.files = Some((work_dir, cited(files)));
                self.look_again();
            }
            Event::Notice { session_id, text } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    let last = match conversation.entries.last() {
                        Some(Entry::Notice(text)) => Some(text.as_str()),
                        _ => None,
                    };
                    if replaces(&text, last) {
                        conversation.entries.pop();
                    }
                    conversation.entries.push(Entry::Notice(text));
                }
            }
            Event::Folder { trust } => return self.set_trust(trust),
            Event::Forked { session_id } => return self.show(Page::Conversation(session_id)),
            Event::Back {
                session_id,
                id,
                files,
                changed,
            } => self.back_found(&session_id, &id, files, changed),
            Event::WentBack {
                session_id,
                id,
                files,
                talk,
                whole,
            } => return self.went_back(session_id, &id, files, talk, whole),
            Event::Context { session_id, context } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.context = Some(context);
                }
            }
            Event::Changes { work_dir, files } => self.set_folder_changes(&work_dir, files),
            Event::Copied { folder } => self.copied = Some(folder),
            Event::CopyKept { folder } => {
                self.done = Some(format!(
                    "A cópia separada da conversa ficou em {folder}, porque há nela algo que não está em um commit"
                ));
            }
            Event::Exported { file } => self.done = Some(format!("Conversa salva em {file}")),
            event @ (Event::Offers { .. }
            | Event::Review { .. }
            | Event::AddFailed { .. }
            | Event::Installed { .. }) => return self.adding_event(event),
            Event::History {
                item,
                busy,
                entries,
                status,
            } => {
                let work_dir = item.work_dir.clone();
                let can_write = !item.old && !work_dir.is_empty();
                self.set_history(item, busy, entries, status);
                let mut commands = self.check_limits();
                commands.extend(self.ask_changes());
                commands.extend(can_write.then_some(Command::CheckFolder { work_dir }));
                return commands;
            }
            Event::Status { session_id, status } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.status = status;
                }
            }
            Event::Limits { limits } => {
                self.limits_asked = Some(Instant::now());
                self.limits = Some(limits);
            }
            Event::Session { session_id, model } => return self.session(session_id, model),
            Event::TextDelta { session_id, text } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    match conversation.entries.last_mut() {
                        Some(Entry::Agent(last)) => last.push_str(&text),
                        _ => conversation.entries.push(Entry::Agent(text)),
                    }
                }
            }
            Event::Thinking {
                session_id,
                text,
                seconds,
            } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.think(&text, seconds);
                }
            }
            Event::ToolUse { session_id, call } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.act(call);
                }
            }
            Event::ToolResult {
                session_id,
                id,
                output,
                failed,
            } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.finish(&id, output, failed);
                }
            }
            Event::Inside {
                session_id,
                call,
                entry,
            } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.act_inside(&call, entry);
                }
            }
            Event::Helper {
                session_id,
                call,
                entries,
            } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.fill_helper(&call, entries);
                }
            }
            Event::Task { session_id, task } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    task.keep(&mut conversation.tasks);
                }
            }
            Event::Reading { session_id, id } => {
                let Some(conversation) = self.open.get_mut(&session_id) else {
                    return Vec::new();
                };
                let starts = !conversation.busy;
                conversation.read(id.as_deref());
                // Ninguém pediu esta resposta agora, mas ela também é lida em voz alta.
                let shown = self.page == Page::Conversation(session_id);
                if starts && shown && self.reading.is_none() {
                    self.read_along();
                }
            }
            Event::Withdrawn { session_id, id } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.withdraw(&id);
                }
            }
            Event::PermissionRequest {
                session_id,
                id,
                call,
                tool,
                input,
                terms,
            } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.ask(id, call, &tool, &input, &terms);
                    self.notice(&session_id, "O Claude espera a sua decisão");
                }
                // Um subagente pode pedir depois do fim da resposta, sem nada sendo lido.
                let shown = self.page == Page::Conversation(session_id);
                if shown && self.talk.is_some() && self.reading.is_none() {
                    self.read_along();
                }
            }
            Event::Page {
                session_id,
                id,
                sites,
                ask,
            } => return self.page_ask(session_id, id, sites, ask),
            Event::PermissionClosed {
                session_id,
                id,
                denied,
            } => {
                // O que o usuário respondeu já saiu da fila.
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.close_request(&id, denied);
                }
            }
            Event::TurnEnd { session_id, ok } => {
                self.free_page(&session_id);
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    // Os pedidos que ficam são de subagentes que continuam em segundo plano.
                    conversation.busy = false;
                    conversation.wanted = false;
                    if !ok && !matches!(conversation.entries.last(), Some(Entry::Error(_))) {
                        conversation.entries.push(Entry::Notice(INTERRUPTED.into()));
                    }
                }
                self.notice_end(&session_id, ok);
                let this = |reading: &Reading| reading.live && reading.session_id == session_id;
                if !ok && self.reading.as_ref().is_some_and(this) {
                    self.reading = None;
                }
                let shown = self.page == Page::Conversation(session_id.clone());
                if self.cut.take_if(|cut| *cut == session_id).is_some() && shown {
                    return self.send();
                }
                if shown && self.whole_folder {
                    return self.ask_changes();
                }
            }
            Event::Error {
                session_id: Some(session_id),
                message,
            } => {
                if let Some(conversation) = self.open.get_mut(&session_id) {
                    conversation.entries.push(Entry::Error(message));
                }
            }
            Event::Error {
                session_id: None,
                message,
            } => {
                (self.checking, self.looking) = (false, false);
                self.error = Some(message);
            }
            Event::StartFailed { message } => {
                self.give_back();
                self.error = Some(message);
            }
            Event::Exited => {
                self.link = Link::Dead;
                self.give_back();
                self.talk = None;
                for conversation in self.open.values_mut() {
                    conversation.abandon();
                }
            }
        }
        Vec::new()
    }

    /// A mensagem de uma conversa que não começou volta para a caixa de texto, antes do que
    /// já tiver sido escrito nela.
    fn give_back(&mut self) {
        self.copied = None;
        if let Some(message) = self.starting.take() {
            let written = std::mem::replace(&mut self.draft, message);
            if !written.text.is_empty() {
                append(&mut self.draft.text, &written.text);
            }
            self.draft.files.extend(written.files);
        }
    }

    fn set_history(
        &mut self,
        item: ConversationItem,
        busy: bool,
        entries: Vec<HistoryEntry>,
        status: Status,
    ) {
        let work_dir = item.work_dir.clone();
        let entries = entries.into_iter().map(|entry| shown(entry, &work_dir));
        match self.open.get_mut(&item.session_id) {
            // Já aberta nesta execução: o que está na tela tem também os avisos.
            Some(conversation) if !conversation.outdated => {
                (conversation.busy, conversation.status) = (busy, status);
            }
            Some(conversation) => {
                conversation.entries = entries.collect();
                conversation.count_changes();
                let mut status = status;
                if conversation.active_model == item.model {
                    // Com o agente fechado, o histórico não diz o que ele já tinha informado.
                    let known = std::mem::take(&mut conversation.status);
                    status.model = known.model;
                    status.effort = status.effort.or(known.effort);
                }
                (conversation.busy, conversation.status) = (busy, status);
                conversation.active_model.clone_from(&item.model);
                (conversation.item, conversation.outdated) = (item, false);
            }
            None => {
                let session_id = item.session_id.clone();
                let mut conversation = Conversation::new(item, status, entries.collect());
                conversation.busy = busy;
                self.open.insert(session_id, conversation);
            }
        }
    }

    fn session(&mut self, session_id: String, model: String) -> Commands {
        if let Some(conversation) = self.open.get_mut(&session_id) {
            conversation.active_model = model;
            return Vec::new();
        }
        let Some(message) = self.starting.take() else {
            return Vec::new();
        };
        let project = self.work_dir.trim().to_owned();
        let copy = self.copied.take();
        let item = ConversationItem {
            session_id: session_id.clone(),
            title: title(&message),
            model,
            work_dir: copy.clone().unwrap_or_else(|| project.clone()),
            copy_of: copy.map(|_| project).unwrap_or_default(),
            ..ConversationItem::default()
        };
        self.apart = false;
        let status = Status {
            effort: self.effort.clone(),
            mode: self.mode,
            style: self.style.take(),
            fast: std::mem::take(&mut self.fast),
            ..Status::default()
        };
        let mut conversation = Conversation::new(item, status, Vec::new());
        if self.mode == Mode::Unasked {
            // Vale só para esta conversa.
            self.mode = Mode::Manual;
        }
        let mut commands = vec![conversation.say(message)];
        if !conversation.item.copy_of.is_empty() {
            // É uma pasta nova: a tela ainda não sabe nada dela.
            commands.push(Command::CheckFolder {
                work_dir: conversation.item.work_dir.clone(),
            });
        }
        self.open.insert(session_id.clone(), conversation);
        self.move_tabs(&session_id);
        // Se o usuário já foi para outra tela, a conversa começa em segundo plano.
        if self.page == Page::New {
            self.page = Page::Conversation(session_id);
            self.read_along();
        }
        commands
    }
}
