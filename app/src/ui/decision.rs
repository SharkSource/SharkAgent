//! O cartão em que o usuário responde ao Claude, o que fica dele na conversa e o seletor de modo.

use super::answer::{Answer, AnswerInput, counts};
use super::chat::{Refs, change_block, code};
use super::sidebar::signal;
use super::theme::{
    BODY, CAPTION, CORNER, MARGIN, Palette, READING, card, glyph, icon, line, mono, prose, quiet_button, text,
};
use super::{Chat, Message};
use crate::action::Stage;
use crate::protocol::{Mode, Place};
use crate::state::{Conversation, Form, Kind, Permission, Reply, Row, Said, Signal, State, place_name};
use std::rc::Rc;
use windows_reactor::*;

/// Largura do painel dos modos.
const PANEL: f64 = 320.0;
/// Até este tamanho, uma regra cabe ao lado do título da linha.
const SHORT: usize = 40;

/// O pedido da frente. O plano fica na conversa, e o cartão só pergunta o que fazer com ele.
pub fn view(
    permission: &Permission,
    waiting: usize,
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Border {
    let mut parts = vec![keyed("header", header(permission, waiting, palette))];
    if let Kind::Questions(form) = &permission.kind {
        parts.extend(questions(permission, form, palette, refs, context));
    } else {
        parts.extend(request(permission, palette));
        parts.push(keyed("rows", rows(permission, palette, context)));
        let hint = match permission.kind {
            Kind::Plan => "O que mudar no plano",
            _ => "Se negar, diga o que fazer em vez disso (opcional)",
        };
        parts.push(keyed(
            "note",
            field(permission, hint, &permission.note, refs, context),
        ));
    }
    card()
        .padding(16.0)
        .max_width(READING)
        .margin(Thickness::xy(MARGIN, 0.0))
        .automation_name("Pedido do Claude")
        .transitions([ThemeTransition::Entrance])
        .content(StackPanel::new().spacing(12.0).keyed_children(parts))
}

fn header(permission: &Permission, waiting: usize, palette: &Palette) -> Grid {
    let action = &permission.action;
    let title = match (&permission.kind, &action.command) {
        (Kind::Plan, _) => "Seguir este plano?".to_owned(),
        (Kind::Questions(form), _) if form.questions.len() > 1 => "Perguntas do Claude".to_owned(),
        (Kind::Questions(_), _) => "Pergunta do Claude".to_owned(),
        (_, Some(_)) => "Executar comando".to_owned(),
        _ => format!("{} {}", action.verb, action.target).trim_end().to_owned(),
    };
    let place = match &permission.kind {
        Kind::Questions(form) if form.questions.len() > 1 => {
            format!("{} de {}", form.at + 1, form.questions.len())
        }
        _ if waiting > 1 => format!("mais {} na fila", waiting - 1),
        _ => String::new(),
    };
    Grid::new()
        .columns([
            GridLength::Pixel(16.0),
            GridLength::STAR,
            GridLength::Auto,
            GridLength::Auto,
        ])
        .column_spacing(8.0)
        .children((
            signal(palette, Signal::Waiting),
            line(&title, BODY, palette.primary)
                .font_weight(FontWeight::SEMI_BOLD)
                .grid_column(1)
                .tooltip(&title),
            counts(action, palette).grid_column(2),
            text(place, CAPTION, palette.secondary).grid_column(3),
        ))
}

/// O que será feito, por inteiro.
fn request(permission: &Permission, palette: &Palette) -> Option<KeyedView> {
    if permission.kind == Kind::Plan {
        return None;
    }
    let action = &permission.action;
    let mut body: Vec<KeyedView> = Vec::new();
    let warning = |content: &str| text(content, CAPTION, palette.removed).text_wrapping(TextWrapping::Wrap);
    if action.disguised {
        let hidden =
            "Tem caracteres invisíveis ou que trocam a ordem do texto; aqui eles aparecem como [U+…]";
        body.push(keyed("disguised", warning(hidden)));
    }
    if permission.replaces {
        body.push(keyed("replaces", warning("Substitui todo o arquivo atual")));
    }
    if !permission.reason.is_empty() {
        let reason = text(&permission.reason, CAPTION, palette.secondary);
        body.push(keyed("reason", reason.text_wrapping(TextWrapping::Wrap)));
    }
    if let Some(command) = &action.command {
        body.push(keyed("command", code(command, palette)));
    }
    if !action.change.is_empty() {
        let blocks = action.change.iter().enumerate();
        let blocks = blocks.map(|(index, block)| keyed(index, change_block(block, palette)));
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
    let content = ScrollView::new()
        .max_height(280.0)
        .content(StackPanel::new().spacing(8.0).keyed_children(body));
    Some(keyed("request", content))
}

fn rows(permission: &Permission, palette: &Palette, context: &ViewContext<Chat>) -> StackPanel {
    let rows = permission.rows().into_iter().enumerate().map(|(index, row)| {
        let marked = permission.choice == Some(index);
        let message = Message::Decide(permission.id.clone(), row.reply);
        let glyph = match row.reply {
            Reply::Allow | Reply::ApproveEdits => glyph::DONE,
            Reply::Always if row.title.starts_with("Aceitar") => glyph::EDIT,
            Reply::Always => glyph::DONE_ALL,
            Reply::ApproveAsking => glyph::KEY,
            Reply::Change => glyph::EDIT,
            Reply::Deny => glyph::CLOSE,
        };
        let name = format!("{} {} {}", row.title, row.grants.join(" "), row.legend);
        let button = choice_button(name.trim(), marked)
            .on_click(context.message(message))
            .content(with_icon(icon(glyph, palette.primary), described(&row, palette)));
        let place = match &permission.kind {
            Kind::Action {
                always: Some(always),
                place,
            } if row.reply == Reply::Always && always.places.len() > 1 => Some(keyed(
                "place",
                place_menu(&permission.id, &always.places, *place, palette, context),
            )),
            _ => None,
        };
        let content = Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(8.0)
            .children((
                marked_row(button, marked, palette),
                Border::new()
                    .grid_column(1)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(Grid::new().keyed_children(place)),
            ));
        keyed(index, content)
    });
    StackPanel::new().spacing(4.0).keyed_children(rows)
}

/// Título, o que a resposta libera e a legenda.
fn described(row: &Row, palette: &Palette) -> StackPanel {
    let title = text(row.title, BODY, palette.primary).text_wrapping(TextWrapping::Wrap);
    let grant = |grant: &String| mono(grant, palette.primary).text_wrapping(TextWrapping::Wrap);
    let mut parts = Vec::new();
    match &row.grants[..] {
        [one] if one.chars().count() <= SHORT => parts.push(keyed(
            "title",
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.0)
                .children((title, grant(one))),
        )),
        grants => {
            parts.push(keyed("title", title));
            let grants = grants.iter().enumerate();
            parts.extend(grants.map(|(index, one)| keyed(format!("grant-{index}"), grant(one))));
        }
    }
    if !row.legend.is_empty() {
        let legend = text(&row.legend, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap);
        parts.push(keyed("legend", legend));
    }
    StackPanel::new().keyed_children(parts)
}

fn with_icon(icon: FontIcon, content: StackPanel) -> Grid {
    Grid::new()
        .columns([GridLength::Pixel(16.0), GridLength::STAR])
        .column_spacing(12.0)
        .children((
            icon.vertical_alignment(VerticalAlignment::Top)
                .margin(Thickness::new(0.0, 2.0, 0.0, 0.0)),
            content.grid_column(1),
        ))
}

/// `marked` é dito a quem usa um leitor de tela: a cor sozinha não basta.
fn choice_button(name: &str, marked: bool) -> Button {
    let name = if marked {
        format!("{name}, destacada")
    } else {
        name.to_owned()
    };
    Button::new()
        .style(ButtonStyle::Subtle)
        .padding(Thickness::xy(12.0, 8.0))
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .horizontal_content_alignment(HorizontalAlignment::Stretch)
        .automation_name(name)
}

fn marked_row(button: Button, marked: bool, palette: &Palette) -> Border {
    let (fill, stroke) = if marked {
        (palette.raised, palette.secondary)
    } else {
        (Color::transparent(), Color::transparent())
    };
    Border::new()
        .background(fill)
        .border_brush(stroke)
        .border_thickness(1.0)
        .corner_radius(CORNER)
        .content(button)
}

fn place_menu(
    id: &str,
    places: &[Place],
    chosen: Place,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> View {
    let items = places.iter().enumerate();
    let items = items.map(|(index, place)| MenuItem::item(index.to_string(), place_name(*place)));
    let (id, places) = (id.to_owned(), places.to_vec());
    quiet_button()
        .automation_name("Mudar onde vale")
        .content(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.0)
                .children((
                    text("Mudar onde vale", CAPTION, palette.secondary),
                    icon(glyph::EXPANDED, palette.secondary).font_size(12.0),
                )),
        )
        .menu(Menu::new(
            items,
            context.callback(move |key: Key| {
                let place = key.as_str().and_then(|key| key.parse::<usize>().ok());
                let place = place.and_then(|index| places.get(index));
                place.map_or(Message::Nothing, |place| Message::Place(id.clone(), *place))
            }),
        ))
        .tooltip(place_name(chosen))
}

/// O campo de texto do cartão, que recebe o foco quando ele aparece. As setas e o Enter
/// respondem daqui; Tab leva aos botões, que respondem por conta própria.
fn field(
    permission: &Permission,
    hint: &str,
    written: &str,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Border {
    let id = permission.id.clone();
    let multiple = matches!(&permission.kind, Kind::Questions(form) if form.current().multiple);
    let spaces = multiple && permission.choice.is_some() && written.is_empty();
    let sender = context.sender();
    let input = TextBox::new()
        .element_ref(&refs.card)
        .automation_name(hint)
        .placeholder_text(hint)
        .text(written)
        .text_wrapping(TextWrapping::Wrap)
        .on_text_changed(context.callback(move |text: Rc<str>| Message::Note(id.clone(), text.to_string())));
    Border::new()
        .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
            match key(&info, spaces) {
                Some(message) => sender.send(message),
                None => false,
            }
        }))
        .content(input)
}

/// O que uma tecla faz no cartão.
pub fn key(info: &KeyEventInfo, spaces: bool) -> Option<Message> {
    if info.key == VirtualKey::TAB && info.modifiers == InputModifiers::SHIFT {
        return Some(Message::NextMode);
    }
    if info.modifiers != InputModifiers::NONE {
        return None;
    }
    match info.key {
        VirtualKey::UP => Some(Message::MoveChoice(false)),
        VirtualKey::DOWN => Some(Message::MoveChoice(true)),
        VirtualKey::ENTER => Some(Message::Confirm),
        VirtualKey::ESCAPE => Some(Message::Decline),
        VirtualKey::SPACE if spaces => Some(Message::ToggleChoice),
        _ => None,
    }
}

fn questions(
    permission: &Permission,
    form: &Form,
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Vec<KeyedView> {
    let id = &permission.id;
    let question = form.current();
    let mut parts = Vec::new();
    if form.questions.len() > 1 {
        let tabs = form.questions.iter().enumerate().map(|(index, question)| {
            let done = question.is_answered();
            let mark = done.then(|| keyed("done", icon(glyph::DONE, palette.secondary).font_size(12.0)));
            let color = if index == form.at {
                palette.primary
            } else {
                palette.secondary
            };
            let name = keyed("name", line(&question.header, BODY, color).max_width(160.0));
            let state = if done { ", respondida" } else { "" };
            let tab = quiet_button()
                .automation_name(format!("{}{state}", question.header))
                .on_click(context.message(Message::ShowQuestion(id.clone(), index)))
                .content(
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(8.0)
                        .keyed_children(mark.into_iter().chain([name])),
                );
            keyed(index, marked_row(tab, index == form.at, palette))
        });
        let tabs = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(4.0)
            .keyed_children(tabs);
        parts.push(keyed("tabs", tabs));
    }
    let asked = prose(&question.text, BODY, palette.primary).font_weight(FontWeight::SEMI_BOLD);
    let several = question.multiple.then(|| {
        keyed(
            "several",
            text("Pode marcar mais de um", CAPTION, palette.secondary),
        )
    });
    let asked = [keyed("asked", asked)].into_iter().chain(several);
    let asked = keyed("asked", StackPanel::new().spacing(4.0).keyed_children(asked));

    let options = question.options.iter().enumerate().map(|(index, option)| {
        let glyph = match (question.multiple, option.chosen) {
            (true, true) => glyph::BOX_ON,
            (true, false) => glyph::BOX_OFF,
            (false, true) => glyph::RADIO_ON,
            (false, false) => glyph::RADIO_OFF,
        };
        let marked = question.multiple && permission.choice == Some(index);
        let state = if option.chosen { ", marcada" } else { "" };
        let label = text(&option.label, BODY, palette.primary).text_wrapping(TextWrapping::Wrap);
        let mut lines = vec![keyed("label", label)];
        if !option.description.is_empty() {
            let description = text(&option.description, CAPTION, palette.secondary);
            lines.push(keyed(
                "description",
                description.text_wrapping(TextWrapping::Wrap),
            ));
        }
        if option.chosen && !option.preview.is_empty() {
            let preview = code(&option.preview, palette).margin(Thickness::new(0.0, 8.0, 0.0, 0.0));
            lines.push(keyed("preview", preview));
        }
        let name = format!("{}{state}. {}", option.label, option.description);
        let button = choice_button(&name, marked)
            .on_click(context.message(Message::Pick(id.clone(), index)))
            .content(with_icon(
                icon(glyph, palette.primary),
                StackPanel::new().keyed_children(lines),
            ));
        keyed(index, marked_row(button, marked, palette))
    });
    let body = StackPanel::new().spacing(8.0).keyed_children([
        asked,
        keyed("options", StackPanel::new().spacing(4.0).keyed_children(options)),
    ]);
    // A chave devolve a rolagem ao começo em cada pergunta.
    parts.push(keyed(
        format!("question-{}", form.at),
        ScrollView::new().max_height(360.0).content(body),
    ));
    parts.push(keyed(
        format!("other-{}", form.at),
        field(permission, "Outra resposta", &question.other, refs, context),
    ));

    let answer = Button::new()
        .style(ButtonStyle::Accent)
        .min_width(96.0)
        .is_enabled(question.is_answered())
        .content("Responder")
        .on_click(context.message(Message::Respond(id.clone())));
    let mut buttons = vec![keyed("answer", answer)];
    if form.at > 0 {
        let back = Button::new()
            .min_width(96.0)
            .content("Voltar")
            .on_click(context.message(Message::ShowQuestion(id.clone(), form.at - 1)));
        buttons.push(keyed("back", back));
    }
    let decline = quiet_button()
        .content(text("Não responder", BODY, palette.secondary))
        .on_click(context.message(Message::Decline))
        .tooltip("Não responder (Esc)");
    parts.push(keyed(
        "buttons",
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .children((
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(8.0)
                    .keyed_children(buttons),
                Border::new().grid_column(1).content(decline),
            )),
    ));
    parts
}

/// O que fica na conversa: o plano inteiro ou as perguntas com as respostas.
pub fn said(said: &Said, stage: Stage, palette: &Palette) -> View {
    let (title, body): (&str, View) = match said {
        Said::Plan(plan) => {
            let title = match stage {
                Stage::Waiting => "Plano",
                Stage::Done => "Plano aprovado",
                Stage::Denied | Stage::Failed => "Plano não aprovado",
            };
            let plan = AnswerInput {
                text: plan.clone(),
                palette: *palette,
                finished: None,
                voice: None,
                on_listen: Callback::new(|()| {}),
            };
            (title, View::component::<Answer>(plan))
        }
        Said::Questions(questions) => {
            let title = match stage {
                Stage::Waiting => "O Claude espera sua resposta",
                Stage::Done => "Perguntas do Claude",
                Stage::Denied | Stage::Failed => "Você preferiu não responder",
            };
            let questions = questions.iter().enumerate().map(|(index, (question, answer))| {
                let mut lines = vec![keyed("question", prose(question, BODY, palette.secondary))];
                if !answer.is_empty() {
                    lines.push(keyed("answer", prose(answer, BODY, palette.primary)));
                }
                keyed(index, StackPanel::new().keyed_children(lines))
            });
            (
                title,
                StackPanel::new().spacing(8.0).keyed_children(questions).into(),
            )
        }
    };
    let glyph = match said {
        Said::Plan(_) => glyph::CREATE,
        Said::Questions(_) => glyph::CHAT,
    };
    let title = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .children((
            icon(glyph, palette.secondary),
            text(title, CAPTION, palette.secondary),
        ));
    Border::new()
        .border_brush(palette.hairline)
        .border_thickness(Thickness::new(1.0, 0.0, 0.0, 0.0))
        .padding(Thickness::new(16.0, 0.0, 0.0, 0.0))
        .content(StackPanel::new().spacing(12.0).children((title, body)))
        .into()
}

fn mode_glyph(mode: Mode) -> &'static str {
    match mode {
        Mode::Manual => glyph::KEY,
        Mode::AcceptEdits => glyph::EDIT,
        Mode::Plan => glyph::CREATE,
        Mode::Auto => glyph::BOLT,
        Mode::Unasked => glyph::WARNING,
    }
}

/// O modo de permissão, na faixa embaixo da caixa. A cor de atenção acompanha o nome, e não o
/// substitui.
pub fn mode_button(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let shown = state.shown_mode();
    let color = |mode| {
        if mode == Mode::Unasked {
            palette.caution
        } else {
            palette.primary
        }
    };
    let rows = state.modes().map(|(mode, name, description)| {
        let chosen = mode == shown;
        let mark = chosen.then(|| keyed("chosen", icon(glyph::DONE, palette.secondary)));
        let state = if chosen { ", em uso" } else { "" };
        let content = Grid::new()
            .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Pixel(16.0)])
            .column_spacing(12.0)
            .children((
                icon(mode_glyph(mode), color(mode)),
                StackPanel::new().grid_column(1).children((
                    text(name, BODY, color(mode)),
                    text(description, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap),
                )),
                Grid::new().grid_column(2).keyed_children(mark),
            ));
        let row = Button::new()
            .style(ButtonStyle::Subtle)
            .padding(Thickness::xy(12.0, 8.0))
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .horizontal_content_alignment(HorizontalAlignment::Stretch)
            .automation_name(format!("{name}{state}. {description}"))
            .on_click(context.message(Message::Mode(mode)))
            .content(content);
        keyed(name, row)
    });
    let panel = StackPanel::new()
        .width(PANEL)
        .margin(-8.0)
        .spacing(4.0)
        .keyed_children(rows);
    let names = crate::state::MODES.iter();
    let name = names
        .clone()
        .find(|(mode, ..)| *mode == shown)
        .map_or("", |(_, name, _)| *name);
    quiet_button()
        .automation_name(format!("Modo de permissão: {name}"))
        .content(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.0)
                .children((
                    icon(mode_glyph(shown), color(shown)),
                    line(name, BODY, color(shown)),
                    icon(glyph::EXPANDED, palette.secondary).font_size(12.0),
                )),
        )
        .flyout_with(Flyout::rich(panel).placement(FlyoutPlacement::BottomEdgeAlignedLeft))
        .tooltip("Modo de permissão (Shift+Tab)")
}

/// O cartão do plano fica no lugar da caixa, a menos que ela esteja ouvindo o usuário.
pub fn replaces_box(state: &State, conversation: &Conversation) -> bool {
    let plan = conversation
        .deciding()
        .is_some_and(|asked| asked.kind == Kind::Plan);
    plan && state.dictation == crate::state::Dictation::Off && state.talk.is_none()
}
