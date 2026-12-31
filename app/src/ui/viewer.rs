//! O painel do Visor, à direita da conversa ou por cima dela.

use super::files;
use super::theme::{
    BODY, CAPTION, MARGIN, Palette, code_family, glyph, icon, icon_button, line, prose, text,
};
use super::{Chat, Message};
use crate::media::Place;
use crate::state::{Driver, Viewer};
use crate::viewer::web::{Web, WebInput};
use crate::viewer::{Look, Shown};
use windows_reactor::*;

/// O fundo das páginas do Visor, o mesmo de `viewer.css`.
fn back(dark: bool) -> Color {
    if dark {
        Color::rgb(0x20, 0x20, 0x20)
    } else {
        Color::rgb(0xf3, 0xf3, 0xf3)
    }
}

/// `width` é infinita quando o painel ocupa a janela e ausente quando ele está escondido.
pub fn view(
    viewer: &Viewer,
    width: Option<f64>,
    dark: bool,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Border {
    let serial = viewer.serial;
    let content: View = match (&viewer.problem, &viewer.shown) {
        (Some(problem), _) => trouble(viewer, problem, palette, context).into(),
        // O mesmo tocador da conversa, que continua de onde está.
        (None, Shown::File { found, .. }) if found.plays => files::place(found, Place::Screen).into(),
        (None, _) => View::component::<Web>(WebInput {
            shown: viewer.shown.clone(),
            look: Look {
                dark,
                code_font: code_family(),
            },
            on_event: context.callback(move |happening| Message::Viewer(serial, happening)),
        }),
    };
    let progress = ProgressBar::new()
        .is_indeterminate(true)
        .vertical_alignment(VerticalAlignment::Top);
    let progress = viewer.loading.then(|| keyed("progress", progress));
    let refused = viewer.refused.as_ref().map(|reason| {
        let notice = InfoBar::new()
            .severity(InfoBarSeverity::Informational)
            .is_open(true)
            .is_closable(false)
            .message(reason);
        keyed("refused", notice)
    });
    let hidden = width.is_none();
    let width = width.unwrap_or(1.0);
    let full = width.is_infinite();
    let whole = viewer.cinema || (viewer.whole && viewer.problem.is_none());
    let header = header(viewer, full, palette, context);
    let driver = driver(viewer, palette, context).map(|driver| keyed("driver", driver));
    // Enquanto o Claude a usa, o mouse não chega à página: os dois mexeriam nela ao mesmo tempo.
    let shield = (viewer.driver == Driver::Claude && viewer.problem.is_none())
        .then(|| keyed("shield", Border::new().background(Color::transparent())));
    let sender = context.sender();
    let panel = Border::new()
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
            info.key == VirtualKey::ESCAPE && sender.send(Message::CloseViewer)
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
                    Grid::new().keyed_children((!viewer.cinema).then(|| keyed("header", header))),
                    Grid::new().grid_row(1).keyed_children(driver),
                    Grid::new().grid_row(2).keyed_children(refused),
                    Grid::new()
                        .grid_row(3)
                        .keyed_children([keyed(format!("content-{serial}"), content)]),
                    Grid::new().grid_row(3).keyed_children(shield),
                    Grid::new().grid_row(3).keyed_children(progress),
                )),
        );
    // Escondida, a página continua viva, e nada passa por cima da tela.
    let panel = panel
        .is_hit_test_visible(!hidden)
        .opacity(if hidden { 0.0 } else { 1.0 });
    if full { panel } else { panel.width(width) }
}

/// Quem está usando a página do Claude, e o botão para trocar.
fn driver(viewer: &Viewer, palette: &Palette, context: &ViewContext<Chat>) -> Option<Border> {
    let (said, button, held) = match viewer.driver {
        Driver::User => return None,
        Driver::Claude => ("O Claude está usando esta página", "Assumir", true),
        Driver::Taken => ("Você assumiu a página", "Devolver ao Claude", false),
    };
    let said = text(said, BODY, palette.primary).text_wrapping(TextWrapping::Wrap);
    let row = Grid::new()
        .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
        .column_spacing(8.0)
        .children((
            icon(glyph::AGENT, palette.secondary).vertical_alignment(VerticalAlignment::Center),
            said.vertical_alignment(VerticalAlignment::Center).grid_column(1),
            Button::new()
                .content(button)
                .on_click(context.message(Message::HoldPage(held)))
                .grid_column(2),
        ));
    let band = Border::new()
        .background(palette.raised)
        .padding(Thickness::new(16.0, 8.0, 8.0, 8.0))
        .content(row);
    Some(band)
}

fn header(viewer: &Viewer, full: bool, palette: &Palette, context: &ViewContext<Chat>) -> Border {
    // O endereço inteiro, para se ver onde se está.
    let title = if viewer.shown.is_site() {
        viewer.address.clone()
    } else {
        viewer.shown.title()
    };
    let hint = match &viewer.shown {
        Shown::File { found, .. } => found.path.clone(),
        _ => title.clone(),
    };
    let (wide, name) = if full {
        (glyph::RESTORE, "Voltar ao lado da conversa")
    } else {
        (glyph::MAXIMIZE, "Ocupar a janela")
    };
    let mut buttons = Vec::new();
    if !viewer.whole {
        let wide = icon_button(wide, name, palette.primary)
            .on_click(context.message(Message::WidenViewer))
            .tooltip(name);
        buttons.push(keyed("wide", wide));
    }
    if let Some((glyph, name, message)) = way_out(viewer) {
        let out = icon_button(glyph, name, palette.primary)
            .on_click(context.message(message))
            .tooltip(name);
        buttons.push(keyed("out", out));
    }
    buttons.push(keyed(
        "close",
        icon_button(glyph::CLOSE, "Fechar o Visor", palette.primary)
            .on_click(context.message(Message::CloseViewer))
            .tooltip("Fechar (Esc)"),
    ));
    Border::new()
        .border_brush(palette.hairline)
        .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
        .padding(Thickness::new(16.0, 8.0, 8.0, 8.0))
        .content(
            Grid::new()
                .columns([GridLength::STAR, GridLength::Auto])
                .column_spacing(8.0)
                .children((
                    line(title, BODY, palette.primary)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .tooltip(hint),
                    StackPanel::new()
                        .grid_column(1)
                        .orientation(Orientation::Horizontal)
                        .spacing(4.0)
                        .keyed_children(buttons),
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
        Shown::Code { .. } | Shown::Drawing { .. } => None,
    }
}

/// O motivo de não haver o que mostrar e o que dá para fazer.
fn trouble(viewer: &Viewer, problem: &str, palette: &Palette, context: &ViewContext<Chat>) -> StackPanel {
    let button = |name: &str, message| Button::new().content(name).on_click(context.message(message));
    let mut actions = Vec::new();
    let can_retry = match &viewer.shown {
        Shown::File { found, .. } => found.has_view(),
        _ => true,
    };
    if can_retry {
        actions.push(keyed("again", button("Tentar de novo", Message::ReloadViewer)));
    }
    if let Some((_, name, message)) = way_out(viewer) {
        actions.push(keyed("out", button(name, message)));
    }
    if let Shown::File { found, .. } = &viewer.shown
        && found.can_launch()
    {
        let message = Message::Reveal(found.path.clone());
        actions.push(keyed("folder", button("Mostrar na pasta", message)));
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
