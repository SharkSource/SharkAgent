//! Navegação: páginas, conversas fixadas, projetos e recentes.

use super::theme::{BODY, Palette, glyph, icon, icon_button, line, text};
use super::{Chat, Message, chat::checked};
use crate::menus;
use crate::protocol::{ConversationItem, Display, ItemChange};
use crate::state::{MAX_FOLDERS, Page, Places, Project, ProjectChange, Signal, State, Target, same_folder};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_reactor::*;

pub const WIDTH: f64 = 280.0;
/// Só os ícones, com a lateral recolhida.
pub const COMPACT: f64 = 48.0;
/// Título, sinal e opções de uma linha, depois do ícone; mais larga, o item a cortaria.
const ROW: f64 = 204.0;
/// Seguido do nome, nos menus; sozinho, tira da seção.
const SECTION: &str = "section:";
/// As demais ficam em "Ver todas".
const MAX_RECENT: usize = 20;
const MAX_PROJECTS: usize = 4;
const CONVERSATION: &str = "conversation:";
/// Seguido da pasta: começa uma conversa nela.
pub const PROJECT: &str = "project:";
/// "Ver todas", que leva à mesma página de "Procurar".
pub const ALL: &str = "all";
/// Abre ou recolhe a lateral quando a barra de título não tem lugar para o botão.
pub const PANE: &str = "pane";

/// Identifica a página nos itens da navegação.
pub fn tag(page: &Page) -> String {
    match page {
        Page::New => "new".into(),
        Page::Conversation(id) => format!("{CONVERSATION}{id}"),
        Page::Search => "search".into(),
        Page::Projects => "projects".into(),
        Page::Skills => "skills".into(),
        Page::Plugins => "plugins".into(),
        Page::Agents => "agents".into(),
        Page::Servers => "servers".into(),
        Page::Rules => "rules".into(),
        Page::Memory => "memory".into(),
        Page::Write => "write".into(),
        Page::Store => "store".into(),
        Page::Old => "old".into(),
        Page::Add => "add".into(),
        Page::Settings => "settings".into(),
        Page::Account => "account".into(),
    }
}

pub fn page(tag: &str) -> Option<Page> {
    if let Some(id) = tag.strip_prefix(CONVERSATION) {
        return Some(Page::Conversation(id.to_owned()));
    }
    [Page::New, Page::Search, Page::Projects, Page::Settings]
        .into_iter()
        .find(|page| self::tag(page) == tag)
}

#[derive(Clone, Copy)]
pub struct Highlight<'a> {
    /// Se a página da tela aparece selecionada.
    pub marked: bool,
    /// A conversa ou o projeto sob o mouse: o `session_id` ou a etiqueta do item.
    pub hovered: Option<&'a str>,
}

/// Com a lateral recolhida sobram os ícones das páginas.
pub fn view(
    state: &State,
    open: bool,
    narrow: bool,
    highlight: Highlight,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> NavigationView {
    let main = |page, glyph, name, hint| {
        let selected = highlight.marked && state.page == page;
        item(page, glyph, name, selected, hint)
    };
    let mut items = Vec::new();
    if !open || narrow {
        let name = if open {
            "Recolher a lateral"
        } else {
            "Abrir a lateral"
        };
        let pane = NavigationViewItem::new()
            .tag(PANE)
            .icon(Icon::font(glyph::PANE))
            .content(name);
        // A chave muda junto para o item nascer sem a seleção que o clique deu ao anterior.
        items.push(keyed(name, pane));
    }
    items.push(main(Page::New, glyph::ADD, "Criar", "Nova conversa (Ctrl+N)"));
    items.push(main(
        Page::Search,
        glyph::SEARCH,
        "Procurar",
        "Procurar conversas (Ctrl+P)",
    ));
    if open {
        items.extend(sections(state, highlight, palette, context));
    } else {
        items.push(main(Page::Projects, glyph::FOLDER, "Projetos", "Projetos"));
    }
    let settings = item(
        Page::Settings,
        glyph::SETTINGS,
        "Ajustes",
        state.page.is_section(),
        "Ajustes",
    );
    NavigationView::new()
        .pane_display_mode(if open && !narrow {
            NavigationViewPaneDisplayMode::Left
        } else {
            NavigationViewPaneDisplayMode::LeftCompact
        })
        .is_pane_open(open)
        .open_pane_length(WIDTH)
        .is_settings_visible(false)
        .is_pane_toggle_button_visible(false)
        .is_back_button_visible(NavigationViewBackButtonVisible::Collapsed)
        .keyed_menu_items(items)
        .keyed_footer_menu_items([settings])
        .on_is_pane_open_changed(context.callback(Message::PaneOpen))
        .on_selected_tag_changed(
            context
                .callback(|tag: Option<std::rc::Rc<str>>| Message::Navigate(tag.map(|tag| tag.to_string()))),
        )
}

fn sections(
    state: &State,
    highlight: Highlight,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Vec<KeyedView> {
    let (archived, active): (Vec<_>, Vec<_>) = state
        .list
        .iter()
        // As feitas por programas ficam só em "Procurar".
        .filter(|item| !item.automatic)
        .partition(|item| item.archived);
    let (pinned, others): (Vec<_>, Vec<_>) = active.into_iter().partition(|item| item.pinned);
    let places = &state.places();
    let conversation =
        |item: &&ConversationItem| conversation(state, places, highlight, palette, item, context);
    let project = |item: &&Project| project(places, highlight, palette, item, context);
    let (kept, projects): (Vec<_>, Vec<_>) = places.projects.iter().partition(|item| item.pinned);
    let mut rows = Vec::new();
    if !pinned.is_empty() || !kept.is_empty() {
        rows.push(section("pinned", "Fixados", palette));
        rows.extend(kept.iter().map(project));
        rows.extend(pinned.iter().map(conversation));
    }
    let (loose, grouped): (Vec<_>, Vec<_>) = projects.into_iter().partition(|item| item.section.is_empty());
    let hidden = state.all_projects().iter().any(|item| item.archived);
    if !loose.is_empty() || hidden {
        rows.push(section("projects-title", "Projetos", palette));
        rows.extend(loose.iter().take(MAX_PROJECTS).map(project));
        if loose.len() > MAX_PROJECTS || hidden {
            rows.push(more(
                &tag(&Page::Projects),
                state.page == Page::Projects,
                "Ver todos",
            ));
        }
    }
    for name in &places.sections {
        let projects = grouped.iter().filter(|item| item.section == *name).map(project);
        let inside = others.iter().filter(|item| item.section == *name);
        let inside: Vec<_> = projects.chain(inside.map(conversation)).collect();
        // Os fixados já estão em cima.
        if !inside.is_empty() {
            rows.push(section(format!("section:{name}"), name, palette));
            rows.extend(inside);
        }
    }
    let recent: Vec<_> = others.iter().filter(|item| item.section.is_empty()).collect();
    if !recent.is_empty() {
        rows.push(section("recent", "Recentes", palette));
        rows.extend(recent.iter().take(MAX_RECENT).map(|item| conversation(item)));
    }
    if recent.len() > MAX_RECENT || !archived.is_empty() {
        rows.push(more(ALL, false, "Ver todas"));
    }
    rows
}

fn item(page: Page, glyph: &str, name: &str, selected: bool, hint: &str) -> KeyedView {
    let tag = tag(&page);
    let item = NavigationViewItem::new()
        .tag(&tag)
        .icon(Icon::font(glyph))
        .is_selected(selected)
        .content(name)
        .tooltip(hint);
    keyed(tag, item)
}

/// Leva à página com a lista completa.
fn more(tag: &str, selected: bool, name: &str) -> KeyedView {
    let item = NavigationViewItem::new()
        .tag(tag)
        .icon(Icon::font(glyph::LIST))
        .is_selected(selected)
        .content(name);
    keyed(tag, item)
}

/// Título de uma seção. É um item que não responde ao mouse: o reactor não oferece
/// o `NavigationViewItemHeader`.
fn section(key: impl Into<Key>, name: &str, palette: &Palette) -> KeyedView {
    let item = NavigationViewItem::new()
        .selects_on_invoked(false)
        .is_hit_test_visible(false)
        .margin(Thickness::new(0.0, 12.0, 0.0, 0.0))
        .automation_name(name)
        .content(text(name, BODY, palette.primary).font_weight(FontWeight::SEMI_BOLD));
    keyed(key, item)
}

fn project(
    places: &Places,
    highlight: Highlight,
    palette: &Palette,
    project: &Project,
    context: &ViewContext<Chat>,
) -> KeyedView {
    let tag = format!("{PROJECT}{}", project.work_dir);
    let menu = project_menu(places, project, context);
    let content = with_options(
        line(&project.name, BODY, palette.primary),
        Border::new(),
        &project.name,
        (&tag, highlight.hovered == Some(&tag)),
        menu.clone(),
        palette,
        context,
    );
    let item = NavigationViewItem::new()
        .tag(&tag)
        .icon(Icon::font(glyph::FOLDER))
        .automation_name(&project.name)
        .content(content)
        .menu(menu)
        .tooltip(&project.work_dir);
    keyed(tag.to_lowercase(), item)
}

fn conversation(
    state: &State,
    places: &Places,
    highlight: Highlight,
    palette: &Palette,
    item: &ConversationItem,
    context: &ViewContext<Chat>,
) -> KeyedView {
    let page = Page::Conversation(item.session_id.clone());
    let selected = highlight.marked && state.page == page;
    let hovered = highlight.hovered == Some(&item.session_id);
    let (weight, mark) = if item.unread {
        (FontWeight::SEMI_BOLD, ", não lida")
    } else {
        (FontWeight::NORMAL, "")
    };
    let menu = conversation_menu(places, item, context);
    let content = with_options(
        line(&item.title, BODY, palette.primary).font_weight(weight),
        Border::new()
            .vertical_alignment(VerticalAlignment::Center)
            .content(signal(palette, state.signal(&item.session_id))),
        &item.title,
        (&item.session_id, hovered || selected),
        menu.clone(),
        palette,
        context,
    );
    let view = NavigationViewItem::new()
        .tag(tag(&page))
        .icon(Icon::font(if item.copy_of.is_empty() {
            glyph::CHAT
        } else {
            glyph::FORK
        }))
        .automation_name(format!("{}{mark}", item.title))
        .is_selected(selected)
        .content(content)
        .menu(menu);
    keyed(item.session_id.clone(), view)
}

/// Uma linha com o botão de opções, que só aparece se `shown`. A chave identifica a linha
/// quando o mouse passa por ela.
#[allow(clippy::too_many_arguments)]
fn with_options(
    title: TextBlock,
    signal: Border,
    name: &str,
    (key, shown): (&str, bool),
    menu: Menu,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Border {
    let hover = |key: &str, over| {
        let key = key.to_owned();
        context.callback(move |_: FocusEventInfo| Message::HoverItem(key.clone(), over))
    };
    // Só fica transparente: tirado da tela, fecharia o próprio menu.
    let options = icon_button(glyph::MORE, &format!("Opções de {name}"), palette.primary)
        .width(28.0)
        .height(28.0)
        .opacity(if shown { 1.0 } else { 0.0 })
        .menu(menu);
    let content = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto, GridLength::Auto])
        .column_spacing(4.0)
        .width(ROW)
        .children((
            title,
            signal.grid_column(1),
            // Quem usa o teclado também precisa ver onde está.
            Border::new()
                .grid_column(2)
                .on_got_focus(hover(key, true))
                .on_lost_focus(hover(key, false))
                .content(options),
        ));
    let (entered, exited) = (key.to_owned(), key.to_owned());
    Border::new()
        .height(32.0)
        .background(Color::transparent())
        .on_pointer_entered(
            context.callback(move |_: PointerEventInfo| Message::HoverItem(entered.clone(), true)),
        )
        .on_pointer_exited(
            context.callback(move |_: PointerEventInfo| Message::HoverItem(exited.clone(), false)),
        )
        .content(content)
}

/// Seções para onde dá para mover algo que está em `current`.
fn section_items(places: &Places, current: &str) -> Vec<MenuItem> {
    let others = places.sections.iter().filter(|name| *name != current);
    let others = others.map(|name| menus::item(format!("{SECTION}{name}"), glyph::TAG, name));
    let mut items: Vec<_> = others.collect();
    if !items.is_empty() {
        items.push(MenuItem::separator("sections"));
    }
    items.push(menus::item("new-section", glyph::ADD, "Nova seção"));
    if !current.is_empty() {
        items.push(menus::item(SECTION, glyph::CLOSE, &format!("Tirar de {current}")));
    }
    items
}

fn pin_item(pinned: bool) -> MenuItem {
    if pinned {
        menus::item("pin", glyph::UNPIN, "Desafixar")
    } else {
        menus::item("pin", glyph::PIN, "Fixar")
    }
}

fn archive_item(archived: bool) -> MenuItem {
    let name = if archived { "Desarquivar" } else { "Arquivar" };
    menus::item("archive", glyph::ARCHIVE, name)
}

/// O que dá para fazer com um projeto.
pub fn project_menu(places: &Places, project: &Project, context: &ViewContext<Chat>) -> Menu {
    let (pinned, archived) = (project.pinned, project.archived);
    let items = [
        menus::item("new", glyph::ADD, "Nova conversa"),
        MenuItem::separator("first"),
        pin_item(pinned),
        menus::item("rename", glyph::RENAME, "Mudar o nome"),
        menus::submenu(
            "group",
            glyph::TAG,
            "Mover para a seção",
            section_items(places, &project.section),
        ),
        MenuItem::separator("second"),
        archive_item(archived),
        menus::item("delete", glyph::DELETE, "Apagar"),
    ];
    let folder = project.work_dir.clone();
    let choose = move |key: Key| {
        let folder = folder.clone();
        let key = key.as_str().unwrap_or_default();
        if let Some(name) = key.strip_prefix(SECTION) {
            return Message::ChangeProject(folder, ProjectChange::Section(name.to_owned()));
        }
        match key {
            "new" => Message::Project(folder),
            "pin" => Message::ChangeProject(folder, ProjectChange::Pin(!pinned)),
            "archive" => Message::ChangeProject(folder, ProjectChange::Archive(!archived)),
            "rename" => Message::AskRename(Target::Project(folder)),
            "new-section" => Message::AskSection(Target::Project(folder)),
            "delete" => Message::AskDeleteProject(folder),
            _ => Message::Nothing,
        }
    };
    Menu::new(items, context.callback(choose))
}

/// O que dá para fazer com uma conversa.
pub fn conversation_menu(places: &Places, item: &ConversationItem, context: &ViewContext<Chat>) -> Menu {
    const FOLDER: &str = "folder:";
    const DISPLAY: &str = "display:";
    let others = places.folders.iter();
    let others = others.filter(|(folder, _)| !same_folder(folder, item.project()));
    let others = others
        .take(MAX_FOLDERS)
        .map(|(folder, label)| menus::item(format!("{FOLDER}{folder}"), glyph::FOLDER, label));
    let mut folders: Vec<_> = others.collect();
    if !folders.is_empty() {
        folders.push(MenuItem::separator("folders"));
    }
    folders.push(menus::item("pick", glyph::OPEN_FOLDER, "Escolher outra pasta"));

    let sections = section_items(places, &item.section);
    let mut items = vec![
        if item.unread {
            menus::item("unread", glyph::SEEN, "Marcar como lida")
        } else {
            menus::item("unread", glyph::UNREAD, "Marcar como não lida")
        },
        MenuItem::separator("first"),
        pin_item(item.pinned),
        menus::item("rename", glyph::RENAME, "Mudar o nome"),
        menus::submenu("move", glyph::MOVE, "Mover para projeto", folders),
        menus::submenu("group", glyph::TAG, "Mover para a seção", sections),
        MenuItem::separator("second"),
    ];
    // Só o Claude Code sabe continuar uma conversa, e as antigas não são dele.
    if !item.old {
        let displays = Display::ALL.iter().enumerate().map(|(index, (display, name))| {
            MenuItem::item(
                format!("{DISPLAY}{index}"),
                checked(name, *display == item.display),
            )
        });
        items.push(menus::submenu("display", glyph::VIEW, "Exibição", displays));
        items.push(menus::item("fork", glyph::FORK, "Ramificar"));
        if !item.outside {
            items.push(menus::item("terminal", glyph::RUN, "Abrir no terminal"));
        }
    }
    items.extend([
        menus::item("export", glyph::EXPORT, "Exportar"),
        MenuItem::separator("third"),
        archive_item(item.archived),
        menus::item("delete", glyph::DELETE, "Apagar"),
    ]);
    let item = item.clone();
    let choose = move |key: Key| {
        let id = item.session_id.clone();
        let key = key.as_str().unwrap_or_default();
        if let Some(folder) = key.strip_prefix(FOLDER) {
            return Message::Change(id, ItemChange::Move(folder.to_owned()));
        }
        if let Some(name) = key.strip_prefix(SECTION) {
            return Message::Change(id, ItemChange::Section(name.to_owned()));
        }
        if let Some(index) = key.strip_prefix(DISPLAY) {
            let display = index
                .parse()
                .ok()
                .and_then(|index: usize| Display::ALL.get(index));
            return display.map_or(Message::Nothing, |(display, _)| {
                Message::Change(id, ItemChange::Display(*display))
            });
        }
        match key {
            "unread" => Message::Change(id, ItemChange::Unread(!item.unread)),
            "pin" => Message::Change(id, ItemChange::Pin(!item.pinned)),
            "archive" => Message::Change(id, ItemChange::Archive(!item.archived)),
            "rename" => Message::AskRename(Target::Conversation(id)),
            "pick" => Message::PickMove(id),
            "fork" => Message::Fork(id),
            "terminal" => Message::Terminal(id, true),
            "export" => Message::PickExport(id),
            "new-section" => Message::AskSection(Target::Conversation(id)),
            "delete" => Message::AskDelete(id),
            _ => Message::Nothing,
        }
    };
    Menu::new(items, context.callback(choose))
}

/// A luz de sinal: acesa quando o agente espera uma decisão, só o contorno
/// enquanto ele trabalha, apagada no resto do tempo.
pub fn signal(palette: &Palette, signal: Signal) -> View {
    let light = Border::new()
        .width(8.0)
        .height(8.0)
        .corner_radius(4.0)
        .horizontal_alignment(HorizontalAlignment::Center)
        .vertical_alignment(VerticalAlignment::Center);
    match signal {
        Signal::Waiting => light
            .background(ThemeBrush::Accent)
            .automation_name("Aguardando você")
            .tooltip("Aguardando você"),
        Signal::Working => light
            .background(Color::transparent())
            .border_brush(palette.secondary)
            .border_thickness(1.0)
            .automation_name("Trabalhando")
            .tooltip("Trabalhando"),
        Signal::Outside => icon(glyph::RUN, palette.secondary)
            .automation_name("Aberta no terminal")
            .tooltip("Aberta no terminal"),
        Signal::None => light.background(Color::transparent()).into(),
    }
}

/// Há quanto tempo, ex.: "há 5 min".
pub fn ago(then: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64);
    elapsed(now.saturating_sub(then) / 60_000)
}

fn elapsed(minutes: u64) -> String {
    match minutes {
        0 => "agora".into(),
        1..60 => format!("há {minutes} min"),
        60..1440 => format!("há {} h", minutes / 60),
        1440..2880 => "há 1 dia".into(),
        _ => format!("há {} dias", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::{Page, elapsed, page, tag};

    #[test]
    fn every_page_survives_the_round_trip_through_its_tag() {
        let pages = [
            Page::New,
            Page::Conversation("search".into()),
            Page::Search,
            Page::Projects,
            Page::Settings,
        ];
        for expected in pages {
            assert!(page(&tag(&expected)) == Some(expected));
        }
        assert!(page("outra").is_none());
    }

    #[test]
    fn shows_age_in_the_largest_unit() {
        let ages = [0, 59, 60, 1439, 1440, 50_000].map(elapsed);
        assert_eq!(
            ages,
            [
                "agora",
                "há 59 min",
                "há 1 h",
                "há 23 h",
                "há 1 dia",
                "há 34 dias"
            ]
        );
    }
}
