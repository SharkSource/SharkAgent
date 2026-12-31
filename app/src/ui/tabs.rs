//! As abas do Visor, como as do Bloco de Notas: a aberta se emenda na página, e só ela e a que está
//! sob o mouse mostram o botão de fechar.

use super::theme::{BODY, CORNER, OVERLAY_CORNER, Palette, glyph, icon, icon_button, line};
use super::{Chat, Message, sidebar};
use crate::state::{Signal, State, Viewer};
use crate::viewer::Shown;
use windows_reactor::*;

const HEIGHT: f64 = 40.0;
/// Curva que liga o pé da aba à página; ocupa também o espaço entre duas abas.
const CURVE: f64 = 8.0;
/// Lado da borda de onde saem as curvas.
const OUTER: f64 = 2.0 * CURVE;
/// As abas encolhem até `NARROWEST` para caber; depois disso, rolam.
const WIDEST: f64 = 216.0;
const NARROWEST: f64 = 144.0;
/// À esquerda das abas, para a curva da primeira.
const BEFORE: f64 = 8.0;
/// À direita delas: o botão de mais e os dois do painel.
const AFTER: f64 = 40.0 + 80.0;

/// `panel` é a largura do Visor.
fn available(panel: f64) -> f64 {
    (panel - BEFORE - AFTER).max(NARROWEST)
}

fn width(state: &State, panel: f64) -> f64 {
    let share = available(panel) / state.tabs().count().max(1) as f64;
    share.clamp(NARROWEST, WIDEST).floor()
}

/// Largura de todas as abas juntas.
pub fn extent(state: &State, panel: f64) -> f64 {
    state.tabs().count() as f64 * width(state, panel)
}

/// Onde rolar para a aba aberta aparecer, com um pedaço da anterior.
pub fn offset(state: &State, panel: f64) -> f64 {
    let open = state.viewer().map(|viewer| viewer.serial);
    let at = state.tabs().position(|tab| Some(tab.serial) == open);
    let width = width(state, panel);
    (at.unwrap_or(0) as f64 * width - width / 2.0).max(0.0)
}

pub fn view(
    state: &State,
    palette: &Palette,
    panel: f64,
    hovered: Option<u64>,
    scroll: &ElementRef<ScrollView>,
    context: &ViewContext<Chat>,
) -> StackPanel {
    let width = width(state, panel);
    let open = state.viewer().map(|viewer| viewer.serial);
    let all: Vec<_> = state.tabs().collect();
    let tabs = all.iter().enumerate().map(|(index, viewer)| {
        let serial = viewer.serial;
        let selected = Some(serial) == open;
        // A divisória some ao lado da aba aberta, que já tem forma própria.
        let next = all.get(index + 1).map(|next| next.serial);
        let look = TabLook {
            width,
            selected,
            divided: !selected && (next.is_none() || next != open),
            hovered: hovered == Some(serial),
            // O Claude espera que ela volte à vista.
            wanted: viewer.shown.is_browser() && state.is_page_wanted(),
        };
        keyed(serial.to_string(), tab(viewer, look, palette, context))
    });
    let tabs = ScrollView::new()
        .element_ref(scroll)
        .content_orientation(ScrollingContentOrientation::Horizontal)
        .horizontal_scroll_bar_visibility(ScrollingScrollBarVisibility::Hidden)
        .vertical_scroll_bar_visibility(ScrollingScrollBarVisibility::Hidden)
        .max_width(available(panel))
        // O controle arredonda o próprio recorte; a sobra embaixo tira esses cantos do pé das abas.
        .height(HEIGHT + CORNER)
        .margin(Thickness::new(0.0, 0.0, 0.0, -CORNER))
        .content(
            StackPanel::new()
                .height(HEIGHT)
                .vertical_alignment(VerticalAlignment::Top)
                .orientation(Orientation::Horizontal)
                .keyed_children(tabs),
        );
    let add = icon_button(glyph::ADD, "Nova aba", palette.primary)
        .on_click(context.message(Message::NewTab))
        .tooltip("Nova aba (Ctrl+T)");
    let add = Border::new()
        .margin(Thickness::new(4.0, 0.0, 4.0, 0.0))
        .vertical_alignment(VerticalAlignment::Center)
        .content(add);
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .children((tabs, add))
}

struct TabLook {
    width: f64,
    selected: bool,
    divided: bool,
    hovered: bool,
    wanted: bool,
}

fn tab(viewer: &Viewer, look: TabLook, palette: &Palette, context: &ViewContext<Chat>) -> Border {
    let TabLook { selected, .. } = look;
    let (serial, title) = (viewer.serial, viewer.name());
    let closable = selected || look.hovered;
    let (fill, weight, mark) = if selected {
        (palette.layer, FontWeight::SEMI_BOLD, ", selecionada")
    } else {
        (Color::transparent(), FontWeight::NORMAL, "")
    };
    let sign: View = if look.wanted {
        sidebar::signal(palette, Signal::Waiting)
    } else {
        let glyph = match &viewer.shown {
            Shown::Browser { .. } => glyph::AGENT,
            Shown::Site(_) => glyph::WEB,
            Shown::Changes => glyph::CHANGES,
            _ => glyph::READ,
        };
        icon(glyph, palette.secondary).into()
    };
    let open = Button::new()
        .style(ButtonStyle::Subtle)
        .height(32.0)
        .padding(Thickness::new(8.0, 0.0, if closable { 32.0 } else { 8.0 }, 0.0))
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .horizontal_content_alignment(HorizontalAlignment::Stretch)
        .automation_name(format!("Aba {title}{mark}"))
        .content(
            Grid::new()
                .columns([GridLength::Pixel(16.0), GridLength::STAR])
                .column_spacing(8.0)
                .children((
                    Grid::new().children((sign,)),
                    line(&title, BODY, palette.primary)
                        .font_weight(weight)
                        .grid_column(1),
                )),
        )
        .on_click(context.message(Message::SelectTab(serial)))
        .tooltip(&title);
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
            .on_click(context.message(Message::CloseTab(Some(serial))));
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
        pieces.push(keyed("left", foot(palette, true).grid_column(0)));
        pieces.push(keyed("right", foot(palette, false).grid_column(2)));
    } else if look.divided {
        let divider = Border::new()
            .width(1.0)
            .height(16.0)
            .background(palette.hairline)
            .horizontal_alignment(HorizontalAlignment::Right)
            .grid_column(2);
        pieces.push(keyed("divider", divider));
    }
    Border::new()
        .width(look.width)
        .height(HEIGHT)
        .background(Color::transparent())
        .on_pointer_entered(context.callback(move |_: PointerEventInfo| Message::HoverTab(serial, true)))
        .on_pointer_exited(context.callback(move |_: PointerEventInfo| Message::HoverTab(serial, false)))
        .on_pointer_pressed(context.callback(move |info: PointerEventInfo| {
            if info.is_middle_button_pressed {
                Message::CloseTab(Some(serial))
            } else {
                Message::Nothing
            }
        }))
        .content(
            Grid::new()
                .columns([
                    GridLength::Pixel(CURVE),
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

    #[test]
    fn tabs_shrink_to_fit_and_then_scroll() {
        let mut state = State::new(String::new());
        let open = |state: &mut State, count: usize| {
            for index in state.tabs().count()..count {
                state.show_in_viewer(Shown::Site(format!("https://{index}.dev")));
            }
        };
        open(&mut state, 2);
        assert_eq!(width(&state, 720.0), WIDEST);
        open(&mut state, 4);
        let four = width(&state, 720.0);
        assert!((NARROWEST..WIDEST).contains(&four) && 4.0 * four <= available(720.0));
        open(&mut state, 30);
        assert_eq!(width(&state, 720.0), NARROWEST);
        let end = offset(&state, 720.0) + available(720.0);
        assert!(end >= extent(&state, 720.0), "a última aparece inteira");
        let first = state.tabs().next().unwrap().serial;
        state.select_tab(first);
        assert_eq!(offset(&state, 720.0), 0.0);
    }
}
