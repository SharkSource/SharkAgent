//! Página de adicionar e atualizar skills e plugins. A lógica está em `crate::adding`.

use super::chat::{change_block, code};
use super::theme::{
    BODY, CAPTION, MARGIN, PAGE, Palette, card, code_family, glyph, group, icon, line, quiet_button, text,
    with_fallback,
};
use super::{Chat, Message};
use crate::adding::{Adding, Busy, Step};
use crate::diff::Kind;
use crate::protocol::{Offer, ReviewFile, ReviewItem};
use std::rc::Rc;
use windows_reactor::*;

/// Acima disto, a lista pede uma busca em vez de mostrar tudo.
const MAX_SHOWN: usize = 100;
/// Com poucos itens, a busca só ocuparia espaço.
const MIN_FILTER: usize = 8;

pub fn title(adding: &Adding) -> String {
    match &adding.updating {
        Some(name) => format!("Atualizar {name}"),
        None => "Adicionar à biblioteca".to_owned(),
    }
}

/// Botões no topo da página, que ficam à vista com a lista rolada.
pub fn actions(adding: &Adding, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let button = |name: &str, step| {
        let button = Button::new()
            .content(name)
            .on_click(context.message(Message::Add(step)));
        (name.to_owned(), button)
    };
    let key = |(name, button): (String, Button)| keyed(name, button);
    let main = |(name, button): (String, Button), enabled| {
        keyed(name, button.style(ButtonStyle::Accent).is_enabled(enabled))
    };
    match adding.busy {
        Some(Busy::Installing) => return Vec::new(),
        Some(_) => return vec![key(button("Cancelar", Step::Cancel))],
        None => {}
    }
    let first = adding.offers.is_empty() && adding.review.is_empty();
    let back = if first && adding.updating.is_none() {
        button("Cancelar", Step::Cancel)
    } else {
        button("Voltar", Step::Back)
    };
    let mut actions = vec![key(back)];
    if !adding.review.is_empty() {
        let name = if adding.updating.is_some() {
            "Atualizar"
        } else {
            "Instalar"
        };
        actions.push(main(button(name, Step::Install), true));
    } else if !adding.offers.is_empty() {
        let chosen = !adding.picks().is_empty();
        actions.push(main(button("Ver conteúdo", Step::Review), chosen));
    }
    actions
}

pub fn view(adding: &Adding, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    if let Some(problem) = &adding.problem {
        let bar = InfoBar::new()
            .severity(InfoBarSeverity::Error)
            .is_open(true)
            .is_closable(false)
            .message(problem);
        rows.push(keyed("problem", bar));
    }
    let busy = match adding.busy {
        Some(Busy::Searching) => Some("Procurando"),
        Some(Busy::Fetching) => Some("Baixando para você conferir"),
        Some(Busy::Installing) => Some("Instalando"),
        None => None,
    };
    if let Some(busy) = busy {
        rows.push(keyed("busy", waiting(busy, palette)));
    } else if adding.up_to_date {
        let message = "Você já tem a versão mais recente";
        rows.push(keyed("current", text(message, BODY, palette.primary)));
    } else if !adding.review.is_empty() {
        rows.push(keyed("intro", intro(review_intro(adding), palette)));
        for (index, item) in adding.review.iter().enumerate() {
            rows.push(keyed(
                format!("item:{index}"),
                review(adding, index, item, palette, context),
            ));
        }
    } else if !adding.offers.is_empty() {
        offers(adding, palette, context, &mut rows);
    } else if adding.updating.is_none() {
        rows.push(keyed("github", github(adding, palette, context)));
        rows.push(keyed("folder", folder(palette, context)));
    }
    Grid::new().children((ScrollView::new().content(
        StackPanel::new()
            .max_width(PAGE)
            .margin(Thickness::new(MARGIN, 0.0, MARGIN, 24.0))
            .spacing(12.0)
            .keyed_children(rows),
    ),))
}

fn intro(message: impl AsRef<str>, palette: &Palette) -> TextBlock {
    text(message, BODY, palette.secondary).text_wrapping(TextWrapping::Wrap)
}

fn waiting(message: &str, palette: &Palette) -> StackPanel {
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(12.0)
        .children((
            ProgressRing::new().is_active(true).width(20.0).height(20.0),
            text(message, BODY, palette.primary),
        ))
}

/// Cartão de uma origem: título, explicação e o controle dela.
fn source(title: &str, detail: &str, control: impl Into<View>, palette: &Palette) -> Border {
    card()
        .padding(16.0)
        .content(StackPanel::new().spacing(12.0).children((
            StackPanel::new().spacing(4.0).children((
                group(title, 0.0),
                text(detail, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap),
            )),
            control.into(),
        )))
}

fn github(adding: &Adding, palette: &Palette, context: &ViewContext<Chat>) -> Border {
    let sender = context.sender();
    let field = Border::new()
        .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
            let enter = info.key == VirtualKey::ENTER;
            if enter && !info.status.was_down {
                _ = sender.send(Message::Add(Step::Search));
            }
            enter
        }))
        .content(
            TextBox::new()
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .automation_name("Endereço no GitHub")
                .placeholder_text("dono/repositório ou o endereço da página")
                .text(&adding.address)
                .on_text_changed(
                    context.callback(|text: Rc<str>| Message::Add(Step::Address(text.to_string()))),
                ),
        );
    let search = Button::new()
        .content("Procurar")
        .is_enabled(!adding.address.trim().is_empty())
        .on_click(context.message(Message::Add(Step::Search)));
    let control = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(8.0)
        .children((field, Border::new().grid_column(1).content(search)));
    let detail = "Repositórios públicos. O endereço pode ser o de uma pasta dentro do repositório";
    source("Do GitHub", detail, control, palette)
}

fn folder(palette: &Palette, context: &ViewContext<Chat>) -> Border {
    let pick = Button::new()
        .content("Escolher pasta")
        .on_click(context.message(Message::PickSource));
    let detail =
        "A pasta de uma skill, a de um plugin ou uma que reúna várias. O SharkAgent guarda uma cópia";
    source("Deste computador", detail, pick, palette)
}

fn count(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

pub(super) fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{} KB", bytes / 1000),
        _ => format!("{},{} MB", bytes / 1_000_000, bytes % 1_000_000 / 100_000),
    }
}

fn offers(adding: &Adding, palette: &Palette, context: &ViewContext<Chat>, rows: &mut Vec<KeyedView>) {
    let message = format!(
        "{}: {}. Marque o que quer conferir; nada é instalado ainda",
        adding.place,
        count(adding.offers.len(), "item", "itens")
    );
    rows.push(keyed("intro", intro(message, palette)));
    if adding.offers.len() > MIN_FILTER {
        let filter = TextBox::new()
            .automation_name("Filtrar")
            .placeholder_text("Filtrar por nome ou descrição")
            .text(&adding.filter)
            .on_text_changed(context.callback(|text: Rc<str>| Message::Add(Step::Filter(text.to_string()))));
        rows.push(keyed("filter", filter));
    }
    let shown: Vec<_> = adding.shown().collect();
    for (plugins, title) in [(true, "Plugins"), (false, "Skills")] {
        let some = shown.iter().take(MAX_SHOWN);
        let some = some.filter(|(_, offer, _)| offer.plugin == plugins);
        let mut some = some.peekable();
        if some.peek().is_some() {
            rows.push(keyed(title, group(title, 0.0)));
        }
        rows.extend(some.map(|(index, offer, chosen)| {
            let row = option(*index, offer, *chosen, palette, context);
            keyed(format!("{plugins}/{}", offer.path), row)
        }));
    }
    if shown.is_empty() {
        rows.push(keyed("none", intro("Nada combina com o filtro", palette)));
    } else if shown.len() > MAX_SHOWN {
        let more = format!("E mais {}; use o filtro para encontrar", shown.len() - MAX_SHOWN);
        rows.push(keyed("more", intro(more, palette)));
    }
}

fn option(index: usize, offer: &Offer, chosen: bool, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let about = if offer.present {
        "Já está na biblioteca".to_owned()
    } else {
        format!(
            "{}, {}",
            count(offer.files, "arquivo", "arquivos"),
            size(offer.size)
        )
    };
    let detail = if offer.description.is_empty() {
        about
    } else {
        format!("{about}. {}", offer.description)
    };
    CheckBox::new()
        .automation_name(&offer.name)
        .is_checked(chosen)
        .is_enabled(!offer.present)
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .content(StackPanel::new().max_width(PAGE - 64.0).children((
            line(&offer.name, BODY, palette.primary),
            line(&detail, CAPTION, palette.secondary),
        )))
        .on_is_checked_changed(
            context.callback(move |chosen: Option<bool>| {
                Message::Add(Step::Choose(index, chosen == Some(true)))
            }),
        )
        .tooltip(&offer.description)
}

fn review_intro(adding: &Adding) -> &'static str {
    if adding.updating.is_some() {
        "Confira o que muda. Suas escolhas continuam as mesmas, e nada é trocado antes de você confirmar"
    } else {
        "Confira o conteúdo. Instalar guarda uma cópia na sua biblioteca, desligada até você ligar"
    }
}

fn review(
    adding: &Adding,
    index: usize,
    item: &ReviewItem,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Border {
    let kind = if item.plugin { "Plugin" } else { "Skill" };
    let files = if adding.updating.is_some() {
        format!("{} de {} com mudanças", item.files.len(), item.total)
    } else {
        count(item.total, "arquivo", "arquivos")
    };
    let mut rows = vec![
        keyed("name", group(&item.name, 0.0)),
        keyed(
            "kind",
            text(format!("{kind}, {files}"), CAPTION, palette.secondary),
        ),
    ];
    if !item.description.is_empty() {
        let description = text(&item.description, BODY, palette.primary).text_wrapping(TextWrapping::Wrap);
        rows.push(keyed(
            "description",
            description.margin(Thickness::new(0.0, 8.0, 0.0, 0.0)),
        ));
    }
    rows.push(keyed("runs", runs(&item.runs, palette)));
    rows.push(keyed("files", group("Arquivos", 16.0)));
    for (position, file) in item.files.iter().enumerate() {
        rows.push(keyed(
            format!("file:{}", file.path),
            file_row(adding, (index, position), file, palette, context),
        ));
    }
    card()
        .padding(16.0)
        .content(StackPanel::new().spacing(4.0).keyed_children(rows))
}

/// O que o item pode executar, antes dos arquivos: é o que mais pesa na decisão.
fn runs(runs: &[String], palette: &Palette) -> StackPanel {
    let mut lines = vec![keyed("title", group("O que pode executar", 16.0))];
    if runs.is_empty() {
        let nothing = "Nada foi encontrado. As instruções ainda podem pedir que o agente rode comandos";
        lines.push(keyed("none", intro(nothing, palette)));
    }
    lines.extend(runs.iter().map(|run| {
        let run_line = text(run, BODY, palette.primary)
            .text_wrapping(TextWrapping::Wrap)
            .is_text_selection_enabled(true);
        keyed(run.as_str(), run_line)
    }));
    StackPanel::new().spacing(4.0).keyed_children(lines)
}

fn file_row(
    adding: &Adding,
    at: (usize, usize),
    file: &ReviewFile,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> StackPanel {
    let open = adding.open.get(&at);
    let state = match (adding.updating.is_some(), file.added, file.removed) {
        (_, _, true) => "Sai".to_owned(),
        (true, true, _) => format!("Novo, {}", size(file.size)),
        (true, false, _) => format!("Mudou, {}", size(file.size)),
        (false, ..) => size(file.size),
    };
    let arrow = if open.is_some() {
        glyph::EXPANDED
    } else {
        glyph::COLLAPSED
    };
    let label = Grid::new()
        .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
        .column_spacing(8.0)
        .children((
            icon(arrow, palette.secondary).font_size(12.0),
            line(&file.path, BODY, palette.primary)
                .font_family(with_fallback(code_family()))
                .grid_column(1),
            text(state, CAPTION, palette.secondary).grid_column(2),
        ));
    let toggle = quiet_button()
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .horizontal_content_alignment(HorizontalAlignment::Stretch)
        .automation_name(&file.path)
        .on_click(context.message(Message::Add(Step::Toggle(at.0, at.1))))
        .content(label);
    let mut rows = vec![keyed("toggle", toggle)];
    if let Some(blocks) = open {
        let content: View = match &blocks[..] {
            [] => intro("Não é texto, ou é grande demais para mostrar aqui", palette)
                .margin(Thickness::new(32.0, 0.0, 0.0, 4.0))
                .into(),
            [whole] if whole.kind == Kind::Same => ScrollView::new()
                .max_height(480.0)
                .content(code(&whole.text, palette))
                .into(),
            blocks => {
                let blocks = blocks.iter().enumerate();
                let blocks =
                    blocks.map(|(index, block)| keyed(index.to_string(), change_block(block, palette)));
                ScrollView::new()
                    .max_height(480.0)
                    .content(StackPanel::new().keyed_children(blocks))
                    .into()
            }
        };
        rows.push(keyed("content", content));
    }
    StackPanel::new().spacing(4.0).keyed_children(rows)
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn sizes_are_short() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(38_400), "38 KB");
        assert_eq!(size(1_250_000), "1,2 MB");
    }
}
