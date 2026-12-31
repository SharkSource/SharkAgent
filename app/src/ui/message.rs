//! O que acontece na janela e as mudanças que não pedem nada ao agente.

use super::{Chat, LAYOUT_DELAY, NARROW, RESIZE_DELAY, SPEAKERS_PACE, files, rules, settings, tabs, theme};
use crate::adding::Step;
use crate::agent::attach;
use crate::agent::config::Paths;
use crate::agent::memory::{self, Saved, Text};
use crate::agent::rules::{RuleForm, RuleKind};
use crate::agent::servers::ServerForm;
use crate::content::Found;
use crate::dictation::Heard;
use crate::links::{self, Target};
use crate::markdown::is_site;
use crate::protocol::{Event, Extension, ItemChange, Mode, OldId, Place, Rule, Scope, SkillSource, SkillUse};
use crate::settings::Theme;
use crate::state::{self, Dialog, Dictation, File, Page, Part, ProjectChange, Reply, Talk};
use crate::update;
use crate::viewer::Shown;
use crate::viewer::web::{self, Happening};
use crate::voice::{Speaker, speakers};
use serde_json::Value;
use windows_reactor::*;

#[derive(Clone)]
pub(super) enum Message {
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
    /// Abre uma aba no Visor.
    NewTab,
    SelectTab(u64),
    /// Fecha a aba do Visor; sem número, a que está à vista.
    CloseTab(Option<u64>),
    /// Vai para a aba ao lado; verdadeiro é para a esquerda.
    NextTab(bool),
    /// Rola as abas até a da tela; o número diz quantas vezes ainda tentar de novo.
    ShowTab(u8),
    TabHidden(u8),
    /// Aba sob o mouse, que mostra o botão de fechar.
    HoverTab(u64, bool),
    HoverItem(String, bool),
    /// O clique não era com o botão do meio.
    Nothing,
    Project(String),
    UseSkill(String),
    /// Muda o destaque na lista da "/" ou do "@"; verdadeiro desce.
    MoveMention(bool),
    /// Escolhe o item da posição informada.
    Choose(usize),
    CloseMention,
    CaretToEnd,
    PickFiles,
    /// Abre o seletor de arquivos sobre a janela informada.
    PickFilesOver(isize),
    /// Arquivos soltos sobre a conversa.
    Dropped(DroppedData),
    /// Anexa o que está na área de transferência.
    Paste,
    /// Arquivos conferidos e o motivo de algum ter sido recusado.
    Attach(Vec<File>, Option<String>),
    Detach(String),
    /// Modelo, pela posição na lista.
    Select(usize),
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
    StopTask(String),
    /// Tira da fila a mensagem informada.
    Withdraw(String),
    /// Vai ver o que fez um subagente, pela ação que o abriu.
    OpenHelper(String),
    ShowEarlier,
    /// Ctrl+O.
    NextDisplay,
    /// Responde ao pedido informado.
    Decide(String, Reply),
    /// Move o destaque do cartão; verdadeiro desce.
    MoveChoice(bool),
    ToggleChoice,
    /// Enter no cartão.
    Confirm,
    /// Escolhe a opção da posição informada na pergunta que está na tela.
    Pick(String, usize),
    ShowQuestion(String, usize),
    Respond(String),
    /// Esc no cartão.
    Decline,
    Note(String, String),
    Place(String, Place),
    FocusCard,
    Mode(Mode),
    /// Shift+Tab.
    NextMode,
    AllowUnasked(bool),
    Change(String, ItemChange),
    ChangeProject(String, ProjectChange),
    AskDeleteProject(String),
    AskSection(state::Target),
    PickMove(String),
    Fork(String),
    /// Leva a conversa ao terminal ou a traz de volta.
    Terminal(String, bool),
    /// Escolhe onde gravar a conversa.
    PickExport(String),
    PickExportOver(isize, String),
    Export(String, String),
    /// Se o usuário confia na pasta da tela.
    Trust(bool),
    DismissDone,
    PickMoveOver(isize, String),
    AskRename(state::Target),
    AskDelete(String),
    /// Abre o campo da chave de API.
    EditKey,
    AskRemoveKey,
    ChooseOld(OldId, bool),
    BringOld,
    /// O usuário fechou o aviso dos dados da versão 1.x.
    OldSeen,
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
    /// Muda algo do Claude Code.
    Extend(Extension),
    /// Abre um diálogo.
    Ask(Dialog),
    /// Quando usar uma skill, pela pasta dela.
    SetSkill(String, SkillSource, SkillUse),
    /// Plugin e se deve ficar ligado.
    SetPlugin(String, Scope, bool),
    ViewPlugin(String, Scope),
    SearchStore(String),
    /// Começa a conversa em que o Claude escreve um agente.
    DraftAgent,
    Add(Step),
    /// Nome da seção dos ajustes.
    Section(Option<String>),
    /// Servidor MCP e se deve ficar ligado.
    SetServer(String, bool),
    NewServer,
    EditServer(String, Scope),
    /// O servidor do formulário foi gravado, ou por que não.
    ServerSaved(Option<String>),
    /// Desiste de esperar o login de um servidor.
    StopLogin(String),
    /// Onde o servidor novo vale, pela posição na lista.
    ServerScope(Option<usize>),
    /// Programa ou endereço, pela posição na lista.
    ServerKind(Option<usize>),
    NewRule,
    EditRule(Rule),
    /// O efeito, a ação e onde vale, pela posição nas listas do formulário.
    RuleEffect(Option<usize>),
    RuleKind(Option<usize>),
    RulePlace(Option<usize>),
    RuleWhole(bool),
    /// Escolhe uma pasta de fora do projeto.
    PickExtra,
    PickExtraOver(isize),
    ExtraPicked(String),
    /// Liga ou desliga as anotações do Claude.
    SetNotes(bool),
    /// Abre um texto no editor, pelo caminho e pelo nome a mostrar.
    OpenText(String, String),
    TextRead(String, String, Result<Option<Text>, String>),
    WriteText(String),
    SaveText,
    TextSaved(String, Result<Saved, String>),
    DiscardText,
    /// Qual versão fica quando o arquivo mudou no disco.
    KeepMine,
    KeepTheirs,
    KeepWriting,
    /// Um de `protocol::EFFORTS`.
    Effort(String),
    /// Um dos estilos de resposta do Claude Code.
    Style(String),
    /// Liga ou desliga o modo rápido.
    Fast(bool),
    ViewLimits,
    /// Mostra a aba das alterações.
    ViewChanges,
    /// Só as desta conversa, ou todas as da pasta.
    ChangesOf(bool),
    /// Abre ou fecha as linhas de um arquivo.
    Unfold(String),
    /// "Voltar até aqui", pela mensagem.
    AskBack(String),
    BackChoice(Part),
    /// Resume a conversa.
    Compact,
    /// A próxima conversa trabalha em uma cópia do projeto.
    Apart(bool),
    /// Só desenha de novo, para o tempo que falta andar.
    Tick,
    /// Escolhe a pasta de onde adicionar.
    PickSource,
    PickSourceOver(isize),
    Refresh,
    /// Desiste da instalação ou do login em andamento.
    StopSetup(&'static str),
    /// Liga ou desliga os avisos do Windows.
    Notices(bool),
    /// Um clique no aviso desta conversa.
    Noticed(String),
    /// Leva a conversa ao fim. `true`: de novo daqui a pouco, porque a largura dela ainda muda.
    ScrollToEnd(bool),
    /// Um link, um arquivo ou um trecho clicado na conversa.
    Follow(Target),
    /// O arquivo que se queria ver foi achado, ou não.
    Look(Result<Shown, String>),
    /// O que aconteceu no Visor do número informado.
    Viewer(u64, Happening),
    WidenViewer,
    ReloadViewer,
    /// `Esc`: sai da tela inteira ou fecha o que não é um site.
    LeaveViewer,
    /// Mostra ou esconde o painel.
    ToggleViewer,
    /// Volta à página que o Claude usa.
    ShowPage,
    /// O que se escreve no endereço; nada devolve o que havia.
    Address(Option<String>),
    /// O campo do endereço recebeu o foco: um clique o seleciona inteiro.
    AddressFocus,
    SelectAddress,
    FocusAddress,
    Visit,
    PageBack,
    /// Assume a página que o Claude usa, ou a devolve.
    HoldPage(bool),
    /// O que a página respondeu ao Claude: a aba, a conversa, o pedido e a resposta.
    PageDone(u64, String, u64, Result<Value, String>),
    /// Abre o endereço no navegador do Windows.
    Browse(String),
    /// Abre o arquivo no programa do Windows.
    Launch(Found),
    /// Mostra o arquivo na pasta dele.
    Reveal(String),
    ClearViewer,
    ViewerCleared(Result<(), String>),
}

/// Separa os arquivos que podem ser anexados.
fn checked(files: Vec<String>) -> Message {
    let protected = Paths::from_env().providers;
    let mut refused = None;
    let check = |path: String| match attach::check(&path, &protected) {
        Ok((size, image)) => Some(File { path, size, image }),
        Err(error) => {
            refused = Some(format!("{error:#}"));
            None
        }
    };
    Message::Attach(files.into_iter().filter_map(check).collect(), refused)
}

impl Chat {
    /// Grava um texto direto no disco: pelos canais, `redact` trocaria uma parte dele.
    fn store_text(&self, draft: Option<state::Unsaved>, context: &ComponentContext<Self>) {
        let Some((file, before, content)) = draft else {
            return;
        };
        _ = context.spawn_background(move |_| {
            let saved = memory::save(&file, before.as_ref(), &content);
            Message::TextSaved(
                file.display().to_string(),
                saved.map_err(|error| format!("{error:#}")),
            )
        });
    }

    /// Mensagens que só mudam a tela, sem nada a pedir ao agente.
    pub(super) fn change(&mut self, message: Message, context: &ComponentContext<Self>) {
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
            Message::ScrollToEnd(again) => {
                self.scroll_to_end();
                if again {
                    let next = Message::ScrollToEnd(false);
                    self.scroll_timer = Some(context.set_timeout(RESIZE_DELAY, next));
                }
            }
            Message::Mark => self.marked = true,
            Message::HoverItem(id, true) => self.hovered_item = Some(id),
            Message::HoverItem(id, false) => {
                if self.hovered_item.as_ref() == Some(&id) {
                    self.hovered_item = None;
                }
            }
            Message::HoverTab(page, true) => self.hovered_tab = Some(page),
            Message::HoverTab(page, false) => {
                if self.hovered_tab == Some(page) {
                    self.hovered_tab = None;
                }
            }
            Message::ShowTab(tries) => {
                let panel = self.panel_width();
                let offset = tabs::offset(&self.state, panel);
                let extent = tabs::extent(&self.state, panel);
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
            Message::FocusCard => {
                _ = self.refs.card.request_focus();
            }
            Message::MoveChoice(down) => state.move_choice(down),
            Message::ToggleChoice => state.toggle_choice(),
            Message::Pick(id, option) => state.pick(&id, option),
            Message::ShowQuestion(id, index) => state.show_question(&id, index),
            Message::Note(id, text) => state.write_note(&id, text),
            Message::Place(id, place) => state.set_place(&id, place),
            Message::MoveMention(down) => {
                state.move_mention(down);
                if let Some(mention) = &state.mention {
                    self.refs.show_choice(mention);
                }
            }
            Message::CloseMention => state.close_mention(),
            Message::Unfold(path) => state.unfold(path),
            Message::BackChoice(part) => state.choose_back(part),
            Message::Apart(apart) => state.set_apart(apart),
            Message::Ask(dialog) => state.dialog = Some(dialog),
            Message::ViewPlugin(id, scope) => state.view_plugin(&id, scope),
            Message::NewServer => state.new_server(),
            Message::EditServer(name, scope) => {
                match ServerForm::open(&Paths::from_env(), &state.work_dir, &name, scope) {
                    Ok(mut form) => {
                        form.taken = state.server_names(Some(&name));
                        state.dialog = Some(Dialog::Server(form));
                    }
                    Err(error) => state.error = Some(format!("{error:#}")),
                }
            }
            Message::ServerScope(Some(place)) => {
                if let Some(Dialog::Server(form)) = &mut state.dialog {
                    form.scope = if place == 1 { Scope::Local } else { Scope::User };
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
            Message::NewRule => state.new_rule(),
            Message::EditRule(rule) => state.dialog = Some(Dialog::Rule(RuleForm::open(&rule))),
            Message::RuleEffect(Some(index)) => {
                if let Some(Dialog::Rule(form)) = &mut state.dialog {
                    form.effect = rules::effect_at(index);
                }
            }
            Message::RuleKind(Some(index)) => {
                if let Some(Dialog::Rule(form)) = &mut state.dialog {
                    form.set_kind(RuleKind::ALL[index.min(RuleKind::ALL.len() - 1)]);
                }
            }
            Message::RulePlace(Some(index)) => {
                let place = rules::PLACES[index.min(rules::PLACES.len() - 1)];
                match &mut state.dialog {
                    Some(Dialog::Rule(form)) => form.scope = place,
                    Some(Dialog::Folder(extra)) => extra.scope = place,
                    _ => {}
                }
            }
            Message::RuleWhole(whole) => {
                if let Some(Dialog::Rule(form)) = &mut state.dialog {
                    form.whole = whole;
                }
            }
            Message::PickExtra => {
                _ = context.run_window(|window| Message::PickExtraOver(window.as_raw() as isize));
            }
            Message::PickExtraOver(window) => {
                let start = state.work_dir.clone();
                _ = context.spawn_background(move |_| {
                    match crate::picker::folder(window, &start, "Escolher pasta extra") {
                        Some(folder) => Message::ExtraPicked(folder),
                        None => Message::Nothing,
                    }
                });
            }
            Message::ExtraPicked(folder) => state.new_folder(folder),
            Message::OpenText(file, name) => {
                if state.can_write(&file, &name) {
                    _ = context.spawn_background(move |_| {
                        let read = memory::load(file.as_ref()).map_err(|error| format!("{error:#}"));
                        Message::TextRead(file, name, read)
                    });
                }
            }
            Message::TextRead(file, name, read) => state.open_text(file, name, read),
            Message::WriteText(text) => state.write(text),
            Message::SaveText => {
                let draft = state.save_text();
                self.store_text(draft, context);
            }
            Message::KeepMine => {
                let draft = state.keep_mine();
                self.store_text(draft, context);
            }
            Message::KeepWriting => state.keep_writing(),
            Message::CaretToEnd => crate::caret::to_end(self.window as _),
            Message::PickFiles => {
                _ = context.run_window(|window| Message::PickFilesOver(window.as_raw() as isize));
            }
            Message::PickFilesOver(window) => {
                let start = state
                    .current()
                    .map_or(&state.work_dir, |current| &current.item.work_dir);
                let start = start.clone();
                _ = context.spawn_background(move |_| checked(crate::picker::files(window, &start)));
            }
            Message::Dropped(DroppedData::StorageItems(items)) => {
                let files = items.into_iter().map(|item| item.path).collect();
                _ = context.spawn_background(move |_| checked(files));
            }
            Message::Paste => {
                _ = context.spawn_background(move |_| {
                    let folder = Paths::from_env().providers.with_file_name("pasted");
                    match crate::paste::files(&folder) {
                        Ok(files) => checked(files),
                        Err(error) => Message::Attach(Vec::new(), Some(format!("{error:#}"))),
                    }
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
            Message::DismissDone => state.done = None,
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
                    let title = "Escolher pasta de skills";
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
            Message::PickExport(id) => {
                let over = |window: isize| Message::PickExportOver(window, id);
                _ = context.run_window(|window| over(window.as_raw() as isize));
            }
            Message::PickExportOver(window, id) => {
                let (start, name) = (state.work_dir.clone(), state.export_name(&id));
                _ = context.spawn_background(move |_| {
                    match crate::picker::save(window, &start, "Exportar conversa", &name) {
                        Some(file) => Message::Export(id, file),
                        None => Message::Nothing,
                    }
                });
            }
            Message::EditKey => state.dialog = Some(Dialog::Key(String::new())),
            Message::ChooseOld(id, on) => state.extensions.old.choose(id, on),
            Message::Notices(on) => self.change_settings(|settings| settings.notices_off = !on),
            Message::OldSeen => state.extensions.old.seen = true,
            Message::AskRemoveKey => state.dialog = Some(Dialog::RemoveKey),
            Message::FormName(text) => match &mut state.dialog {
                Some(Dialog::Rename { title, .. }) => *title = text,
                Some(Dialog::Section { name, .. }) => *name = text,
                Some(Dialog::Server(form)) => form.name = text,
                Some(Dialog::Store(source)) => *source = text,
                Some(Dialog::Rule(form)) => form.text = text,
                _ => {}
            },
            Message::FormUrl(text) => {
                if let Some(Dialog::Server(form)) = &mut state.dialog {
                    form.target = text;
                }
            }
            Message::FormKey(text) => match &mut state.dialog {
                Some(Dialog::Key(key)) => *key = text,
                Some(Dialog::Server(form)) => form.fields = text,
                _ => {}
            },
            Message::Listen(entry) => state.toggle_reading(entry),
            Message::Quiet => state.reading = None,
            Message::ShowEarlier => state.show_earlier(),
            Message::Dictate => {
                let free = state.talk.is_none() && state.dictation != Dictation::Transcribing;
                if state.has_dictation && state.has_box() && free {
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
            Message::Follow(Target::Content(shown)) => state.show_in_viewer(shown),
            Message::Follow(Target::Address(address)) => match links::read_file(&address) {
                Some((file, line)) => {
                    let work_dir = state
                        .current()
                        .map_or(&state.work_dir, |current| &current.item.work_dir);
                    let work_dir = work_dir.clone();
                    _ = context.spawn_background(move |_| {
                        Message::Look(match files::find(&work_dir, &file) {
                            Some(found) => Ok(Shown::File { found, line }),
                            None => Err(format!(
                                "Não foi possível abrir {file}: ele não existe mais, está na rede ou contém chaves"
                            )),
                        })
                    });
                }
                None if is_site(&address) => state.show_in_viewer(Shown::Site(address)),
                None => {}
            },
            Message::Look(Ok(shown)) => state.show_in_viewer(shown),
            Message::Look(Err(reason)) => state.error = Some(reason),
            Message::Viewer(serial, happening) => {
                if let Some(address) = state.viewer_event(serial, happening) {
                    state.show_in_viewer(Shown::Site(address));
                }
            }
            Message::WidenViewer => state.widen_viewer(),
            Message::ReloadViewer => state.reload_viewer(),
            Message::LeaveViewer => state.leave_viewer(),
            Message::ToggleViewer => state.toggle_viewer(),
            Message::ShowPage => state.show_page(),
            Message::NewTab => state.new_tab(),
            Message::SelectTab(serial) => state.select_tab(serial),
            Message::CloseTab(Some(serial)) => state.close_tab(serial),
            Message::CloseTab(None) => state.close_this_tab(),
            Message::NextTab(back) => state.next_tab(back),
            Message::Address(text) => state.type_address(text),
            Message::AddressFocus => {
                self.caret_timer = Some(context.set_timeout(LAYOUT_DELAY, Message::SelectAddress));
            }
            Message::SelectAddress => crate::caret::select_all(self.window as _),
            Message::FocusAddress => {
                _ = self.refs.address.request_focus();
            }
            Message::Visit => state.visit(),
            Message::PageBack => state.page_back(),
            Message::Browse(address) if is_site(&address) => update::open(&address),
            Message::Launch(found) => files::launch(&found),
            Message::Reveal(path) => files::reveal(&path),
            Message::ClearViewer => {
                state.close_viewers();
                _ = context.spawn_background(|_| {
                    Message::ViewerCleared(web::clear().map_err(|error| error.to_string()))
                });
            }
            Message::ViewerCleared(result) => match result {
                Ok(()) => state.done = Some("Dados do Visor apagados".to_owned()),
                Err(error) => {
                    state.error = Some(format!("Não foi possível apagar os dados do Visor: {error}"));
                }
            },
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
