//! Páginas de lista: conversas, projetos, skills, plugins e servidores MCP.

use super::sidebar::{ago, conversation_menu, project_menu};
use super::theme::{
    BODY, CAPTION, MARGIN, PAGE, Palette, ROW, card, code_family, glyph, group, icon, icon_button, line,
    named_button, row, switch as toggle, text, with_fallback,
};
use super::{Chat, Message};
use crate::adding::Step;
use crate::menus;
use crate::protocol::{FolderTrust, LibraryChange, Plugin, Server, Skill, SkillSource};
use crate::state::{Check, ImportForm, Page, State, folder_name, short_path, size_label};
use windows_reactor::*;

/// `field` fica parado em cima enquanto a lista rola.
pub fn search(state: &State, field: Border, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    let mut group = "";
    let places = state.places();
    for item in state.search() {
        let kind = match (item.automatic, item.archived) {
            (true, _) => "Feitas por programas",
            (false, true) => "Arquivadas",
            (false, false) => "",
        };
        if kind != group {
            group = kind;
            rows.push(heading(kind, rows.is_empty()));
        }
        let content = entry(
            palette,
            glyph::CHAT,
            line(&item.title, BODY, palette.primary),
            &state.folder_label(&item.work_dir),
            &ago(item.updated_at),
        );
        let open = context.message(Message::Open(Page::Conversation(item.session_id.clone())));
        let menu = conversation_menu(&places, item, context);
        let line = with_options(row(&item.title, open, content), &item.title, menu, palette);
        rows.push(keyed(item.session_id.clone(), line));
    }
    let field = field
        .max_width(PAGE)
        .margin(Thickness::new(MARGIN, 0.0, MARGIN, 12.0));
    let list = page(palette, "", "Nenhuma conversa encontrada", rows).grid_row(1);
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR])
        .children((field, list))
}

pub fn projects(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    let mut in_archive = false;
    let places = state.places();
    for project in state.all_projects() {
        if project.archived && !in_archive {
            in_archive = true;
            rows.push(heading("Arquivados", rows.is_empty()));
        }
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
        let menu = project_menu(&places, &project, context);
        let line = with_options(row(&project.name, open, content), &project.name, menu, palette);
        rows.push(keyed(project.work_dir.to_lowercase(), line));
    }
    let intro = "Pastas em que o Claude já trabalhou. Escolha uma para começar uma conversa nela";
    page(palette, intro, "Nenhum projeto", rows)
}

pub fn skills(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    for (index, (origin, skills)) in state.skill_groups().into_iter().enumerate() {
        rows.push(heading(origin, index == 0));
        rows.extend(skills.into_iter().map(|skill| {
            let row = skill_row(skill, &state.work_dir, palette, context);
            keyed(skill.name.clone(), row)
        }));
    }
    let folder = state.folder().filter(|folder| folder.trusted == Some(false));
    if let Some(folder) = folder {
        let off = format!(
            "Você escolheu não confiar em {}. O que vem nesta pasta não é usado",
            folder_name(&folder.folder)
        );
        let allow = named_button(glyph::SHIELD, "Confiar").on_click(context.message(Message::Trust(true)));
        rows.push(keyed("off", notice(&off, vec![keyed("allow", allow)], palette)));
    }
    let intro = "Instruções prontas para uma tarefa. Escolha uma ou digite @ na mensagem; o Claude também pode sugerir";
    page(palette, intro, EMPTY, rows)
}

/// Uma linha e o menu dela, à direita.
fn with_options(row: impl Into<View>, name: &str, menu: Menu, palette: &Palette) -> Grid {
    let options = icon_button(glyph::MORE, &format!("Opções de {name}"), palette.secondary).menu(menu);
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(4.0)
        .children((
            row.into(),
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(options),
        ))
}

/// Título de um grupo de linhas.
fn heading(name: &str, first: bool) -> KeyedView {
    let title = Border::new()
        .padding(Thickness::new(8.0, 0.0, 8.0, 4.0))
        .content(group(name, if first { 8.0 } else { 24.0 }));
    keyed(format!("group:{name}"), title)
}

const EMPTY: &str = "Sua biblioteca está vazia. Importe o que você já tem no Claude Code ou adicione do GitHub ou de uma pasta";

/// Clicar começa uma mensagem com a skill; o botão ao lado muda como ela é usada.
fn skill_row(skill: &Skill, work_dir: &str, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let name = format!("@{}", skill.name);
    let title = line(&name, BODY, palette.primary).font_family(with_fallback(code_family()));
    let state = match (skill.off, skill.always, skill.auto) {
        (true, ..) => "Desligada",
        (_, true, _) => "Sempre nesta pasta",
        (_, _, true) => "Automática",
        _ => "",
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
    // Desligada, ela não pode ser chamada: o clique liga.
    let open = context.message(if skill.off {
        Message::Library(LibraryChange::Skill {
            skill: skill.name.clone(),
            on: true,
        })
    } else {
        Message::UseSkill(skill.name.clone())
    });
    let hint = if skill.off {
        format!("Clique para ligar. {}", skill.description)
    } else {
        skill.description.clone()
    };
    let more = icon_button(glyph::MORE, &format!("Opções de {name}"), palette.secondary)
        .menu(skill_menu(skill, work_dir, context));
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(4.0)
        .children((
            row(&name, open, content).tooltip(&hint),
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
        "Deixar o Claude usar sozinho"
    };
    let mut items = Vec::new();
    if skill.off {
        items.push(menus::item("switch", glyph::POWER, "Ligar"));
    } else {
        items.push(menus::item("auto", glyph::AGENT, auto));
    }
    let folder = folder_name(work_dir);
    if !folder.is_empty() && !skill.off {
        let always = if skill.always {
            format!("Não usar sempre em {folder}")
        } else {
            format!("Usar sempre em {folder} ({})", size_label(skill.size))
        };
        items.push(menus::item("always", glyph::FOLDER, &always));
    }
    if !skill.off && skill.source == SkillSource::User {
        items.push(menus::item("switch", glyph::POWER, "Desligar"));
    }
    if !skill.origin.is_empty() {
        items.extend([
            MenuItem::separator("origin"),
            menus::item("update", glyph::UPDATE, &update_label(&skill.origin)),
        ]);
    }
    let last = match skill.source {
        SkillSource::User => Some(("remove", glyph::DELETE, "Remover")),
        SkillSource::Project => Some(("distrust", glyph::SHIELD, "Deixar de confiar nesta pasta")),
        SkillSource::Plugin => None,
    };
    if let Some((key, glyph, label)) = last {
        items.extend([MenuItem::separator("separator"), menus::item(key, glyph, label)]);
    }
    let (name, auto, always, off) = (skill.name.clone(), skill.auto, skill.always, skill.off);
    Menu::new(
        items,
        context.callback(move |key: Key| {
            let skill = name.clone();
            match key.as_str() {
                Some("auto") => Message::Library(LibraryChange::Auto { skill, on: !auto }),
                Some("always") => Message::Library(LibraryChange::Always { skill, on: !always }),
                Some("switch") => Message::Library(LibraryChange::Skill { skill, on: off }),
                Some("update") => Message::Add(Step::Update {
                    plugin: false,
                    name: skill.clone(),
                    id: skill,
                }),
                Some("distrust") => Message::Trust(false),
                _ => Message::AskRemoveSkill(skill),
            }
        }),
    )
}

fn update_label(origin: &str) -> String {
    format!("Procurar atualização em {}", short_path(origin, 48))
}

/// Pergunta, uma vez por pasta, se o que vem nela pode ser usado, e mostra tudo.
pub fn trust_question(
    folder: &FolderTrust,
    above: f64,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Border {
    let answer = |glyph, name: &str, trusted| {
        let button = named_button(glyph, name).on_click(context.message(Message::Trust(trusted)));
        keyed(name, button)
    };
    let question = format!("Confiar em {}?", folder_name(&folder.folder));
    let why = "Esta pasta traz configurações que podem rodar programas ou dar instruções ao Claude. \
               Confie só se souber quem as escreveu. Sem a sua resposta, nada disto é usado.";
    let wrapped = |content: String, color| text(content, BODY, color).text_wrapping(TextWrapping::Wrap);
    let brings = folder.brings.iter().map(|brought| {
        let row = StackPanel::new().spacing(2.0).children((
            text(&brought.kind, CAPTION, palette.secondary),
            wrapped(brought.names.join("\n"), palette.primary),
        ));
        keyed(brought.kind.as_str(), row)
    });
    // Tudo pode ser visto, mesmo que não caiba: é nisto que o usuário vai confiar.
    let list = ScrollView::new()
        .max_height(200.0)
        .content(StackPanel::new().spacing(8.0).keyed_children(brings));
    let actions = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .keyed_children([
            answer(glyph::SHIELD, "Confiar", true),
            answer(glyph::CLOSE, "Abrir sem isto", false),
        ]);
    let content = StackPanel::new().spacing(12.0).children((
        text(question, BODY, palette.primary).font_weight(FontWeight::SEMI_BOLD),
        wrapped(why.to_owned(), palette.primary),
        list,
        actions,
    ));
    card()
        .padding(Thickness::new(16.0, 12.0, 16.0, 16.0))
        .content(content)
        .max_width(PAGE)
        .margin(Thickness::new(MARGIN, above, MARGIN, 12.0))
}

pub fn notice(message: &str, actions: Vec<KeyedView>, palette: &Palette) -> Border {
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
        let mut items = Vec::new();
        if !plugin.origin.is_empty() {
            let update = menus::item("update", glyph::UPDATE, &update_label(&plugin.origin));
            items.extend([update, MenuItem::separator("separator")]);
        }
        items.push(menus::item("remove", glyph::DELETE, "Remover"));
        let menu = Menu::new(
            items,
            context.callback(move |key: Key| {
                let (id, name) = (id.clone(), name.clone());
                match key.as_str() {
                    Some("update") => Message::Add(Step::Update {
                        plugin: true,
                        id,
                        name,
                    }),
                    _ => Message::AskRemovePlugin(id, name),
                }
            }),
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
                more.menu(menu),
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
    let intro = "Pacotes de skills, agentes e servidores MCP";
    page(palette, intro, EMPTY, rows.collect())
}

pub fn servers(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    for (from_plugin, title) in [(false, "Seus"), (true, "De plugins ligados")] {
        let group = state.servers.iter();
        let mut group = group
            .filter(|server| server.plugin.is_some() == from_plugin)
            .peekable();
        if group.peek().is_some() {
            rows.push(heading(title, rows.is_empty()));
        }
        rows.extend(group.map(|server| {
            let check = state.checks.get(&server.name);
            keyed(
                format!("server:{}", server.name),
                server_row(server, check, palette, context),
            )
        }));
    }
    let intro = "Programas e serviços que dão ferramentas ao Claude, como acesso a um banco de dados. Cada uso pede a sua permissão";
    let empty = "Nenhum servidor. Adicione um pelo comando que o inicia ou pelo endereço dele";
    page(palette, intro, empty, rows)
}

fn server_row(
    server: &Server,
    check: Option<&Check>,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> View {
    let (status, color) = match check {
        None => (String::new(), palette.secondary),
        Some(Check::Running) => ("Testando".to_owned(), palette.secondary),
        Some(Check::Works(1)) => ("1 ferramenta".to_owned(), palette.secondary),
        Some(Check::Works(count)) => (format!("{count} ferramentas"), palette.secondary),
        Some(Check::Failed(_)) => ("Não ligou".to_owned(), palette.removed),
    };
    let about = match &server.plugin {
        Some(plugin) => format!("{plugin}: {}", server.address),
        None => server.address.clone(),
    };
    // O motivo toma o lugar da descrição: é o que o usuário precisa resolver.
    let about = match check {
        Some(Check::Failed(reason)) => reason,
        _ => &about,
    };
    let mut items = vec![menus::item("check", glyph::REFRESH, "Testar")];
    if server.plugin.is_none() {
        items.extend([
            menus::item("edit", glyph::EDIT, "Editar"),
            MenuItem::separator("separator"),
            menus::item("remove", glyph::DELETE, "Remover"),
        ]);
    }
    let name = server.name.clone();
    let menu = Menu::new(
        items,
        context.callback(move |key: Key| match key.as_str() {
            Some("check") => Message::CheckServer(name.clone()),
            Some("edit") => Message::EditServer(Some(name.clone())),
            _ => Message::AskRemoveServer(name.clone()),
        }),
    );
    let mut controls = vec![keyed(
        "status",
        text(status, CAPTION, color).vertical_alignment(VerticalAlignment::Center),
    )];
    // Os de um plugin ligam e desligam com ele.
    if server.plugin.is_none() {
        let name = server.name.clone();
        let switch = toggle(&server.name, server.on)
            .on_toggled(context.callback(move |on: bool| Message::SetServer(name.clone(), on)));
        controls.push(keyed("switch", switch));
    }
    let more = icon_button(
        glyph::MORE,
        &format!("Opções de {}", server.name),
        palette.secondary,
    );
    controls.push(keyed("more", more.menu(menu)));
    let controls = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(16.0)
        .keyed_children(controls);
    let title = line(&server.name, BODY, palette.primary);
    Border::new()
        .height(ROW)
        .padding(Thickness::new(8.0, 0.0, 0.0, 0.0))
        .content(entry_with(palette, glyph::SERVER, title, about, controls))
        .tooltip(about)
}

pub fn server_actions(context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let add = named_button(glyph::ADD, "Adicionar")
        .style(ButtonStyle::Accent)
        .automation_name("Adicionar servidor")
        .on_click(context.message(Message::EditServer(None)));
    vec![keyed("add-server", add)]
}

pub fn actions(context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let import = named_button(glyph::IMPORT, "Importar do Claude Code")
        .on_click(context.message(Message::FindImports));
    let add = named_button(glyph::ADD, "Adicionar")
        .style(ButtonStyle::Accent)
        .on_click(context.message(Message::Add(Step::Start)));
    vec![keyed("import", import), keyed("add", add)]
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

/// O que o plugin oferece.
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
