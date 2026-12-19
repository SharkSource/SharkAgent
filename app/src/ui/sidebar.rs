//! Navegação: páginas, conversas fixadas, projetos e recentes.

use super::theme::{BODY, Palette, conversation_menu, glyph, line, text};
use super::{Chat, Message};
use crate::protocol::ConversationItem;
use crate::state::{Page, Project, Signal, State};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_reactor::*;

pub const WIDTH: f64 = 280.0;
/// Só os ícones, com a lateral recolhida.
pub const COMPACT: f64 = 48.0;
/// Espaço para o título de uma conversa e o sinal dela.
const ROW: f64 = 236.0;
/// As demais ficam em "Ver todas".
const MAX_RECENT: usize = 20;
const MAX_PROJECTS: usize = 4;
const CONVERSATION: &str = "conversation:";
/// Seguido da pasta: começa uma conversa nela.
pub const PROJECT: &str = "project:";
/// Lupa da lateral recolhida, que a abre com o foco na busca.
pub const FIND: &str = "find";
/// Botão que abre a lateral recolhida.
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
        Page::Settings => "settings".into(),
    }
}

pub fn page(tag: &str) -> Option<Page> {
    if let Some(id) = tag.strip_prefix(CONVERSATION) {
        return Some(Page::Conversation(id.to_owned()));
    }
    [
        Page::New,
        Page::Search,
        Page::Projects,
        Page::Skills,
        Page::Plugins,
        Page::Settings,
    ]
    .into_iter()
    .find(|page| self::tag(page) == tag)
}

/// Com a lateral recolhida sobram os ícones das páginas.
pub fn view(
    state: &State,
    open: bool,
    narrow: bool,
    marked: bool,
    search: Grid,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> NavigationView {
    let mut items = vec![
        item(
            Page::New,
            glyph::EDIT,
            "Nova conversa",
            marked && state.page == Page::New,
        ),
        item(Page::Skills, glyph::SKILL, "Skills", state.page == Page::Skills),
        item(
            Page::Plugins,
            glyph::PLUGIN,
            "Plugins",
            state.page == Page::Plugins,
        ),
    ];
    if open {
        items.extend(sections(state, marked, palette, context));
    } else {
        let find = NavigationViewItem::new()
            .tag(FIND)
            .icon(Icon::font(glyph::SEARCH))
            .content("Buscar conversas");
        items.insert(0, keyed(FIND, find));
        let expand = NavigationViewItem::new()
            .tag(PANE)
            .icon(Icon::font(glyph::PANE))
            .content("Abrir a lateral");
        items.insert(0, keyed(PANE, expand));
        let selected = state.page == Page::Projects;
        items.push(item(Page::Projects, glyph::FOLDER, "Projetos", selected));
    }
    let settings = item(
        Page::Settings,
        glyph::SETTINGS,
        "Ajustes",
        state.page == Page::Settings,
    );
    NavigationView::new()
        .pane_display_mode(if open && !narrow {
            NavigationViewPaneDisplayMode::Left
        } else {
            NavigationViewPaneDisplayMode::LeftCompact
        })
        .is_pane_open(open)
        .open_pane_length(WIDTH)
        .pane_header(search)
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

fn sections(state: &State, marked: bool, palette: &Palette, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let (pinned, recent): (Vec<_>, Vec<_>) = state.list.iter().partition(|item| item.pinned);
    let conversation = |item: &&ConversationItem| conversation(state, marked, palette, item, context);
    let mut rows = Vec::new();
    if !pinned.is_empty() {
        rows.push(section("pinned", "Fixados", palette));
        rows.extend(pinned.iter().map(conversation));
    }
    let projects = state.projects();
    if !projects.is_empty() {
        rows.push(section("projects-title", "Projetos", palette));
        rows.extend(projects.iter().take(MAX_PROJECTS).map(project));
        if projects.len() > MAX_PROJECTS {
            rows.push(more(state, Page::Projects, "Ver todos"));
        }
    }
    if !recent.is_empty() {
        rows.push(section("recent", "Recentes", palette));
        rows.extend(recent.iter().take(MAX_RECENT).map(conversation));
        if recent.len() > MAX_RECENT {
            rows.push(more(state, Page::Search, "Ver todas"));
        }
    }
    rows
}

fn item(page: Page, glyph: &str, name: &str, selected: bool) -> KeyedView {
    let tag = tag(&page);
    let item = NavigationViewItem::new()
        .tag(&tag)
        .icon(Icon::font(glyph))
        .is_selected(selected)
        .content(name);
    keyed(tag, item)
}

/// Leva à página com a lista completa.
fn more(state: &State, page: Page, name: &str) -> KeyedView {
    let tag = tag(&page);
    let item = NavigationViewItem::new()
        .tag(&tag)
        .is_selected(state.page == page)
        .content(name);
    keyed(tag, item)
}

/// Título de uma seção. É um item que não responde ao mouse: o reactor não oferece
/// o `NavigationViewItemHeader`.
fn section(key: &'static str, name: &str, palette: &Palette) -> KeyedView {
    let item = NavigationViewItem::new()
        .selects_on_invoked(false)
        .is_hit_test_visible(false)
        .margin(Thickness::new(0.0, 12.0, 0.0, 0.0))
        .automation_name(name)
        .content(text(name, BODY, palette.primary).font_weight(FontWeight::SEMI_BOLD));
    keyed(key, item)
}

fn project(project: &Project) -> KeyedView {
    let tag = format!("{PROJECT}{}", project.work_dir);
    let item = NavigationViewItem::new()
        .tag(&tag)
        .icon(Icon::font(glyph::FOLDER))
        .automation_name(&project.name)
        .content(project.name.as_str())
        .tooltip(&project.work_dir);
    keyed(tag.to_lowercase(), item)
}

fn conversation(
    state: &State,
    marked: bool,
    palette: &Palette,
    item: &ConversationItem,
    context: &ViewContext<Chat>,
) -> KeyedView {
    let page = Page::Conversation(item.session_id.clone());
    let content = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(8.0)
        .width(ROW)
        .children((
            line(&item.title, BODY, palette.primary),
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(signal(palette, state.signal(&item.session_id))),
        ));
    let view = NavigationViewItem::new()
        .tag(tag(&page))
        .automation_name(&item.title)
        .is_selected(marked && state.page == page)
        .content(content)
        .menu(conversation_menu(&item.session_id, item.pinned, context));
    keyed(item.session_id.clone(), view)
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
            Page::Skills,
            Page::Plugins,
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
