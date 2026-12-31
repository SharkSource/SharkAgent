//! O topo da página, com o título e as ações dela, e os avisos.

use super::theme::{BODY, MARGIN, glyph, line, named_button};
use super::{Chat, Message, NARROW, adding, chat, extensions, library, old, rules, settings, sidebar, theme};
use crate::state::{Link, Page};
use std::rc::Rc;
use windows_reactor::*;

/// Altura da barra de título.
const BAR: f64 = 48.0;

/// À esquerda da barra de título: o ícone do app e, com a lateral aberta, o nome dele e o botão de recolhê-la.
pub(super) fn brand(palette: &theme::Palette, pane: f64, context: &ViewContext<Chat>) -> Grid {
    let open = pane > sidebar::COMPACT;
    let icon = Image::new()
        .source_data(EncodedImage::from_static(include_bytes!(
            "../../assets/shark.png"
        )))
        .width(16.0)
        .height(16.0);
    let name = open.then(|| keyed("name", theme::text("SharkAgent", theme::CAPTION, palette.primary)));
    let brand = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .vertical_alignment(VerticalAlignment::Center)
        .margin(Thickness::new(16.0, 0.0, 0.0, 0.0))
        .spacing(16.0)
        .is_hit_test_visible(false)
        .keyed_children([keyed("icon", icon)].into_iter().chain(name));
    let collapse = open.then(|| {
        let button = theme::icon_button(theme::glyph::PANE, "Recolher a lateral", palette.primary)
            .on_click(context.message(Message::TogglePane))
            .tooltip("Recolher a lateral");
        keyed("collapse", button)
    });
    let collapse = StackPanel::new()
        .grid_column(1)
        .vertical_alignment(VerticalAlignment::Center)
        .margin(Thickness::new(0.0, 0.0, 4.0, 0.0))
        .keyed_children(collapse);
    Grid::new()
        .width(pane)
        .height(BAR)
        .columns([GridLength::STAR, GridLength::Auto])
        .children((brand, collapse))
}

/// Margem à direita da barra de título, escondida sob os botões da janela. O WinUI só recalcula onde
/// a barra aceita cliques quando o tamanho dela muda; sem isto, o botão da lateral arrastaria a janela.
pub(super) fn nudge(pane: f64) -> f64 {
    if pane > sidebar::COMPACT { 0.0 } else { 8.0 }
}

impl Chat {
    pub(super) fn pane_open(&self) -> bool {
        if self.width < NARROW {
            self.peeking
        } else {
            !self.settings.pane_closed
        }
    }

    /// Quanto o Visor ocupa de fato.
    pub(super) fn panel_width(&self) -> f64 {
        self.viewer_width()
            .map_or(0.0, |width| if width.is_finite() { width } else { self.width })
    }

    /// Largura da página, sem as margens.
    pub(super) fn page_width(&self) -> f64 {
        let viewer = self.viewer_width().filter(|width| width.is_finite());
        (self.width - self.pane_width() - viewer.unwrap_or_default() - 2.0 * MARGIN).max(0.0)
    }

    pub(super) fn viewer_width(&self) -> Option<f64> {
        self.state.viewer_width(self.width - self.pane_width())
    }

    /// O que a lateral ocupa, sem contar quando ela abre por cima da página.
    pub(super) fn pane_width(&self) -> f64 {
        if self.pane_open() && self.width >= NARROW {
            sidebar::WIDTH
        } else {
            sidebar::COMPACT
        }
    }

    pub(super) fn search_box(&self, context: &ViewContext<Self>) -> Border {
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
    pub(super) fn header(&self, available: f64, context: &ViewContext<Self>) -> Grid {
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
                let settings = named_button(glyph::PERSON, "Abrir Conta")
                    .on_click(context.message(Message::Open(Page::Account)));
                let actions = self.lacks_model().then(|| keyed("settings", settings));
                let browser = keyed("browser", chat::browser_button(state, palette, context));
                ("", String::new(), actions.into_iter().chain([browser]).collect())
            }
            Page::Conversation(_) => {
                return state.current().map_or_else(Grid::new, |current| {
                    chat::about(state, current, available, palette, context)
                });
            }
            Page::Search => ("Conversas", count(state.search().count()), Vec::new()),
            Page::Projects => ("Projetos", count(state.projects().len()), Vec::new()),
            Page::Skills => ("Ajustes", String::new(), extensions::skill_actions(context)),
            Page::Plugins => ("Ajustes", String::new(), extensions::plugin_actions(context)),
            Page::Agents => ("Ajustes", String::new(), extensions::agent_actions(context)),
            Page::Servers => (
                "Ajustes",
                String::new(),
                extensions::server_actions(state, palette, context),
            ),
            Page::Rules => ("Ajustes", String::new(), rules::rule_actions(state, context)),
            Page::Memory => ("Ajustes", String::new(), Vec::new()),
            Page::Write => match &state.writing {
                Some(writing) => (
                    writing.name.as_str(),
                    String::new(),
                    rules::write_actions(writing, context),
                ),
                None => ("", String::new(), Vec::new()),
            },
            Page::Store => (
                "Adicionar plugin",
                String::new(),
                extensions::store_actions(context),
            ),
            Page::Old => ("Dados da versão 1.x", String::new(), old::actions(context)),
            Page::Add => match &state.adding {
                Some(adding) => {
                    adding_title = adding::title(adding);
                    let actions = adding::actions(adding, context);
                    (adding_title.as_str(), String::new(), actions)
                }
                None => ("", String::new(), Vec::new()),
            },
            Page::Settings => ("Ajustes", String::new(), Vec::new()),
            Page::Account => (
                "Ajustes",
                String::new(),
                settings::account_actions(state, palette, context),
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
            // Sem título, os botões ficam no canto, como na conversa.
            .max_width(if state.page == Page::New {
                f64::INFINITY
            } else {
                theme::PAGE
            })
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
    pub(super) fn warning(&self, context: &ViewContext<Self>) -> Option<KeyedView> {
        let state = &self.state;
        let above = 0.0;
        let bar = InfoBar::new()
            .max_width(theme::PAGE)
            .margin(Thickness::new(MARGIN, above, MARGIN, 12.0))
            .severity(InfoBarSeverity::Warning)
            .is_open(true);
        if state.link == Link::Dead {
            let message = "A ligação com o Claude parou; feche e abra o SharkAgent de novo";
            return Some(keyed("dead", bar.is_closable(false).message(message)));
        }
        if let Some(error) = state.shown_error() {
            let bar = bar
                .message(error)
                .on_closed(context.message(Message::DismissError));
            return Some(keyed(error.as_str(), bar));
        }
        if let Some(done) = &state.done {
            let bar = bar
                .severity(InfoBarSeverity::Success)
                .message(done)
                .on_closed(context.message(Message::DismissDone));
            return Some(keyed(done.as_str(), bar));
        }
        if let Some(folder) = state.unanswered_folder().filter(|_| !self.lacks_model()) {
            let palette = &theme::palette(self.scheme);
            let question = library::trust_question(folder, above, palette, context);
            return Some(keyed("trust", question));
        }
        self.lacks_model().then(|| {
            let problem = state.account.problem.as_deref();
            let message = settings::capitalize(problem.unwrap_or("o Claude Code não informou nenhum modelo"));
            keyed("no-model", bar.is_closable(false).message(message))
        })
    }

    /// Não há com quem conversar, e não é porque a lista ainda está chegando.
    fn lacks_model(&self) -> bool {
        let state = &self.state;
        let waiting = state.link != Link::Ready || state.checking;
        let alone = state.lacking().is_none();
        state.page == Page::New && !waiting && alone && state.selected_model().is_none()
    }
}
