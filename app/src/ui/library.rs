//! Páginas de lista: conversas, projetos, skills e plugins.

use super::sidebar::ago;
use super::theme::{
    BODY, CAPTION, MARGIN, PAGE, Palette, ROW, code_family, glyph, group, icon, line, row, switch as toggle,
    text, with_fallback,
};
use super::{Chat, Message};
use crate::protocol::Plugin;
use crate::state::{Page, State, folder_name};
use windows_reactor::*;

pub fn search(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let rows = state.search().map(|item| {
        let content = entry(
            palette,
            glyph::CHAT,
            line(&item.title, BODY, palette.primary),
            &folder_name(&item.work_dir),
            &ago(item.updated_at),
        );
        let open = context.message(Message::Open(Page::Conversation(item.session_id.clone())));
        keyed(item.session_id.clone(), row(&item.title, open, content))
    });
    page(palette, "", "Nenhuma conversa encontrada", rows.collect())
}

pub fn projects(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let rows = state.projects().into_iter().map(|project| {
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
        keyed(project.work_dir.to_lowercase(), row(&project.name, open, content))
    });
    let intro = "Pastas em que o agente já trabalhou. Escolha uma para começar uma conversa nela";
    page(palette, intro, "Nenhum projeto", rows.collect())
}

pub fn skills(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    for (index, (origin, skills)) in state.skill_groups().into_iter().enumerate() {
        let title = group(origin, if index == 0 { 8.0 } else { 24.0 });
        let title = Border::new()
            .padding(Thickness::new(8.0, 0.0, 8.0, 4.0))
            .content(title);
        rows.push(keyed(format!("group:{origin}"), title));
        rows.extend(skills.into_iter().map(|skill| {
            let name = format!("@{}", skill.name);
            let title = line(&name, BODY, palette.primary).font_family(with_fallback(code_family()));
            let content = Grid::new()
                .height(ROW)
                .children((described(title, &skill.description, palette),));
            let open = context.message(Message::UseSkill(skill.name.clone()));
            keyed(
                skill.name.clone(),
                row(&name, open, content).tooltip(&skill.description),
            )
        }));
    }
    let intro =
        "Instruções prontas para uma tarefa. Escolha uma ou digite @ na mensagem, com qualquer provedor";
    page(palette, intro, "Nenhuma skill instalada em .claude\\skills", rows)
}

/// Os plugins de um provedor, cada um com o botão de ligar.
pub fn plugins(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let Some(provider) = state.plugin_provider() else {
        return page(palette, "", "Nenhum provedor configurado", Vec::new());
    };
    let is_claude = provider.kind == "claude-code";
    let rows = state.plugins.iter().map(|plugin| {
        let parts = parts(plugin);
        let control: View = if is_claude || !parts.is_empty() {
            let (provider, id) = (provider.id.clone(), plugin.id.clone());
            let switch = toggle(&plugin.name, plugin.providers.contains(&provider)).on_toggled(
                context.callback(move |on: bool| Message::SetPlugin(provider.clone(), id.clone(), on)),
            );
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(16.0)
                .children((
                    text(&parts, CAPTION, palette.secondary).vertical_alignment(VerticalAlignment::Center),
                    switch,
                ))
                .into()
        } else {
            text("Só no Claude", CAPTION, palette.secondary).into()
        };
        let title = line(&plugin.name, BODY, palette.primary);
        let content = entry_with(palette, glyph::PLUGIN, title, &plugin.description, control);
        keyed(
            format!("{}/{}", provider.id, plugin.id),
            Border::new()
                .height(ROW)
                .padding(Thickness::xy(8.0, 0.0))
                .content(content)
                .tooltip(&plugin.description),
        )
    });
    let intro = if is_claude {
        "A escolha vale só no SharkAgent; o Claude Code continua como está".to_owned()
    } else {
        format!(
            "{} usa as skills, os agentes e os servidores MCP dos plugins. Automações (hooks) e suporte a linguagens (LSP) só funcionam no Claude",
            provider.name
        )
    };
    page(
        palette,
        &intro,
        "Nenhum plugin instalado no Claude Code",
        rows.collect(),
    )
}

/// O que o plugin oferece a qualquer provedor.
fn parts(plugin: &Plugin) -> String {
    let count = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{count} {many}")),
    };
    let parts = [
        count(plugin.skills, "skill", "skills"),
        count(plugin.agents, "agente", "agentes"),
        count(plugin.servers, "servidor", "servidores"),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// Escolhe de qual provedor são os plugins mostrados.
pub fn plugin_actions(state: &State, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let shown = state.plugin_provider().map(|provider| &provider.id);
    let choose = ComboBox::new()
        .width(208.0)
        .automation_name("Provedor")
        .items_source(state.providers.iter().map(|provider| provider.name.as_str()))
        .selected_index(
            state
                .providers
                .iter()
                .position(|provider| Some(&provider.id) == shown),
        )
        .on_selection_changed(context.callback(Message::PluginsOf));
    vec![keyed("provider", choose)]
}

fn page(palette: &Palette, intro: &str, empty: &str, mut rows: Vec<KeyedView>) -> Grid {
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

fn entry(palette: &Palette, glyph: &str, title: TextBlock, description: &str, meta: &str) -> Grid {
    let meta = text(meta, CAPTION, palette.secondary);
    entry_with(palette, glyph, title, description, meta)
}

fn entry_with(
    palette: &Palette,
    glyph: &str,
    title: TextBlock,
    description: &str,
    control: impl Into<View>,
) -> Grid {
    Grid::new()
        .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
        .column_spacing(12.0)
        .children((
            icon(glyph, palette.primary),
            described(title, description, palette).grid_column(1),
            Border::new()
                .grid_column(2)
                .vertical_alignment(VerticalAlignment::Center)
                .content(control),
        ))
}

/// Nome e descrição, uma linha cada; o texto inteiro fica na dica da linha.
fn described(title: TextBlock, description: &str, palette: &Palette) -> StackPanel {
    StackPanel::new()
        .spacing(2.0)
        .vertical_alignment(VerticalAlignment::Center)
        .children((title, line(description, CAPTION, palette.secondary)))
}
