//! Páginas de lista: conversas e projetos, com as peças que as outras listas usam.

use super::sidebar::{ago, conversation_menu, project_menu};
use super::theme::{
    BODY, CAPTION, MARGIN, PAGE, Palette, card, glyph, group, icon, icon_button, line, named_button, row,
    text,
};
use super::{Chat, Message};
use crate::protocol::FolderTrust;
use crate::state::{Page, State, folder_name};
use windows_reactor::*;

/// `field` fica parado em cima enquanto a lista rola.
pub fn search(state: &State, field: Border, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    let mut group = "";
    let places = state.places();
    for item in state.search() {
        let kind = match (item.automatic, item.archived) {
            (true, _) => "Feitas por programas",
            (false, true) => "Arquivadas",
            (false, false) => "",
        };
        if kind != group {
            group = kind;
            rows.push(heading(kind, rows.is_empty()));
        }
        let content = entry(
            palette,
            glyph::CHAT,
            line(&item.title, BODY, palette.primary),
            &state.folder_label(&item.work_dir),
            &ago(item.updated_at),
        );
        let open = context.message(Message::Open(Page::Conversation(item.session_id.clone())));
        let menu = conversation_menu(&places, item, context);
        let line = with_options(row(&item.title, open, content), &item.title, menu, palette);
        rows.push(keyed(item.session_id.clone(), line));
    }
    let field = field
        .max_width(PAGE)
        .margin(Thickness::new(MARGIN, 0.0, MARGIN, 12.0));
    let list = page(palette, "", "Nenhuma conversa encontrada", rows).grid_row(1);
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR])
        .children((field, list))
}

pub fn projects(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    let mut in_archive = false;
    let places = state.places();
    for project in state.all_projects() {
        if project.archived && !in_archive {
            in_archive = true;
            rows.push(heading("Arquivados", rows.is_empty()));
        }
        let count = match project.conversations {
            0 => "Sem conversas".to_owned(),
            1 => "1 conversa".to_owned(),
            count => format!("{count} conversas"),
        };
        let content = entry(
            palette,
            glyph::FOLDER,
            line(&project.name, BODY, palette.primary),
            &project.work_dir,
            &count,
        );
        let open = context.message(Message::Project(project.work_dir.clone()));
        let menu = project_menu(&places, &project, context);
        let line = with_options(row(&project.name, open, content), &project.name, menu, palette);
        rows.push(keyed(project.work_dir.to_lowercase(), line));
    }
    let intro = "Pastas em que o Claude já trabalhou. Escolha uma para começar uma conversa nela";
    page(palette, intro, "Nenhum projeto", rows)
}

/// Uma linha e o menu dela, à direita.
pub fn with_options(row: impl Into<View>, name: &str, menu: Menu, palette: &Palette) -> Grid {
    let options = icon_button(glyph::MORE, &format!("Opções de {name}"), palette.secondary).menu(menu);
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(4.0)
        .children((
            row.into(),
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(options),
        ))
}

/// Título de um grupo de linhas.
pub fn heading(name: &str, first: bool) -> KeyedView {
    let title = Border::new()
        .padding(Thickness::new(8.0, 0.0, 8.0, 4.0))
        .content(group(name, if first { 8.0 } else { 24.0 }));
    keyed(format!("group:{name}"), title)
}

/// Pergunta, uma vez por pasta, se o que vem nela pode ser usado, e mostra tudo.
pub fn trust_question(
    folder: &FolderTrust,
    above: f64,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Border {
    let answer = |glyph, name: &str, trusted| {
        let button = named_button(glyph, name).on_click(context.message(Message::Trust(trusted)));
        keyed(name, button)
    };
    let question = format!("Confiar em {}?", folder_name(&folder.folder));
    let why = "Esta pasta traz configurações que podem rodar programas ou dar instruções ao Claude. \
               Confie só se souber quem as escreveu. Sem a sua resposta, nada disto é usado.";
    let wrapped = |content: String, color| text(content, BODY, color).text_wrapping(TextWrapping::Wrap);
    let brings = folder.brings.iter().map(|brought| {
        let row = StackPanel::new().spacing(2.0).children((
            text(&brought.kind, CAPTION, palette.secondary),
            wrapped(brought.names.join("\n"), palette.primary),
        ));
        keyed(brought.kind.as_str(), row)
    });
    // Tudo pode ser visto, mesmo que não caiba: é nisto que o usuário vai confiar.
    let list = ScrollView::new()
        .max_height(200.0)
        .content(StackPanel::new().spacing(8.0).keyed_children(brings));
    let actions = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .keyed_children([
            answer(glyph::SHIELD, "Confiar", true),
            answer(glyph::CLOSE, "Abrir sem isto", false),
        ]);
    let content = StackPanel::new().spacing(12.0).children((
        text(question, BODY, palette.primary).font_weight(FontWeight::SEMI_BOLD),
        wrapped(why.to_owned(), palette.primary),
        list,
        actions,
    ));
    card()
        .padding(Thickness::new(16.0, 12.0, 16.0, 16.0))
        .content(content)
        .max_width(PAGE)
        .margin(Thickness::new(MARGIN, above, MARGIN, 12.0))
}

pub fn notice(message: &str, actions: Vec<KeyedView>, palette: &Palette) -> Border {
    card().padding(Thickness::new(16.0, 12.0, 12.0, 12.0)).content(
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(16.0)
            .children((
                text(message, BODY, palette.primary)
                    .text_wrapping(TextWrapping::Wrap)
                    .vertical_alignment(VerticalAlignment::Center),
                StackPanel::new()
                    .grid_column(1)
                    .orientation(Orientation::Horizontal)
                    .vertical_alignment(VerticalAlignment::Center)
                    .spacing(8.0)
                    .keyed_children(actions),
            )),
    )
}

pub fn page(palette: &Palette, intro: &str, empty: &str, mut rows: Vec<KeyedView>) -> Grid {
    if rows.is_empty() {
        let empty = text(empty, BODY, palette.secondary).margin(Thickness::xy(8.0, 8.0));
        rows.push(keyed("empty", empty));
    }
    if !intro.is_empty() {
        let intro = text(intro, BODY, palette.secondary)
            .text_wrapping(TextWrapping::Wrap)
            .margin(Thickness::new(8.0, 0.0, 8.0, 12.0));
        rows.insert(0, keyed("intro", intro));
    }
    Grid::new().children((ScrollView::new().content(
        StackPanel::new()
            .max_width(PAGE + 16.0)
            // O destaque da linha passa das bordas, para o texto dela alinhar com o título.
            .margin(Thickness::new(MARGIN - 8.0, 0.0, MARGIN - 8.0, 24.0))
            .keyed_children(rows),
    ),))
}

pub fn entry(palette: &Palette, glyph: &str, title: TextBlock, description: &str, meta: &str) -> Grid {
    let meta = text(meta, CAPTION, palette.secondary);
    let description = line(description, CAPTION, palette.secondary);
    entry_with(palette, glyph, title, description, meta)
}

pub fn entry_with(
    palette: &Palette,
    glyph: &str,
    title: TextBlock,
    description: TextBlock,
    control: impl Into<View>,
) -> Grid {
    Grid::new()
        .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
        .column_spacing(12.0)
        .children((
            icon(glyph, palette.primary),
            described(title, description).grid_column(1),
            Border::new()
                .grid_column(2)
                .vertical_alignment(VerticalAlignment::Center)
                .content(control),
        ))
}

/// Nome e descrição, uma linha cada; o texto inteiro fica na dica da linha.
pub fn described(title: TextBlock, description: TextBlock) -> StackPanel {
    StackPanel::new()
        .spacing(2.0)
        .vertical_alignment(VerticalAlignment::Center)
        .children((title, description))
}
