//! Interface WinUI 3 com windows-reactor. O que a tela mostra vive em
//! `crate::state`; aqui ficam só o desenho e a ligação com o agente.

mod adding;
mod answer;
mod chat;
mod library;
mod settings;
mod sidebar;
mod tabs;
mod theme;

use crate::adding::Step;
use crate::agent::attach;
use crate::agent::config::{self, Paths};
use crate::agent::servers::{self, ServerForm};
use crate::dictation::{Control, Heard, Listener};
use crate::protocol::{Command, Event, ItemChange, LibraryChange, ServerChange};
use crate::settings::{ProjectMark, Settings, Theme};
use crate::state::{Commands, Dialog, Dictation, Link, Page, ProjectChange, Reading, State, Talk, Target};
use crate::update;
use crate::voice::script::Part;
use crate::voice::{Narrator, Speaker, speakers};
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use theme::{BODY, MARGIN, line};
use tokio::sync::mpsc;
use windows_reactor::*;

/// Tamanho inicial da janela.
const SIZE: (f64, f64) = (1240.0, 820.0);
/// Com os ajustes abertos, de quanto em quanto tempo se procuram fones e caixas ligados ou
/// desligados.
const SPEAKERS_PACE: Duration = Duration::from_secs(2);
const LAYOUT_DELAY: Duration = Duration::from_millis(50);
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
    hovered_tab: Option<Page>,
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

#[derive(Clone)]
enum Message {
    Agent(Vec<Event>),
    Scheme(ColorScheme),
    /// Largura da janela.
    Width(f64),
    TogglePane,
    /// O Windows abriu ou fechou a lateral.
    PaneOpen(bool),
    ComposerFocus(bool),
    /// Item escolhido na navegação.
    Navigate(Option<String>),
    Open(Page),
    NewChat,
    /// Fecha a aba; sem página, a que está na tela.
    CloseTab(Option<Page>),
    /// Vai para a aba ao lado; verdadeiro é para a esquerda.
    NextTab(bool),
    /// Rola as abas até a da tela; o número diz quantas vezes ainda tentar de novo.
    ShowTab(u8),
    TabHidden(u8),
    /// Aba sob o mouse, que mostra o botão de fechar.
    HoverTab(Page, bool),
    HoverItem(String, bool),
    /// O clique não era com o botão do meio.
    Nothing,
    Project(String),
    UseSkill(String),
    /// Muda a skill destacada na lista do "@"; verdadeiro desce.
    MoveSkill(bool),
    /// Completa com a skill da posição informada.
    ChooseSkill(usize),
    CloseSkills,
    CaretToEnd,
    PickFiles,
    /// Abre o seletor de arquivos sobre a janela informada.
    PickFilesOver(isize),
    /// Arquivos escolhidos e o motivo de algum ter sido recusado.
    Attach(Vec<String>, Option<String>),
    Detach(String),
    /// Provedor e modelo, pela posição na lista.
    Select(usize, usize),
    Query(String),
    /// Abre a página de busca, com o foco no campo.
    Search,
    /// Abre a primeira conversa encontrada.
    OpenFirst,
    LeaveSearch,
    DismissError,
    PickFolder,
    WindowReady(isize),
    Mark,
    FocusInput,
    /// Abre o seletor de pastas sobre a janela informada.
    PickFolderOver(isize),
    Folder(Option<String>),
    Draft(String),
    /// Tecla Enter: completa a skill destacada ou envia, se houver o que enviar.
    Enter,
    Stop,
    Permit(bool),
    Change(String, ItemChange),
    ChangeProject(String, ProjectChange),
    AskDeleteProject(String),
    AskSection(Target),
    PickMove(String),
    PickMoveOver(isize, String),
    AskRename(Target),
    AskDelete(String),
    /// Posição na lista de modelos de provedor.
    AddProvider(usize),
    EditProvider(String),
    /// Id e nome.
    AskRemoveProvider(String, String),
    FormName(String),
    FormUrl(String),
    FormKey(String),
    DialogClosed(ContentDialogResult),
    Theme(Option<usize>),
    /// Letra escolhida, pela posição em `theme::FONTS`.
    Font(usize),
    ShowFonts(usize, bool),
    /// O mesmo, em `theme::CODE_FONTS`.
    CodeFont(usize),
    /// Lê ou para de ler a resposta da posição informada.
    Listen(usize),
    /// Para a leitura em andamento.
    Quiet,
    /// Começa a ouvir o microfone ou termina e transcreve.
    Dictate,
    CancelDictation,
    /// Número da gravação e o que foi dito; nada, se foi descartada.
    Dictated(u64, Result<Option<String>, String>),
    /// Começa ou encerra a conversa por voz.
    Talk,
    /// Número da conversa por voz e o que ela percebeu.
    Heard(u64, Heard),
    /// O microfone da conversa por voz fechou, com o motivo se não deu certo.
    TalkEnded(u64, Option<String>),
    /// A leitura desta vez começou a soar.
    Sounding(u64),
    /// A leitura desta vez acabou, com o motivo se não deu certo.
    Silent(u64, Option<String>),
    ReadAloud(bool),
    /// Posição em `settings::SPEEDUPS`.
    VoiceSpeedup(Option<usize>),
    /// Saída de som da voz; nada é a padrão do Windows.
    Speaker(Option<Speaker>),
    FindSpeakers,
    Speakers(Vec<Speaker>),
    AutoUpdate(bool),
    /// O botão da atualização, que procura, baixa ou abre a página.
    Update,
    Updated(update::State),
    Library(LibraryChange),
    /// Plugin e se deve ficar ligado.
    SetPlugin(String, bool),
    AskRemoveSkill(String),
    /// Id e nome do plugin.
    AskRemovePlugin(String, String),
    /// Procura o que importar do Claude Code.
    FindImports,
    Add(Step),
    /// Nome da seção dos ajustes.
    Section(Option<String>),
    /// Servidor MCP e se deve ficar ligado.
    SetServer(String, bool),
    CheckServer(String),
    /// Abre o formulário; sem nome, para um servidor novo.
    EditServer(Option<String>),
    AskRemoveServer(String),
    /// Programa ou endereço, pela posição na lista.
    ServerKind(Option<usize>),
    /// Um de `protocol::EFFORTS`.
    Effort(String),
    ViewLimits,
    /// Só desenha de novo, para o tempo que falta andar.
    Tick,
    /// Escolhe a pasta de onde adicionar.
    PickSource,
    PickSourceOver(isize),
    /// Marca ou desmarca um item a importar: se é plugin, a posição e a escolha.
    ChooseImport(bool, usize, bool),
    Refresh,
    ScrollToEnd,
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
            .map(|(provider, model)| (provider.id.clone(), model.id.clone()));
        let commands = act(&mut self.state);
        if let Some((provider, model)) = choice.filter(|_| !commands.is_empty()) {
            let work_dir = self.state.work_dir.clone();
            self.change_settings(|settings| {
                (settings.provider, settings.model, settings.work_dir) = (provider, model, work_dir);
            });
        }
        commands
    }

    /// Faz a voz acompanhar o que o estado pede.
    fn follow_reading(&mut self, before: Option<(String, usize)>, context: &ComponentContext<Self>) {
        let now = reading_key(&self.state);
        if now != before {
            self.turn = self.narrator.next_turn();
            self.script = now.map(|_| self.start_reading(context));
        }
        if let Some(script) = &self.script {
            let (parts, done) = self.state.next_parts();
            for part in parts {
                _ = script.send(part);
            }
            if done {
                self.script = None;
            }
        }
    }

    fn start_reading(&self, context: &ComponentContext<Self>) -> Sender<Part> {
        let (send, receive) = channel();
        let (turn, narrator) = (self.turn, self.narrator.clone());
        let speed = 1.0 + self.settings.voice_speedup.min(100) as f32 / 100.0;
        let eager = self.state.talk.is_some();
        let sounding = context.completion();
        _ = context.spawn_background(move |_| {
            let result = narrator.read(turn, receive, speed, eager, || {
                _ = sounding.complete(Message::Sounding(turn))
            });
            let error = result.err().map(|error| {
                crate::agent::log::log(format!("voz: {error:#}"));
                format!("Não foi possível ler em voz alta: {error:#}")
            });
            Message::Silent(turn, error)
        });
        send
    }

    /// Liga e desliga o microfone conforme o estado.
    fn follow_dictation(&mut self, before: Dictation, context: &ComponentContext<Self>) {
        match (before, self.state.dictation) {
            (Dictation::Off, Dictation::Listening) => {
                let number = self.recording.0 + 1;
                let control = Control::default();
                self.recording = (number, control.clone());
                let listener = self.listener.clone();
                _ = context.spawn_background(move |_| {
                    let heard = listener.listen(&control).map_err(|error| {
                        crate::agent::log::log(format!("ditado: {error:#}"));
                        format!("Não foi possível transcrever: {error:#}")
                    });
                    Message::Dictated(number, heard)
                });
            }
            (Dictation::Listening, Dictation::Transcribing) => self.recording.1.finish(),
            (Dictation::Listening, Dictation::Off) => self.recording.1.cancel(),
            _ => {}
        }
    }

    /// Abre e fecha o microfone da conversa por voz conforme o estado.
    fn follow_talk(&mut self, before: bool, context: &ComponentContext<Self>) {
        match (before, self.state.talk.is_some()) {
            (false, true) => {
                let number = self.talking.0 + 1;
                let control = Control::default();
                self.talking = (number, control.clone());
                self.narrator.prepare();
                let (listener, narrator) = (self.listener.clone(), self.narrator.clone());
                let heard = context.completion();
                _ = context.spawn_background(move |_| {
                    let result = listener.converse(&control, &narrator, |event| {
                        _ = heard.clone().complete(Message::Heard(number, event));
                    });
                    let error = result.err().map(|error| {
                        crate::agent::log::log(format!("conversa: {error:#}"));
                        format!("A conversa por voz parou: {error:#}")
                    });
                    Message::TalkEnded(number, error)
                });
            }
            (true, false) => self.talking.1.cancel(),
            _ => {}
        }
    }

    fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        change(&mut self.settings);
        if self.settings != before {
            crate::settings::save(&self.settings);
        }
    }
}

/// Qual resposta está sendo lida, sem contar se o som já começou.
fn reading_key(state: &State) -> Option<(String, usize)> {
    let key = |reading: &Reading| (reading.session_id.clone(), reading.first);
    state.reading.as_ref().map(key)
}

/// O que decide a ordem dos itens da lateral: de cada conversa, se está fixada, se está
/// arquivada e a seção; e as escolhas para os projetos.
type Order = (Vec<(String, bool, bool, String)>, Vec<ProjectMark>);

/// Faz o que o diálogo propôs.
fn accept(state: &mut State, dialog: Dialog) -> Commands {
    let path = Paths::from_env().providers;
    // A chave vai direto para o arquivo, sem passar pelos canais de mensagens.
    let saved = match dialog {
        Dialog::Delete { session_id, .. } => return state.delete(session_id),
        Dialog::DeleteProject { folder, .. } => return state.delete_project(&folder),
        Dialog::Rename { target, title } => return state.rename(target, &title),
        Dialog::Section { target, name } => return state.add_section(target, &name),
        Dialog::Provider(form) => config::save(&path, &form.edit()),
        Dialog::RemoveProvider { id, .. } => config::remove(&path, &id),
        Dialog::Import(form) => return state.change_library(form.change()),
        Dialog::RemoveSkill(name) => return state.change_library(LibraryChange::RemoveSkill(name)),
        Dialog::RemovePlugin { id, .. } => return state.change_library(LibraryChange::RemovePlugin(id)),
        Dialog::RemoveServer(name) => return state.change_servers(ServerChange::Remove(name)),
        Dialog::Server(form) => {
            return match servers::save(&Paths::from_env().servers, &form) {
                Ok(()) => state.server_saved(form.old, form.name.trim().to_owned()),
                Err(error) => {
                    state.error = Some(format!("{error:#}"));
                    Vec::new()
                }
            };
        }
    };
    let commands = state.refresh_providers();
    state.error = saved.err().map(|error| format!("{error:#}"));
    commands
}

impl Component for Chat {
    type Input = Bridge;
    type Message = Message;

    fn create(bridge: &Bridge, context: &ComponentContext<Self>) -> Self {
        theme::use_fonts(&bridge.settings.font, &bridge.settings.code_font);
        let settings = bridge.settings.clone();
        let mut state = State::new(bridge.work_dir.clone());
        state.preferred = (settings.provider.clone(), settings.model.clone());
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
        state.restoring = Some(settings.tabs.clone());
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
                scroll: ElementRef::new(),
                search: ElementRef::new(),
                skills: ElementRef::new(),
                tabs: ElementRef::new(),
            },
        };
        chat.listen(context);
        _ = context.run_window(|window| {
            crate::icon::set(window.as_raw());
            Message::WindowReady(window.as_raw() as isize)
        });
        chat
    }

    fn update(&mut self, message: Message, context: &ComponentContext<Self>) {
        let shown = self.shown();
        let page = self.state.page.clone();
        let strip = (self.width, self.pane_width());
        let reading = reading_key(&self.state);
        let dictation = self.state.dictation;
        let talking = self.state.talk.is_some();
        let (mut scroll, mut resume) = (false, false);
        // Estes botões somem com o clique, e o foco iria parar em outro controle.
        let vanishing = matches!(message, Message::Stop | Message::Permit(_));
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
            Message::CloseTab(page) => {
                let page = page.unwrap_or_else(|| state.page.clone());
                state.close_tab(&page)
            }
            Message::NextTab(back) => state.next_tab(back),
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
                self.change(Message::ChooseSkill(selected), context);
                Vec::new()
            }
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
            Message::Permit(allow) => state.permit(allow),
            Message::Change(id, change) => state.change(id, change),
            Message::ChangeProject(folder, change) => state.change_project(folder, change),
            Message::SetPlugin(plugin, on) => state.set_plugin(plugin, on),
            Message::SetServer(name, on) => state.set_server(name, on),
            Message::Select(provider, model) => state.select(provider, model),
            Message::ViewLimits => state.view_limits(),
            Message::Tick => {
                self.clock = Some(context.set_timeout(MINUTE, Message::Tick));
                Vec::new()
            }
            Message::Effort(effort) => {
                let commands = state.set_effort(effort.clone());
                self.change_settings(|settings| settings.effort = effort);
                commands
            }
            Message::CheckServer(name) => state.check_server(name),
            Message::Library(change) => state.change_library(change),
            Message::FindImports => vec![Command::ListImports],
            Message::Add(step) => state.add(step),
            Message::Refresh => state.refresh_providers(),
            Message::DialogClosed(result) => match state.dialog.take() {
                Some(dialog) if result == ContentDialogResult::Primary => accept(state, dialog),
                _ => Vec::new(),
            },
            other => {
                self.change(other, context);
                Vec::new()
            }
        };
        for command in commands {
            _ = self.bridge.tx.send(command);
        }
        if self.state.page == Page::Search && page != Page::Search {
            self.before_search = Some(page.clone());
        }
        if self.state.marks != self.settings.projects {
            let marks = self.state.marks.clone();
            self.change_settings(|settings| settings.projects = marks);
        }
        if let Some(tabs) = self.state.saved_tabs() {
            self.change_settings(|settings| settings.tabs = tabs);
        }
        if self.state.page != Page::Settings {
            self.speakers_timer = None;
        } else if self.speakers_timer.is_none() {
            self.speakers_timer = Some(context.set_timeout(Duration::ZERO, Message::FindSpeakers));
        }
        self.follow_reading(reading, context);
        self.follow_dictation(dictation, context);
        self.follow_talk(talking, context);
        if resume {
            // Se a leitura foi encerrada ou trocada, isto vale só para a próxima.
            self.narrator.pause(false);
        }
        let deciding = self
            .state
            .current()
            .is_some_and(|current| !current.permissions.is_empty());
        if vanishing && !deciding {
            _ = self.refs.input.request_focus();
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
        if self.state.page != page || (self.width, self.pane_width()) != strip {
            // A aba pode ter acabado de surgir.
            self.tab_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::ShowTab(TAB_TRIES)));
        }
        if scroll && self.turn > 0 && !self.state.read_aloud {
            // Quem já ouviu uma resposta deve querer outra. O modelo pode ter saído da memória;
            // assim volta antes de ela terminar.
            self.narrator.prepare();
        }
        if scroll || self.shown() != shown {
            // Só há para onde rolar depois que o conteúdo novo for medido.
            self.scroll_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::ScrollToEnd));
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
        let page_key = sidebar::tag(&state.page) + if loaded { "+" } else { "" };
        let input = match state.page {
            Page::Search => self.refs.search.clone(),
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
        let focused = self.composer_focused;
        let body = match &state.page {
            Page::New => chat::new_conversation(state, focused, palette, &self.refs, context),
            Page::Conversation(_) => match state.current() {
                Some(current) => chat::conversation(state, current, focused, palette, &self.refs, context),
                // O conteúdo chega em instantes, na mensagem `history`.
                None => Grid::new(),
            },
            Page::Search => library::search(state, self.search_box(context), palette, context),
            Page::Projects => library::projects(state, palette, context),
            Page::Skills => library::skills(state, palette, context),
            Page::Plugins => library::plugins(state, palette, context),
            Page::Servers => library::servers(state, palette, context),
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
            Page::Providers => settings::providers(state, palette, context),
        };
        let sections = state.page.is_section();
        let sections = sections.then(|| keyed("sections", settings::sections(&state.page, context)));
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

        let shortcut =
            |key, message| KeyAccelerator::new(key, AcceleratorModifiers::Control, context.message(message));
        let sender = context.sender();
        // Só o `Border` oferece as teclas antes de elas chegarem ao campo com o foco.
        let body = Border::new()
            .grid_row(1)
            .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
                let control = info.modifiers.contains(InputModifiers::CONTROL)
                    && !info.modifiers.contains(InputModifiers::ALT);
                let back = info.modifiers.contains(InputModifiers::SHIFT);
                let message = match info.key {
                    VirtualKey::W if control && !back => Message::CloseTab(None),
                    VirtualKey::TAB if control => Message::NextTab(back),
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
        Grid::new()
            .key_accelerators(KeyAccelerators::new([
                shortcut(AcceleratorKey::N, Message::NewChat),
                shortcut(AcceleratorKey::P, Message::Search),
                shortcut(AcceleratorKey::R, Message::Dictate),
            ]))
            .rows([GridLength::Auto, GridLength::STAR])
            .keyed_children([
                keyed(
                    "title",
                    TitleBar::new()
                        .preferred_height(WindowTitleBarHeight::Tall)
                        .is_pane_toggle_button_visible(false)
                        .margin(Thickness::new(
                            0.0,
                            0.0,
                            tabs::nudge(state, self.pane_width()),
                            0.0,
                        ))
                        .left_header(tabs::view(
                            state,
                            palette,
                            self.width,
                            self.pane_width(),
                            self.hovered_tab.as_ref(),
                            &self.refs.tabs,
                            context,
                        )),
                ),
                // Os controles só leem a letra ao nascer: trocá-la refaz a tela.
                keyed(format!("body:{}:{}", theme::family(), theme::code_family()), body),
            ])
            .content_dialog(settings::dialog(state.dialog.as_ref(), palette, context))
    }
}

impl Chat {
    fn pane_open(&self) -> bool {
        if self.width < NARROW {
            self.peeking
        } else {
            !self.settings.pane_closed
        }
    }

    /// Largura da página, sem as margens.
    fn page_width(&self) -> f64 {
        (self.width - self.pane_width() - 2.0 * MARGIN).max(0.0)
    }

    /// O que a lateral ocupa, sem contar quando ela abre por cima da página.
    fn pane_width(&self) -> f64 {
        if self.pane_open() && self.width >= NARROW {
            sidebar::WIDTH
        } else {
            sidebar::COMPACT
        }
    }

    fn search_box(&self, context: &ViewContext<Self>) -> Border {
        let sender = context.sender();
        Border::new()
            .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
                let message = match info.key {
                    VirtualKey::ENTER => Message::OpenFirst,
                    VirtualKey::ESCAPE => Message::LeaveSearch,
                    _ => return false,
                };
                if !info.status.was_down {
                    _ = sender.send(message);
                }
                true
            }))
            .content(
                TextBox::new()
                    .element_ref(&self.refs.search)
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .placeholder_text("Procurar por título ou pasta")
                    .automation_name("Procurar conversas")
                    .text(&self.state.query)
                    .on_text_changed(context.callback(|text: Rc<str>| Message::Query(text.to_string()))),
            )
    }

    /// Título da página, quantos itens ela tem e as ações à direita.
    fn header(&self, available: f64, context: &ViewContext<Self>) -> Grid {
        let state = &self.state;
        let palette = &theme::palette(self.scheme);
        let count = |count: usize| {
            if count > 0 {
                count.to_string()
            } else {
                String::new()
            }
        };
        let adding_title;
        let (title, detail, actions) = match &state.page {
            Page::New => {
                let settings = Button::new()
                    .content("Configurar provedores")
                    .on_click(context.message(Message::Open(Page::Providers)));
                let actions = self.lacks_model().then(|| keyed("settings", settings));
                ("", String::new(), actions.into_iter().collect())
            }
            // O título está na aba.
            Page::Conversation(_) => {
                return state
                    .current()
                    .map_or_else(Grid::new, |current| chat::about(state, current, palette, context));
            }
            Page::Search => ("Conversas", count(state.search().count()), Vec::new()),
            Page::Projects => ("Projetos", count(state.projects().len()), Vec::new()),
            Page::Skills | Page::Plugins => ("Ajustes", String::new(), library::actions(context)),
            Page::Servers => ("Ajustes", String::new(), library::server_actions(context)),
            Page::Add => match &state.adding {
                Some(adding) => {
                    adding_title = adding::title(adding);
                    let actions = adding::actions(adding, context);
                    (adding_title.as_str(), String::new(), actions)
                }
                None => ("", String::new(), Vec::new()),
            },
            Page::Settings => ("Ajustes", String::new(), Vec::new()),
            Page::Providers => (
                "Ajustes",
                String::new(),
                settings::provider_actions(state, palette, context),
            ),
        };
        if title.is_empty() && actions.is_empty() {
            return Grid::new();
        }
        let title = theme::text(title, theme::TITLE, palette.primary)
            .font_weight(FontWeight::SEMI_BOLD)
            .max_width((available.min(theme::PAGE) - 264.0).max(120.0))
            .max_lines(1)
            .text_trimming(TextTrimming::CharacterEllipsis)
            .automation_heading_level(AutomationHeadingLevel::Level1);
        let detail = line(detail, BODY, palette.secondary)
            .max_width(180.0)
            .margin(Thickness::new(0.0, 8.0, 0.0, 0.0));
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .min_height(40.0)
            .max_width(theme::PAGE)
            .margin(Thickness::new(MARGIN, 16.0, MARGIN, 12.0))
            .children((
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .vertical_alignment(VerticalAlignment::Center)
                    .spacing(12.0)
                    .children((title, detail)),
                StackPanel::new()
                    .grid_column(1)
                    .orientation(Orientation::Horizontal)
                    .vertical_alignment(VerticalAlignment::Center)
                    .spacing(8.0)
                    .keyed_children(actions),
            ))
    }

    /// O problema atual, dito de forma que dê para resolver.
    fn warning(&self, context: &ViewContext<Self>) -> Option<KeyedView> {
        let state = &self.state;
        // Sem o título da página, o aviso encostaria nas abas.
        let above = if state.page == Page::New { 12.0 } else { 0.0 };
        let bar = InfoBar::new()
            .max_width(theme::PAGE)
            .margin(Thickness::new(MARGIN, above, MARGIN, 12.0))
            .severity(InfoBarSeverity::Warning)
            .is_open(true);
        if state.link == Link::Dead {
            let message = "O agente encerrou; feche e abra o SharkAgent de novo";
            return Some(keyed("dead", bar.is_closable(false).message(message)));
        }
        if let Some(error) = &state.error {
            let bar = bar
                .message(error)
                .on_closed(context.message(Message::DismissError));
            return Some(keyed(error.as_str(), bar));
        }
        let unanswered = state.unanswered_skills();
        if !unanswered.is_empty() && !self.lacks_model() {
            let palette = &theme::palette(self.scheme);
            let question = library::trust_question(unanswered, above, palette, context);
            return Some(keyed("trust", question));
        }
        self.lacks_model().then(|| {
            let message = "Nenhum modelo disponível. Adicione a chave de um provedor para começar";
            keyed("no-model", bar.is_closable(false).message(message))
        })
    }

    /// Não há com quem conversar, e não é porque a lista ainda está chegando.
    fn lacks_model(&self) -> bool {
        let state = &self.state;
        let waiting = state.link != Link::Ready || state.loading_providers;
        state.page == Page::New && !waiting && state.selected_model().is_none()
    }

    /// Mensagens que só mudam a tela, sem nada a pedir ao agente.
    fn change(&mut self, message: Message, context: &ComponentContext<Self>) {
        let state = &mut self.state;
        match message {
            Message::Scheme(scheme) => self.scheme = scheme,
            Message::Width(width) => {
                self.width = width;
                self.peeking &= width < NARROW;
            }
            Message::TogglePane if self.width < NARROW => self.peeking = !self.peeking,
            Message::TogglePane => {
                self.change_settings(|settings| settings.pane_closed = !settings.pane_closed);
            }
            // Um clique fora fecha a lateral que está por cima da página.
            Message::PaneOpen(open) => self.peeking &= open,
            Message::ComposerFocus(focused) => self.composer_focused = focused,
            Message::ScrollToEnd => self.scroll_to_end(),
            Message::Mark => self.marked = true,
            Message::HoverItem(id, true) => self.hovered_item = Some(id),
            Message::HoverItem(id, false) => {
                if self.hovered_item.as_ref() == Some(&id) {
                    self.hovered_item = None;
                }
            }
            Message::HoverTab(page, true) => self.hovered_tab = Some(page),
            Message::HoverTab(page, false) => {
                if self.hovered_tab.as_ref() == Some(&page) {
                    self.hovered_tab = None;
                }
            }
            Message::ShowTab(tries) => {
                let (window, pane) = (self.width, self.pane_width());
                let offset = tabs::offset(&self.state, window, pane);
                let extent = tabs::extent(&self.state, window, pane);
                let sender = context.sender();
                let finished = move |result: Result<ScrollViewMetrics, IntegrationError>| {
                    // Logo que uma aba surge, o WinUI às vezes ignora o pedido e a faixa não sai do lugar.
                    let there = result.is_ok_and(|view| {
                        let end = (view.extent_width - view.viewport_width).max(0.0);
                        view.extent_width + 1.0 >= extent
                            && (view.horizontal_offset - offset.min(end)).abs() < 1.0
                    });
                    if !there && tries > 0 {
                        _ = sender.send(Message::TabHidden(tries - 1));
                    }
                };
                _ = self.refs.tabs.request_scroll_to(offset, 0.0, false, finished);
            }
            Message::TabHidden(tries) => {
                self.tab_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::ShowTab(tries)));
            }
            // Ao abrir, o Windows daria o foco a outro controle.
            Message::WindowReady(window) => {
                self.window = window;
                if let Err(code) = crate::menus::open_below() {
                    crate::agent::log::log(format!("menus abrem para cima: erro {code:#010x}"));
                }
                self.focus_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::FocusInput));
            }
            Message::FocusInput => {
                _ = self.refs.input.request_focus();
            }
            Message::MoveSkill(down) => {
                state.move_mention(down);
                if let Some(mention) = &state.mention {
                    self.refs.show_skill(mention.selected);
                }
            }
            Message::ChooseSkill(index) => {
                state.complete_mention(index);
                _ = self.refs.input.request_focus();
                self.caret_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::CaretToEnd));
            }
            Message::CloseSkills => state.mention = None,
            Message::AskRemoveSkill(name) => state.dialog = Some(Dialog::RemoveSkill(name)),
            Message::AskRemovePlugin(id, name) => state.dialog = Some(Dialog::RemovePlugin { id, name }),
            Message::AskRemoveServer(name) => state.dialog = Some(Dialog::RemoveServer(name)),
            Message::EditServer(name) => {
                match ServerForm::open(&Paths::from_env().servers, name.as_deref()) {
                    Ok(form) => state.dialog = Some(Dialog::Server(form)),
                    Err(error) => state.error = Some(format!("{error:#}")),
                }
            }
            Message::ServerKind(Some(kind)) => {
                if let Some(Dialog::Server(form)) = &mut state.dialog
                    && form.remote != (kind == 1)
                {
                    form.remote = kind == 1;
                    // O que estava escrito era para o outro tipo.
                    form.target.clear();
                    form.fields.clear();
                }
            }
            Message::ChooseImport(is_plugin, index, chosen) => {
                if let Some(Dialog::Import(form)) = &mut state.dialog {
                    let mark = if is_plugin {
                        form.plugins.get_mut(index).map(|(_, mark)| mark)
                    } else {
                        form.skills.get_mut(index).map(|(_, mark)| mark)
                    };
                    if let Some(mark) = mark {
                        *mark = chosen;
                    }
                }
            }
            Message::CaretToEnd => crate::caret::to_end(self.window as _),
            Message::PickFiles => {
                _ = context.run_window(|window| Message::PickFilesOver(window.as_raw() as isize));
            }
            Message::PickFilesOver(window) => {
                let start = state
                    .current()
                    .map_or(&state.work_dir, |current| &current.item.work_dir);
                let start = start.clone();
                _ = context.spawn_background(move |_| {
                    let protected = Paths::from_env().providers;
                    let mut refused = None;
                    let mut files = crate::picker::files(window, &start);
                    files.retain(|file| match attach::check(file, &protected) {
                        Ok(()) => true,
                        Err(error) => {
                            refused = Some(format!("{error:#}"));
                            false
                        }
                    });
                    Message::Attach(files, refused)
                });
            }
            Message::Attach(files, refused) => {
                state.attach(files);
                state.error = refused;
                _ = self.refs.input.request_focus();
            }
            Message::Detach(file) => {
                state.detach(&file);
                _ = self.refs.input.request_focus();
            }
            Message::DismissError => state.error = None,
            Message::Draft(text) => state.set_draft(text),
            Message::PickFolder => {
                _ = context.run_window(|window| Message::PickFolderOver(window.as_raw() as isize));
            }
            Message::PickFolderOver(window) => {
                let start = state.work_dir.clone();
                _ = context.spawn_background(move |_| {
                    Message::Folder(crate::picker::folder(window, &start, "Escolher pasta do projeto"))
                });
            }
            Message::PickSource => {
                _ = context.run_window(|window| Message::PickSourceOver(window.as_raw() as isize));
            }
            Message::PickSourceOver(window) => {
                let start = state.work_dir.clone();
                _ = context.spawn_background(move |_| {
                    let title = "Escolher pasta de skills ou plugins";
                    match crate::picker::folder(window, &start, title) {
                        Some(folder) => Message::Add(Step::Folder(folder)),
                        None => Message::Nothing,
                    }
                });
            }
            Message::AskRename(target) => state.ask_rename(target),
            Message::AskDeleteProject(folder) => state.ask_delete_project(folder),
            Message::AskDelete(id) => state.ask_delete(id),
            Message::AskSection(target) => {
                let name = String::new();
                state.dialog = Some(Dialog::Section { target, name });
            }
            Message::PickMove(id) => {
                let over = |window: isize| Message::PickMoveOver(window, id);
                _ = context.run_window(|window| over(window.as_raw() as isize));
            }
            Message::PickMoveOver(window, id) => {
                let start = state.work_dir.clone();
                _ = context.spawn_background(move |_| {
                    match crate::picker::folder(window, &start, "Escolher pasta do projeto") {
                        Some(folder) => Message::Change(id, ItemChange::Move(folder)),
                        None => Message::Nothing,
                    }
                });
            }
            Message::AddProvider(template) => {
                state.dialog = settings::new_provider(template).map(Dialog::Provider);
            }
            Message::EditProvider(id) => {
                let provider = state.providers.iter().find(|provider| provider.id == id);
                state.dialog = provider.map(|provider| Dialog::Provider(settings::edit_provider(provider)));
            }
            Message::AskRemoveProvider(id, name) => {
                state.dialog = Some(Dialog::RemoveProvider { id, name });
            }
            Message::FormName(text) => match &mut state.dialog {
                Some(Dialog::Rename { title, .. }) => *title = text,
                Some(Dialog::Section { name, .. }) => *name = text,
                Some(Dialog::Provider(form)) => form.name = text,
                Some(Dialog::Server(form)) => form.name = text,
                _ => {}
            },
            Message::FormUrl(text) => match &mut state.dialog {
                Some(Dialog::Provider(form)) => form.base_url = text,
                Some(Dialog::Server(form)) => form.target = text,
                _ => {}
            },
            Message::FormKey(text) => match &mut state.dialog {
                Some(Dialog::Provider(form)) => form.key = text,
                Some(Dialog::Server(form)) => form.fields = text,
                _ => {}
            },
            Message::Listen(entry) => state.toggle_reading(entry),
            Message::Quiet => state.reading = None,
            Message::Dictate => {
                let has_box = matches!(state.page, Page::New | Page::Conversation(_));
                let free = state.talk.is_none() && state.dictation != Dictation::Transcribing;
                if state.has_dictation && has_box && free {
                    state.toggle_dictation();
                    _ = self.refs.input.request_focus();
                }
            }
            Message::CancelDictation => state.cancel_dictation(),
            Message::Talk => {
                state.toggle_talk();
                _ = self.refs.input.request_focus();
            }
            Message::Heard(number, heard) if number == self.talking.0 && state.talk.is_some() => {
                state.talk = Some(match heard {
                    Heard::Speaking => Talk::Hearing,
                    Heard::Finished => Talk::Understanding,
                    Heard::Quiet | Heard::Said(_) => Talk::Listening,
                });
            }
            Message::TalkEnded(number, error) if number == self.talking.0 => {
                state.talk = None;
                state.error = error.or(state.error.take());
            }
            Message::Dictated(number, heard) if number == self.recording.0 => {
                match heard {
                    Ok(Some(text)) => state.dictated(&text),
                    Ok(None) => state.dictation = Dictation::Off,
                    Err(error) => {
                        state.dictation = Dictation::Off;
                        state.error = Some(error);
                    }
                }
                _ = self.refs.input.request_focus();
                self.caret_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::CaretToEnd));
            }
            Message::Sounding(turn) if turn == self.turn => {
                if let Some(reading) = &mut state.reading {
                    reading.sounding = true;
                }
            }
            Message::Silent(turn, error) if turn == self.turn => {
                state.reading = None;
                state.error = error.or(state.error.take());
            }
            Message::ReadAloud(on) => {
                state.read_aloud = on;
                self.change_settings(|settings| settings.read_aloud = on);
            }
            Message::VoiceSpeedup(Some(index)) => {
                let speedup = settings::SPEEDUPS[index.min(settings::SPEEDUPS.len() - 1)];
                self.change_settings(|settings| settings.voice_speedup = speedup);
            }
            Message::Speaker(speaker) => {
                self.narrator
                    .use_speaker(speaker.clone().map(|speaker| speaker.id));
                self.change_settings(|settings| settings.speaker = speaker);
            }
            Message::FindSpeakers => {
                _ = context.spawn_background(|_| Message::Speakers(speakers()));
            }
            Message::Speakers(found) => {
                self.speakers = found;
                self.speakers_timer = Some(context.set_timeout(SPEAKERS_PACE, Message::FindSpeakers));
            }
            Message::AutoUpdate(on) => self.change_settings(|settings| settings.updates_off = !on),
            Message::Update => {
                let news = context.completion();
                self.update = self
                    .update
                    .act(move |state| _ = news.clone().complete(Message::Updated(state)));
            }
            Message::Updated(state) => self.update = state,
            Message::Theme(Some(index)) => {
                let theme = [Theme::System, Theme::Light, Theme::Dark][index.min(2)];
                self.change_settings(|settings| settings.theme = theme);
            }
            Message::ShowFonts(index, open) => self.open_fonts[index] = open,
            Message::Font(index) => {
                self.change_settings(|settings| settings.font = theme::FONTS[index].to_owned());
                theme::use_fonts(&self.settings.font, &self.settings.code_font);
            }
            Message::CodeFont(index) => {
                self.change_settings(|settings| settings.code_font = theme::CODE_FONTS[index].to_owned());
                theme::use_fonts(&self.settings.font, &self.settings.code_font);
            }
            _ => {}
        }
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
    App::run_component::<Chat>(bridge).map_err(|error| anyhow::anyhow!("falha na interface: {error}"))
}
