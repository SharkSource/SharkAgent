//! Interface WinUI 3 com windows-reactor. O que a tela mostra vive em
//! `crate::state`; aqui ficam só o desenho e a ligação com o agente.

mod adding;
mod answer;
mod changes;
mod chat;
mod decision;
mod extensions;
mod files;
mod header;
mod library;
mod message;
mod old;
mod rules;
mod settings;
mod setup;
mod sidebar;
mod speech;
mod tabs;
mod theme;
mod viewer;
mod work;

use crate::agent::config::{self, Paths};
use crate::agent::servers::{self, ServerForm};
use crate::dictation::{Control, Heard, Listener};
use crate::protocol::{Command, Event, Extension, Mode, PageTrouble};
use crate::settings::{ProjectMark, Settings, Theme};
use crate::state::{
    Commands, Dialog, Dictation, Driver, Errand, Link, Notice, Page, PageTask, State, Viewer,
};
use crate::update;
use crate::viewer::web;
use crate::voice::script::Part;
use crate::voice::{Narrator, Speaker};
use message::Message;
use speech::reading_key;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc;
use windows_reactor::*;

/// Tamanho inicial da janela.
const SIZE: (f64, f64) = (1240.0, 820.0);
/// Com os ajustes abertos, de quanto em quanto tempo se procuram fones e caixas ligados ou
/// desligados.
const SPEAKERS_PACE: Duration = Duration::from_secs(2);
const LAYOUT_DELAY: Duration = Duration::from_millis(50);
const RESIZE_DELAY: Duration = Duration::from_millis(250);
const MINUTE: Duration = Duration::from_secs(60);
/// Uma repetição costuma bastar; o limite só impede que os pedidos continuem para sempre.
const TAB_TRIES: u8 = 20;
/// Abaixo desta largura a lateral se recolhe e, quando aberta, fica por cima da página.
const NARROW: f64 = 900.0;

#[derive(Clone)]
struct Bridge {
    tx: mpsc::UnboundedSender<Command>,
    rx: Arc<Mutex<mpsc::UnboundedReceiver<Event>>>,
    work_dir: String,
    settings: Settings,
}

// Exigido por Component::Input; a ponte é a mesma durante toda a vida da janela.
impl PartialEq for Bridge {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.rx, &other.rx)
    }
}

struct Chat {
    bridge: Bridge,
    state: State,
    settings: Settings,
    narrator: Narrator,
    /// Saídas de som conectadas; em dia só com os ajustes abertos.
    speakers: Vec<Speaker>,
    /// Ligado enquanto os ajustes estão abertos, também durante a busca.
    speakers_timer: Option<ComponentTimer>,
    /// Vez da leitura atual.
    turn: u64,
    /// Por onde a leitura atual recebe o que falar; fechar diz que não há mais nada.
    script: Option<Sender<Part>>,
    listener: Listener,
    /// Número da gravação atual e como encerrá-la.
    recording: (u64, Control),
    /// O mesmo para a conversa por voz.
    talking: (u64, Control),
    scheme: ColorScheme,
    /// Largura da janela.
    width: f64,
    /// Na janela estreita, a lateral foi aberta por cima da página.
    peeking: bool,
    composer_focused: bool,
    /// Página para onde voltar ao sair da busca.
    before_search: Option<Page>,
    /// Conversas na ordem em que a lateral as mostra.
    order: Order,
    /// Falso só enquanto a lateral se reorganiza: o WinUI esquece qual item estava
    /// selecionado quando ele muda de lugar, e a marca precisa ser refeita depois.
    marked: bool,
    mark_timer: Option<ComponentTimer>,
    clock: Option<ComponentTimer>,
    focus_timer: Option<ComponentTimer>,
    caret_timer: Option<ComponentTimer>,
    tab_timer: Option<ComponentTimer>,
    /// Aba do Visor sob o mouse.
    hovered_tab: Option<u64>,
    /// Conversa da lateral sob o mouse.
    hovered_item: Option<String>,
    /// Modelos de letra e de letra do código à mostra nos ajustes.
    open_fonts: [bool; 2],
    update: update::State,
    /// Identificador da janela no Windows; zero até ela existir.
    window: isize,
    refs: chat::Refs,
    /// Rolagem agendada; descartar o timer a cancelaria.
    scroll_timer: Option<ComponentTimer>,
}

impl Chat {
    /// Espera eventos em uma thread de fundo e os entrega juntos, para que uma
    /// resposta rápida não redesenhe a tela a cada pedaço de texto.
    fn listen(&self, context: &ComponentContext<Self>) {
        let rx = Arc::clone(&self.bridge.rx);
        _ = context.spawn_background(move |_| {
            let mut rx = rx.lock().unwrap_or_else(PoisonError::into_inner);
            let mut events = vec![rx.blocking_recv().unwrap_or(Event::Exited)];
            while let Ok(event) = rx.try_recv() {
                events.push(event);
            }
            Message::Agent(events)
        });
    }

    /// Conversa cujo conteúdo está na tela.
    fn shown(&self) -> Option<String> {
        self.state
            .current()
            .map(|conversation| conversation.item.session_id.clone())
    }

    fn scroll_to_end(&self) {
        _ = self
            .refs
            .scroll
            .request_scroll_to(0.0, f64::from(i32::MAX), false, |_| {});
    }

    /// Envia por `act` e guarda o modelo e a pasta se isso iniciou uma conversa.
    fn sending(&mut self, act: impl FnOnce(&mut State) -> Commands) -> Commands {
        let choice = self
            .state
            .selected_model()
            .filter(|_| self.state.page == Page::New)
            .map(|model| model.id.clone());
        let commands = act(&mut self.state);
        if let Some(model) = choice.filter(|_| !commands.is_empty()) {
            let work_dir = self.state.work_dir.clone();
            self.change_settings(|settings| {
                (settings.model, settings.work_dir) = (model, work_dir);
            });
        }
        commands
    }

    fn choose(&mut self, index: usize, context: &ComponentContext<Self>) -> Commands {
        let commands = self.sending(|state| state.choose(index));
        _ = self.refs.input.request_focus();
        self.caret_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::CaretToEnd));
        commands
    }

    fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        change(&mut self.settings);
        if self.settings != before {
            crate::settings::save(&self.settings);
        }
    }
}

/// O que decide a ordem dos itens da lateral: de cada conversa, se está fixada, se está
/// arquivada e a seção; e as escolhas para os projetos.
type Order = (Vec<(String, bool, bool, String)>, Vec<ProjectMark>);

/// O pedido na tela e a pergunta dele que está à mostra.
fn deciding(state: &State) -> Option<(String, usize)> {
    let (id, at) = state.current()?.deciding()?.step();
    Some((id.to_owned(), at))
}

/// Faz o que o diálogo propôs.
fn accept(state: &mut State, dialog: Dialog) -> Commands {
    let path = Paths::from_env().providers;
    // A chave vai direto para o arquivo, sem passar pelos canais de mensagens.
    let saved = match dialog {
        Dialog::Delete { session_id, .. } => return state.delete(session_id),
        Dialog::DeleteProject { folder, .. } => return state.delete_project(&folder),
        Dialog::Rename { target, title } => return state.rename(target, &title),
        Dialog::Section { target, name } => return state.add_section(target, &name),
        Dialog::Back(back) => return back.go(),
        Dialog::Context => return state.compact(),
        Dialog::Key(key) => config::save_key(&path, Some(&key)),
        Dialog::RemoveKey => config::save_key(&path, None),
        Dialog::Install => return state.extend(Extension::InstallClaude),
        Dialog::Remove { change, .. } => return state.extend(change),
        Dialog::Plugin { plugin, .. } => return state.set_plugin(&plugin.id, plugin.scope, true),
        Dialog::Store(source) => return state.extend(Extension::AddStore(source)),
        Dialog::Rule(form) => return state.save_rule(&form),
        Dialog::Folder(extra) => return state.extend(Extension::AddFolder(extra)),
        Dialog::Discard { .. } => return state.discard_text(),
        // Leva tempo: veja `Message::DialogClosed`.
        Dialog::Server(form) => {
            state.extensions.saving = Some(form);
            return Vec::new();
        }
    };
    let commands = state.check_account();
    state.error = saved.err().map(|error| format!("{error:#}"));
    commands
}

/// Grava o servidor no Claude Code e diz por que não deu certo.
fn save_server(form: &ServerForm) -> Option<String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
    let save = |runtime: tokio::runtime::Runtime| runtime.block_on(servers::save(&Paths::from_env(), form));
    let saved = runtime.map_err(Into::into).and_then(save);
    let problem = saved.err().map(|error| format!("{error:#}"))?;
    Some(crate::agent::redact(&problem))
}

impl Component for Chat {
    type Input = Bridge;
    type Message = Message;

    fn create(bridge: &Bridge, context: &ComponentContext<Self>) -> Self {
        theme::use_fonts(&bridge.settings.font, &bridge.settings.code_font);
        let settings = bridge.settings.clone();
        let mut state = State::new(bridge.work_dir.clone());
        state.preferred = settings.model.clone();
        let narrator = Narrator::new(Paths::from_env().providers.with_file_name("voice"));
        narrator.use_speaker(settings.speaker.clone().map(|speaker| speaker.id));
        state.has_voice = narrator.is_installed();
        if state.has_voice && settings.read_aloud {
            // Aberto desde já, para a primeira leitura não esperar. Ocupa perto de 1 GB, por
            // isso só para quem usa.
            narrator.prepare();
        }
        let listener = Listener::new(Paths::from_env().providers.with_file_name("dictation"));
        state.has_dictation = listener.is_installed();
        state.read_aloud = settings.read_aloud;
        state.effort = Some(settings.effort.clone()).filter(|effort| !effort.is_empty());
        state.marks = settings.projects.clone();
        state.mode = settings.mode;
        state.can_unask = settings.bypass_allowed;
        state.extensions.old.seen = settings.old_seen;
        let chat = Self {
            bridge: bridge.clone(),
            state,
            settings,
            narrator,
            speakers: Vec::new(),
            speakers_timer: None,
            turn: 0,
            script: None,
            listener,
            recording: Default::default(),
            talking: Default::default(),
            scheme: ColorScheme::Dark,
            width: SIZE.0,
            peeking: false,
            composer_focused: false,
            before_search: None,
            order: Order::default(),
            marked: true,
            mark_timer: None,
            clock: Some(context.set_timeout(MINUTE, Message::Tick)),
            focus_timer: None,
            caret_timer: None,
            tab_timer: None,
            hovered_tab: None,
            hovered_item: None,
            open_fonts: [false; 2],
            update: update::State::default(),
            window: 0,
            scroll_timer: None,
            refs: chat::Refs {
                input: ElementRef::new(),
                card: ElementRef::new(),
                scroll: ElementRef::new(),
                search: ElementRef::new(),
                text: ElementRef::new(),
                choices: ElementRef::new(),
                tabs: ElementRef::new(),
                address: ElementRef::new(),
            },
        };
        chat.listen(context);
        let sender = context.sender();
        crate::links::listen(move |target| _ = sender.send(Message::Follow(target)));
        _ = context.run_window(|window| {
            crate::icon::set(window.as_raw());
            crate::media::meet(window.as_raw().cast());
            Message::WindowReady(window.as_raw() as isize)
        });
        chat
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        let shown = self.shown();
        let page = self.state.page.clone();
        let viewing = self.state.viewer().map(|viewer| viewer.serial);
        let whole_screen = self.state.is_whole_screen();
        let strip = self.panel_width();
        let reading = reading_key(&self.state);
        let dictation = self.state.dictation;
        let talking = self.state.talk.is_some();
        let (mut scroll, mut resume) = (false, false);
        // Estes botões somem com o clique, e o foco iria parar em outro controle.
        let vanishing = matches!(
            message,
            Message::Stop
                | Message::Withdraw(_)
                | Message::Decide(..)
                | Message::Confirm
                | Message::Respond(_)
                | Message::Decline
        );
        let asked = deciding(&self.state);
        let state = &mut self.state;
        let commands = match message {
            Message::Agent(events) => {
                let commands = events.into_iter().flat_map(|event| state.event(event)).collect();
                if state.link != Link::Dead {
                    self.listen(context);
                }
                commands
            }
            Message::Open(page) => state.show(page),
            Message::BringOld => state.bring_old(),
            Message::Navigate(Some(tag)) if tag.starts_with(sidebar::PROJECT) => {
                self.peeking = false;
                // A pasta não fica selecionada: quem está aberta é a conversa nova.
                self.marked = false;
                self.mark_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::Mark));
                state.new_conversation(Some(tag[sidebar::PROJECT.len()..].to_owned()))
            }
            Message::Navigate(Some(tag)) if tag == sidebar::PANE => {
                self.marked = false;
                self.mark_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::Mark));
                self.change(Message::TogglePane, context);
                Vec::new()
            }
            Message::Navigate(Some(tag)) if tag == sidebar::ALL => {
                self.peeking = false;
                // Quem fica selecionado é "Procurar", que leva à mesma página.
                self.marked = false;
                self.mark_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::Mark));
                state.show(Page::Search)
            }
            Message::Navigate(tag) => match tag.as_deref().and_then(sidebar::page) {
                // A seleção também muda quando é o app que troca de página.
                Some(Page::Settings) if state.page.is_section() => Vec::new(),
                Some(page) if page != state.page => {
                    self.peeking = false;
                    match page {
                        Page::New => state.new_conversation(None),
                        page => state.show(page),
                    }
                }
                _ => Vec::new(),
            },
            Message::Section(name) => {
                let mut sections = Page::SECTIONS.into_iter();
                let section = sections.find(|(_, section)| name.as_deref() == Some(*section));
                // Como na lateral: o aviso pode chegar quando a tela já é outra.
                match section.filter(|(page, _)| state.page.is_section() && *page != state.page) {
                    Some((page, _)) => state.show(page),
                    None => Vec::new(),
                }
            }
            Message::Query(text) => {
                state.query = text;
                Vec::new()
            }
            Message::Search => {
                self.peeking = false;
                _ = self.refs.search.request_focus();
                state.show(Page::Search)
            }
            Message::OpenFirst if state.page == Page::Search => {
                self.peeking = false;
                let first = state.search().next().map(|item| item.session_id.clone());
                first.map_or_else(Vec::new, |id| state.show(Page::Conversation(id)))
            }
            Message::LeaveSearch if state.page == Page::Search => {
                state.show(self.before_search.take().unwrap_or(Page::New))
            }
            Message::NewChat => state.new_conversation(None),
            Message::Project(work_dir) => state.new_conversation(Some(work_dir)),
            Message::UseSkill(name) => {
                self.caret_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::CaretToEnd));
                state.use_skill(&name)
            }
            Message::Enter if state.dictation == Dictation::Listening => {
                self.change(Message::Dictate, context);
                Vec::new()
            }
            Message::Enter if state.mention.is_some() => {
                let selected = state.mention.as_ref().map_or(0, |mention| mention.selected);
                self.choose(selected, context)
            }
            Message::Choose(index) => self.choose(index, context),
            Message::Draft(text) => state.set_draft(text),
            Message::Style(style) => state.set_style(style),
            Message::Fast(on) => state.set_fast(on),
            Message::Folder(Some(work_dir)) => state.set_folder(work_dir),
            Message::Enter => {
                let commands = self.sending(State::send);
                scroll = !commands.is_empty();
                commands
            }
            Message::Heard(number, Heard::Said(text)) if number == self.talking.0 => {
                let commands = self.sending(|state| state.said(&text));
                scroll = !commands.is_empty();
                resume = true;
                commands
            }
            Message::Stop => state.stop(),
            Message::StopTask(id) => state.stop_task(id),
            Message::Withdraw(id) => state.withdraw(id),
            Message::OpenHelper(call) => state.open_helper(&call),
            Message::NextDisplay => state.next_display(),
            Message::Decide(id, reply) => state.decide(&id, reply),
            Message::Confirm => state.confirm(),
            Message::Respond(id) => state.respond(&id),
            Message::Decline => state.decline(),
            Message::Mode(mode) => {
                crate::menus::close_panel();
                state.set_mode(mode)
            }
            Message::NextMode => state.next_mode(),
            Message::AllowUnasked(allowed) => {
                let commands = state.allow_unasked(allowed);
                self.change_settings(|settings| settings.bypass_allowed = allowed);
                commands
            }
            Message::Change(id, change) => state.change(id, change),
            Message::Fork(session_id) => vec![Command::ForkConversation { session_id }],
            Message::Terminal(session_id, true) => vec![Command::OpenTerminal { session_id }],
            Message::Terminal(session_id, false) => vec![Command::LeaveTerminal { session_id }],
            Message::Export(session_id, file) => vec![Command::ExportConversation { session_id, file }],
            Message::Trust(trusted) => state.trust(trusted),
            Message::ChangeProject(folder, change) => state.change_project(folder, change),
            Message::SetSkill(id, source, usage) => state.set_skill(&id, source, usage),
            Message::SetPlugin(id, scope, on) => state.set_plugin(&id, scope, on),
            Message::SetServer(name, on) => state.set_server(&name, on),
            Message::ServerSaved(problem) => state.server_saved(problem),
            Message::StopLogin(name) => state.stop_login(&name),
            Message::SearchStore(query) if query == state.extensions.shop.query => Vec::new(),
            Message::SearchStore(query) => state.search_store(query),
            Message::Extend(change) => state.extend(change),
            Message::SetNotes(on) => state.set_notes(on),
            Message::DiscardText => state.discard_text(),
            Message::KeepTheirs => state.keep_theirs(),
            Message::TextSaved(file, result) => state.text_saved(&file, result),
            Message::DraftAgent => {
                self.caret_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::CaretToEnd));
                state.draft_agent()
            }
            Message::Select(model) => state.select(model),
            Message::ViewLimits => state.view_limits(),
            Message::ViewChanges => state.view_changes(),
            Message::ChangesOf(whole) => state.choose_changes(whole),
            Message::AskBack(id) => state.ask_back(&id),
            Message::Compact => {
                crate::menus::close_panel();
                state.compact()
            }
            Message::Tick => {
                self.clock = Some(context.set_timeout(MINUTE, Message::Tick));
                Vec::new()
            }
            Message::Effort(effort) => {
                let commands = state.set_effort(effort.clone());
                self.change_settings(|settings| settings.effort = effort);
                commands
            }
            Message::Add(step) => state.add(step),
            Message::Refresh => state.check_account(),
            Message::StopSetup(item) => state.stop_setup(item),
            Message::Noticed(session_id) => {
                crate::notify::bring(self.window);
                state.show(Page::Conversation(session_id))
            }
            Message::HoldPage(held) => state.hold_page(held),
            Message::PageDone(serial, session_id, id, reply) => {
                if let Some(address) = web::address(serial) {
                    state.page_moved(serial, address);
                }
                vec![Command::PageReply {
                    session_id,
                    id,
                    reply: reply.map_err(PageTrouble::Failed),
                }]
            }
            Message::DialogClosed(result) => match state.dialog.take() {
                Some(Dialog::Discard { file, name }) if result == ContentDialogResult::Primary => {
                    let commands = state.discard_text();
                    self.change(Message::OpenText(file, name), context);
                    commands
                }
                Some(dialog) if result == ContentDialogResult::Primary => {
                    let commands = accept(state, dialog);
                    if let Some(form) = state.extensions.saving.clone() {
                        // As chaves vão direto ao Claude Code, sem passar pelos canais de mensagens.
                        _ = context.spawn_background(move |_| Message::ServerSaved(save_server(&form)));
                    }
                    commands
                }
                _ => Vec::new(),
            },
            other => {
                self.change(other, context);
                Vec::new()
            }
        };
        for errand in std::mem::take(&mut self.state.errands) {
            let Errand { serial, task } = errand;
            match task {
                PageTask::Allow(sites) => web::allow(serial, sites),
                PageTask::Go(address) => web::go(serial, &address),
                PageTask::Back => web::back(serial),
                PageTask::Reload => web::reload(serial),
                PageTask::Call {
                    session_id,
                    id,
                    method,
                    params,
                } => {
                    let sender = context.sender();
                    web::call(serial, &method, &params, move |reply| {
                        _ = sender.send(Message::PageDone(serial, session_id, id, reply));
                    });
                }
            }
        }
        for notice in std::mem::take(&mut self.state.notices) {
            if self.settings.notices_off || crate::notify::is_in_front() {
                continue;
            }
            let Notice {
                session_id,
                title,
                text,
                quiet,
            } = notice;
            let clicked = context.completion();
            let id = session_id.clone();
            crate::notify::show(&session_id, &title, text, quiet, move || {
                _ = clicked.clone().complete(Message::Noticed(id.clone()));
            });
        }
        if let Some(id) = self.shown().filter(|_| crate::notify::is_in_front()) {
            crate::notify::remove(&id);
        }
        let pages = self.state.viewers.iter();
        let pages = pages.filter(|viewer| viewer.shown.is_browser());
        web::drive(pages.map(|viewer| (viewer.serial, viewer.driver == Driver::Claude)));
        for command in commands {
            _ = self.bridge.tx.send(command);
        }
        if self.state.page == Page::Settings && page != Page::Settings {
            self.state.notices_blocked = crate::notify::is_blocked();
        }
        if self.state.page == Page::Search && page != Page::Search {
            self.before_search = Some(page.clone());
        }
        if self.state.marks != self.settings.projects {
            let marks = self.state.marks.clone();
            self.change_settings(|settings| settings.projects = marks);
        }
        if self.state.extensions.old.seen {
            self.change_settings(|settings| settings.old_seen = true);
        }
        if self.state.page != Page::Settings {
            self.speakers_timer = None;
        } else if self.speakers_timer.is_none() {
            self.speakers_timer = Some(context.set_timeout(Duration::ZERO, Message::FindSpeakers));
        }
        let viewer = self.state.viewer();
        let now_viewing = viewer.map(|viewer| viewer.serial);
        let blank = viewer.is_some_and(Viewer::is_blank);
        if viewing != now_viewing {
            crate::media::bring_back();
            // A aba pode ter acabado de surgir.
            self.tab_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::ShowTab(TAB_TRIES)));
        }
        if whole_screen != self.state.is_whole_screen() {
            crate::media::fill_screen(!whole_screen);
        }
        if self.state.viewers.is_empty() {
            web::forget();
        }
        if viewing != now_viewing && blank {
            self.focus_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::FocusAddress));
        } else if viewing.is_some() && now_viewing.is_none() && self.state.has_box() {
            self.focus_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::FocusInput));
        }
        self.follow_reading(reading, context);
        self.follow_dictation(dictation, context);
        self.follow_talk(talking, context);
        if resume {
            // Se a leitura foi encerrada ou trocada, isto vale só para a próxima.
            self.narrator.pause(false);
        }
        let mode = self.state.mode;
        if mode != Mode::Unasked && mode != self.settings.mode {
            self.change_settings(|settings| settings.mode = mode);
        }
        let now = deciding(&self.state);
        if now.is_some() {
            let plan = self.state.current();
            let plan = plan.is_some_and(|current| decision::replaces_box(&self.state, current));
            // Quem está escrevendo continua onde está.
            let free = self.state.composing().text.is_empty() || plan;
            let quiet = self.state.dictation == Dictation::Off && self.state.talk.is_none();
            if now != asked && free && quiet && self.state.dialog.is_none() {
                self.focus_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::FocusCard));
            }
        } else if vanishing {
            // Só depois do desenho: no lugar do plano, a caixa ainda não existe.
            self.focus_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::FocusInput));
        }
        let order = self.state.list.iter();
        let order: Vec<_> = order
            .map(|item| {
                let section = item.section.clone();
                (item.session_id.clone(), item.pinned, item.archived, section)
            })
            .collect();
        let order = (order, self.state.marks.clone());
        if order != self.order {
            self.order = order;
            self.marked = false;
            self.mark_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::Mark));
        }
        if self.panel_width() != strip {
            self.tab_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::ShowTab(TAB_TRIES)));
        }
        if scroll && self.turn > 0 && !self.state.read_aloud {
            // Quem já ouviu uma resposta deve querer outra. O modelo pode ter saído da memória;
            // assim volta antes de ela terminar.
            self.narrator.prepare();
        }
        if scroll || self.shown() != shown {
            // Só há para onde rolar depois que o conteúdo novo for medido.
            // Com a conversa volta a página do Claude, que lhe tira um pedaço.
            let again = self.state.viewer().is_some();
            let next = Message::ScrollToEnd(again);
            self.scroll_timer = Some(context.set_timeout(LAYOUT_DELAY, next));
        }
    }

    fn view(&self, _: &Bridge, context: &mut ViewContext<Self>) -> View {
        let state = &self.state;
        let palette = &theme::palette(self.scheme);
        context.window_title("SharkAgent");
        context.window_visuals(
            WindowVisuals::new()
                .client_size(SIZE.0, SIZE.1)
                .constraints(WindowConstraints {
                    min_width: Some(720.0),
                    min_height: Some(560.0),
                    max_width: None,
                    max_height: None,
                })
                .backdrop(SystemBackdrop::Mica)
                .theme(match self.settings.theme {
                    Theme::System => WindowTheme::System,
                    Theme::Light => WindowTheme::Light,
                    Theme::Dark => WindowTheme::Dark,
                }),
        );
        context.on_color_scheme(context.callback(Message::Scheme));
        context.on_window_size(context.callback(|size: WindowSize| Message::Width(size.width)));

        let loaded = state.current().is_some();
        let waits = state.page == Page::New && state.lacking().is_some();
        let page_key =
            sidebar::tag(&state.page) + if loaded { "+" } else { "" } + if waits { "?" } else { "" };
        let input = match state.page {
            Page::Search => self.refs.search.clone(),
            Page::Write => self.refs.text.clone(),
            _ => self.refs.input.clone(),
        };
        context.use_effect("page-shown", page_key.clone(), move || {
            // Nas páginas sem campo não há o que focar.
            _ = input.request_focus();
            None
        });

        let narrow = self.width < NARROW;
        let open = self.pane_open();
        let available = self.page_width();
        let roomy = available >= theme::READING;
        let focused = self.composer_focused;
        let body = match &state.page {
            Page::New if state.lacking().is_some() => setup::view(state, palette, context),
            Page::New => chat::new_conversation(state, focused, roomy, palette, &self.refs, context),
            Page::Conversation(_) => match state.current() {
                Some(current) => {
                    chat::conversation(state, current, (focused, roomy), palette, &self.refs, context)
                }
                // O conteúdo chega em instantes, na mensagem `history`.
                None => Grid::new(),
            },
            Page::Search => library::search(state, self.search_box(context), palette, context),
            Page::Projects => library::projects(state, palette, context),
            Page::Skills => extensions::skills(state, palette, context),
            Page::Plugins => extensions::plugins(state, palette, context),
            Page::Agents => extensions::agents(state, palette, context),
            Page::Servers => extensions::servers(state, palette, context),
            Page::Rules => rules::rules(state, palette, context),
            Page::Memory => rules::memory(state, palette, context),
            Page::Write => match &state.writing {
                Some(writing) => rules::write(writing, palette, &self.refs.text, context),
                None => Grid::new(),
            },
            Page::Store => extensions::store(state, palette, context),
            Page::Old => old::view(state, palette, context),
            Page::Add => match &state.adding {
                Some(adding) => adding::view(adding, palette, context),
                None => Grid::new(),
            },
            Page::Settings => settings::view(
                state,
                &self.settings,
                self.open_fonts,
                &self.speakers,
                &self.update,
                palette,
                context,
            ),
            Page::Account => settings::account(state, palette, context),
        };
        let sections = state.page.is_section();
        let sections = sections.then(|| settings::sections(&state.page, available, context));
        let content = Grid::new()
            .rows([
                GridLength::Auto,
                GridLength::Auto,
                GridLength::Auto,
                GridLength::STAR,
            ])
            .children((
                self.header(available, context),
                Grid::new().grid_row(1).keyed_children(sections),
                Grid::new().grid_row(2).keyed_children(self.warning(context)),
                // A chave dá a cada página a sua própria posição de rolagem.
                Grid::new()
                    .grid_row(3)
                    .keyed_children([keyed(page_key.as_str(), body)]),
            ));

        let beside = self.viewer_width();
        let content = content.margin(Thickness::new(
            0.0,
            0.0,
            beside.filter(|width| width.is_finite()).unwrap_or_default(),
            0.0,
        ));

        // Em qualquer ponto da conversa, e não só sobre a caixa.
        let content = if matches!(state.page, Page::New | Page::Conversation(_)) && state.has_box() {
            let copy = DragDropAction::new(DragDropOperation::Copy).caption("Anexar");
            let area = Border::new()
                // Sem um fundo, os espaços vazios não receberiam nada.
                .background(Color::transparent())
                .drop_policy(DragDropPolicy::new().storage_items(copy))
                .on_drop(context.callback(Message::Dropped))
                .content(content);
            Grid::new().children((area,))
        } else {
            content
        };

        let shortcut =
            |key, message| KeyAccelerator::new(key, AcceleratorModifiers::Control, context.message(message));
        let sender = context.sender();
        // Quem usa o Esc primeiro é o que está mais perto do usuário.
        let can_leave = state.can_leave_viewer()
            && state.mention.is_none()
            && state.dictation == Dictation::Off
            && state.talk.is_none()
            && state.dialog.is_none()
            && deciding(state).is_none();
        let has_viewer = state.viewer().is_some();
        let writing = state.page == Page::Write && state.dialog.is_none();
        // Só o `Border` oferece as teclas antes de elas chegarem ao campo com o foco.
        let body = Border::new()
            .grid_row(1)
            .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
                let control = info.modifiers.contains(InputModifiers::CONTROL)
                    && !info.modifiers.contains(InputModifiers::ALT);
                let back = info.modifiers.contains(InputModifiers::SHIFT);
                if let Some(message) = viewer::shortcut(&info).filter(|_| has_viewer) {
                    return sender.send(message);
                }
                let message = match info.key {
                    // O windows-reactor não tem o O entre os atalhos.
                    VirtualKey::O if control && !back => Message::NextDisplay,
                    VirtualKey::S if control && !back && writing => Message::SaveText,
                    VirtualKey::ESCAPE if can_leave => Message::LeaveViewer,
                    _ => return false,
                };
                sender.send(message)
            }))
            .content(
                sidebar::view(
                    state,
                    open,
                    narrow,
                    sidebar::Highlight {
                        // Por cima da página, devolver a seleção faria o WinUI fechar a lateral.
                        marked: self.marked && !self.peeking,
                        hovered: self.hovered_item.as_deref(),
                    },
                    palette,
                    context,
                )
                .content(content),
            );
        let viewer = (!state.viewers.is_empty()).then(|| {
            let place = viewer::Panel {
                width: beside,
                room: self.panel_width(),
                hovered: self.hovered_tab,
                dark: self.scheme != ColorScheme::Light,
            };
            viewer::view(state, &place, palette, &self.refs, context)
        });
        Grid::new()
            .key_accelerators(KeyAccelerators::new([
                shortcut(AcceleratorKey::N, Message::NewChat),
                shortcut(AcceleratorKey::P, Message::Search),
                shortcut(AcceleratorKey::R, Message::Dictate),
            ]))
            .rows([GridLength::Auto, GridLength::STAR])
            .keyed_children(
                [
                    keyed(
                        "title",
                        TitleBar::new()
                            .preferred_height(WindowTitleBarHeight::Tall)
                            .is_pane_toggle_button_visible(false)
                            .margin(Thickness::new(0.0, 0.0, header::nudge(self.pane_width()), 0.0))
                            .left_header(header::brand(palette, self.pane_width(), context)),
                    ),
                    // Os controles só leem a letra ao nascer: trocá-la refaz a tela.
                    keyed(format!("body:{}:{}", theme::family(), theme::code_family()), body),
                ]
                .into_iter()
                // Por cima do corpo: assim ele muda de tamanho sem recomeçar o vídeo.
                .chain(viewer.map(|viewer| keyed("viewer", viewer))),
            )
            .content_dialog(settings::dialog(state, palette, context))
    }
}

pub fn run(
    tx: mpsc::UnboundedSender<Command>,
    rx: mpsc::UnboundedReceiver<Event>,
    work_dir: String,
    settings: Settings,
) -> anyhow::Result<()> {
    let bridge = Bridge {
        tx,
        rx: Arc::new(Mutex::new(rx)),
        work_dir,
        settings,
    };
    let result = App::run_component::<Chat>(bridge);
    crate::notify::clear();
    result.map_err(|error| anyhow::anyhow!("falha na interface: {error}"))
}
