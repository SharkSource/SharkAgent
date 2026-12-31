//! Os dados da versão 1.x: o aviso do Início e a página que os copia para o Claude Code.

use super::extensions::reason;
use super::library::notice;
use super::settings::{capitalize, cards, setting};
use super::theme::{BODY, CAPTION, PAGE, Palette, card, glyph, group, icon_button, line, named_button, text};
use super::{Chat, Message};
use crate::protocol::{Extension, OldItem, OldKind};
use crate::state::{Dialog, Page, State, joined};
use windows_reactor::*;

/// Só até o usuário ver a página ou fechar o aviso.
pub fn hint(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Option<KeyedView> {
    let message = state.extensions.old.notice()?;
    let see = named_button(glyph::VIEW, "Ver").on_click(context.message(Message::Open(Page::Old)));
    let close = icon_button(glyph::CLOSE, "Fechar aviso", palette.secondary)
        .on_click(context.message(Message::OldSeen))
        .tooltip("Fechar aviso");
    let notice = notice(&message, vec![keyed("see", see), keyed("close", close)], palette);
    Some(keyed("old", notice.margin(Thickness::new(0.0, 0.0, 0.0, 24.0))))
}

/// A linha dos ajustes que leva à página.
pub fn row(palette: &Palette, context: &ViewContext<Chat>) -> Border {
    let open = named_button(glyph::VIEW, "Ver")
        .automation_name("Ver dados da versão 1.x")
        .on_click(context.message(Message::Open(Page::Old)));
    setting(
        palette,
        glyph::ARCHIVE,
        "Dados da versão 1.x",
        "Copie as skills, os plugins e os servidores antigos para o Claude Code",
        open,
    )
}

pub fn actions(context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let back = named_button(glyph::BACK, "Voltar").on_click(context.message(Message::Open(Page::Settings)));
    vec![keyed("back", back)]
}

pub fn view(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let old = &state.extensions.old;
    let busy = state.extensions.working("old:").is_some();
    let explain = |message: &str| {
        text(message, BODY, palette.secondary)
            .text_wrapping(TextWrapping::Wrap)
            .margin(Thickness::new(0.0, 0.0, 0.0, 8.0))
    };
    let mut rows = Vec::new();
    let troubles = ["old:", "old-keys:"].map(|item| state.extensions.trouble(item));
    let troubles: Vec<_> = troubles.into_iter().flatten().map(capitalize).collect();
    if !troubles.is_empty() {
        let bar = InfoBar::new()
            .severity(InfoBarSeverity::Error)
            .is_open(true)
            .is_closable(false)
            .margin(Thickness::new(0.0, 0.0, 0.0, 8.0))
            .message(troubles.join(". "));
        rows.push(keyed("problem", bar));
    }
    if old.is_empty() {
        rows.push(keyed(
            "none",
            explain("Não há dados da versão 1.x neste computador"),
        ));
        return cards(rows);
    }
    if !old.items.is_empty() {
        rows.push(keyed(
            "intro",
            explain("O que você marcar é copiado para o Claude Code e passa a existir também no terminal. Os arquivos antigos ficam como estão"),
        ));
    }
    let mut above = 8.0;
    for (kind, title) in [
        (OldKind::Skill, "Skills"),
        (OldKind::Plugin, "Plugins"),
        (OldKind::Server, "Servidores MCP"),
    ] {
        let items: Vec<_> = old.items.iter().filter(|item| item.id.kind == kind).collect();
        if items.is_empty() {
            continue;
        }
        rows.push(keyed(title, group(title, above)));
        above = 24.0;
        rows.extend(items.into_iter().map(|item| {
            let key = format!("{title}:{}", item.id.id);
            keyed(key, option(item, old.is_chosen(item), busy, palette, context))
        }));
    }
    if !old.items.is_empty() {
        rows.push(keyed("bring", bring(old.chosen(), busy, palette, context)));
    }
    if !old.keys.is_empty() {
        let names = joined(&old.keys);
        let ask = Dialog::Remove {
            change: Extension::EraseOldKeys,
            name: names.clone(),
        };
        let erase = named_button(glyph::DELETE, "Apagar chaves")
            .is_enabled(!busy && state.extensions.working("old-keys:").is_none())
            .on_click(context.message(Message::Ask(ask)));
        rows.push(keyed("keys", group("Chaves antigas", above)));
        let about = format!("De {names}. O app não as usa mais");
        rows.push(keyed(
            "erase",
            setting(palette, glyph::KEY, "Chaves da versão 1.x", &about, erase),
        ));
    }
    cards(rows)
}

fn option(
    item: &OldItem,
    chosen: bool,
    busy: bool,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Border {
    let mut lines = vec![keyed("name", line(&item.name, BODY, palette.primary))];
    if let Some(problem) = &item.problem {
        let why = format!("Não dá para copiar: {problem}");
        lines.push(keyed("problem", reason(&why, palette)));
    } else if !item.description.is_empty() {
        let about = line(&item.description, CAPTION, palette.secondary);
        lines.push(keyed("about", about));
    }
    // O que pode executar aparece inteiro, antes de copiar.
    lines.extend(item.runs.iter().map(|run| {
        let shown = text(run, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap);
        keyed(run.as_str(), shown)
    }));
    let side = match item.id.kind {
        _ if item.present => "Já está no Claude Code",
        // O motivo já está à esquerda.
        _ if item.problem.is_some() => "",
        OldKind::Skill if !item.on => "Estava desligada",
        _ if !item.on => "Estava desligado",
        _ if item.has_key => "Usa uma chave",
        _ => "",
    };
    let id = item.id.clone();
    let check = CheckBox::new()
        .automation_name(&item.name)
        .is_checked(chosen)
        .is_enabled(!busy && !item.present && item.problem.is_none())
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .content(
            StackPanel::new()
                .max_width(PAGE - 240.0)
                .margin(Thickness::new(8.0, 0.0, 0.0, 0.0))
                .keyed_children(lines),
        )
        .on_is_checked_changed(
            context.callback(move |on: Option<bool>| Message::ChooseOld(id.clone(), on == Some(true))),
        );
    card().padding(Thickness::xy(16.0, 8.0)).content(
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(16.0)
            .children((
                check,
                text(side, CAPTION, palette.secondary)
                    .grid_column(1)
                    .vertical_alignment(VerticalAlignment::Center),
            )),
    )
}

fn bring(chosen: usize, busy: bool, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let name = match (busy, chosen) {
        (true, _) => "Copiando".to_owned(),
        (_, 0) => "Copiar".to_owned(),
        (_, 1) => "Copiar 1 item".to_owned(),
        (_, count) => format!("Copiar {count} itens"),
    };
    let button = named_button(glyph::COPY, name)
        .style(ButtonStyle::Accent)
        .is_enabled(!busy && chosen > 0)
        .on_click(context.message(Message::BringOld));
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(16.0)
        .margin(Thickness::new(0.0, 8.0, 0.0, 0.0))
        .children((
            text(
                "As skills e os plugins chegam desligados. Os servidores passam a valer em todas as pastas",
                CAPTION,
                palette.secondary,
            )
            .text_wrapping(TextWrapping::Wrap)
            .vertical_alignment(VerticalAlignment::Center),
            Border::new().grid_column(1).content(button),
        ))
}
