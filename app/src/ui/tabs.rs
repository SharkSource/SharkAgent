//! Abas das conversas, na barra de título, como as do Bloco de Notas: a aberta se emenda
//! na página, e só ela e a que está sob o mouse mostram o botão de fechar.

use super::theme::{BODY, CORNER, OVERLAY_CORNER, Palette, glyph, icon_button, line, text};
use super::{Chat, Message, sidebar};
use crate::state::{Page, Signal, State};
use windows_reactor::*;

/// Altura da barra de título e das abas, que encostam na página.
const BAR: f64 = 48.0;
const HEIGHT: f64 = 40.0;
/// Curva que liga o pé da aba à página; ocupa também o espaço entre duas abas.
const CURVE: f64 = 8.0;
/// Lado da borda de onde saem as curvas.
const OUTER: f64 = 2.0 * CURVE;
/// As abas encolhem até `NARROWEST` para caber; depois disso, rolam.
const WIDEST: f64 = 248.0;
const NARROWEST: f64 = 136.0;
/// À direita das abas: o botão de mais, um trecho livre para arrastar a janela e os
/// botões dela.
const AFTER: f64 = 40.0 + 48.0 + 144.0;

/// `pane` é a largura da lateral, onde as abas começam.
fn available(window: f64, pane: f64) -> f64 {
    (window - pane - AFTER).max(NARROWEST)
}

fn width(state: &State, window: f64, pane: f64) -> f64 {
    let share = available(window, pane) / state.tabs.len().max(1) as f64;
    share.clamp(NARROWEST, WIDEST).floor()
}

/// Largura de todas as abas juntas. A primeira não tem a curva da esquerda.
pub fn extent(state: &State, window: f64, pane: f64) -> f64 {
    state.tabs.len() as f64 * width(state, window, pane) - CURVE
}

/// Onde rolar para a aba da tela aparecer, com um pedaço da anterior.
pub fn offset(state: &State, window: f64, pane: f64) -> f64 {
    let at = state.tabs.iter().position(|page| *page == state.page);
    let width = width(state, window, pane);
    (at.unwrap_or(0) as f64 * width - width / 2.0).max(0.0)
}

/// Margem à direita da barra de título, escondida sob os botões da janela. O WinUI só
/// recalcula onde a barra aceita cliques quando o tamanho dela muda; sem isto, as abas
/// que surgem depois arrastariam a janela.
pub fn nudge(state: &State, pane: f64) -> f64 {
    let collapsed = if pane > sidebar::COMPACT { 0 } else { 8 };
    (state.tabs.len() % 8 + collapsed) as f64
}

pub fn view(
    state: &State,
    palette: &Palette,
    window: f64,
    pane: f64,
    hovered: Option<&Page>,
    scroll: &ElementRef<ScrollView>,
    context: &ViewContext<Chat>,
) -> Grid {
    let width = width(state, window, pane);
    let tabs = state.tabs.iter().enumerate().map(|(index, page)| {
        // A divisória some ao lado da aba aberta, que já tem forma própria.
        let next = state.tabs.get(index + 1);
        let divided = state.page != *page && next != Some(&state.page);
        let hovered = hovered == Some(page);
        keyed(
            sidebar::tag(page),
            tab(state, page, width, divided, hovered, palette, context),
        )
    });
    let tabs = ScrollView::new()
        .element_ref(scroll)
        .content_orientation(ScrollingContentOrientation::Horizontal)
        .horizontal_scroll_bar_visibility(ScrollingScrollBarVisibility::Hidden)
        .vertical_scroll_bar_visibility(ScrollingScrollBarVisibility::Hidden)
        .max_width(available(window, pane))
        // O controle arredonda o próprio recorte; a sobra embaixo tira esses cantos do pé das abas.
        .height(HEIGHT + CORNER)
        .margin(Thickness::new(0.0, 0.0, 0.0, -CORNER))
        .vertical_alignment(VerticalAlignment::Bottom)
        .content(
            StackPanel::new()
                .height(HEIGHT)
                .vertical_alignment(VerticalAlignment::Top)
                .orientation(Orientation::Horizontal)
                .keyed_children(tabs),
        );
    let add = icon_button(glyph::ADD, "Nova aba", palette.primary)
        .on_click(context.message(Message::NewChat))
        .tooltip("Nova aba (Ctrl+N)");
    let add = Border::new()
        .margin(Thickness::new(4.0, 0.0, 4.0, 4.0))
        .vertical_alignment(VerticalAlignment::Bottom)
        .content(add);
    let strip = StackPanel::new()
        .grid_column(1)
        .orientation(Orientation::Horizontal)
        .children((tabs, add));
    Grid::new()
        .height(BAR)
        .columns([GridLength::Pixel(pane), GridLength::Auto])
        .children((brand(palette, pane > sidebar::COMPACT, context), strip))
}

/// O ícone do app e, com a lateral aberta, o nome dele e o botão de recolhê-la.
fn brand(palette: &Palette, open: bool, context: &ViewContext<Chat>) -> Grid {
    let icon = Image::new()
        .source_data(EncodedImage::from_static(include_bytes!(
            "../../assets/shark.png"
        )))
        .width(16.0)
        .height(16.0);
    let name = open.then(|| keyed("name", text("SharkAgent", super::theme::CAPTION, palette.primary)));
    let brand = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .vertical_alignment(VerticalAlignment::Center)
        .margin(Thickness::new(16.0, 0.0, 0.0, 0.0))
        .spacing(16.0)
        .is_hit_test_visible(false)
        .keyed_children([keyed("icon", icon)].into_iter().chain(name));
    let collapse = open.then(|| {
        let button = icon_button(glyph::PANE, "Recolher a lateral", palette.primary)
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
        .columns([GridLength::STAR, GridLength::Auto])
        .children((brand, collapse))
}

fn tab(
    state: &State,
    page: &Page,
    width: f64,
    divided: bool,
    hovered: bool,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Border {
    let (title, signal) = match page {
        Page::Conversation(id) => (state.title(id), state.signal(id)),
        _ => ("Nova conversa", Signal::None),
    };
    let selected = state.page == *page;
    let first = state.tabs.first() == Some(page);
    let start = if first { 0.0 } else { CURVE };
    // Fechar a única aba nova só abriria outra igual.
    let closable = (selected || hovered) && state.tabs[..] != [Page::New];
    let (fill, weight, mark) = if selected {
        (palette.layer, FontWeight::SEMI_BOLD, ", selecionada")
    } else {
        (Color::transparent(), FontWeight::NORMAL, "")
    };
    let light = (signal != Signal::None).then(|| {
        let light = Border::new()
            .margin(Thickness::new(0.0, 0.0, 8.0, 0.0))
            .content(sidebar::signal(palette, signal));
        keyed("signal", light)
    });
    let open = Button::new()
        .style(ButtonStyle::Subtle)
        .height(32.0)
        .padding(Thickness::new(8.0, 0.0, if closable { 32.0 } else { 8.0 }, 0.0))
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .horizontal_content_alignment(HorizontalAlignment::Stretch)
        .automation_name(format!("Aba {title}{mark}"))
        .content(
            Grid::new()
                .columns([GridLength::Auto, GridLength::STAR])
                .children((
                    Grid::new().keyed_children(light),
                    line(title, BODY, palette.primary)
                        .font_weight(weight)
                        .grid_column(1),
                )),
        )
        .on_click(context.message(if selected {
            Message::Nothing
        } else {
            Message::Open(page.clone())
        }));
    // Na barra de título só os controles recebem o mouse, e o resto arrasta a janela. Por
    // isso a aba aberta também é um botão, só que sem reagir.
    let open = if selected {
        let still = [
            "SubtleButtonBackgroundPointerOver",
            "SubtleButtonBackgroundPressed",
        ];
        open.resource_overrides(still.into_iter().fold(ResourceOverrides::new(), |still, key| {
            still.set(key, Color::transparent())
        }))
    } else {
        open
    };
    let mut parts = vec![keyed("open", open)];
    if closable {
        let close = Button::new()
            .style(ButtonStyle::Subtle)
            .width(24.0)
            .height(24.0)
            .padding(0.0)
            .margin(Thickness::new(0.0, 0.0, 4.0, 0.0))
            .horizontal_alignment(HorizontalAlignment::Right)
            .vertical_alignment(VerticalAlignment::Center)
            .automation_name(format!("Fechar aba {title}"))
            .content(
                FontIcon::new()
                    .glyph(glyph::CLOSE)
                    .font_size(12.0)
                    .foreground(palette.primary),
            )
            .on_click(context.message(Message::CloseTab(Some(page.clone()))));
        parts.push(keyed("close", close));
    }
    let body = Border::new()
        .grid_column(1)
        .background(fill)
        .corner_radius(CornerRadius::new(OVERLAY_CORNER, OVERLAY_CORNER, 0.0, 0.0))
        .padding(Thickness::xy(CORNER, 0.0))
        .content(Grid::new().keyed_children(parts));
    let mut pieces = vec![keyed("body", body)];
    if selected {
        if !first {
            pieces.push(keyed("left", foot(palette, true).grid_column(0)));
        }
        pieces.push(keyed("right", foot(palette, false).grid_column(2)));
    } else if divided {
        let divider = Border::new()
            .width(1.0)
            .height(16.0)
            .background(palette.hairline)
            .horizontal_alignment(HorizontalAlignment::Right)
            .grid_column(2);
        pieces.push(keyed("divider", divider));
    }
    let (middle, entered, exited) = (page.clone(), page.clone(), page.clone());
    Border::new()
        .width(width - CURVE + start)
        .height(HEIGHT)
        .background(Color::transparent())
        .on_pointer_entered(
            context.callback(move |_: PointerEventInfo| Message::HoverTab(entered.clone(), true)),
        )
        .on_pointer_exited(
            context.callback(move |_: PointerEventInfo| Message::HoverTab(exited.clone(), false)),
        )
        .on_pointer_pressed(context.callback(move |info: PointerEventInfo| {
            if info.is_middle_button_pressed {
                Message::CloseTab(Some(middle.clone()))
            } else {
                Message::Nothing
            }
        }))
        .content(
            Grid::new()
                .columns([
                    GridLength::Pixel(start),
                    GridLength::STAR,
                    GridLength::Pixel(CURVE),
                ])
                .keyed_children(pieces),
        )
}

/// Canto côncavo no pé da aba: o lado de dentro de uma borda arredondada, de que só cabe
/// um quarto no espaço.
fn foot(palette: &Palette, left: bool) -> Border {
    let (corners, thickness, side) = if left {
        (
            CornerRadius::new(0.0, 0.0, OUTER, 0.0),
            Thickness::new(0.0, 0.0, CURVE, CURVE),
            HorizontalAlignment::Left,
        )
    } else {
        (
            CornerRadius::new(0.0, 0.0, 0.0, OUTER),
            Thickness::new(CURVE, 0.0, 0.0, CURVE),
            HorizontalAlignment::Right,
        )
    };
    let curve = Border::new()
        .width(OUTER)
        .height(OUTER)
        .horizontal_alignment(side)
        .vertical_alignment(VerticalAlignment::Top)
        .border_brush(palette.layer)
        .border_thickness(thickness)
        .corner_radius(corners);
    Border::new()
        .width(CURVE)
        .height(CURVE)
        .vertical_alignment(VerticalAlignment::Bottom)
        .content(curve)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: f64 = 1240.0;
    const PANE: f64 = sidebar::WIDTH;

    #[test]
    fn tabs_shrink_to_fit_and_then_scroll() {
        let mut state = State::new(String::new());
        let tabs = |count: usize| (0..count).map(|id| Page::Conversation(id.to_string())).collect();
        state.tabs = tabs(2);
        assert_eq!(width(&state, WINDOW, PANE), WIDEST);
        state.tabs = tabs(4);
        let four = width(&state, WINDOW, PANE);
        assert!((NARROWEST..WIDEST).contains(&four) && 4.0 * four <= available(WINDOW, PANE));
        assert!(
            width(&state, WINDOW, sidebar::COMPACT) > four,
            "a lateral recolhida dá espaço"
        );
        state.tabs = tabs(30);
        assert_eq!(width(&state, WINDOW, PANE), NARROWEST);
        assert_eq!(offset(&state, WINDOW, PANE), 0.0);
        state.page = Page::Conversation("29".into());
        let end = offset(&state, WINDOW, PANE) + available(WINDOW, PANE);
        assert!(end >= 30.0 * NARROWEST, "a última aparece inteira");
        let before = nudge(&state, PANE);
        assert_ne!(before, nudge(&state, sidebar::COMPACT));
        state.tabs.pop();
        assert_ne!(before, nudge(&state, PANE));
    }
}
