//! Conversa nova e conversa em andamento.

use super::answer::{Answer, AnswerInput, Steps, StepsInput, Voice};
use super::changes;
use super::decision;
use super::files::{Files, FilesInput, file_glyph};
use super::sidebar;
use super::theme::{
    BODY, CAPTION, CORNER, MARGIN, OVERLAY_CORNER, Palette, READING, TITLE, card, code_family, code_weight,
    composer_button, glyph, icon, icon_button, labeled, line, mono, named_button, prose, quiet_button, text,
    with_fallback,
};
use super::work::{self, FullStep, FullStepInput, HelperCard, HelperInput, Thought, ThoughtInput};
use super::{Chat, Message, library, old};
use crate::agent::paths::is_remote;
use crate::content::{self, size};
use crate::diff::{Block, Kind};
use crate::menus;
use crate::protocol::{Display, EFFORTS};
use crate::state::{
    ChoiceKind, Conversation, Dictation, Entry, File, MAX_FOLDERS, Mention, Page, Signal, State, Step,
    folder_name, remaining, style_name,
};
use std::path::Path;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};
use windows_reactor::*;

/// Altura da caixa de mensagem com uma linha.
const COMPOSER: f64 = 104.0;
/// Faixa dos botões dela, embaixo do texto.
const BUTTONS: f64 = 52.0;
/// Anexos lado a lado na caixa de mensagem.
const FILES_PER_ROW: usize = 3;
/// Altura das imagens anexadas.
const PICTURE: f64 = 64.0;
/// Largura do painel de limites.
const PANEL: f64 = 280.0;

pub struct Refs {
    pub input: ElementRef<TextBox>,
    /// O campo do cartão de decisão.
    pub card: ElementRef<TextBox>,
    pub scroll: ElementRef<ScrollView>,
    pub search: ElementRef<TextBox>,
    /// O editor de um texto que o Claude lê.
    pub text: ElementRef<TextBox>,
    /// A lista da "/" e do "@".
    pub choices: ElementRef<ScrollView>,
    /// As abas do Visor e o endereço da que está aberta.
    pub tabs: ElementRef<ScrollView>,
    pub address: ElementRef<TextBox>,
}

impl Refs {
    /// Deixa à vista a escolha destacada, com uma vizinha de cada lado.
    pub fn show_choice(&self, mention: &Mention) {
        let offset = (mention.selected as f64 - 1.0).max(0.0) * choice_size(mention).0;
        _ = self.choices.request_scroll_to(0.0, offset, false, |_| {});
    }
}

/// Mostra ou esconde o Visor. Diz também quando o Claude espera a página dele.
pub fn browser_button(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let (name, hint) = match (state.is_page_wanted(), state.viewer().is_some()) {
        (true, _) => (
            "Voltar à página do Claude",
            "O Claude espera para usar a página dele",
        ),
        (_, true) => ("Esconder o navegador", "Esconder o navegador; as abas continuam"),
        _ => ("Navegador", "Navegador"),
    };
    if state.is_page_wanted() {
        let content = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(8.0)
            .children((
                sidebar::signal(palette, Signal::Waiting),
                line(name, BODY, palette.primary),
            ));
        return Button::new()
            .content(content)
            .automation_name(name)
            .on_click(context.message(Message::ShowPage))
            .tooltip(hint);
    }
    icon_button(glyph::WEB, name, palette.primary)
        .on_click(context.message(Message::ToggleViewer))
        .tooltip(hint)
}

/// O título da conversa, a pasta e o menu dela, no alto da página.
pub fn about(
    state: &State,
    conversation: &Conversation,
    available: f64,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Grid {
    let item = &conversation.item;
    let title = line(state.title(&item.session_id), BODY, palette.primary)
        .font_weight(FontWeight::SEMI_BOLD)
        .max_width((available * 0.5).max(120.0))
        .automation_heading_level(AutomationHeadingLevel::Level1);
    let options = icon_button(glyph::MORE, "Opções da conversa", palette.primary)
        .menu(sidebar::conversation_menu(&state.places(), item, context));
    let folder = labeled(
        glyph::FOLDER,
        state.folder_label(&item.work_dir),
        palette.secondary,
    );
    let mut parts = vec![
        keyed(
            "folder",
            folder
                .grid_column(1)
                .margin(Thickness::new(12.0, 0.0, 0.0, 0.0))
                .horizontal_alignment(HorizontalAlignment::Left)
                .tooltip(&item.work_dir),
        ),
        keyed("title", title),
        keyed(
            "browser",
            Border::new()
                .grid_column(4)
                .content(browser_button(state, palette, context)),
        ),
        keyed("options", Border::new().grid_column(5).content(options)),
    ];
    if let Some(changes) = changes::button(state, conversation, palette, context) {
        parts.push(keyed("changes", Border::new().grid_column(3).content(changes)));
    }
    if let Some(tasks) = work::tasks_button(conversation, palette, context) {
        parts.push(keyed("tasks", Border::new().grid_column(2).content(tasks)));
    }
    Grid::new()
        .columns([
            GridLength::Auto,
            GridLength::STAR,
            GridLength::Auto,
            GridLength::Auto,
            GridLength::Auto,
            GridLength::Auto,
        ])
        .column_spacing(4.0)
        .margin(Thickness::new(MARGIN, 8.0, MARGIN, 8.0))
        .keyed_children(parts)
}

pub fn new_conversation(
    state: &State,
    focused: bool,
    roomy: bool,
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Grid {
    let title = match state.project_name(&state.work_dir) {
        folder if folder.is_empty() => "O que vamos fazer?".to_owned(),
        folder => format!("O que vamos fazer em {folder}?"),
    };
    let title = line(title, TITLE, palette.primary)
        .font_weight(FontWeight::SEMI_BOLD)
        .horizontal_alignment(HorizontalAlignment::Center)
        .margin(Thickness::new(0.0, 0.0, 0.0, 24.0))
        .automation_heading_level(AutomationHeadingLevel::Level1);
    // Um pouco acima do centro, onde o olho espera o começo da página.
    Grid::new()
        .rows([GridLength::Star(2.0), GridLength::Auto, GridLength::Star(3.0)])
        .children((
            StackPanel::new()
                .grid_row(1)
                .max_width(READING)
                .margin(Thickness::xy(MARGIN, 0.0))
                .children((
                    Grid::new().keyed_children(old::hint(state, palette, context)),
                    title,
                    composer(state, focused, palette, refs, context),
                    status_bar(state, roomy, palette, context),
                )),
            // A lista fica no espaço livre de baixo, e nada se move.
            Grid::new()
                .grid_row(2)
                .max_width(READING)
                .margin(Thickness::new(MARGIN, 8.0, MARGIN, 0.0))
                .vertical_alignment(VerticalAlignment::Top)
                .keyed_children(choice_list(state, palette, refs, context)),
        ))
}

pub fn conversation(
    state: &State,
    conversation: &Conversation,
    (focused, roomy): (bool, bool),
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Grid {
    if !conversation.can_write() {
        let (reason, actions) = if conversation.item.old {
            let reason = "Conversa da versão anterior, que o Claude Code não tem. Dá para ler e copiar, mas não para continuar";
            (reason, Vec::new())
        } else {
            let reason = "Esta conversa está aberta no terminal. Feche-a lá antes de continuar aqui: escrever nos dois lugares a dividiria em duas";
            let id = conversation.item.session_id.clone();
            let here = named_button(glyph::CHAT, "Continuar aqui")
                .on_click(context.message(Message::Terminal(id, false)));
            (reason, vec![keyed("here", here)])
        };
        let notice = library::notice(reason, actions, palette)
            .max_width(READING)
            .margin(Thickness::new(MARGIN, 8.0, MARGIN, 16.0))
            .grid_row(1);
        return Grid::new()
            .rows([GridLength::STAR, GridLength::Auto])
            .children((history(state, conversation, palette, refs, context), notice));
    }
    let mut rows = vec![
        keyed("history", history(state, conversation, palette, refs, context)),
        keyed(
            "status",
            Grid::new()
                .max_width(READING)
                .margin(Thickness::new(MARGIN, 0.0, MARGIN, 8.0))
                .grid_row(3)
                .children((status_bar(state, roomy, palette, context),)),
        ),
    ];
    if let Some(permission) = conversation.deciding() {
        let card = decision::view(permission, conversation.permissions.len(), palette, refs, context);
        rows.push(keyed(format!("card-{}", permission.id), card.grid_row(1)));
    }
    let mut writing = Vec::new();
    if let Some(queue) = work::queue(conversation, palette, context) {
        writing.push(keyed("queue", queue));
    }
    if !decision::replaces_box(state, conversation) {
        let composer = composer(state, focused, palette, refs, context);
        writing.push(keyed("composer", composer));
    }
    if !writing.is_empty() {
        let writing = StackPanel::new()
            .spacing(8.0)
            .max_width(READING)
            .margin(Thickness::new(MARGIN, 8.0, MARGIN, 0.0))
            .keyed_children(writing);
        rows.push(keyed("writing", writing.grid_row(2)));
    }
    if let Some(list) = choice_list(state, palette, refs, context) {
        // Por cima do fim da conversa, que assim não se move.
        let list = Grid::new()
            .grid_row(0)
            .grid_row_span(2)
            // Passa das bordas do texto, que de outro modo apareceria nos cantos redondos.
            .max_width(READING + 16.0)
            .margin(Thickness::xy(MARGIN - 8.0, 0.0))
            .vertical_alignment(VerticalAlignment::Bottom)
            .keyed_children([list]);
        rows.push(keyed("choices", list));
    }
    Grid::new()
        .rows([
            GridLength::STAR,
            GridLength::Auto,
            GridLength::Auto,
            GridLength::Auto,
        ])
        .keyed_children(rows)
}

fn history(
    state: &State,
    conversation: &Conversation,
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> ScrollView {
    let display = conversation.item.display;
    let work_dir = &conversation.item.work_dir;
    let (parts, hidden) = conversation.parts();
    let mut views = Vec::new();
    if hidden > 0 {
        let earlier = quiet_button()
            .horizontal_alignment(HorizontalAlignment::Center)
            .content(line("Mostrar o que veio antes", BODY, palette.primary))
            .on_click(context.message(Message::ShowEarlier));
        views.push(keyed("earlier", earlier));
    }
    for (index, chunk) in parts {
        let last = index + chunk.len() == conversation.entries.len();
        let view: View = match &chunk[0] {
            Entry::Tool(Step {
                said: Some(said),
                stage,
                ..
            }) => decision::said(said, *stage, work_dir, palette),
            Entry::Tool(_) if display == Display::Full => {
                let steps = chunk.iter().enumerate().filter_map(|(index, entry)| match entry {
                    Entry::Tool(step) => Some(keyed(
                        index,
                        View::component::<FullStep>(FullStepInput {
                            action: Rc::clone(&step.action),
                            stage: step.stage,
                            output: Rc::clone(&step.output),
                            palette: *palette,
                        }),
                    )),
                    _ => None,
                });
                StackPanel::new().spacing(8.0).keyed_children(steps).into()
            }
            Entry::Tool(_) => {
                let actions = chunk.iter().filter_map(|entry| match entry {
                    Entry::Tool(step) => Some((Rc::clone(&step.action), step.stage)),
                    _ => None,
                });
                View::component::<Steps>(StepsInput {
                    actions: actions.collect(),
                    palette: *palette,
                    live: last && conversation.busy,
                })
            }
            Entry::User { id, text, files } => {
                let message = card()
                    .corner_radius(OVERLAY_CORNER)
                    .padding(Thickness::xy(12.0, 8.0))
                    .horizontal_alignment(HorizontalAlignment::Right)
                    .content(said(text, files, work_dir, palette));
                let back = conversation.can_go_back(id).then(|| {
                    let button = quiet_button()
                        .horizontal_alignment(HorizontalAlignment::Right)
                        .automation_name("Voltar até aqui")
                        .content(
                            StackPanel::new()
                                .orientation(Orientation::Horizontal)
                                .spacing(4.0)
                                .children((
                                    icon(glyph::UNDO, palette.secondary).font_size(12.0),
                                    line("Voltar até aqui", CAPTION, palette.secondary),
                                )),
                        )
                        .on_click(context.message(Message::AskBack(id.clone())))
                        .tooltip("Volta os arquivos ou a conversa para antes desta mensagem");
                    keyed("back", button)
                });
                StackPanel::new()
                    .spacing(2.0)
                    .margin(Thickness::new(96.0, 8.0, 0.0, 8.0))
                    .keyed_children([keyed("message", message)].into_iter().chain(back))
                    .into()
            }
            // Componente próprio: só a resposta que mudou é interpretada de novo.
            Entry::Agent(content) => View::component::<Answer>(AnswerInput {
                text: content.clone(),
                work_dir: work_dir.clone(),
                live: last && conversation.busy,
                made: if conversation.ends_turn(index) {
                    conversation.made(index)
                } else {
                    Vec::new()
                },
                palette: *palette,
                finished: conversation.ends_turn(index).then_some(if last {
                    conversation.item.updated_at
                } else {
                    0
                }),
                voice: state.has_voice.then(|| match state.reading_of(index) {
                    Some(reading) if reading.sounding => Voice::Speaking,
                    Some(_) => Voice::Preparing,
                    None => Voice::Quiet,
                }),
                on_listen: context.callback(move |()| Message::Listen(index)),
            }),
            Entry::Thinking { text, seconds } => View::component::<Thought>(ThoughtInput {
                text: text.clone(),
                seconds: *seconds,
                live: last && conversation.busy,
                open: display != Display::Brief,
                palette: *palette,
            }),
            Entry::Helper(helper) => {
                let id = helper.step.id.clone();
                let task = conversation.task_of(&helper.step);
                let stop = task.map(|task| task.id.clone()).unwrap_or_default();
                View::component::<HelperCard>(HelperInput {
                    helper: Rc::clone(helper),
                    work_dir: work_dir.clone(),
                    task: task.cloned(),
                    live: conversation.busy,
                    open: display == Display::Full,
                    palette: *palette,
                    on_open: context.callback(move |()| Message::OpenHelper(id.clone())),
                    on_stop: context.callback(move |()| Message::StopTask(stop.clone())),
                })
            }
            Entry::Notice(content) => text(content, CAPTION, palette.secondary).into(),
            Entry::Error(content) => InfoBar::new()
                .severity(InfoBarSeverity::Error)
                .is_open(true)
                .is_closable(false)
                .message(content)
                .into(),
        };
        // Outro modo de exibição, outro padrão: o que o usuário abriu ou fechou não vale nele.
        views.push(keyed(format!("{index}/{display:?}"), view));
    }
    if conversation.busy && conversation.permissions.is_empty() {
        let ring = ProgressRing::new().is_active(true).width(16.0).height(16.0);
        let mut parts = vec![
            keyed("ring", ring),
            keyed("text", text("Trabalhando", CAPTION, palette.secondary)),
        ];
        if state.reading.as_ref().is_some_and(|reading| reading.sounding) {
            let quiet = icon_button(glyph::STOP, "Parar leitura", palette.secondary)
                .on_click(context.message(Message::Quiet))
                .tooltip("Parar leitura");
            parts.push(keyed("quiet", quiet));
        }
        let working = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .height(32.0)
            .spacing(12.0)
            .keyed_children(parts);
        views.push(keyed("working", working));
    }
    ScrollView::new()
        .element_ref(&refs.scroll)
        // Acompanha o fim da conversa, a menos que o usuário role para cima.
        .vertical_anchor_ratio(1.0)
        .content(
            StackPanel::new()
                .spacing(16.0)
                .max_width(READING)
                .margin(Thickness::new(MARGIN, 0.0, MARGIN, 24.0))
                .keyed_children(views),
        )
}

/// Mensagem do usuário: os anexos e, embaixo, o texto.
fn said(text: &str, files: &[String], work_dir: &str, palette: &Palette) -> StackPanel {
    let files = (!files.is_empty()).then(|| {
        let files = FilesInput {
            work_dir: work_dir.to_owned(),
            files: files.to_vec(),
            palette: *palette,
        };
        keyed("files", View::component::<Files>(files))
    });
    let text = (!text.is_empty()).then(|| keyed("text", prose(text, BODY, palette.primary)));
    StackPanel::new()
        .spacing(8.0)
        .keyed_children(files.into_iter().chain(text))
}

pub fn change_block(block: &Block, palette: &Palette) -> Border {
    let (mark, color, fill) = match block.kind {
        Kind::Same => (' ', palette.secondary, Color::transparent()),
        Kind::Removed => ('\u{2212}', palette.removed, palette.removed_fill),
        Kind::Added => ('+', palette.added, palette.added_fill),
    };
    let lines: Vec<String> = block
        .text
        .split('\n')
        .map(|line| format!("{mark} {line}"))
        .collect();
    Border::new()
        .background(fill)
        .padding(Thickness::xy(12.0, 4.0))
        .content(
            mono(lines.join("\n"), color)
                .line_height(20.0)
                .text_wrapping(TextWrapping::Wrap)
                .is_text_selection_enabled(true),
        )
}

pub fn code(content: &str, palette: &Palette) -> Border {
    Border::new()
        .border_brush(palette.hairline)
        .border_thickness(1.0)
        .corner_radius(CORNER)
        .padding(Thickness::xy(16.0, 12.0))
        .content(
            mono(content, palette.primary)
                .line_height(20.0)
                .text_wrapping(TextWrapping::Wrap)
                .is_text_selection_enabled(true),
        )
}

/// A caixa de mensagem: anexos em cima, texto no meio e os botões embaixo.
fn composer(
    state: &State,
    focused: bool,
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Border {
    let sender = context.sender();
    let draft = state.composing();
    let placeholder = match state.dictation {
        _ if state.talk.is_some() => state.talk_status().unwrap_or_default(),
        Dictation::Listening => "Ouvindo. Enter termina, Esc descarta",
        Dictation::Transcribing => "Transcrevendo",
        Dictation::Off => "Digite / para comandos e @ para arquivos",
    };
    // Com anexos em cima, só os cantos de baixo são arredondados.
    let top = if draft.files.is_empty() {
        OVERLAY_CORNER
    } else {
        0.0
    };
    let corners = CornerRadius::new(top, top, OVERLAY_CORNER, OVERLAY_CORNER);
    // Mais fechada que a da moldura: o contorno do campo fica todo debaixo de `cover`.
    let inner = |corner: f64| if corner > 0.0 { corner + 4.0 } else { 0.0 };
    let hidden = CornerRadius::new(
        inner(top),
        inner(top),
        inner(OVERLAY_CORNER),
        inner(OVERLAY_CORNER),
    );
    let input = TextBox::new()
        .element_ref(&refs.input)
        .automation_name("Mensagem")
        .placeholder_text(placeholder)
        .text(&draft.text)
        .accepts_return(true)
        .text_wrapping(TextWrapping::Wrap)
        .background(palette.field)
        .corner_radius(hidden)
        .padding(Thickness::new(16.0, 16.0, 16.0, BUTTONS))
        .min_height(COMPOSER)
        .max_height(320.0)
        .on_text_changed(context.callback(|text: Rc<str>| Message::Draft(text.to_string())));
    let choosing = state.mention.is_some();
    let listening = state.dictation == Dictation::Listening;
    let talking = state.talk.is_some();
    let card = state.card_has_keys();
    let input = Border::new()
        .on_got_focus(context.callback(|_: FocusEventInfo| Message::ComposerFocus(true)))
        .on_lost_focus(context.callback(|_: FocusEventInfo| Message::ComposerFocus(false)))
        .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
            let next_mode = info.key == VirtualKey::TAB && info.modifiers == InputModifiers::SHIFT;
            if next_mode && !choosing {
                return sender.send(Message::NextMode);
            }
            let paste = info.key == VirtualKey::V && info.modifiers == InputModifiers::CONTROL
                || info.key == VirtualKey::INSERT && info.modifiers == InputModifiers::SHIFT;
            // Um texto copiado é com o próprio campo.
            if paste && crate::paste::has_files() {
                return sender.send(Message::Paste);
            }
            // Shift+Enter continua quebrando a linha.
            if info.modifiers != InputModifiers::NONE {
                return false;
            }
            let message = match info.key {
                VirtualKey::ENTER if !card || listening => Message::Enter,
                VirtualKey::ESCAPE if listening => Message::CancelDictation,
                VirtualKey::TAB if choosing => Message::Enter,
                VirtualKey::UP if choosing => Message::MoveMention(false),
                VirtualKey::DOWN if choosing => Message::MoveMention(true),
                VirtualKey::ESCAPE if choosing => Message::CloseMention,
                VirtualKey::ESCAPE if talking => Message::Talk,
                // Com um pedido na tela e nada escrito, as teclas são do cartão.
                _ if card => return decision::key(&info, false).is_some_and(|message| sender.send(message)),
                _ => return false,
            };
            sender.send(message)
        }))
        .content(input);
    // Cobre o contorno e o sublinhado que o WinUI desenha no campo. Os de fora são iguais,
    // mas incluem os anexos.
    let (background, fill) = if focused {
        (palette.field_under_focus, palette.field_focused)
    } else {
        (palette.field, palette.field)
    };
    let cover = Border::new()
        .is_hit_test_visible(false)
        .border_brush(fill)
        .border_thickness(4.0)
        .corner_radius(corners);
    Border::new()
        .background(background)
        .border_brush(palette.hairline)
        .border_thickness(1.0)
        .corner_radius(OVERLAY_CORNER)
        .content(
            Grid::new().rows([GridLength::Auto, GridLength::Auto]).children((
                Grid::new().keyed_children(attachments(&draft.files, fill, palette, context)),
                Grid::new()
                    .grid_row(1)
                    .children((input, cover, controls(state, context))),
            )),
        )
}

fn attachments(
    files: &[File],
    fill: Color,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Option<KeyedView> {
    let remove = |file: &File| {
        icon_button(
            glyph::CLOSE,
            &format!("Remover {}", folder_name(&file.path)),
            palette.primary,
        )
        .on_click(context.message(Message::Detach(file.path.clone())))
    };
    let (images, others): (Vec<_>, Vec<_>) = files
        .iter()
        // Um arquivo da rede só é aberto ao enviar.
        .partition(|file| file.image && !is_remote(Path::new(&file.path)));
    let pictures = images.iter().filter_map(|file| {
        let image = Image::new().source_file(&file.path).ok()?;
        let close = Border::new()
            .background(palette.flyout)
            .corner_radius(CORNER)
            .horizontal_alignment(HorizontalAlignment::Right)
            .vertical_alignment(VerticalAlignment::Top)
            .margin(4.0)
            .content(remove(file).width(24.0).height(24.0).padding(0.0));
        let picture = Border::new()
            .automation_name(folder_name(&file.path))
            .background(palette.raised)
            .corner_radius(CORNER)
            .width(PICTURE * 1.5)
            .height(PICTURE)
            .content(Grid::new().children((image.stretch(Stretch::UniformToFill), close)))
            .tooltip(&file.path);
        Some(keyed(file.path.as_str(), picture))
    });
    let pictures = ScrollView::new()
        .horizontal_scroll_bar_visibility(ScrollingScrollBarVisibility::Auto)
        .vertical_scroll_bar_visibility(ScrollingScrollBarVisibility::Hidden)
        .content_orientation(ScrollingContentOrientation::Horizontal)
        .content(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.0)
                .keyed_children(pictures),
        );
    let cards = others.iter().enumerate().map(|(index, file)| {
        let name = folder_name(&file.path);
        let extension = Path::new(&file.path).extension();
        let kind = extension.map_or_else(String::new, |kind| kind.to_string_lossy().to_uppercase() + " · ");
        let content = Grid::new()
            .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
            .column_spacing(12.0)
            .children((
                icon(
                    file_glyph(content::kind_of(Path::new(&file.path))),
                    palette.secondary,
                ),
                StackPanel::new()
                    .grid_column(1)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        line(&name, BODY, palette.primary),
                        line(format!("{kind}{}", size(file.size)), CAPTION, palette.secondary),
                    )),
                remove(file).grid_column(2),
            ));
        let card = Border::new()
            .grid_row((index / FILES_PER_ROW) as i32)
            .grid_column((index % FILES_PER_ROW) as i32)
            .background(palette.raised)
            .corner_radius(CORNER)
            .padding(Thickness::new(12.0, 8.0, 4.0, 8.0))
            .content(content)
            .tooltip(&file.path);
        keyed(file.path.as_str(), card)
    });
    let cards = Grid::new()
        .columns([GridLength::STAR; FILES_PER_ROW])
        .rows(vec![GridLength::Auto; others.len().div_ceil(FILES_PER_ROW)])
        .column_spacing(8.0)
        .row_spacing(8.0)
        .keyed_children(cards);
    let rows = [
        (!images.is_empty()).then(|| keyed("pictures", pictures)),
        (!others.is_empty()).then(|| keyed("cards", cards)),
    ];
    let strip = Border::new()
        .background(fill)
        .corner_radius(CornerRadius::new(OVERLAY_CORNER, OVERLAY_CORNER, 0.0, 0.0))
        .padding(Thickness::new(8.0, 8.0, 8.0, 0.0))
        .content(
            StackPanel::new()
                .spacing(8.0)
                .keyed_children(rows.into_iter().flatten()),
        );
    (!files.is_empty()).then(|| keyed("files", strip))
}

/// Altura de cada linha da lista e quantas aparecem sem rolar.
fn choice_size(mention: &Mention) -> (f64, usize) {
    match mention.choices.first().map(|choice| choice.kind) {
        Some(ChoiceKind::Command) => (56.0, 5),
        _ => (40.0, 7),
    }
}

/// O que combina com a "/" ou o "@" sendo digitado.
fn choice_list(
    state: &State,
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Option<KeyedView> {
    let mention = state.mention.as_ref()?;
    let (height, most) = choice_size(mention);
    let visible = mention.choices.len().min(most) as f64;
    let rows = mention.choices.iter().enumerate().map(|(index, choice)| {
        let origin = line(&choice.origin, CAPTION, palette.secondary)
            .max_width(200.0)
            // Na mesma linha de base do nome, que é maior.
            .margin(Thickness::new(0.0, 2.0, 0.0, 0.0));
        let content: View = if choice.kind == ChoiceKind::Command {
            StackPanel::new()
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(8.0)
                        .children((
                            line(&choice.title, BODY, palette.primary)
                                .font_family(with_fallback(code_family()))
                                .font_weight(code_weight(code_family()))
                                .max_width(400.0),
                            origin,
                        )),
                    line(&choice.detail, CAPTION, palette.secondary),
                ))
                .into()
        } else {
            let sign = match choice.kind {
                ChoiceKind::Folder => Some(glyph::FOLDER),
                ChoiceKind::Agent => Some(glyph::AGENT),
                ChoiceKind::File => Some(file_glyph(content::kind_of(Path::new(&choice.title)))),
                ChoiceKind::Option | ChoiceKind::Command => None,
            };
            let sign = sign.map(|sign| {
                keyed(
                    "icon",
                    icon(sign, palette.secondary).margin(Thickness::new(0.0, 0.0, 12.0, 0.0)),
                )
            });
            Grid::new()
                .columns([
                    GridLength::Auto,
                    GridLength::Auto,
                    GridLength::STAR,
                    GridLength::Auto,
                ])
                .children((
                    Grid::new().keyed_children(sign),
                    line(&choice.title, BODY, palette.primary)
                        .max_width(320.0)
                        .grid_column(1),
                    line(&choice.detail, CAPTION, palette.secondary)
                        .margin(Thickness::xy(12.0, 0.0))
                        .grid_column(2),
                    origin.grid_column(3),
                ))
                .into()
        };
        let button = Button::new()
            .style(ButtonStyle::Subtle)
            .height(height)
            .padding(Thickness::xy(12.0, 0.0))
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .horizontal_content_alignment(HorizontalAlignment::Stretch)
            .automation_name(format!("{}, {}. {}", choice.title, choice.origin, choice.detail))
            .content(content)
            .on_click(context.message(Message::Choose(index)));
        let fill = if index == mention.selected {
            palette.raised
        } else {
            Color::transparent()
        };
        let row = Border::new()
            .background(fill)
            .corner_radius(CORNER)
            .content(button);
        keyed(
            format!("{} {} {}", choice.title, choice.detail, choice.origin),
            row,
        )
    });
    let list = Border::new()
        .automation_name("Sugestões")
        .background(palette.flyout)
        .border_brush(palette.flyout_stroke)
        .border_thickness(1.0)
        .corner_radius(OVERLAY_CORNER)
        .padding(4.0)
        .content(
            ScrollView::new()
                .element_ref(&refs.choices)
                .height(visible * height)
                .content(StackPanel::new().keyed_children(rows)),
        );
    Some(keyed("choices", list))
}

/// Anexar à esquerda; ditar, limites, conversar e parar à direita. Quem envia é o Enter.
fn controls(state: &State, context: &ViewContext<Chat>) -> Grid {
    let current = state.current();
    let attach = composer_button(glyph::ADD, "Adicionar arquivos")
        .style(ButtonStyle::Subtle)
        .on_click(context.message(Message::PickFiles))
        .tooltip("Adicionar arquivos");
    let busy = current.is_some_and(|conversation| conversation.busy);
    let stop = busy.then(|| {
        let stop = composer_button(glyph::STOP, "Parar").on_click(context.message(Message::Stop));
        keyed("stop", stop)
    });
    // Ouvindo, o botão é o de terminar; transcrevendo, só espera.
    let dictate: View = match state.dictation {
        Dictation::Off => composer_button(glyph::MICROPHONE, "Ditar")
            .style(ButtonStyle::Subtle)
            .on_click(context.message(Message::Dictate))
            .tooltip("Ditar (Ctrl+R)"),
        Dictation::Listening => composer_button(glyph::STOP, "Terminar ditado")
            .style(ButtonStyle::Accent)
            .on_click(context.message(Message::Dictate))
            .tooltip("Terminar e transcrever (Enter)"),
        Dictation::Transcribing => ProgressRing::new()
            .is_active(true)
            .width(16.0)
            .height(16.0)
            .margin(10.0)
            .into(),
    };
    let dictate_key = match state.dictation {
        Dictation::Off => "dictate",
        Dictation::Listening => "listening",
        Dictation::Transcribing => "transcribing",
    };
    let dictate = (state.has_dictation && state.talk.is_none()).then(|| keyed(dictate_key, dictate));
    let can_talk = state.has_voice && state.has_dictation && state.dictation == Dictation::Off;
    let talk = can_talk.then(|| match state.talk {
        Some(_) => {
            let end = composer_button(glyph::TALK, "Encerrar conversa por voz")
                .style(ButtonStyle::Accent)
                .on_click(context.message(Message::Talk))
                .tooltip("Encerrar conversa por voz (Esc)");
            keyed("talking", end)
        }
        None => {
            let start = composer_button(glyph::TALK, "Conversar por voz")
                .style(ButtonStyle::Subtle)
                .on_click(context.message(Message::Talk))
                .tooltip("Conversar por voz");
            keyed("talk", start)
        }
    });
    let buttons = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .keyed_children(dictate.into_iter().chain(talk).chain(stop));
    Grid::new()
        .height(36.0)
        .margin(8.0)
        .vertical_alignment(VerticalAlignment::Bottom)
        .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
        .children((attach, buttons.grid_column(2)))
}

/// Embaixo da caixa de mensagem: a pasta e o modo à esquerda; o modelo, o esforço e os limites à direita.
/// Sem espaço (`roomy`), os da direita ficam só com o texto.
fn status_bar(state: &State, roomy: bool, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let folder: View = match state.current() {
        Some(conversation) => {
            let folder = &conversation.item.work_dir;
            line(state.folder_label(folder), BODY, palette.secondary)
                .margin(Thickness::xy(8.0, 0.0))
                .tooltip(folder)
        }
        None => folder_menu(state, palette, context),
    };
    let model = model_menu(state, roomy, palette, context);
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto])
        .column_spacing(8.0)
        .height(40.0)
        .margin(Thickness::xy(8.0, 0.0))
        .children((
            Border::new()
                .horizontal_alignment(HorizontalAlignment::Left)
                .vertical_alignment(VerticalAlignment::Center)
                .content(
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(8.0)
                        .children((folder, decision::mode_button(state, palette, context))),
                ),
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .grid_column(1)
                .content(model),
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .grid_column(2)
                .content(limits_button(state, roomy, palette, context)),
        ))
}

/// Abre o painel com os limites do plano; fora dele, nada do uso aparece.
fn limits_button(state: &State, roomy: bool, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let content: View = if roomy {
        labeled(glyph::GAUGE, "Limites", palette.primary).into()
    } else {
        line("Limites", BODY, palette.primary).into()
    };
    quiet_button()
        .automation_name("Limites")
        .content(content)
        .on_click(context.message(Message::ViewLimits))
        .flyout_with(
            Flyout::rich(usage_panel(state, false, palette, context))
                .placement(FlyoutPlacement::BottomEdgeAlignedRight),
        )
        .tooltip("Contexto da conversa e limites de uso")
}

/// O que ocupa o contexto da conversa e, embaixo, os limites do plano.
pub fn usage_panel(
    state: &State,
    in_dialog: bool,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> StackPanel {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |time| time.as_secs());
    let limits: Vec<_> = state
        .limits
        .iter()
        .flatten()
        .map(|limit| {
            let left = limit.resets_at.and_then(|until| remaining(until, now));
            // Já renovou, mesmo que ninguém tenha perguntado de novo.
            let renewed = limit.resets_at.is_some() && left.is_none();
            (limit, if renewed { 0 } else { limit.used }, left)
        })
        .collect();
    let title = line("Limites do plano", BODY, palette.primary)
        .font_weight(FontWeight::SEMI_BOLD)
        .max_width(PANEL);
    let rows = limits.iter().enumerate().map(|(index, (limit, used, left))| {
        let left = match left {
            Some(left) => format!("Renova em {left}"),
            None => "Renovado agora há pouco".to_owned(),
        };
        let row = StackPanel::new().spacing(4.0).children((
            Grid::new()
                .columns([GridLength::STAR, GridLength::Auto])
                .children((
                    line(&limit.name, BODY, palette.primary),
                    percent(&limit.name, *used, palette).grid_column(1),
                )),
            meter(*used, palette),
            line(
                if limit.resets_at.is_some() {
                    left.as_str()
                } else {
                    "Sem data para renovar"
                },
                CAPTION,
                palette.secondary,
            ),
        ));
        keyed(index, row)
    });
    let none = limits
        .is_empty()
        .then(|| keyed("none", prose(state.no_limits(), BODY, palette.secondary)));
    let current = state.current().filter(|current| current.can_write());
    let used = current.map(|current| {
        let usage = changes::usage(current, PANEL, in_dialog, palette, context);
        keyed("context", usage)
    });
    let limits = StackPanel::new().spacing(8.0).children((
        title,
        StackPanel::new().spacing(16.0).keyed_children(rows.chain(none)),
    ));
    StackPanel::new()
        .width(PANEL)
        .spacing(24.0)
        .keyed_children(used.into_iter().chain([keyed("limits", limits)]))
}

/// Verde, amarelo e vermelho, conforme falta menos para acabar.
fn usage_color(used: u8, palette: &Palette) -> Color {
    match used {
        80.. => palette.removed,
        50.. => palette.caution,
        _ => palette.added,
    }
}

fn percent(name: &str, used: u8, palette: &Palette) -> TextBlock {
    line(format!("{used}%"), CAPTION, usage_color(used, palette)).automation_name(format!("{name} {used}%"))
}

fn meter(used: u8, palette: &Palette) -> Border {
    let filled = Border::new()
        .width(PANEL * f64::from(used.min(100)) / 100.0)
        .corner_radius(2.0)
        .background(usage_color(used, palette))
        .horizontal_alignment(HorizontalAlignment::Left);
    Border::new()
        .width(PANEL)
        .height(4.0)
        .corner_radius(2.0)
        .background(palette.hairline)
        .vertical_alignment(VerticalAlignment::Center)
        .content(filled)
}

/// Projetos conhecidos e o seletor de pastas do Windows.
fn folder_menu(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> View {
    const PICK: &str = "pick";
    const APART: &str = "apart";
    let places = state.places();
    let folders = places.folders.iter().take(MAX_FOLDERS);
    let folders = folders.map(|(folder, label)| menus::item(folder.as_str(), glyph::FOLDER, label));
    let pick = [
        MenuItem::separator("separator"),
        menus::item(PICK, glyph::OPEN_FOLDER, "Escolher outra pasta"),
    ];
    let apart = state.starts_apart();
    let copy = state.can_start_apart().then(|| {
        [
            MenuItem::separator("line"),
            menus::item(
                APART,
                glyph::FORK,
                if apart {
                    "✓\u{2002}Trabalhar em uma cópia separada"
                } else {
                    "Trabalhar em uma cópia separada"
                },
            ),
        ]
    });
    let hint = if apart {
        "Uma pasta e um ramo do git só desta conversa, a partir do último commit. O que ainda não está em um commit não vai junto"
    } else {
        &state.work_dir
    };
    let name = match state.folder_label(&state.work_dir) {
        folder if folder.is_empty() => "Escolher pasta".to_owned(),
        folder if apart => format!("{folder}, cópia separada"),
        folder => folder,
    };
    quiet_button()
        .automation_name("Pasta do projeto")
        .content(dropdown(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.0)
                .children((
                    icon(glyph::FOLDER, palette.primary),
                    line(name, BODY, palette.primary).max_width(240.0),
                )),
            palette,
        ))
        .menu(Menu::new(
            folders.chain(pick).chain(copy.into_iter().flatten()),
            context.callback(move |key: Key| match key.as_str() {
                Some(APART) => Message::Apart(!apart),
                Some(PICK) | None => Message::PickFolder,
                Some(folder) => Message::Folder(Some(folder.to_owned())),
            }),
        ))
        .tooltip(hint)
}

/// Os modelos e, em um submenu, o esforço.
fn model_menu(state: &State, roomy: bool, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let name = match (state.current(), state.selected_model()) {
        (Some(conversation), _) => state.model_name(conversation),
        (None, Some(model)) => &model.name,
        (None, None) if state.checking => "Procurando modelos",
        (None, None) => "Escolher modelo",
    };
    let shown = state.shown_model();
    let models = state.account.models.iter().enumerate();
    let models = models.map(|(index, model)| {
        let name = checked(&model.name, Some(index) == shown);
        MenuItem::item(format!("model/{index}"), name)
    });
    let none = state.account.models.is_empty();
    let none = none.then(|| MenuItem::item("account/", "Verificar a conta"));
    let effort = effort_name(state.shown_effort());
    let efforts = effort.map(|shown| {
        let items = EFFORTS.iter();
        let items =
            items.map(|(id, name)| MenuItem::item(format!("effort/{id}"), checked(name, *name == shown)));
        MenuItem::submenu("efforts", "Esforço", items)
    });
    let style = state.shown_style();
    let styles = state.styles().iter();
    let styles: Vec<_> = styles
        .map(|id| MenuItem::item(format!("style/{id}"), checked(style_name(id), id == style)))
        .collect();
    let styles = (!styles.is_empty()).then(|| MenuItem::submenu("styles", "Estilo", styles));
    let on = state.shown_fast();
    let fast = state.has_fast().then(|| match state.no_fast() {
        // Ligado no terminal, ele ainda pode ser desligado aqui.
        Some(reason) if !on => MenuItem::disabled("fast/", reason),
        _ => MenuItem::item(
            format!("fast/{}", !on),
            checked("Modo rápido (cobrado à parte)", on),
        ),
    });
    let more: Vec<_> = efforts.into_iter().chain(styles).chain(fast).collect();
    let line_above = (!more.is_empty()).then(|| MenuItem::separator("more"));
    let choose = context.callback(|key: Key| {
        let (kind, id) = key
            .as_str()
            .and_then(|key| key.split_once('/'))
            .unwrap_or_default();
        match kind {
            "model" => id.parse().map_or(Message::Nothing, Message::Select),
            "effort" => Message::Effort(id.to_owned()),
            "style" => Message::Style(id.to_owned()),
            "fast" => Message::Fast(id == "true"),
            _ => Message::Open(Page::Account),
        }
    });
    let details = [effort, on.then_some("Rápido")];
    let details = details.into_iter().flatten();
    let content = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .keyed_children(
            roomy
                .then(|| keyed("icon", icon(glyph::AGENT, palette.primary)))
                .into_iter()
                .chain([keyed("model", line(name, BODY, palette.primary).max_width(200.0))])
                .chain(details.map(|detail| keyed(detail, line(detail, BODY, palette.secondary)))),
        );
    quiet_button()
        .automation_name("Modelo")
        .content(content)
        .menu(Menu::new(
            models.chain(none).chain(line_above).chain(more),
            choose,
        ))
        .tooltip("Modelo, esforço e estilo. Vale a partir da próxima mensagem")
}

/// Um item de menu com a marca de escolhido. Os outros ficam alinhados a ele.
pub fn checked(name: &str, chosen: bool) -> String {
    let mark = if chosen { "✓\u{2002}" } else { "\u{2003}\u{2002}" };
    format!("{mark}{name}")
}

fn effort_name(effort: Option<&str>) -> Option<&'static str> {
    let effort = EFFORTS.iter().find(|(id, _)| Some(*id) == effort);
    effort.map(|(_, name)| *name)
}

fn dropdown(content: impl Into<View>, palette: &Palette) -> StackPanel {
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .children((
            content.into(),
            icon(glyph::EXPANDED, palette.secondary).font_size(12.0),
        ))
}
