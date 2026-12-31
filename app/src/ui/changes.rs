//! O que mudou nos arquivos, a volta a uma mensagem e o que ocupa o contexto.

use super::answer::{inset, tally};
use super::chat::change_block;
use super::theme::{
    BODY, CAPTION, CORNER, MARGIN, Palette, glyph, icon, icon_button, line, mono, named_button, prose,
    quiet_button, text,
};
use super::{Chat, Message};
use crate::diff::Block;
use crate::links;
use crate::protocol::{ChangeKind, Context as Usage};
use crate::state::{Back, Changed, Conversation, Part, State};
use std::path::Path;
use windows_reactor::*;

/// Quantas linhas de um arquivo são desenhadas de uma vez.
const MOST_LINES: usize = 600;
/// Quantas partes do contexto têm uma cor só delas; as outras são somadas.
const PARTS: usize = 4;

/// Um arquivo da aba, de qualquer uma das duas listas.
struct Row<'a> {
    path: &'a str,
    tag: &'static str,
    added: usize,
    removed: usize,
    /// Cada trecho, com a primeira linha dele, se for conhecida.
    pieces: Vec<(Option<u32>, &'a [Block])>,
    /// O que dizer além das linhas.
    note: &'static str,
    /// O caminho completo; nada, se ele não existe mais.
    file: Option<String>,
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Fica no alto da conversa, com os números dela.
pub fn button(
    state: &State,
    conversation: &Conversation,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Option<View> {
    let changes = &conversation.changes;
    if changes.is_empty() {
        // O que mudou na pasta por outros meios também tem onde ser visto.
        return state.has_git().then(|| {
            icon_button(glyph::CHANGES, "Alterações", palette.primary)
                .on_click(context.message(Message::ViewChanges))
                .tooltip("Alterações nos arquivos da pasta")
        });
    }
    let (added, removed) = totals(changes);
    let files = plural(changes.len(), "arquivo", "arquivos");
    let button = quiet_button()
        .automation_name(format!("Alterações: {files}, +{added} \u{2212}{removed}"))
        .content(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.0)
                .children((
                    icon(glyph::CHANGES, palette.primary),
                    line(files, BODY, palette.primary),
                    tally(added, removed, palette).vertical_alignment(VerticalAlignment::Center),
                )),
        )
        .on_click(context.message(Message::ViewChanges))
        .tooltip("O que o Claude mudou nesta conversa");
    Some(button)
}

fn totals(changes: &[Changed]) -> (usize, usize) {
    let sum = |count: fn(&Changed) -> usize| changes.iter().map(count).sum();
    (sum(|file| file.added), sum(|file| file.removed))
}

/// A escolha entre as duas listas, no lugar em que um site tem o endereço.
pub fn bar(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let git = state.has_git();
    let names = [("Desta conversa", false), ("Da pasta (git)", true)];
    let options = names.into_iter().filter(|(_, whole)| git || !whole);
    let options = options.map(|(name, whole)| {
        let chosen = state.whole_folder == whole || !git;
        let weight = if chosen {
            FontWeight::SEMI_BOLD
        } else {
            FontWeight::NORMAL
        };
        let color = if chosen {
            palette.primary
        } else {
            palette.secondary
        };
        let button = quiet_button()
            .automation_name(if chosen {
                format!("{name}, à vista")
            } else {
                name.to_owned()
            })
            .content(line(name, BODY, color).font_weight(weight))
            .on_click(context.message(Message::ChangesOf(whole)));
        let button = Border::new()
            .corner_radius(CORNER)
            .background(if chosen {
                palette.raised
            } else {
                Color::transparent()
            })
            .content(button);
        keyed(name, button)
    });
    let reload = (git && state.whole_folder).then(|| {
        let button = icon_button(glyph::REFRESH, "Ver de novo", palette.primary)
            .on_click(context.message(Message::ChangesOf(true)))
            .tooltip("Ver de novo");
        keyed("reload", button)
    });
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .children((
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(4.0)
                .keyed_children(options),
            StackPanel::new().grid_column(1).keyed_children(reload),
        ))
}

pub fn view(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> ScrollView {
    let say = |content: &str| vec![keyed("empty", prose(content, BODY, palette.secondary))];
    let whole = state.whole_folder && state.has_git();
    let content = if whole {
        match state.folder_changes() {
            None => say("Vendo o que mudou na pasta"),
            Some(Err(reason)) => say(&format!("Não foi possível ver as alterações: {reason}")),
            Some(Ok(files)) if files.is_empty() => say("Nada mudou nesta pasta desde o último commit"),
            Some(Ok(files)) => {
                let rows = files.iter().map(|file| Row {
                    path: &file.path,
                    tag: match file.kind {
                        ChangeKind::Edited => "",
                        ChangeKind::New => "novo",
                        ChangeKind::Deleted => "apagado",
                    },
                    added: file.added,
                    removed: file.removed,
                    pieces: file
                        .pieces
                        .iter()
                        .map(|piece| (piece.line, &piece.blocks[..]))
                        .collect(),
                    note: if file.opaque {
                        "Não é um arquivo de texto, ou é grande demais para mostrar"
                    } else if file.cut {
                        "Há mais linhas do que as mostradas aqui"
                    } else {
                        ""
                    },
                    file: (file.kind != ChangeKind::Deleted).then(|| {
                        let file = Path::new(state.folder_here()).join(&file.path);
                        file.to_string_lossy().replace('/', "\\")
                    }),
                });
                list(rows.collect(), "Desde o último commit", state, palette, context)
            }
        }
    } else {
        let changes = state
            .current()
            .map(|current| &current.changes[..])
            .unwrap_or_default();
        if changes.is_empty() {
            say("Nada mudou nesta conversa")
        } else {
            let rows = changes.iter().map(|file| Row {
                path: &file.path,
                tag: if file.is_new { "novo" } else { "" },
                added: file.added,
                removed: file.removed,
                pieces: file
                    .actions
                    .iter()
                    .map(|action| (None, &action.change[..]))
                    .collect(),
                note: "",
                file: Some(file.file.clone()),
            });
            let about = "As edições do Claude, somadas. O que um comando do terminal mudou não aparece aqui";
            list(rows.collect(), about, state, palette, context)
        }
    };
    ScrollView::new().content(
        StackPanel::new()
            .spacing(4.0)
            .margin(Thickness::new(16.0, 12.0, 16.0, MARGIN))
            .keyed_children(content),
    )
}

fn list(
    rows: Vec<Row>,
    about: &str,
    state: &State,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Vec<KeyedView> {
    let sum = |count: fn(&Row) -> usize| rows.iter().map(count).sum::<usize>();
    let (added, removed) = (sum(|row| row.added), sum(|row| row.removed));
    let total = StackPanel::new()
        .margin(Thickness::new(0.0, 0.0, 0.0, 8.0))
        .children((
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.0)
                .children((
                    line(plural(rows.len(), "arquivo", "arquivos"), BODY, palette.primary)
                        .font_weight(FontWeight::SEMI_BOLD),
                    tally(added, removed, palette).vertical_alignment(VerticalAlignment::Center),
                )),
            text(about, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap),
        ));
    let files = rows.iter().map(|row| {
        let open = state.unfolded.contains(row.path);
        let lines = open.then(|| keyed("lines", lines(row, palette)));
        let header = keyed("header", header(row, open, palette, context));
        let file = StackPanel::new().keyed_children([header].into_iter().chain(lines));
        keyed(format!("file/{}", row.path), file)
    });
    [keyed("total", total)].into_iter().chain(files).collect()
}

fn header(row: &Row, open: bool, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let arrow = if open { glyph::EXPANDED } else { glyph::COLLAPSED };
    let state = if open { "aberto" } else { "fechado" };
    let name = format!(
        "{} {}, +{} \u{2212}{}, {state}",
        row.path, row.tag, row.added, row.removed
    );
    Button::new()
        .style(ButtonStyle::Subtle)
        .padding(Thickness::xy(8.0, 6.0))
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .horizontal_content_alignment(HorizontalAlignment::Stretch)
        .automation_name(name)
        .on_click(context.message(Message::Unfold(row.path.to_owned())))
        .content(
            Grid::new()
                .columns([
                    GridLength::Pixel(16.0),
                    GridLength::STAR,
                    GridLength::Auto,
                    GridLength::Auto,
                ])
                .column_spacing(8.0)
                .children((
                    icon(arrow, palette.secondary).font_size(12.0),
                    mono(row.path, palette.primary)
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .grid_column(1),
                    text(row.tag, CAPTION, palette.secondary).grid_column(2),
                    tally(row.added, row.removed, palette).grid_column(3),
                )),
        )
        .tooltip(row.path)
}

/// As linhas de um arquivo, até certo ponto.
fn lines(row: &Row, palette: &Palette) -> Border {
    let mut parts = Vec::new();
    let mut left = MOST_LINES;
    let mut cut = false;
    for (index, (first, blocks)) in row.pieces.iter().enumerate() {
        if left == 0 {
            cut = true;
            break;
        }
        let place = match first {
            Some(first) => format!("Linha {first}"),
            None if row.pieces.len() > 1 => format!("Edição {}", index + 1),
            None => String::new(),
        };
        if !place.is_empty() {
            let place = text(place, CAPTION, palette.secondary).margin(Thickness::new(12.0, 8.0, 0.0, 4.0));
            parts.push(keyed(format!("place/{index}"), place));
        }
        for (at, block) in blocks.iter().enumerate() {
            let count = block.text.split('\n').count();
            let shown = if count > left {
                cut = true;
                let lines: Vec<_> = block.text.split('\n').take(left).collect();
                &Block {
                    kind: block.kind,
                    text: lines.join("\n"),
                }
            } else {
                block
            };
            if left > 0 {
                parts.push(keyed(format!("{index}/{at}"), change_block(shown, palette)));
            }
            left = left.saturating_sub(count);
        }
    }
    let note = match row.note {
        "" if cut => "Há mais linhas do que as mostradas aqui",
        "" if row.pieces.is_empty() => "Nenhuma linha mudou",
        note => note,
    };
    if !note.is_empty() {
        let note = prose(note, CAPTION, palette.secondary).margin(Thickness::xy(12.0, 8.0));
        parts.push(keyed("note", note));
    }
    if let Some(file) = &row.file {
        let address = links::file(file, None);
        let see = quiet_button()
            .horizontal_alignment(HorizontalAlignment::Left)
            .automation_name(format!("Ver {}", row.path))
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(8.0)
                    .children((
                        icon(glyph::READ, palette.primary).font_size(12.0),
                        line("Ver o arquivo", CAPTION, palette.primary),
                    )),
            )
            .on_click(move || links::open(&address));
        parts.push(keyed("see", see));
    }
    inset(StackPanel::new().keyed_children(parts), palette).margin(Thickness::new(15.0, 0.0, 0.0, 8.0))
}

/// O conteúdo da janela "Voltar até aqui".
pub fn back_form(back: &Back, palette: &Palette, context: &ViewContext<Chat>) -> StackPanel {
    let mut parts = vec![keyed(
        "said",
        prose(
            format!("Antes de \u{201c}{}\u{201d}", back.said),
            BODY,
            palette.secondary,
        ),
    )];
    if back.changed {
        let notice = InfoBar::new()
            .severity(InfoBarSeverity::Warning)
            .is_open(true)
            .is_closable(false)
            .message(
                "Os arquivos mudaram desde que esta janela abriu. Nada voltou; confira e escolha de novo.",
            );
        parts.push(keyed("changed", notice));
    }
    let rows = back.rows().into_iter().map(|(part, title, legend, can)| {
        let chosen = back.choice == Some(part);
        let mark = if chosen { glyph::RADIO_ON } else { glyph::RADIO_OFF };
        let color = if can { palette.primary } else { palette.secondary };
        let name = format!("{title}. {legend}{}", if chosen { ", escolhida" } else { "" });
        let button = Button::new()
            .style(ButtonStyle::Subtle)
            .padding(Thickness::xy(12.0, 8.0))
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .horizontal_content_alignment(HorizontalAlignment::Stretch)
            .automation_name(name)
            .is_enabled(can)
            .on_click(context.message(Message::BackChoice(part)))
            .content(
                Grid::new()
                    .columns([GridLength::Pixel(16.0), GridLength::STAR])
                    .column_spacing(12.0)
                    .children((
                        icon(mark, color)
                            .vertical_alignment(VerticalAlignment::Top)
                            .margin(Thickness::new(0.0, 2.0, 0.0, 0.0)),
                        StackPanel::new().grid_column(1).children((
                            text(title, BODY, color),
                            text(legend, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap),
                        )),
                    )),
            );
        keyed(format!("{part:?}"), button)
    });
    parts.push(keyed("rows", StackPanel::new().spacing(4.0).keyed_children(rows)));
    let names = back.names();
    // Só a conversa não mexe neles.
    if !names.is_empty() && back.choice != Some(Part::Talk) {
        let names = names.into_iter().enumerate().map(|(index, (name, gone))| {
            let gone = if gone { "será apagado" } else { "" };
            let row = Grid::new()
                .columns([GridLength::STAR, GridLength::Auto])
                .column_spacing(8.0)
                .children((
                    mono(name, palette.primary).text_wrapping(TextWrapping::Wrap),
                    text(gone, CAPTION, palette.removed).grid_column(1),
                ));
            keyed(index, row)
        });
        let names = ScrollView::new()
            .max_height(160.0)
            .content(StackPanel::new().spacing(4.0).keyed_children(names));
        parts.push(keyed("names", names));
    }
    let mut warning = "O que foi alterado por comandos do terminal não volta".to_owned();
    if back.left() > 0 {
        let files = plural(back.left(), "arquivo fica", "arquivos ficam");
        warning = format!("{warning}. {files} como está, por falta de uma cópia guardada");
    }
    parts.push(keyed("warning", prose(warning, CAPTION, palette.secondary)));
    StackPanel::new().width(440.0).spacing(12.0).keyed_children(parts)
}

/// Em milhares, como o resto do app conta tokens.
fn thousands(tokens: u64) -> String {
    match tokens {
        0 => "0".to_owned(),
        1..1_000 => "menos de mil".to_owned(),
        _ => format!("{} mil", (tokens + 500) / 1_000),
    }
}

fn percent(tokens: u64, most: u64) -> u64 {
    (tokens * 100 + most / 2).checked_div(most).unwrap_or(0).min(100)
}

/// As partes maiores e a soma das outras.
fn main_parts(usage: &Usage) -> Vec<(String, u64)> {
    let mut parts = usage.parts.clone();
    if parts.len() > PARTS {
        let others = parts.split_off(PARTS).iter().map(|(_, tokens)| tokens).sum();
        parts.push(("Outros".to_owned(), others));
    }
    parts
}

/// O que ocupa o contexto da conversa, com o botão de resumi-la.
pub fn usage(
    conversation: &Conversation,
    width: f64,
    in_dialog: bool,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> StackPanel {
    let title = line("Contexto desta conversa", BODY, palette.primary).font_weight(FontWeight::SEMI_BOLD);
    let mut parts = vec![keyed("title", title)];
    let say = |content: &str| keyed("said", prose(content, BODY, palette.secondary));
    match &conversation.context {
        None if conversation.entries.is_empty() => parts.push(say("Ainda sem dados")),
        None => parts.push(say("Medindo")),
        Some(Err(_)) => parts.push(say("Não foi possível medir")),
        Some(Ok(usage)) => {
            let total = format!(
                "{} de {}, {}%",
                thousands(usage.used),
                thousands(usage.most),
                percent(usage.used, usage.most)
            );
            parts.push(keyed("total", line(total, CAPTION, palette.secondary)));
            // Verde, amarelo e vermelho ficam para os limites, onde dizem quanto falta.
            let gray = |alpha| Color {
                a: alpha,
                ..palette.secondary
            };
            let colors = [palette.accent, gray(0xd8), gray(0x98), gray(0x68), gray(0x40)];
            let shown = main_parts(usage);
            let bar = shown.iter().zip(colors).map(|((name, tokens), color)| {
                let share = *tokens as f64 / usage.most.max(1) as f64;
                let part = Border::new().width(width * share).height(4.0).background(color);
                keyed(name.clone(), part)
            });
            let bar = StackPanel::new()
                .orientation(Orientation::Horizontal)
                .keyed_children(bar);
            parts.push(keyed(
                "bar",
                Border::new()
                    .width(width)
                    .height(4.0)
                    .corner_radius(2.0)
                    .background(palette.hairline)
                    .content(bar),
            ));
            let legend = shown.iter().zip(colors).map(|((name, tokens), color)| {
                let row = Grid::new()
                    .columns([GridLength::Pixel(8.0), GridLength::STAR, GridLength::Auto])
                    .column_spacing(8.0)
                    .children((
                        Border::new()
                            .width(8.0)
                            .height(8.0)
                            .corner_radius(2.0)
                            .background(color)
                            .vertical_alignment(VerticalAlignment::Center),
                        line(name, CAPTION, palette.primary).grid_column(1),
                        line(thousands(*tokens), CAPTION, palette.secondary).grid_column(2),
                    ));
                keyed(name.clone(), row)
            });
            parts.push(keyed(
                "legend",
                StackPanel::new().spacing(4.0).keyed_children(legend),
            ));
            if let Some(at) = usage.compacts_at {
                let note = format!("O Claude Code resume sozinho em {}", thousands(at));
                parts.push(keyed("note", prose(note, CAPTION, palette.secondary)));
            }
        }
    }
    // Na janela, o botão é o dela.
    if !in_dialog {
        let compact = named_button(glyph::SHRINK, "Compactar agora")
            .is_enabled(!conversation.entries.is_empty())
            .on_click(context.message(Message::Compact))
            .tooltip("Resume a conversa para liberar contexto");
        parts.push(keyed("compact", compact));
    }
    StackPanel::new().width(width).spacing(8.0).keyed_children(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_told_in_thousands() {
        assert_eq!(thousands(81_400), "81 mil");
        assert_eq!(thousands(10), "menos de mil");
        assert_eq!((percent(81_000, 400_000), percent(1, 0)), (20, 0));
    }

    #[test]
    fn small_parts_are_added_up() {
        let usage = Usage {
            parts: (1..=6).rev().map(|n| (n.to_string(), n)).collect(),
            ..Usage::default()
        };
        let parts = main_parts(&usage);
        assert_eq!(parts.len(), PARTS + 1);
        assert_eq!(parts[PARTS], ("Outros".to_owned(), 3));
    }
}
