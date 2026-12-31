//! O painel do Visor, à direita da conversa ou por cima dela: as abas, o endereço e o conteúdo.

use super::chat::Refs;
use super::theme::{
    BODY, CAPTION, MARGIN, Palette, code_family, glyph, icon, icon_button, is_heavy, line, named_button,
    prose, text,
};
use super::{Chat, Message};
use super::{changes, files, tabs};
use crate::media::Place;
use crate::state::{Driver, State, Viewer};
use crate::viewer::web::{Web, WebInput};
use crate::viewer::{Look, Shown};
use std::rc::Rc;
use windows_reactor::*;

/// O fundo das páginas do Visor, o mesmo de `viewer.css`.
fn back(dark: bool) -> Color {
    if dark {
        Color::rgb(0x20, 0x20, 0x20)
    } else {
        Color::rgb(0xf3, 0xf3, 0xf3)
    }
}

/// Onde o painel fica.
pub struct Panel {
    /// Infinita quando ele ocupa a janela, ausente quando está escondido.
    pub width: Option<f64>,
    /// Quanto ele ocupa de fato.
    pub room: f64,
    /// Aba sob o mouse.
    pub hovered: Option<u64>,
    pub dark: bool,
}

/// Os atalhos das abas, como nos navegadores.
pub fn shortcut(info: &KeyEventInfo) -> Option<Message> {
    let has = |modifier| info.modifiers.contains(modifier);
    if !has(InputModifiers::CONTROL) || has(InputModifiers::ALT) {
        return None;
    }
    let shift = has(InputModifiers::SHIFT);
    match info.key {
        VirtualKey::W if !shift => Some(Message::CloseTab(None)),
        VirtualKey::T if !shift => Some(Message::NewTab),
        VirtualKey::TAB => Some(Message::NextTab(shift)),
        _ => None,
    }
}

pub fn view(
    state: &State,
    panel: &Panel,
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Border {
    let Panel { room, dark, .. } = *panel;
    let shown = state.viewer();
    // As que não estão à vista continuam vivas, embaixo da que está.
    let contents = state.viewers.iter().filter_map(|viewer| {
        let on_top = shown.is_some_and(|shown| shown.serial == viewer.serial);
        let content = if viewer.shown == Shown::Changes {
            // Não tem uma página a manter viva.
            on_top.then(|| changes::view(state, palette, context))?.into()
        } else {
            content(viewer, on_top, dark, palette, context)?
        };
        let layer = Grid::new()
            .is_hit_test_visible(on_top)
            .opacity(if on_top { 1.0 } else { 0.0 })
            .children((content,));
        Some(keyed(format!("content-{}", viewer.serial), layer))
    });
    let contents = Grid::new().grid_row(3).keyed_children(contents);
    let full = panel.width.is_some_and(f64::is_infinite);
    let whole = state.is_whole_screen();
    let mut above = Vec::new();
    let mut over = Vec::new();
    if let Some(viewer) = shown {
        if !viewer.cinema {
            let header: View = if viewer.whole && viewer.problem.is_none() {
                whole_header(viewer, palette, context).into()
            } else {
                let strip = tabs::view(state, palette, room, panel.hovered, &refs.tabs, context);
                StackPanel::new()
                    .children((
                        strip_row(strip, full, palette, context),
                        bar(state, viewer, palette, refs, context),
                    ))
                    .into()
            };
            above.push(keyed("header", header));
        }
        over = [
            // Enquanto o Claude a usa, o mouse não chega à página: os dois mexeriam nela ao mesmo
            // tempo.
            (viewer.driver == Driver::Claude && viewer.problem.is_none())
                .then(|| keyed("shield", Border::new().background(Color::transparent()))),
            viewer.loading.then(|| {
                let progress = ProgressBar::new()
                    .is_indeterminate(true)
                    .vertical_alignment(VerticalAlignment::Top);
                keyed("progress", progress)
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    let driver = shown.and_then(|viewer| driver(viewer, palette, context));
    let refused = shown.and_then(|viewer| viewer.refused.as_ref()).map(|reason| {
        let notice = InfoBar::new()
            .severity(InfoBarSeverity::Informational)
            .is_open(true)
            .is_closable(false)
            .message(reason);
        keyed("refused", notice)
    });
    let sender = context.sender();
    let can_leave = state.can_leave_viewer();
    let view = Border::new()
        // Em tela inteira, por cima também da barra de título.
        .grid_row(if whole { 0 } else { 1 })
        .grid_row_span(if whole { 2 } else { 1 })
        .background(back(dark))
        .border_brush(palette.hairline)
        .border_thickness(Thickness::new(if full { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0))
        .horizontal_alignment(if full {
            HorizontalAlignment::Stretch
        } else {
            HorizontalAlignment::Right
        })
        .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
            match shortcut(&info) {
                Some(message) => sender.send(message),
                None => info.key == VirtualKey::ESCAPE && can_leave && sender.send(Message::LeaveViewer),
            }
        }))
        .content(
            Grid::new()
                .rows([
                    GridLength::Auto,
                    GridLength::Auto,
                    GridLength::Auto,
                    GridLength::STAR,
                ])
                .children((
                    Grid::new().keyed_children(above),
                    Grid::new()
                        .grid_row(1)
                        .keyed_children(driver.map(|driver| keyed("driver", driver))),
                    Grid::new().grid_row(2).keyed_children(refused),
                    contents,
                    Grid::new().grid_row(3).keyed_children(over),
                )),
        );
    // Escondido, as páginas continuam vivas, e nada passa por cima da tela.
    let hidden = panel.width.is_none();
    let view = view
        .is_hit_test_visible(!hidden)
        .opacity(if hidden { 0.0 } else { 1.0 });
    if full {
        view
    } else {
        view.width(panel.width.unwrap_or(1.0))
    }
}

/// O que a aba mostra; nada se ela está adormecida.
fn content(
    viewer: &Viewer,
    on_top: bool,
    dark: bool,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Option<View> {
    let serial = viewer.serial;
    Some(match (&viewer.problem, &viewer.shown) {
        _ if viewer.asleep => return None,
        (Some(problem), _) => on_top.then(|| trouble(viewer, problem, palette, context))?.into(),
        _ if viewer.is_blank() => {
            let hint =
                "Escreva um endereço ou o que procurar. Os sites abrem sem as contas do seu navegador.";
            prose(hint, BODY, palette.secondary)
                .margin(MARGIN)
                .vertical_alignment(VerticalAlignment::Top)
                .into()
        }
        // O mesmo tocador da conversa, que continua de onde está.
        (None, Shown::File { found, .. }) if found.plays => files::place(found, Place::Screen).into(),
        (None, _) => View::component::<Web>(WebInput {
            serial,
            shown: viewer.shown.clone(),
            look: Look {
                dark,
                code_font: code_family(),
                code_weight: if is_heavy(code_family()) { 350 } else { 400 },
            },
            on_event: context.callback(move |happening| Message::Viewer(serial, happening)),
        }),
    })
}

/// As abas e os botões do painel.
fn strip_row(strip: StackPanel, full: bool, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let (wide, name) = if full {
        (glyph::RESTORE, "Voltar ao lado da conversa")
    } else {
        (glyph::MAXIMIZE, "Ocupar a janela")
    };
    let buttons = StackPanel::new()
        .grid_column(1)
        .orientation(Orientation::Horizontal)
        .vertical_alignment(VerticalAlignment::Center)
        .margin(Thickness::new(0.0, 0.0, 8.0, 0.0))
        .spacing(4.0)
        .children((
            icon_button(wide, name, palette.primary)
                .on_click(context.message(Message::WidenViewer))
                .tooltip(name),
            icon_button(glyph::TUCK, "Esconder o painel", palette.primary)
                .on_click(context.message(Message::ToggleViewer))
                .tooltip("Esconder o painel; as abas continuam"),
        ));
    Grid::new()
        .height(40.0)
        .margin(Thickness::new(0.0, 4.0, 0.0, 0.0))
        .columns([GridLength::STAR, GridLength::Auto])
        .children((strip, buttons))
}

/// Embaixo das abas: o endereço de um site, com o que fazer nele, ou o nome de um arquivo.
fn bar(
    state: &State,
    viewer: &Viewer,
    palette: &Palette,
    refs: &Refs,
    context: &ViewContext<Chat>,
) -> Border {
    let mut left = Vec::new();
    let is_site = viewer.shown.is_site();
    if is_site && !viewer.is_blank() {
        let free = viewer.driver != Driver::Claude;
        let action = |glyph, name, message| {
            icon_button(glyph, name, palette.primary)
                .is_enabled(free)
                .on_click(context.message(message))
                .tooltip(name)
        };
        left.push(keyed("back", action(glyph::BACK, "Voltar", Message::PageBack)));
        left.push(keyed(
            "reload",
            action(glyph::REFRESH, "Recarregar", Message::ReloadViewer),
        ));
    }
    let middle: View = if is_site {
        address_box(viewer, refs, context).grid_column(1).into()
    } else if viewer.shown == Shown::Changes {
        changes::bar(state, palette, context).grid_column(1).into()
    } else {
        let hint = match &viewer.shown {
            Shown::File { found, .. } => found.path.clone(),
            other => other.title(),
        };
        line(&hint, BODY, palette.secondary)
            .margin(Thickness::new(8.0, 0.0, 0.0, 0.0))
            .grid_column(1)
            .tooltip(hint)
    };
    let out = way_out(viewer).filter(|_| !viewer.is_blank());
    let out = out.map(|(glyph, name, message)| {
        let button = icon_button(glyph, name, palette.primary)
            .on_click(context.message(message))
            .tooltip(name);
        keyed("out", button)
    });
    Border::new()
        // Da cor da aba aberta, que se emenda aqui.
        .background(palette.layer)
        .border_brush(palette.hairline)
        .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
        .padding(Thickness::new(8.0, 4.0, 8.0, 4.0))
        .min_height(41.0)
        .content(
            Grid::new()
                .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
                .column_spacing(4.0)
                .children((
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .keyed_children(left),
                    middle,
                    StackPanel::new().grid_column(2).keyed_children(out),
                )),
        )
}

fn address_box(viewer: &Viewer, refs: &Refs, context: &ViewContext<Chat>) -> Border {
    let sender = context.sender();
    Border::new()
        .on_got_focus(context.callback(|_: FocusEventInfo| Message::AddressFocus))
        .on_preview_key_down(RoutedCallback::new(move |info: KeyEventInfo| {
            let message = match info.key {
                VirtualKey::ENTER => Message::Visit,
                VirtualKey::ESCAPE => Message::Address(None),
                _ => return false,
            };
            if !info.status.was_down {
                _ = sender.send(message);
            }
            true
        }))
        .content(
            TextBox::new()
                .element_ref(&refs.address)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .automation_name("Endereço")
                .placeholder_text("Endereço ou o que procurar")
                // O endereço inteiro, para se ver onde se está.
                .text(viewer.typed.as_ref().unwrap_or(&viewer.address))
                .is_enabled(viewer.driver != Driver::Claude)
                .on_text_changed(context.callback(|text: Rc<str>| Message::Address(Some(text.to_string())))),
        )
}

/// Quem está usando a página do Claude, e o botão para trocar.
fn driver(viewer: &Viewer, palette: &Palette, context: &ViewContext<Chat>) -> Option<Border> {
    let (said, glyph, button, held) = match viewer.driver {
        Driver::User => return None,
        Driver::Claude => ("O Claude está usando esta página", glyph::PERSON, "Assumir", true),
        Driver::Taken => ("Você assumiu a página", glyph::AGENT, "Devolver ao Claude", false),
    };
    let said = text(said, BODY, palette.primary).text_wrapping(TextWrapping::Wrap);
    let row = Grid::new()
        .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
        .column_spacing(8.0)
        .children((
            icon(glyph::AGENT, palette.secondary).vertical_alignment(VerticalAlignment::Center),
            said.vertical_alignment(VerticalAlignment::Center).grid_column(1),
            named_button(glyph, button)
                .on_click(context.message(Message::HoldPage(held)))
                .grid_column(2),
        ));
    let band = Border::new()
        .background(palette.raised)
        .padding(Thickness::new(16.0, 8.0, 8.0, 8.0))
        .content(row);
    Some(band)
}

/// O que fica em cima de uma imagem, um vídeo ou um áudio em tela inteira.
fn whole_header(viewer: &Viewer, palette: &Palette, context: &ViewContext<Chat>) -> Border {
    let out = way_out(viewer).map(|(glyph, name, message)| {
        let button = icon_button(glyph, name, palette.primary)
            .on_click(context.message(message))
            .tooltip(name);
        keyed("out", button)
    });
    let close = icon_button(glyph::CLOSE, "Sair da tela inteira", palette.primary)
        .on_click(context.message(Message::LeaveViewer))
        .tooltip("Sair da tela inteira (Esc)");
    let hint = match &viewer.shown {
        Shown::File { found, .. } => found.path.clone(),
        other => other.title(),
    };
    Border::new()
        .border_brush(palette.hairline)
        .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
        .padding(Thickness::new(16.0, 8.0, 8.0, 8.0))
        .content(
            Grid::new()
                .columns([GridLength::STAR, GridLength::Auto])
                .column_spacing(8.0)
                .children((
                    line(viewer.shown.title(), BODY, palette.primary)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .tooltip(hint),
                    StackPanel::new()
                        .grid_column(1)
                        .orientation(Orientation::Horizontal)
                        .spacing(4.0)
                        .keyed_children(out.into_iter().chain([keyed("close", close)])),
                )),
        )
}

/// Como levar o conteúdo para fora do app: o navegador, o programa do Windows ou a pasta.
fn way_out(viewer: &Viewer) -> Option<(&'static str, &'static str, Message)> {
    match &viewer.shown {
        Shown::Site(_) | Shown::Browser { .. } => Some((
            glyph::OUTSIDE,
            "Abrir no navegador",
            Message::Browse(viewer.address.clone()),
        )),
        Shown::File { found, .. } if found.can_launch() => {
            Some((glyph::OUTSIDE, "Abrir no Windows", Message::Launch(found.clone())))
        }
        Shown::File { found, .. } => Some((
            glyph::FOLDER,
            "Mostrar na pasta",
            Message::Reveal(found.path.clone()),
        )),
        Shown::Code { .. } | Shown::Drawing { .. } | Shown::Changes => None,
    }
}

/// O motivo de não haver o que mostrar e o que dá para fazer.
fn trouble(viewer: &Viewer, problem: &str, palette: &Palette, context: &ViewContext<Chat>) -> StackPanel {
    let button = |glyph, name: &str, message| named_button(glyph, name).on_click(context.message(message));
    let mut actions = Vec::new();
    let can_retry = match &viewer.shown {
        Shown::File { found, .. } => found.has_view(),
        _ => true,
    };
    if can_retry {
        actions.push(keyed(
            "again",
            button(glyph::REFRESH, "Tentar de novo", Message::ReloadViewer),
        ));
    }
    if let Some((glyph, name, message)) = way_out(viewer) {
        actions.push(keyed("out", button(glyph, name, message)));
    }
    if let Shown::File { found, .. } = &viewer.shown
        && found.can_launch()
    {
        let message = Message::Reveal(found.path.clone());
        actions.push(keyed(
            "folder",
            button(glyph::FOLDER, "Mostrar na pasta", message),
        ));
    }
    let detail = match &viewer.shown {
        Shown::File { found, .. } => format!("{} · {}", found.name(), found.about()),
        _ => String::new(),
    };
    StackPanel::new()
        .spacing(12.0)
        .margin(MARGIN)
        .vertical_alignment(VerticalAlignment::Center)
        .children((
            icon(glyph::WARNING, palette.caution).horizontal_alignment(HorizontalAlignment::Left),
            prose(problem, BODY, palette.primary),
            text(detail, CAPTION, palette.secondary),
            // Um embaixo do outro: lado a lado, não cabem no painel mais estreito.
            StackPanel::new().spacing(8.0).keyed_children(actions),
        ))
}
