//! Conversa nova e conversa em andamento.

use super::answer::{Answer, AnswerInput, Steps, StepsInput, Voice, counts};
use super::sidebar::{self, signal};
use super::theme::{
    BODY, CAPTION, CORNER, MARGIN, OVERLAY_CORNER, Palette, READING, TITLE, card, code_family,
    composer_button, glyph, icon, icon_button, labeled, line, mono, prose, quiet_button, text, with_fallback,
};
use super::{Chat, Message, library};
use crate::diff::{Block, Kind};
use crate::protocol::EFFORTS;
use crate::state::{
    Conversation, Dictation, Entry, MAX_FOLDERS, Page, Permission, Signal, State, folder_name, remaining,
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
/// Altura de uma skill na lista do "@" e quantas aparecem sem rolar.
const SKILL: f64 = 44.0;
const VISIBLE_SKILLS: usize = 4;
/// Começo da chave dos itens de esforço no menu do modelo.
const EFFORT_KEY: &str = "effort";
/// Largura do painel de limites.
const PANEL: f64 = 240.0;

pub struct Refs {
    pub input: ElementRef<TextBox>,
    pub scroll: ElementRef<ScrollView>,
    pub search: ElementRef<TextBox>,
    pub skills: ElementRef<ScrollView>,
    pub tabs: ElementRef<ScrollView>,
}

impl Refs {
    /// Deixa à vista a skill destacada, com uma vizinha de cada lado.
    pub fn show_skill(&self, index: usize) {
        let offset = (index as f64 - 1.0).max(0.0) * SKILL;
        _ = self.skills.request_scroll_to(0.0, offset, false, |_| {});
    }
}

/// A pasta da conversa e o menu dela, no alto da página.
pub fn about(
    state: &State,
    conversation: &Conversation,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Grid {
    let item = &conversation.item;
    let options = icon_button(glyph::MORE, "Opções da conversa", palette.primary)
        .menu(sidebar::conversation_menu(&state.places(), item, context));
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .margin(Thickness::new(MARGIN, 8.0, MARGIN, 8.0))
        .children((
            labeled(
                glyph::FOLDER,
                state.project_name(&item.work_dir),
                palette.secondary,
            )
            .horizontal_alignment(HorizontalAlignment::Left)
            .tooltip(&item.work_dir),
            Border::new().grid_column(1).content(options),
        ))
}

pub fn new_conversation(
    state: &State,
    focused: bool,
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
                    title,
                    composer(state, focused, palette, refs, context),
                    status_bar(state, palette, context),
                )),
            // A lista do "@" fica no espaço livre de baixo, e nada se move.
            Grid::new()
                .grid_row(2)
                .max_width(READING)
                .margin(Thickness::new(MARGIN, 8.0, MARGIN, 0.0))
                .vertical_alignment(VerticalAlignment::Top)
                .keyed_children(skill_list(state, palette, refs, context)),
        ))
}

pub fn conversation(
    state: &State,
    conversation: &Conversation,
    focused: bool,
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
            let here = Button::new()
                .content("Continuar aqui")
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
            "composer",
            composer(state, focused, palette, refs, context)
                .max_width(READING)
                .margin(Thickness::new(MARGIN, 8.0, MARGIN, 0.0))
                .grid_row(2),
        ),
        keyed(
            "status",
            Grid::new()
                .max_width(READING)
                .margin(Thickness::new(MARGIN, 0.0, MARGIN, 8.0))
                .grid_row(3)
                .children((status_bar(state, palette, context),)),
        ),
    ];
    if let Some(permission) = conversation.permissions.front() {
        let sheet = change_sheet(permission, conversation.permissions.len(), palette, context);
        rows.push(keyed("permission", sheet.grid_row(1)));
    }
    if let Some(list) = skill_list(state, palette, refs, context) {
        // Por cima do fim da conversa, que assim não se move.
        let list = Grid::new()
            .grid_row(0)
            .grid_row_span(2)
            // Passa das bordas do texto, que de outro modo apareceria nos cantos redondos.
            .max_width(READING + 16.0)
            .margin(Thickness::xy(MARGIN - 8.0, 0.0))
            .vertical_alignment(VerticalAlignment::Bottom)
            .keyed_children([list]);
        rows.push(keyed("skills", list));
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
    let is_tool = |entry: &Entry| matches!(entry, Entry::Tool(_));
    let mut index = 0;
    let mut views = Vec::new();
    for chunk in conversation.entries.chunk_by(|a, b| is_tool(a) && is_tool(b)) {
        let last = index + chunk.len() == conversation.entries.len();
        let view: View = match &chunk[0] {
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
            Entry::User { text, files } => card()
                .corner_radius(OVERLAY_CORNER)
                .padding(Thickness::xy(12.0, 8.0))
                .margin(Thickness::new(96.0, 8.0, 0.0, 8.0))
                .horizontal_alignment(HorizontalAlignment::Right)
                .content(said(text, files, palette))
                .into(),
            // Componente próprio: só a resposta que mudou é interpretada de novo.
            Entry::Agent(content) => View::component::<Answer>(AnswerInput {
                text: content.clone(),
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
            Entry::Notice(content) => text(content, CAPTION, palette.secondary).into(),
            Entry::Error(content) => InfoBar::new()
                .severity(InfoBarSeverity::Error)
                .is_open(true)
                .is_closable(false)
                .message(content)
                .into(),
        };
        views.push(keyed(index, view));
        index += chunk.len();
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
fn said(text: &str, files: &[String], palette: &Palette) -> StackPanel {
    let file = |file: &String| {
        let name = labeled(file_glyph(file), folder_name(file), palette.secondary);
        keyed(file.as_str(), name.tooltip(file))
    };
    let text = (!text.is_empty()).then(|| keyed("text", prose(text, BODY, palette.primary)));
    StackPanel::new()
        .spacing(4.0)
        .keyed_children(files.iter().map(file).chain(text))
}

fn file_glyph(file: &str) -> &'static str {
    let extension = Path::new(file).extension().map(|e| e.to_ascii_lowercase());
    let images = ["png", "jpg", "jpeg", "gif", "webp"];
    if extension.is_some_and(|extension| images.iter().any(|image| extension == *image)) {
        glyph::PICTURE
    } else {
        glyph::READ
    }
}

/// O pedido de permissão, mostrado como uma folha de alteração.
fn change_sheet(
    permission: &Permission,
    waiting: usize,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Border {
    let action = &permission.action;
    let title = match (&action.command, action.target.is_empty()) {
        (Some(_), _) => "Executar comando".to_owned(),
        (None, true) => action.verb.clone(),
        (None, false) => format!("{} {}", action.verb, action.target),
    };
    let mut body: Vec<KeyedView> = Vec::new();
    if action.disguised {
        let warning =
            "Tem caracteres invisíveis ou que trocam a ordem do texto; aqui eles aparecem como [U+…]";
        body.push(keyed(
            "disguised",
            text(warning, CAPTION, palette.removed).text_wrapping(TextWrapping::Wrap),
        ));
    }
    if permission.replaces {
        body.push(keyed(
            "replaces",
            text("Substitui todo o arquivo atual", CAPTION, palette.removed),
        ));
    }
    if let Some(command) = &action.command {
        body.push(keyed("command", code(command, palette)));
    }
    if !action.change.is_empty() {
        let blocks = action
            .change
            .iter()
            .enumerate()
            .map(|(index, b)| keyed(index, change_block(b, palette)));
        body.push(keyed(
            "change",
            Border::new()
                .border_brush(palette.hairline)
                .border_thickness(1.0)
                .corner_radius(CORNER)
                .content(StackPanel::new().keyed_children(blocks)),
        ));
    }
    if !action.details.is_empty() {
        body.push(keyed("details", code(&action.details, palette)));
    }

    let queue = if waiting > 1 {
        format!("mais {} na fila", waiting - 1)
    } else {
        String::new()
    };
    let decide = |name: &str, allow| {
        Button::new()
            .content(name)
            .min_width(96.0)
            .on_click(context.message(Message::Permit(allow)))
    };
    card()
        .padding(16.0)
        .max_width(READING)
        .margin(Thickness::xy(MARGIN, 0.0))
        .automation_name("Pedido de permissão")
        .transitions([ThemeTransition::Entrance])
        .content(
            StackPanel::new().spacing(12.0).children((
                Grid::new()
                    .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
                    .column_spacing(8.0)
                    .children((
                        signal(palette, Signal::Waiting),
                        line(title, BODY, palette.primary)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .grid_column(1),
                        counts(action, palette).grid_column(2),
                    )),
                ScrollView::new()
                    .max_height(320.0)
                    .content(StackPanel::new().spacing(8.0).keyed_children(body)),
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(8.0)
                    .children((
                        decide("Permitir", true).style(ButtonStyle::Accent),
                        decide("Negar", false),
                        text(queue, CAPTION, palette.secondary).margin(Thickness::xy(8.0, 0.0)),
                    )),
            )),
        )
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
        Dictation::Off => "Digite @ para ver as skills",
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
    let input = Border::new()
        .on_got_focus(context.callback(|_: FocusEventInfo| Message::ComposerFocus(true)))
        .on_lost_focus(context.callback(|_: FocusEventInfo| Message::ComposerFocus(false)))
        .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
            // Shift+Enter continua quebrando a linha.
            if info.modifiers != InputModifiers::NONE {
                return false;
            }
            let message = match info.key {
                VirtualKey::ENTER => Message::Enter,
                VirtualKey::ESCAPE if listening => Message::CancelDictation,
                VirtualKey::TAB if choosing => Message::Enter,
                VirtualKey::UP if choosing => Message::MoveSkill(false),
                VirtualKey::DOWN if choosing => Message::MoveSkill(true),
                VirtualKey::ESCAPE if choosing => Message::CloseSkills,
                VirtualKey::ESCAPE if talking => Message::Talk,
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
    files: &[String],
    fill: Color,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Option<KeyedView> {
    let chips = files.iter().enumerate().map(|(index, file)| {
        let name = folder_name(file);
        let remove = icon_button(glyph::CLOSE, &format!("Remover {name}"), palette.secondary)
            .on_click(context.message(Message::Detach(file.clone())))
            .grid_column(2);
        let content = Grid::new()
            .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
            .column_spacing(8.0)
            .children((
                icon(file_glyph(file), palette.secondary),
                line(&name, BODY, palette.primary).grid_column(1),
                remove,
            ));
        let chip = Border::new()
            .grid_row((index / FILES_PER_ROW) as i32)
            .grid_column((index % FILES_PER_ROW) as i32)
            .background(palette.raised)
            .corner_radius(CORNER)
            .padding(Thickness::new(12.0, 0.0, 0.0, 0.0))
            .content(content)
            .tooltip(file);
        keyed(file.as_str(), chip)
    });
    let strip = Border::new()
        .background(fill)
        .corner_radius(CornerRadius::new(OVERLAY_CORNER, OVERLAY_CORNER, 0.0, 0.0))
        .padding(Thickness::new(8.0, 8.0, 8.0, 0.0))
        .content(
            Grid::new()
                .columns([GridLength::STAR; FILES_PER_ROW])
                .rows(vec![GridLength::Auto; files.len().div_ceil(FILES_PER_ROW)])
                .column_spacing(8.0)
                .row_spacing(8.0)
                .keyed_children(chips),
        );
    (!files.is_empty()).then(|| keyed("files", strip))
}

/// Skills que combinam com o "@" sendo digitado.
fn skill_list(
    state: &State,
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Option<KeyedView> {
    let selected = state.mention.as_ref()?.selected;
    let matches = state.matches();
    let visible = matches.len().min(VISIBLE_SKILLS) as f64;
    let rows = matches.iter().enumerate().map(|(index, skill)| {
        let name = format!("@{}", skill.name);
        let content = Grid::new()
            .columns([GridLength::Auto, GridLength::STAR])
            .column_spacing(16.0)
            .children((
                line(&name, BODY, palette.primary)
                    .font_family(with_fallback(code_family()))
                    .max_width(280.0),
                line(&skill.description, CAPTION, palette.secondary).grid_column(1),
            ));
        let button = Button::new()
            .style(ButtonStyle::Subtle)
            .height(SKILL)
            .padding(Thickness::xy(12.0, 0.0))
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .horizontal_content_alignment(HorizontalAlignment::Stretch)
            .automation_name(&name)
            .content(content)
            .on_click(context.message(Message::ChooseSkill(index)));
        let fill = if index == selected {
            palette.raised
        } else {
            Color::transparent()
        };
        let row = Border::new()
            .background(fill)
            .corner_radius(CORNER)
            .content(button);
        keyed(skill.name.clone(), row)
    });
    let list = Border::new()
        .automation_name("Skills")
        .background(palette.flyout)
        .border_brush(palette.flyout_stroke)
        .border_thickness(1.0)
        .corner_radius(OVERLAY_CORNER)
        .padding(4.0)
        .content(
            ScrollView::new()
                .element_ref(&refs.skills)
                .height(visible * SKILL)
                .content(StackPanel::new().keyed_children(rows)),
        );
    Some(keyed("skills", list))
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

/// Embaixo da caixa de mensagem: a pasta à esquerda; o modelo, o esforço e os limites à direita.
fn status_bar(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let (folder, model): (View, View) = match state.current() {
        Some(conversation) => {
            let folder = &conversation.item.work_dir;
            let name = line(state.project_name(folder), BODY, palette.secondary)
                .margin(Thickness::xy(8.0, 0.0))
                .tooltip(folder);
            (name, chosen_model(state, conversation, palette, context))
        }
        None => (
            folder_menu(state, palette, context),
            model_menu(state, palette, context),
        ),
    };
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto])
        .column_spacing(8.0)
        .height(40.0)
        .margin(Thickness::xy(8.0, 0.0))
        .children((
            Border::new()
                .horizontal_alignment(HorizontalAlignment::Left)
                .vertical_alignment(VerticalAlignment::Center)
                .content(folder),
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .grid_column(1)
                .content(model),
            Border::new()
                .vertical_alignment(VerticalAlignment::Center)
                .grid_column(2)
                .content(limits_button(state, palette, context)),
        ))
}

/// Abre o painel com os limites do plano; fora dele, nada do uso aparece.
fn limits_button(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> View {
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
    let panel = StackPanel::new().width(PANEL).spacing(16.0).children((
        title,
        StackPanel::new().spacing(16.0).keyed_children(rows.chain(none)),
    ));
    quiet_button()
        .automation_name("Limites")
        .content(line("Limites", BODY, palette.primary))
        .on_click(context.message(Message::ViewLimits))
        .flyout_with(Flyout::rich(panel).placement(FlyoutPlacement::BottomEdgeAlignedRight))
        .tooltip("Limites de uso")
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
    let places = state.places();
    let folders = places.folders.iter().take(MAX_FOLDERS);
    let folders = folders.map(|(folder, label)| MenuItem::item(folder.as_str(), label.as_str()));
    let pick = [
        MenuItem::separator("separator"),
        MenuItem::item(PICK, "Escolher outra pasta"),
    ];
    let name = match state.project_name(&state.work_dir) {
        folder if folder.is_empty() => "Escolher pasta".to_owned(),
        folder => folder,
    };
    quiet_button()
        .automation_name("Pasta do projeto")
        .content(dropdown(
            line(name, BODY, palette.primary).max_width(240.0),
            palette,
        ))
        .menu(Menu::new(
            folders.chain(pick),
            context.callback(|key: Key| match key.as_str() {
                Some(PICK) | None => Message::PickFolder,
                Some(folder) => Message::Folder(Some(folder.to_owned())),
            }),
        ))
        .tooltip(&state.work_dir)
}

/// Os modelos e, em um submenu, o esforço.
fn model_menu(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> View {
    const CHECK: &str = "account";
    let name = match state.selected_model() {
        Some(model) => model.name.as_str(),
        None if state.checking => "Procurando modelos",
        None => "Escolher modelo",
    };
    let models = state.account.models.iter().enumerate();
    let models = models.map(|(index, model)| MenuItem::item(index.to_string(), model.name.as_str()));
    let effort = effort_name(state.shown_effort());
    let efforts = effort.map(|_| {
        [
            MenuItem::separator("effort"),
            MenuItem::submenu("efforts", "Esforço", effort_items()),
        ]
    });
    let none = state.account.models.is_empty();
    let none = none.then(|| MenuItem::item(CHECK, "Verificar a conta"));
    let choose = context.callback(|key: Key| {
        let key = key.as_str().unwrap_or(CHECK);
        match key.split_once('/') {
            Some((_, effort)) => Message::Effort(effort.to_owned()),
            None => key.parse().map_or(Message::Open(Page::Account), Message::Select),
        }
    });
    quiet_button()
        .automation_name("Modelo")
        .content(with_effort(name, effort, palette))
        .menu(Menu::new(
            models.chain(none).chain(efforts.into_iter().flatten()),
            choose,
        ))
        .tooltip("Modelo e esforço")
}

/// O modelo de uma conversa já iniciada, que não muda mais, e o esforço, que pode mudar.
fn chosen_model(
    state: &State,
    conversation: &Conversation,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> View {
    let name = state.model_name(conversation);
    let effort = effort_name(state.shown_effort());
    if effort.is_none() {
        return line(name, BODY, palette.primary)
            .max_width(200.0)
            .margin(Thickness::xy(8.0, 0.0))
            .tooltip("Modelo da conversa");
    }
    let choose = context.callback(|key: Key| {
        let effort = key.as_str().and_then(|key| key.split_once('/'));
        effort.map_or(Message::Nothing, |(_, effort)| Message::Effort(effort.to_owned()))
    });
    let title = [
        MenuItem::disabled("title", "Esforço"),
        MenuItem::separator("separator"),
    ];
    quiet_button()
        .automation_name("Esforço")
        .content(with_effort(name, effort, palette))
        .menu(Menu::new(title.into_iter().chain(effort_items()), choose))
        .tooltip("Modelo e esforço")
}

fn effort_name(effort: Option<&str>) -> Option<&'static str> {
    let effort = EFFORTS.iter().find(|(id, _)| Some(*id) == effort);
    effort.map(|(_, name)| *name)
}

fn effort_items() -> impl Iterator<Item = MenuItem> {
    let item = |(id, name)| MenuItem::item(format!("{EFFORT_KEY}/{id}"), name);
    EFFORTS.into_iter().map(item)
}

fn with_effort(model: &str, effort: Option<&str>, palette: &Palette) -> StackPanel {
    let effort = effort.map(|name| keyed("effort", line(name, BODY, palette.secondary)));
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .keyed_children(
            [keyed(
                "model",
                line(model, BODY, palette.primary).max_width(200.0),
            )]
            .into_iter()
            .chain(effort),
        )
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
