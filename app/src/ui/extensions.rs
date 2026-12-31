//! As seções dos ajustes que mudam o Claude Code: skills, plugins, agentes e servidores MCP, e a
//! procura de plugins nas lojas.

use super::chat::checked;
use super::library::{described, entry, entry_with, heading, notice, page, with_options};
use super::theme::{
    BODY, CAPTION, MARGIN, PAGE, Palette, ROW, code_line, glyph, group, icon_button, line, named_button, row,
    switch as toggle, text,
};
use super::{Chat, Message};
use crate::adding::Step;
use crate::agent::plugins::LOOSE;
use crate::protocol::{
    AgentFile, Extension, Plugin, Scope, Server, ServerStage, Skill, SkillSource, SkillUse, StoreItem,
};
use crate::state::{Dialog, Page, State, folder_name, short_path};
use crate::{links, menus};
use std::rc::Rc;
use windows_reactor::*;

/// Aguarda algo que começou por aqui.
pub(super) fn ring() -> KeyedView {
    keyed(
        "ring",
        ProgressRing::new().is_active(true).width(16.0).height(16.0),
    )
}

pub(super) fn status(content: &str, color: Color) -> KeyedView {
    let status = text(content, CAPTION, color).vertical_alignment(VerticalAlignment::Center);
    keyed("status", status)
}

fn controls(controls: Vec<KeyedView>) -> StackPanel {
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(16.0)
        .keyed_children(controls)
}

/// Um motivo toma o lugar da descrição: é o que o usuário precisa resolver.
pub(super) fn reason(message: &str, palette: &Palette) -> TextBlock {
    line(message, CAPTION, palette.removed)
}

pub(super) fn waiting(what: &str, palette: &Palette) -> KeyedView {
    let row = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(12.0)
        .margin(Thickness::xy(8.0, 8.0))
        .children((
            ProgressRing::new().is_active(true).width(16.0).height(16.0),
            text(what, BODY, palette.secondary),
        ));
    keyed("waiting", row)
}

pub(super) fn problem(message: &str) -> KeyedView {
    let bar = InfoBar::new()
        .severity(InfoBarSeverity::Error)
        .is_open(true)
        .is_closable(false)
        .margin(Thickness::new(8.0, 0.0, 8.0, 8.0))
        .message(message);
    keyed("problem", bar)
}

/// O usuário disse que não confia na pasta: o que ela traz não aparece.
pub(super) fn untrusted(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Option<KeyedView> {
    let folder = state.folder().filter(|folder| folder.trusted == Some(false))?;
    let off = format!(
        "Você escolheu não confiar em {}. O que vem nesta pasta não é usado",
        folder_name(&folder.folder)
    );
    let allow = named_button(glyph::SHIELD, "Confiar").on_click(context.message(Message::Trust(true)));
    Some(keyed(
        "untrusted",
        notice(&off, vec![keyed("allow", allow)], palette),
    ))
}

/// Abrir o arquivo no app ou ver onde ele está.
fn file_items() -> [MenuItem; 2] {
    [
        menus::item("open", glyph::READ, "Abrir arquivo"),
        menus::item("reveal", glyph::OPEN_FOLDER, "Mostrar na pasta"),
    ]
}

pub(super) fn open(file: &str) -> Message {
    links::open(&links::file(file, None));
    Message::Nothing
}

pub(super) fn reveal(file: &str) -> Message {
    super::files::reveal(file);
    Message::Nothing
}

// Skills

pub fn skills(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    rows.extend(state.extensions.problem.as_deref().map(problem));
    for (origin, skills) in state.skill_groups() {
        rows.push(heading(origin, rows.is_empty()));
        rows.extend(skills.into_iter().map(|skill| {
            let key = format!("{:?}:{}", skill.source, skill.name);
            keyed(key, skill_row(state, skill, palette, context))
        }));
    }
    if rows.is_empty() && state.extensions.listing {
        rows.push(waiting("Procurando", palette));
    }
    rows.extend(untrusted(state, palette, context));
    let intro = "Instruções prontas para uma tarefa. Escolha uma ou digite / na mensagem; o Claude também usa as ligadas quando ajudam";
    let empty = "Você ainda não tem skills. Adicione do GitHub ou de uma pasta";
    page(palette, intro, empty, rows)
}

pub fn skill_actions(context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let add = named_button(glyph::ADD, "Adicionar")
        .style(ButtonStyle::Accent)
        .automation_name("Adicionar skill")
        .on_click(context.message(Message::Add(Step::Start)));
    vec![keyed("add-skill", add)]
}

/// Clicar começa uma mensagem com a skill; o botão ao lado muda como ela é usada.
fn skill_row(state: &State, skill: &Skill, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let name = format!("/{}", skill.name);
    let item = format!("skill:{}", skill.id);
    let own = skill.source != SkillSource::Plugin;
    let trouble = state.extensions.trouble(&item).filter(|_| own);
    let title = code_line(&name, palette.primary);
    let about = match trouble {
        Some(trouble) => reason(trouble, palette),
        None => line(&skill.description, CAPTION, palette.secondary),
    };
    let mut side = Vec::new();
    if own && state.extensions.working(&item).is_some() {
        side.push(ring());
    }
    match skill.usage {
        SkillUse::On => {}
        SkillUse::Asked => side.push(status("Só quando você chamar", palette.secondary)),
        SkillUse::Off => side.push(status("Desligada", palette.secondary)),
    }
    let content = Grid::new()
        .height(ROW)
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(12.0)
        .children((described(title, about), controls(side).grid_column(1)));
    // Desligada, ela não pode ser chamada: o clique liga.
    let off = skill.usage == SkillUse::Off;
    let click = context.message(if off {
        Message::SetSkill(skill.id.clone(), skill.source, SkillUse::On)
    } else {
        Message::UseSkill(skill.name.clone())
    });
    let hint = match trouble {
        Some(trouble) => trouble.to_owned(),
        None if off => format!("Clique para ligar. {}", skill.description),
        None => skill.description.clone(),
    };
    let line = row(&name, click, content).tooltip(&hint);
    with_options(line, &name, skill_menu(skill, context), palette)
}

fn skill_menu(skill: &Skill, context: &ViewContext<Chat>) -> Menu {
    let mut items = Vec::new();
    if skill.source != SkillSource::Plugin {
        // Os três jeitos, com a marca no que vale.
        let ways = [
            ("on", "Ligada", SkillUse::On),
            ("asked", "Só quando você chamar", SkillUse::Asked),
            ("off", "Desligada", SkillUse::Off),
        ];
        let ways = ways.map(|(key, name, usage)| MenuItem::item(key, checked(name, skill.usage == usage)));
        items.extend(ways);
        items.push(MenuItem::separator("ways"));
    }
    if !skill.origin.is_empty() {
        let label = format!("Procurar atualização em {}", short_path(&skill.origin, 48));
        items.push(menus::item("update", glyph::UPDATE, &label));
    }
    items.extend(file_items());
    let last = match skill.source {
        SkillSource::User => Some(("remove", glyph::DELETE, "Apagar")),
        SkillSource::Project => Some(("distrust", glyph::SHIELD, "Deixar de confiar nesta pasta")),
        SkillSource::Plugin => None,
    };
    if let Some((key, glyph, label)) = last {
        items.extend([MenuItem::separator("last"), menus::item(key, glyph, label)]);
    }
    let (id, name, source, file) = (
        skill.id.clone(),
        skill.name.clone(),
        skill.source,
        skill.file.clone(),
    );
    Menu::new(
        items,
        context.callback(move |key: Key| {
            let (id, name) = (id.clone(), name.clone());
            match key.as_str() {
                Some("on") => Message::SetSkill(id, source, SkillUse::On),
                Some("asked") => Message::SetSkill(id, source, SkillUse::Asked),
                Some("off") => Message::SetSkill(id, source, SkillUse::Off),
                Some("update") => Message::Add(Step::Update { id, name }),
                Some("open") => open(&file),
                Some("reveal") => reveal(&file),
                Some("distrust") => Message::Trust(false),
                _ => ask(Extension::RemoveSkill(id), &name),
            }
        }),
    )
}

pub(super) fn ask(change: Extension, name: &str) -> Message {
    Message::Ask(Dialog::Remove {
        change,
        name: name.to_owned(),
    })
}

// Plugins

pub fn plugins(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    rows.extend(state.extensions.problem.as_deref().map(problem));
    for (builtin, title) in [(false, "Instalados"), (true, "Do Claude Code")] {
        let group = state.extensions.plugins.iter();
        let mut group = group.filter(|plugin| plugin.builtin == builtin).peekable();
        if group.peek().is_some() {
            rows.push(heading(title, rows.is_empty()));
        }
        rows.extend(group.map(|plugin| {
            let key = format!("{:?}:{}", plugin.scope, plugin.id);
            keyed(key, plugin_row(state, plugin, palette, context))
        }));
    }
    if rows.is_empty() && state.extensions.listing {
        rows.push(waiting("Procurando", palette));
    }
    let intro = "Pacotes que somam skills, agentes, hooks e servidores MCP ao Claude Code. Escolha um para ver o que ele traz";
    let empty = "Nenhum plugin. Adicione um das lojas do Claude Code";
    page(palette, intro, empty, rows)
}

pub fn plugin_actions(context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let add = named_button(glyph::ADD, "Adicionar")
        .style(ButtonStyle::Accent)
        .automation_name("Adicionar plugin")
        .on_click(context.message(Message::Open(Page::Store)));
    vec![keyed("add-plugin", add)]
}

fn plugin_row(state: &State, plugin: &Plugin, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let item = format!("plugin:{}", plugin.id);
    let (id, scope) = (plugin.id.clone(), plugin.scope);
    let mut side = Vec::new();
    if state.extensions.working(&item).is_some() {
        side.push(ring());
    }
    let place = match (scope, plugin.forced) {
        _ if plugin.builtin => "",
        (_, true) => "Ligado pelo projeto",
        (Scope::User, _) => "",
        (Scope::Project, _) => "Do projeto",
        (Scope::Local, _) => "Só nesta pasta",
        (Scope::Other, _) => "Da sua empresa",
    };
    if !place.is_empty() {
        side.push(status(place, palette.secondary));
    }
    let switch = toggle(&plugin.name, plugin.on)
        .is_enabled(scope != Scope::Other)
        .on_toggled(context.callback({
            let id = id.clone();
            move |on: bool| Message::SetPlugin(id.clone(), scope, on)
        }));
    side.push(keyed("switch", switch));
    let about = match state.extensions.trouble(&item) {
        Some(trouble) => reason(trouble, palette),
        None => line(&plugin.description, CAPTION, palette.secondary),
    };
    let hint = state.extensions.trouble(&item).unwrap_or(&plugin.description);
    let title = line(&plugin.name, BODY, palette.primary);
    let view = Message::ViewPlugin(id.clone(), scope);
    let content = entry_with(palette, glyph::PLUGIN, title, about, Grid::new()).height(ROW);
    let mut items = vec![menus::item("view", glyph::VIEW, "Ver o que traz")];
    if !plugin.builtin && scope != Scope::Other {
        // Sem loja, não há onde procurar.
        if !plugin.id.ends_with(LOOSE) {
            items.push(menus::item("update", glyph::UPDATE, "Procurar atualização"));
        }
        items.extend([
            menus::item("reveal", glyph::OPEN_FOLDER, "Mostrar na pasta"),
            MenuItem::separator("last"),
            menus::item("remove", glyph::DELETE, "Remover"),
        ]);
    }
    let (name, folder) = (plugin.name.clone(), plugin.folder.clone());
    let menu = Menu::new(
        items,
        context.callback(move |key: Key| {
            let id = id.clone();
            match key.as_str() {
                Some("view") => Message::ViewPlugin(id, scope),
                Some("update") => Message::Extend(Extension::UpdatePlugin { id, scope }),
                Some("reveal") => reveal(&folder),
                _ => ask(Extension::RemovePlugin { id, scope }, &name),
            }
        }),
    );
    line_with(
        row(&plugin.name, context.message(view), content).tooltip(hint),
        side,
        &plugin.name,
        menu,
        palette,
    )
}

/// Uma linha que abre algo, com os controles e o menu dela à direita, fora do botão.
pub(super) fn line_with(
    row: impl Into<View>,
    mut side: Vec<KeyedView>,
    name: &str,
    menu: Menu,
    palette: &Palette,
) -> View {
    let more = icon_button(glyph::MORE, &format!("Opções de {name}"), palette.secondary).menu(menu);
    side.push(keyed("more", more));
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(12.0)
        .children((
            row.into(),
            controls(side)
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center),
        ))
        .into()
}

/// O que um plugin traz e o que pode executar, antes de ligá-lo.
pub fn plugin_details(plugin: &Plugin, arrived: bool, palette: &Palette) -> StackPanel {
    let wrapped = |content: &str| {
        text(content, BODY, palette.primary)
            .text_wrapping(TextWrapping::Wrap)
            .is_text_selection_enabled(true)
    };
    let mut rows = Vec::new();
    if arrived {
        let hint = "O plugin está desligado. Confira o que ele traz antes de ligar";
        let hint = wrapped(hint).margin(Thickness::new(0.0, 0.0, 0.0, 8.0));
        rows.push(keyed("arrived", hint));
    }
    if !plugin.description.is_empty() {
        rows.push(keyed("description", wrapped(&plugin.description)));
    }
    let store = plugin.id.rsplit_once('@').map(|(_, store)| store);
    if let Some(store) = store.filter(|_| !plugin.builtin) {
        let from = match plugin.version.as_str() {
            "" | "unknown" => format!("Da loja {store}"),
            version => format!("Versão {version}, da loja {store}"),
        };
        rows.push(keyed("from", text(from, CAPTION, palette.secondary)));
    }
    let above = |rows: &Vec<KeyedView>| if rows.is_empty() { 0.0 } else { 8.0 };
    for brought in &plugin.brings {
        rows.push(keyed(
            format!("kind:{}", brought.kind),
            group(&brought.kind, above(&rows)),
        ));
        rows.push(keyed(
            format!("names:{}", brought.kind),
            wrapped(&brought.names.join(", ")),
        ));
    }
    if !plugin.builtin {
        rows.push(keyed("runs", group("O que pode executar", above(&rows))));
        if plugin.runs.is_empty() {
            let nothing = "Nada foi encontrado. As instruções ainda podem pedir que o Claude rode comandos";
            rows.push(keyed("nothing", wrapped(nothing)));
        }
        let runs = plugin.runs.iter();
        rows.extend(runs.map(|run| keyed(format!("run:{run}"), wrapped(run))));
    }
    StackPanel::new().width(480.0).children((ScrollView::new()
        .max_height(400.0)
        .content(StackPanel::new().spacing(4.0).keyed_children(rows)),))
}

// Lojas

/// O campo fica parado em cima enquanto a lista rola.
pub fn store(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let shop = &state.extensions.shop;
    let field = TextBox::new()
        .automation_name("Procurar plugins")
        .placeholder_text("Procurar plugins por nome ou assunto")
        .text(&shop.query)
        .on_text_changed(context.callback(|text: Rc<str>| Message::SearchStore(text.to_string())));
    let field = Border::new()
        .max_width(PAGE)
        .margin(Thickness::new(MARGIN, 0.0, MARGIN, 12.0))
        .content(field);
    let mut rows = Vec::new();
    rows.extend(shop.problem.as_deref().map(problem));
    rows.extend(state.extensions.trouble("store:").map(problem));
    if state.extensions.working("store:").is_some() {
        rows.push(waiting("Adicionando a loja", palette));
    }
    if shop.query.trim().is_empty() && !shop.stores.is_empty() {
        rows.push(heading("Lojas", rows.is_empty()));
        for store in &shop.stores {
            let about = match state.extensions.trouble(&format!("store:{}", store.name)) {
                Some(trouble) => reason(trouble, palette),
                None => line(&store.place, CAPTION, palette.secondary),
            };
            let count = match store.plugins {
                1 => "1 plugin".to_owned(),
                count => format!("{} plugins", thousands(count)),
            };
            let mut side = Vec::new();
            if state
                .extensions
                .working(&format!("store:{}", store.name))
                .is_some()
            {
                side.push(ring());
            }
            side.push(status(&count, palette.secondary));
            let name = store.name.clone();
            let menu = Menu::new(
                [
                    menus::item("update", glyph::UPDATE, "Atualizar a lista"),
                    MenuItem::separator("last"),
                    menus::item("remove", glyph::DELETE, "Remover"),
                ],
                context.callback(move |key: Key| match key.as_str() {
                    Some("update") => Message::Extend(Extension::UpdateStore(name.clone())),
                    _ => ask(Extension::RemoveStore(name.clone()), &name),
                }),
            );
            let title = line(&store.name, BODY, palette.primary);
            let content = Border::new()
                .height(ROW)
                .padding(Thickness::new(8.0, 0.0, 0.0, 0.0))
                .content(entry_with(palette, glyph::STORE, title, about, Grid::new()));
            rows.push(keyed(
                format!("store:{}", store.name),
                line_with(content, side, &store.name, menu, palette),
            ));
        }
        rows.push(heading("Plugins", false));
    }
    rows.extend(shop.items.iter().map(|item| {
        let row = store_row(state, item, palette, context);
        keyed(format!("item:{}", item.id), row)
    }));
    if shop.items.is_empty() && shop.searching {
        rows.push(waiting("Consultando as lojas", palette));
    } else if shop.total > shop.items.len() {
        let more = format!(
            "Mostrando {} de {}. Procure pelo nome ou pelo assunto para ver os outros",
            shop.items.len(),
            thousands(shop.total)
        );
        let more = text(more, CAPTION, palette.secondary).margin(Thickness::xy(8.0, 12.0));
        rows.push(keyed("more", more));
    }
    let empty = if shop.query.trim().is_empty() {
        "Nenhuma loja. Adicione uma pelo repositório, pelo endereço ou pela pasta dela"
    } else {
        "Nenhum plugin encontrado"
    };
    let list = page(palette, "", empty, rows).grid_row(1);
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR])
        .children((field, list))
}

/// Com o ponto dos milhares.
fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut parts = Vec::new();
    let mut end = digits.len();
    while end > 3 {
        parts.insert(0, &digits[end - 3..end]);
        end -= 3;
    }
    parts.insert(0, &digits[..end]);
    parts.join(".")
}

pub fn store_actions(context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let back = named_button(glyph::BACK, "Voltar").on_click(context.message(Message::Open(Page::Plugins)));
    let add = named_button(glyph::STORE, "Adicionar loja")
        .on_click(context.message(Message::Ask(Dialog::Store(String::new()))));
    vec![keyed("back", back), keyed("add-store", add)]
}

fn store_row(state: &State, item: &StoreItem, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let key = format!("plugin:{}", item.id);
    let trouble = state.extensions.trouble(&key);
    let about = match trouble {
        Some(trouble) => reason(trouble, palette),
        None => line(&item.description, CAPTION, palette.secondary),
    };
    let mut side = Vec::new();
    if state.extensions.shop.stores.len() > 1 {
        side.push(keyed(
            "store",
            text(&item.store, CAPTION, palette.secondary).vertical_alignment(VerticalAlignment::Center),
        ));
    }
    if state.extensions.working(&key).is_some() {
        side.push(ring());
        side.push(status("Instalando", palette.secondary));
    } else if item.installed {
        side.push(status("Instalado", palette.secondary));
    } else {
        let install = named_button(glyph::DOWNLOAD, "Instalar")
            .automation_name(format!("Instalar {}", item.name))
            .on_click(context.message(Message::Extend(Extension::InstallPlugin(item.id.clone()))));
        side.push(keyed("install", install));
    }
    let title = line(&item.name, BODY, palette.primary);
    let content = entry_with(palette, glyph::PLUGIN, title, about, controls(side));
    Border::new()
        .height(ROW)
        .padding(Thickness::xy(8.0, 0.0))
        .content(content)
        .tooltip(trouble.unwrap_or(&item.description))
}

// Agentes

pub fn agents(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let mut rows = Vec::new();
    rows.extend(state.extensions.problem.as_deref().map(problem));
    for (origin, agents) in state.agent_groups() {
        rows.push(heading(origin, rows.is_empty()));
        rows.extend(agents.into_iter().map(|agent| {
            let row = agent_row(state, agent, palette, context);
            keyed(format!("agent:{}", agent.file), row)
        }));
    }
    let builtin = state.builtin_agents();
    if !builtin.is_empty() {
        rows.push(heading("Do Claude Code", rows.is_empty()));
        rows.extend(builtin.into_iter().map(|agent| {
            let title = line(&agent.name, BODY, palette.primary);
            let content = entry(palette, glyph::AGENT, title, &agent.description, "");
            let row = Border::new()
                .height(ROW)
                .padding(Thickness::new(8.0, 0.0, 0.0, 0.0))
                .content(content)
                .tooltip(&agent.description);
            keyed(format!("builtin:{}", agent.name), row)
        }));
    }
    if rows.is_empty() && state.extensions.listing {
        rows.push(waiting("Procurando", palette));
    }
    rows.extend(untrusted(state, palette, context));
    let intro =
        "Ajudantes a quem o Claude passa uma parte do trabalho. Escolha um para ler as instruções dele";
    let empty = "Nenhum agente. Peça um ao Claude, dizendo o que ele deve fazer";
    page(palette, intro, empty, rows)
}

pub fn agent_actions(context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let create = named_button(glyph::ADD, "Criar com o Claude")
        .style(ButtonStyle::Accent)
        .on_click(context.message(Message::DraftAgent));
    vec![keyed("create-agent", create)]
}

fn agent_row(state: &State, agent: &AgentFile, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let trouble = state.extensions.trouble(&format!("agent:{}", agent.file));
    let about = match trouble {
        Some(trouble) => reason(trouble, palette),
        None => line(&agent.description, CAPTION, palette.secondary),
    };
    let model = agent.model.as_deref().map(super::settings::capitalize);
    let model = text(model.unwrap_or_default(), CAPTION, palette.secondary);
    let title = line(&agent.name, BODY, palette.primary);
    let content = entry_with(palette, glyph::AGENT, title, about, model).height(ROW);
    let file = agent.file.clone();
    let click = Callback::new(move |()| links::open(&links::file(&file, None)));
    let mut items = file_items().to_vec();
    if agent.source != SkillSource::Plugin {
        items.extend([
            MenuItem::separator("last"),
            menus::item("remove", glyph::DELETE, "Apagar"),
        ]);
    }
    let (name, file) = (agent.name.clone(), agent.file.clone());
    let menu = Menu::new(
        items,
        context.callback(move |key: Key| match key.as_str() {
            Some("open") => open(&file),
            Some("reveal") => reveal(&file),
            _ => ask(Extension::RemoveAgent(file.clone()), &name),
        }),
    );
    let hint = trouble.unwrap_or(&agent.description);
    let line = row(&agent.name, click, content).tooltip(hint);
    with_options(line, &agent.name, menu, palette)
}

// Servidores MCP

pub fn servers(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let extensions = &state.extensions;
    let mut rows = Vec::new();
    rows.extend(extensions.servers_problem.as_deref().map(problem));
    if let Some(form) = &extensions.saving {
        rows.push(waiting(&format!("Salvando {}", form.name.trim()), palette));
    }
    let title = |server: &Server| match (server.scope, &server.plugin) {
        (_, Some(_)) => "De plugins ligados",
        (Scope::User | Scope::Local, _) => "Seus",
        (Scope::Project, _) => "Do projeto",
        (Scope::Other, _) => "Da sua conta ou da sua empresa",
    };
    for wanted in [
        "Seus",
        "Do projeto",
        "De plugins ligados",
        "Da sua conta ou da sua empresa",
    ] {
        let group = extensions.servers.iter();
        let mut group = group.filter(|server| title(server) == wanted).peekable();
        if group.peek().is_some() {
            rows.push(heading(wanted, rows.is_empty()));
        }
        rows.extend(group.map(|server| {
            let key = format!("server:{:?}:{}", server.scope, server.name);
            keyed(key, server_row(state, server, palette, context))
        }));
    }
    if rows.is_empty() && extensions.linking {
        rows.push(waiting("Procurando", palette));
    }
    rows.extend(untrusted(state, palette, context));
    let folder = folder_name(&state.work_dir);
    let intro = "Programas e serviços que dão ferramentas ao Claude, como acesso a um banco de dados";
    let intro = if folder.is_empty() {
        format!("{intro}. Para ligar e desligar, escolha antes uma pasta")
    } else {
        format!("{intro}. O botão liga e desliga só em {folder}")
    };
    let empty = "Nenhum servidor. Adicione um pelo comando que o inicia ou pelo endereço dele";
    page(palette, &intro, empty, rows)
}

pub fn server_actions(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let check = icon_button(glyph::REFRESH, "Verificar de novo", palette.primary)
        .is_enabled(!state.extensions.linking)
        .on_click(context.message(Message::Open(Page::Servers)))
        .tooltip("Verificar de novo");
    let add = named_button(glyph::ADD, "Adicionar")
        .style(ButtonStyle::Accent)
        .automation_name("Adicionar servidor")
        .is_enabled(state.extensions.saving.is_none())
        .on_click(context.message(Message::NewServer));
    vec![keyed("check", check), keyed("add-server", add)]
}

fn server_row(state: &State, server: &Server, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let item = format!("server:{}", server.name);
    let working = state.extensions.working(&item);
    let logging = matches!(working, Some(Extension::Login(_)));
    // "plugin:kit:banco" já está no grupo dos plugins.
    let name = server.name.rsplit(':').next().unwrap_or(&server.name);
    let trouble = state.extensions.trouble(&item);
    let trouble = trouble.or(match server.stage {
        ServerStage::Failed => Some(server.problem.as_deref().unwrap_or("O servidor não respondeu")),
        _ => None,
    });
    let place = match (&server.plugin, server.scope) {
        (Some(plugin), _) => format!("{plugin}: {}", server.address),
        (None, Scope::Local) => format!("Só nesta pasta: {}", server.address),
        _ => server.address.clone(),
    };
    let about = match trouble {
        Some(trouble) => reason(trouble, palette),
        None => line(&place, CAPTION, palette.secondary),
    };
    let button = |glyph, label: &str, message: Message| {
        let button = named_button(glyph, label)
            .automation_name(format!("{label}: {name}"))
            .on_click(context.message(message));
        keyed(label, button)
    };
    let mut side = Vec::new();
    if working.is_some() || server.stage == ServerStage::Connecting {
        side.push(ring());
    }
    if logging {
        side.push(status("Continue no navegador", palette.secondary));
        let stop = Message::StopLogin(server.name.clone());
        side.push(button(glyph::CLOSE, "Cancelar", stop));
    } else {
        let tools = match server.tools {
            1 => "1 ferramenta".to_owned(),
            count => format!("{count} ferramentas"),
        };
        side.push(match server.stage {
            ServerStage::Connecting => status("Conectando", palette.secondary),
            ServerStage::Connected => status(&format!("Conectado, {tools}"), palette.added),
            ServerStage::Failed => status("Não conectou", palette.removed),
            ServerStage::NeedsLogin => status("Precisa de login", palette.caution),
            ServerStage::Off => status("Desligado", palette.secondary),
        });
        let change = match server.stage {
            ServerStage::NeedsLogin => Some((glyph::PERSON, "Entrar", Extension::Login(server.name.clone()))),
            ServerStage::Failed => Some((
                glyph::REFRESH,
                "Religar",
                Extension::Reconnect(server.name.clone()),
            )),
            _ => None,
        };
        if let Some((glyph, label, change)) = change.filter(|_| working.is_none()) {
            side.push(button(glyph, label, Message::Extend(change)));
        }
    }
    if !state.work_dir.is_empty() {
        let switch = toggle(name, server.stage != ServerStage::Off).on_toggled(context.callback({
            let name = server.name.clone();
            move |on: bool| Message::SetServer(name.clone(), on)
        }));
        side.push(keyed("switch", switch));
    }
    let mut items = Vec::new();
    if server.stage != ServerStage::Off {
        items.push(menus::item("reconnect", glyph::REFRESH, "Religar"));
    }
    if server.remote {
        items.push(menus::item("login", glyph::PERSON, "Entrar com uma conta"));
    }
    let own = matches!(server.scope, Scope::User | Scope::Local);
    if own {
        items.push(menus::item("edit", glyph::EDIT, "Editar"));
    }
    if own || server.scope == Scope::Project {
        if !items.is_empty() {
            items.push(MenuItem::separator("last"));
        }
        items.push(menus::item("remove", glyph::DELETE, "Remover"));
    }
    let title = line(name, BODY, palette.primary);
    let content = Border::new()
        .height(ROW)
        .padding(Thickness::new(8.0, 0.0, 0.0, 0.0))
        .content(entry_with(palette, glyph::SERVER, title, about, Grid::new()))
        .tooltip(trouble.unwrap_or(&place));
    let (id, scope, short) = (server.name.clone(), server.scope, name.to_owned());
    let menu = Menu::new(
        items,
        context.callback(move |key: Key| {
            let name = id.clone();
            match key.as_str() {
                Some("reconnect") => Message::Extend(Extension::Reconnect(name)),
                Some("login") => Message::Extend(Extension::Login(name)),
                Some("edit") => Message::EditServer(name, scope),
                _ => ask(Extension::RemoveServer { name, scope }, &short),
            }
        }),
    );
    line_with(content, side, name, menu, palette)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_numbers_have_separators() {
        for (count, expected) in [(7, "7"), (999, "999"), (1000, "1.000"), (1_234_567, "1.234.567")] {
            assert_eq!(thousands(count), expected);
        }
    }
}
