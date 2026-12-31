//! O primeiro uso: o que falta para conversar e o botão que resolve cada item. A seção Conta dos
//! ajustes usa as mesmas linhas.

use super::extensions::ring;
use super::settings::capitalize;
use super::theme::{
    BODY, CAPTION, MARGIN, Palette, READING, TITLE, card, glyph, icon, line, mono, named_button, text,
};
use super::{Chat, Message};
use crate::menus;
use crate::protocol::{Extension, INSTALL, Way};
use crate::state::{Act, Dialog, Item, Stage, State};
use windows_reactor::*;

/// A página da Anthropic que explica a instalação.
const PAGE: &str = "https://code.claude.com/docs/pt/setup";
const BRIDGE: &str = "Componente de ligação";

pub fn view(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let title = line("Falta pouco para começar", TITLE, palette.primary)
        .font_weight(FontWeight::SEMI_BOLD)
        .horizontal_alignment(HorizontalAlignment::Center)
        .automation_heading_level(AutomationHeadingLevel::Level1);
    let about = text(
        "O SharkAgent usa o Claude Code deste computador, com a sua conta",
        BODY,
        palette.secondary,
    )
    .text_wrapping(TextWrapping::Wrap)
    .horizontal_alignment(HorizontalAlignment::Center)
    .margin(Thickness::new(0.0, 8.0, 0.0, 24.0));
    let account = state.setup.as_ref().and_then(|setup| setup.login.as_ref());
    let rows = [
        ("Claude Code", state.program_item()),
        (account.map_or("Conta", |login| &login.name), state.account_item()),
        (BRIDGE, state.bridge_item()),
    ];
    let rows = rows.into_iter().enumerate().map(|(index, (name, item))| {
        // Atualizar o que já serve fica para os ajustes.
        let act = item.act.filter(|_| item.stage != Stage::Done);
        let content = row(name, &item, buttons(act, true, context), palette);
        keyed(index.to_string(), content)
    });
    // Um pouco acima do centro, como o Início.
    Grid::new()
        .rows([GridLength::Star(2.0), GridLength::Auto, GridLength::Star(3.0)])
        .children((StackPanel::new()
            .grid_row(1)
            .max_width(READING)
            .margin(Thickness::xy(MARGIN, 0.0))
            .children((title, about, StackPanel::new().spacing(4.0).keyed_children(rows))),))
}

/// Uma linha com a situação à esquerda e os botões à direita.
fn row(name: &str, item: &Item, buttons: Vec<KeyedView>, palette: &Palette) -> Border {
    let later = item.stage == Stage::Later;
    let mark = match item.stage {
        Stage::Working => ring(),
        Stage::Done => keyed("done", icon(glyph::DONE, palette.added)),
        Stage::Lacking => keyed("lacking", icon(glyph::ERROR, palette.removed)),
        Stage::Later => keyed("later", icon(glyph::WAIT, palette.secondary)),
    };
    let name = line(
        name,
        BODY,
        if later { palette.secondary } else { palette.primary },
    );
    let about = text(capitalize(&item.about), CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap);
    card()
        .min_height(68.0)
        .padding(Thickness::xy(16.0, 12.0))
        .content(
            Grid::new()
                .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
                .column_spacing(16.0)
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    Grid::new()
                        .vertical_alignment(VerticalAlignment::Center)
                        .keyed_children([mark]),
                    StackPanel::new()
                        .grid_column(1)
                        .vertical_alignment(VerticalAlignment::Center)
                        .children((name, about)),
                    StackPanel::new()
                        .grid_column(2)
                        .orientation(Orientation::Horizontal)
                        .vertical_alignment(VerticalAlignment::Center)
                        .spacing(8.0)
                        .keyed_children(buttons),
                )),
        )
}

/// `main` destaca o botão que resolve.
fn buttons(act: Option<Act>, main: bool, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let button = |glyph, name: &str, message: Message| {
        let style = if main {
            ButtonStyle::Accent
        } else {
            ButtonStyle::Default
        };
        let button = named_button(glyph, name).style(style);
        keyed(name, button.on_click(context.message(message)))
    };
    match act {
        None => Vec::new(),
        Some(Act::Install) => vec![
            keyed(
                "page",
                named_button(glyph::OUTSIDE, "Ver página")
                    .automation_name("Ver a página de instalação do Claude Code")
                    .on_click(context.message(Message::Browse(PAGE.to_owned()))),
            ),
            button(glyph::DOWNLOAD, "Instalar", Message::Ask(Dialog::Install)),
        ],
        Some(Act::Update) => vec![button(
            glyph::UPDATE,
            "Atualizar",
            Message::Extend(Extension::UpdateClaude),
        )],
        Some(Act::SignIn) => vec![
            keyed("other", other_ways(context)),
            button(
                glyph::PERSON,
                "Entrar",
                Message::Extend(Extension::SignIn(Way::Plan)),
            ),
        ],
        Some(Act::Retry) => vec![button(glyph::REFRESH, "Tentar de novo", Message::Refresh)],
        Some(Act::Stop(item)) => vec![keyed(
            "stop",
            named_button(glyph::CLOSE, "Cancelar").on_click(context.message(Message::StopSetup(item))),
        )],
    }
}

fn other_ways(context: &ViewContext<Chat>) -> View {
    let choose = |key: Key| match key.as_str() {
        Some("console") => Message::Extend(Extension::SignIn(Way::Console)),
        Some("company") => Message::Extend(Extension::SignIn(Way::Company)),
        _ => Message::EditKey,
    };
    named_button(glyph::MORE, "Outra forma")
        .automation_name("Entrar de outra forma")
        .menu(Menu::new(
            [
                menus::item("console", glyph::OUTSIDE, "Conta do Console (cobrada por uso)"),
                menus::item("company", glyph::PEOPLE, "Login da empresa (SSO)"),
                menus::item("key", glyph::KEY, "Chave de API"),
            ],
            context.callback(choose),
        ))
}

/// A conta e o Claude Code, para os ajustes.
pub fn rows(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let account = state.account_item();
    let login = state.setup.as_ref().and_then(|setup| setup.login.as_ref());
    let leave = login.filter(|_| account.stage == Stage::Done).map(|login| {
        let ask = Dialog::Remove {
            change: Extension::SignOut,
            name: login.name.clone(),
        };
        let leave = named_button(glyph::OUTSIDE, "Sair")
            .automation_name("Sair da conta")
            .on_click(context.message(Message::Ask(ask)));
        vec![keyed("leave", leave)]
    });
    let name = login.map_or("Conta", |login| &login.name);
    let main = account.stage == Stage::Lacking;
    let account_buttons = leave.unwrap_or_else(|| buttons(account.act, main, context));
    let program = state.program_item();
    let program_buttons = buttons(program.act, program.stage == Stage::Lacking, context);
    let bridge = state.bridge_item();
    let mut rows = vec![
        keyed("account", row(name, &account, account_buttons, palette)),
        keyed("claude", row("Claude Code", &program, program_buttons, palette)),
    ];
    if bridge.stage != Stage::Done && state.setup.is_some() {
        let buttons = buttons(bridge.act, true, context);
        rows.push(keyed("bridge", row(BRIDGE, &bridge, buttons, palette)));
    }
    rows
}

/// O que a instalação faz, com o comando inteiro à vista.
pub fn install_form(palette: &Palette) -> StackPanel {
    StackPanel::new().spacing(12.0).width(440.0).children((
        text(
            "O app baixa e roda o instalador oficial da Anthropic neste computador, sem pedir administrador:",
            BODY,
            palette.primary,
        )
        .text_wrapping(TextWrapping::Wrap),
        card()
            .padding(Thickness::xy(12.0, 8.0))
            .content(mono(INSTALL, palette.primary).text_wrapping(TextWrapping::Wrap)),
    ))
}
