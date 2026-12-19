//! Páginas de lista: conversas, projetos, skills e plugins.

use super::sidebar::ago;
use super::theme::{
    BODY, CAPTION, MARGIN, PAGE, Palette, ROW, card, code_family, glyph, group, icon, icon_button, line, row,
    switch as toggle, text, with_fallback,
};
use super::{Chat, Message};
use crate::protocol::{LibraryChange, Plugin, Skill, SkillSource};
use crate::state::{ImportForm, Page, State, folder_name, size_label};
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
            let row = skill_row(skill, &state.work_dir, palette, context);
            keyed(skill.name.clone(), row)
        }));
    }
    if state.project.allowed == Some(false) && !state.project.names.is_empty() {
        let off = format!(
            "Desligadas nesta pasta: {}. Vieram com ela, e você escolheu não usá-las",
            state.project.names.join(", ")
        );
        let allow = Button::new()
            .content("Usar")
            .on_click(context.message(Message::Library(LibraryChange::Trust(true))));
        rows.push(keyed("off", notice(&off, vec![keyed("allow", allow)], palette)));
    }
    let intro = "Instruções prontas para uma tarefa. Escolha uma ou digite @ na mensagem; o agente também pode sugerir";
    page(palette, intro, EMPTY, rows)
}

const EMPTY: &str = "Sua biblioteca está vazia. Importe o que você já tem no Claude Code";

/// Clicar começa uma mensagem com a skill; o botão ao lado muda como ela é usada.
fn skill_row(skill: &Skill, work_dir: &str, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let name = format!("@{}", skill.name);
    let title = line(&name, BODY, palette.primary).font_family(with_fallback(code_family()));
    let state = match (skill.always, skill.auto) {
        (true, _) => "Sempre nesta pasta",
        (false, true) => "Automática",
        (false, false) => "",
    };
    let content = Grid::new()
        .height(ROW)
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(12.0)
        .children((
            described(title, &skill.description, palette),
            text(state, CAPTION, palette.secondary)
                .vertical_alignment(VerticalAlignment::Center)
                .grid_column(1),
        ));
    let open = context.message(Message::UseSkill(skill.name.clone()));
    let more = icon_button(glyph::MORE, &format!("Opções de {name}"), palette.secondary)
        .menu(skill_menu(skill, work_dir, context));
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(4.0)
        .children((
            row(&name, open, content).tooltip(&skill.description),
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(more),
        ))
}

fn skill_menu(skill: &Skill, work_dir: &str, context: &ViewContext<Chat>) -> Menu {
    let auto = if skill.auto {
        "Perguntar antes de usar"
    } else {
        "Deixar o agente usar sozinho"
    };
    let mut items = vec![MenuItem::item("auto", auto)];
    let folder = folder_name(work_dir);
    if !folder.is_empty() {
        let always = if skill.always {
            format!("Não usar sempre em {folder}")
        } else {
            format!("Usar sempre em {folder} ({})", size_label(skill.size))
        };
        items.push(MenuItem::item("always", always));
    }
    let last = match skill.source {
        SkillSource::User => Some(("remove", "Remover")),
        SkillSource::Project => Some(("distrust", "Desligar as skills desta pasta")),
        SkillSource::Plugin => None,
    };
    if let Some((key, label)) = last {
        items.extend([MenuItem::separator("separator"), MenuItem::item(key, label)]);
    }
    let (name, auto, always) = (skill.name.clone(), skill.auto, skill.always);
    Menu::new(
        items,
        context.callback(move |key: Key| {
            let skill = name.clone();
            match key.as_str() {
                Some("auto") => Message::Library(LibraryChange::Auto { skill, on: !auto }),
                Some("always") => Message::Library(LibraryChange::Always { skill, on: !always }),
                Some("distrust") => Message::Library(LibraryChange::Trust(false)),
                _ => Message::AskRemoveSkill(skill),
            }
        }),
    )
}

/// Pergunta, uma vez por pasta, se as skills que vêm nela podem ser usadas.
pub fn trust_question(
    names: &[String],
    above: f64,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Border {
    let question = format!(
        "Esta pasta traz skills próprias: {}. Elas dão instruções ao agente; use só se confiar em quem as escreveu",
        names.join(", ")
    );
    let answer = |name: &str, on| {
        let button = Button::new()
            .content(name)
            .on_click(context.message(Message::Library(LibraryChange::Trust(on))));
        keyed(name, button)
    };
    notice(
        &question,
        vec![answer("Usar", true), answer("Não usar", false)],
        palette,
    )
    .max_width(PAGE)
    .margin(Thickness::new(MARGIN, above, MARGIN, 12.0))
}

fn notice(message: &str, actions: Vec<KeyedView>, palette: &Palette) -> Border {
    card().padding(Thickness::new(16.0, 12.0, 12.0, 12.0)).content(
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(16.0)
            .children((
                text(message, BODY, palette.primary)
                    .text_wrapping(TextWrapping::Wrap)
                    .vertical_alignment(VerticalAlignment::Center),
                StackPanel::new()
                    .grid_column(1)
                    .orientation(Orientation::Horizontal)
                    .vertical_alignment(VerticalAlignment::Center)
                    .spacing(8.0)
                    .keyed_children(actions),
            )),
    )
}

pub fn plugins(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let rows = state.plugins.iter().map(|plugin| {
        let id = plugin.id.clone();
        let switch = toggle(&plugin.name, plugin.on)
            .on_toggled(context.callback(move |on: bool| Message::SetPlugin(id.clone(), on)));
        let (id, name) = (plugin.id.clone(), plugin.name.clone());
        let remove = Menu::new(
            [MenuItem::item("remove", "Remover")],
            context.callback(move |_: Key| Message::AskRemovePlugin(id.clone(), name.clone())),
        );
        let more = icon_button(
            glyph::MORE,
            &format!("Opções de {}", plugin.name),
            palette.secondary,
        );
        let control = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(16.0)
            .children((
                text(parts(plugin), CAPTION, palette.secondary).vertical_alignment(VerticalAlignment::Center),
                switch,
                more.menu(remove),
            ));
        let title = line(&plugin.name, BODY, palette.primary);
        let content = entry_with(palette, glyph::PLUGIN, title, &plugin.description, control);
        keyed(
            plugin.id.clone(),
            Border::new()
                .height(ROW)
                .padding(Thickness::new(8.0, 0.0, 0.0, 0.0))
                .content(content)
                .tooltip(&plugin.description),
        )
    });
    let intro = "Pacotes de skills, agentes e servidores MCP. Ligado aqui, um plugin vale em todos os provedores. Automações (hooks) e suporte a linguagens (LSP) só funcionam no Claude";
    page(palette, intro, EMPTY, rows.collect())
}

pub fn actions(context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let import = Button::new()
        .content("Importar do Claude Code")
        .on_click(context.message(Message::FindImports));
    vec![keyed("import", import)]
}

/// Lista do que há no Claude Code, para marcar o que copiar.
pub fn import_form(form: &ImportForm, palette: &Palette, context: &ViewContext<Chat>) -> StackPanel {
    let intro = if form.is_empty() {
        "Tudo o que há no Claude Code já está na sua biblioteca"
    } else {
        "O SharkAgent guarda uma cópia do que você marcar. O Claude Code continua como está, e cada plugin chega ligado ou desligado como está nele"
    };
    let option = |is_plugin: bool, index: usize, name: &str, detail: &str, chosen: bool| {
        let label = StackPanel::new().width(440.0).children((
            line(name, BODY, palette.primary),
            line(detail, CAPTION, palette.secondary),
        ));
        let check = CheckBox::new()
            .automation_name(name)
            .is_checked(chosen)
            .content(label)
            .on_is_checked_changed(context.callback(move |chosen: Option<bool>| {
                Message::ChooseImport(is_plugin, index, chosen == Some(true))
            }));
        keyed(format!("{is_plugin}/{name}"), check)
    };
    let title = |name: &str, above| keyed(name, group(name, above));
    let mut rows = Vec::new();
    if !form.skills.is_empty() {
        rows.push(title("Skills", 0.0));
        let skills = form.skills.iter().enumerate();
        rows.extend(
            skills.map(|(index, (skill, chosen))| {
                option(false, index, &skill.name, &skill.description, *chosen)
            }),
        );
    }
    if !form.plugins.is_empty() {
        rows.push(title("Plugins", if rows.is_empty() { 0.0 } else { 16.0 }));
        let plugins = form.plugins.iter().enumerate();
        rows.extend(plugins.map(|(index, (plugin, chosen))| {
            let detail = format!("{}. {}", parts(plugin), plugin.description);
            option(true, index, &plugin.name, &detail, *chosen)
        }));
    }
    StackPanel::new().spacing(16.0).children((
        text(intro, BODY, palette.primary)
            .text_wrapping(TextWrapping::Wrap)
            .max_width(480.0),
        ScrollView::new()
            .max_height(360.0)
            .content(StackPanel::new().spacing(8.0).keyed_children(rows)),
    ))
}

/// O que o plugin oferece a qualquer provedor.
fn parts(plugin: &Plugin) -> String {
    let count = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{count} {many}")),
    };
    let parts: Vec<_> = [
        count(plugin.skills, "skill", "skills"),
        count(plugin.agents, "agente", "agentes"),
        count(plugin.servers, "servidor", "servidores"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        "Só no Claude".to_owned()
    } else {
        parts.join(", ")
    }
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
