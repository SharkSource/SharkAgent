//! As seções Permissões e Memória dos ajustes, e o editor dos textos que o Claude lê.

use super::chat::change_block;
use super::extensions::{ask, line_with, open, problem, reason, reveal, ring, status, untrusted, waiting};
use super::library::{entry_with, heading, notice, page, with_options};
use super::theme::{
    BODY, CAPTION, MARGIN, PAGE, Palette, ROW, glyph, line, mono, named_button, row, switch as toggle, text,
};
use super::{Chat, Message};
use crate::agent::rules::{RuleForm, RuleKind, describe};
use crate::menus;
use crate::protocol::{Effect, Extension, ExtraFolder, Hook, MemoryFile, MemoryKind, Rule, Scope, Subject};
use crate::state::{Page, State, Writing, folder_name};
use std::rc::Rc;
use windows_reactor::*;

/// O que o Claude Code recomenda para um `CLAUDE.md`.
const MOST_LINES: usize = 200;
/// Quantos trechos de uma comparação mostrar.
const MOST_BLOCKS: usize = 200;

fn place_name(scope: Scope) -> &'static str {
    match scope {
        Scope::User => "Todas as pastas",
        Scope::Local => "Só você, nesta pasta",
        Scope::Project => "Projeto",
        Scope::Other => "Sua empresa",
    }
}

/// O que não deu certo, em um aviso só.
fn joined(troubles: &[&str]) -> Option<KeyedView> {
    (!troubles.is_empty()).then(|| problem(&troubles.join("\n")))
}

// Permissões

pub fn rules(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let extensions = &state.extensions;
    let book = &extensions.book;
    let mut rows = Vec::new();
    let mut troubles: Vec<_> = extensions.book_problem.as_deref().into_iter().collect();
    troubles.extend(extensions.troubles("rule:"));
    troubles.extend(extensions.troubles("folder:"));
    rows.extend(joined(&troubles));
    for (effect, rules) in state.rule_groups() {
        let title = match effect {
            Effect::Deny => "Negadas",
            Effect::Ask => "Perguntar sempre",
            Effect::Allow => "Permitidas",
        };
        rows.push(heading(title, rows.is_empty()));
        rows.extend(rules.into_iter().map(|rule| {
            let key = format!("rule:{:?}:{}:{}", rule.scope, rule.effect.word(), rule.text);
            keyed(key, rule_row(state, rule, palette, context))
        }));
    }
    if !book.folders.is_empty() {
        rows.push(heading("Pastas extras", rows.is_empty()));
        rows.extend(book.folders.iter().map(|extra| {
            let key = format!("folder:{:?}:{}", extra.scope, extra.folder);
            keyed(key, folder_row(extra, palette, context))
        }));
    }
    if !book.hooks.is_empty() {
        rows.push(heading("Hooks", rows.is_empty()));
        if book.hooks_off {
            let off = "Todos os hooks estão desligados pelo campo disableAllHooks das configurações";
            let off = text(off, CAPTION, palette.caution).margin(Thickness::new(8.0, 0.0, 8.0, 4.0));
            rows.push(keyed("hooks-off", off));
        }
        rows.extend(
            book.hooks
                .iter()
                .enumerate()
                .map(|(index, hook)| keyed(format!("hook:{index}"), hook_row(hook, palette, context))),
        );
    }
    if rows.is_empty() && extensions.reading {
        rows.push(waiting("Procurando", palette));
    }
    rows.extend(untrusted(state, palette, context));
    let intro = "O que o Claude pode fazer sem perguntar, o que ele sempre pergunta e o que ele nunca faz. Uma regra negada ganha das outras";
    let empty = "Nenhuma regra. O Claude pergunta conforme o modo da conversa";
    page(palette, intro, empty, rows)
}

pub fn rule_actions(state: &State, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let free = !state.extensions.is_changing(Subject::Rules);
    let folder = named_button(glyph::FOLDER, "Pasta extra")
        .automation_name("Adicionar pasta extra")
        .is_enabled(free)
        .on_click(context.message(Message::PickExtra));
    let add = named_button(glyph::ADD, "Adicionar")
        .style(ButtonStyle::Accent)
        .automation_name("Adicionar regra")
        .is_enabled(free)
        .on_click(context.message(Message::NewRule));
    vec![keyed("add-folder", folder), keyed("add-rule", add)]
}

fn rule_glyph(rule: &str) -> &'static str {
    let tool = rule.split('(').next().unwrap_or(rule);
    match tool {
        "Bash" | "PowerShell" => glyph::RUN,
        "Read" | "Glob" | "Grep" => glyph::READ,
        "Edit" | "Write" | "NotebookEdit" => glyph::EDIT,
        "WebFetch" | "WebSearch" => glyph::WEB,
        "Agent" | "Task" => glyph::AGENT,
        "Skill" => glyph::LIBRARY,
        tool if tool.starts_with("mcp__") => glyph::SERVER,
        _ => glyph::OTHER,
    }
}

fn side(state: &State, item: &str, place: &str, palette: &Palette) -> StackPanel {
    let working = state.extensions.working(item).is_some();
    let mut parts = Vec::new();
    if working {
        parts.push(ring());
    }
    parts.push(status(place, palette.secondary));
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(16.0)
        .keyed_children(parts)
}

fn rule_row(state: &State, rule: &Rule, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let name = describe(&rule.text);
    let ignored = crate::agent::rules::problem(&rule.text, rule.effect);
    let about = match ignored {
        Some(why) => reason(&format!("Sem efeito: {}. {why}", rule.text), palette),
        None => line(&rule.text, CAPTION, palette.secondary),
    };
    let item = Extension::RemoveRule(rule.clone()).item();
    let title = line(&name, BODY, palette.primary);
    let side = side(state, &item, place_name(rule.scope), palette);
    let content = entry_with(palette, rule_glyph(&rule.text), title, about, side).height(ROW);
    let hint = ignored.map_or_else(|| rule.text.clone(), |why| format!("{}\n{why}", rule.text));
    if rule.scope == Scope::Other {
        return Border::new()
            .height(ROW)
            .padding(Thickness::xy(8.0, 0.0))
            .content(content)
            .tooltip(hint);
    }
    let edit = context.message(Message::EditRule(rule.clone()));
    let items = [
        menus::item("edit", glyph::EDIT, "Editar"),
        MenuItem::separator("last"),
        menus::item("remove", glyph::DELETE, "Apagar"),
    ];
    let (rule, said) = (rule.clone(), name.clone());
    let menu = Menu::new(
        items,
        context.callback(move |key: Key| match key.as_str() {
            Some("edit") => Message::EditRule(rule.clone()),
            _ => ask(Extension::RemoveRule(rule.clone()), &said),
        }),
    );
    with_options(row(&name, edit, content).tooltip(hint), &name, menu, palette).into()
}

fn folder_row(extra: &ExtraFolder, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let title = line(&extra.folder, BODY, palette.primary);
    let about = "O Claude também trabalha nesta pasta";
    let about = line(about, CAPTION, palette.secondary);
    let side = vec![status(place_name(extra.scope), palette.secondary)];
    let content = Border::new()
        .height(ROW)
        .padding(Thickness::new(8.0, 0.0, 0.0, 0.0))
        .content(entry_with(palette, glyph::FOLDER, title, about, Grid::new()));
    if extra.scope == Scope::Other {
        return content.into();
    }
    let name = extra.folder.clone();
    let gone = extra.clone();
    let menu = Menu::new(
        [menus::item("remove", glyph::DELETE, "Remover")],
        context.callback(move |_: Key| ask(Extension::RemoveFolder(gone.clone()), &gone.folder)),
    );
    line_with(content, side, &name, menu, palette)
}

fn hook_row(hook: &Hook, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let when = match hook.event.as_str() {
        "PreToolUse" => "Antes de uma ação",
        "PostToolUse" => "Depois de uma ação",
        "PostToolUseFailure" => "Quando uma ação falha",
        "PermissionRequest" => "Ao pedir permissão",
        "UserPromptSubmit" => "Ao enviar uma mensagem",
        "SessionStart" => "Ao começar a conversa",
        "SessionEnd" => "Ao fechar a conversa",
        "Stop" => "Ao terminar a resposta",
        "SubagentStart" => "Ao começar um subagente",
        "SubagentStop" => "Ao terminar um subagente",
        "PreCompact" => "Antes de resumir a conversa",
        "Notification" => "Ao avisar o usuário",
        event => event,
    };
    let name = match hook.matcher.as_str() {
        "" | "*" => when.to_owned(),
        matcher => format!("{when}: {matcher}"),
    };
    let title = line(&name, BODY, palette.primary);
    let about = line(&hook.runs, CAPTION, palette.secondary);
    let content = Border::new()
        .height(ROW)
        .padding(Thickness::new(8.0, 0.0, 0.0, 0.0))
        .content(entry_with(palette, glyph::BOLT, title, about, Grid::new()))
        .tooltip(&hook.runs);
    let side = vec![status(place_name(hook.scope), palette.secondary)];
    if hook.file.is_empty() {
        return content;
    }
    let file = hook.file.clone();
    let menu = Menu::new(
        [
            menus::item("open", glyph::READ, "Abrir arquivo"),
            menus::item("reveal", glyph::OPEN_FOLDER, "Mostrar na pasta"),
        ],
        context.callback(move |key: Key| match key.as_str() {
            Some("open") => open(&file),
            _ => reveal(&file),
        }),
    );
    line_with(content, side, &name, menu, palette)
}

const EFFECTS: [(Effect, &str); 3] = [
    (Effect::Allow, "Permitir sem perguntar"),
    (Effect::Ask, "Perguntar sempre"),
    (Effect::Deny, "Negar"),
];

/// O lugar da posição informada na lista de `place_box`.
pub const PLACES: [Scope; 3] = [Scope::User, Scope::Local, Scope::Project];

pub fn effect_at(index: usize) -> Effect {
    EFFECTS[index.min(EFFECTS.len() - 1)].0
}

/// Onde algo vale. Sem uma pasta em que o usuário confie, só há um lugar.
fn place_box(scope: Scope, state: &State, context: &ViewContext<Chat>) -> Option<KeyedView> {
    if !state.trusts_work_dir() {
        return None;
    }
    let folder = folder_name(&state.work_dir);
    let place = ComboBox::new()
        .automation_name("Onde vale")
        .header("Onde vale")
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .items_source([
            "Em todas as pastas".to_owned(),
            format!("Só para você, em {folder}"),
            format!("Para todos do projeto {folder}"),
        ])
        .selected_index(PLACES.iter().position(|place| *place == scope))
        .on_selection_changed(context.callback(Message::RulePlace));
    Some(keyed("place", place))
}

pub fn rule_form(
    form: &RuleForm,
    state: &State,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> StackPanel {
    let mut rows = vec![keyed(
        "effect",
        ComboBox::new()
            .automation_name("O que fazer")
            .header("O que fazer")
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .items_source(EFFECTS.map(|(_, name)| name))
            .selected_index(EFFECTS.iter().position(|(effect, _)| *effect == form.effect))
            .on_selection_changed(context.callback(Message::RuleEffect)),
    )];
    let kinds = [
        "Rodar um comando",
        "Ler arquivos",
        "Alterar arquivos",
        "Abrir um site",
        "Usar um servidor MCP",
        "Outra, escrita à mão",
    ];
    rows.push(keyed(
        "kind",
        ComboBox::new()
            .automation_name("Ação")
            .header("Ação")
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .items_source(kinds)
            .selected_index(RuleKind::ALL.iter().position(|kind| *kind == form.kind))
            .on_selection_changed(context.callback(Message::RuleKind)),
    ));
    let (field, example, whole) = match form.kind {
        RuleKind::Command => ("Comando", "npm test", "Aceitar o que vier depois dele"),
        RuleKind::Read | RuleKind::Edit => (
            "Arquivo ou pasta",
            r"src ou D:\Fotos",
            "É uma pasta, com tudo o que há nela",
        ),
        RuleKind::Site => ("Site", "exemplo.com", ""),
        RuleKind::Server => ("Servidor", "github ou github/create_issue", ""),
        RuleKind::Written => ("Regra", "Skill(revisar)", ""),
    };
    // O campo entra na chave: cada tipo tem o seu texto.
    rows.push(keyed(
        field,
        TextBox::new()
            .automation_name(field)
            .header(field)
            .placeholder_text(example)
            .text(&form.text)
            .on_text_changed(context.callback(|text: Rc<str>| Message::FormName(text.to_string()))),
    ));
    if !whole.is_empty() {
        let check = CheckBox::new()
            .content(whole)
            .is_checked(Some(form.whole))
            .on_is_checked_changed(context.callback(|on: Option<bool>| Message::RuleWhole(on == Some(true))));
        rows.push(keyed(whole, check));
    }
    rows.extend(place_box(form.scope, state, context));
    if let Ok(texts) = form.texts() {
        let shown = StackPanel::new().spacing(4.0).children((
            text("Será gravado no Claude Code", CAPTION, palette.secondary),
            mono(texts.join("\n"), palette.primary).text_wrapping(TextWrapping::Wrap),
        ));
        rows.push(keyed("shown", shown));
    }
    // Com o campo ainda vazio, apontar o que falta seria cedo demais.
    if let Some(problem) = state.rule_problem(form).filter(|_| !form.text.trim().is_empty()) {
        let problem = text(problem, CAPTION, palette.removed).text_wrapping(TextWrapping::Wrap);
        rows.push(keyed("problem", problem));
    }
    StackPanel::new().spacing(16.0).width(440.0).keyed_children(rows)
}

pub fn folder_form(
    extra: &ExtraFolder,
    state: &State,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> StackPanel {
    let about = "O Claude passa a ler e alterar esta pasta como se fosse do projeto";
    let mut rows = vec![
        keyed(
            "folder",
            text(&extra.folder, BODY, palette.primary)
                .text_wrapping(TextWrapping::Wrap)
                .font_weight(FontWeight::SEMI_BOLD),
        ),
        keyed(
            "about",
            text(about, BODY, palette.primary).text_wrapping(TextWrapping::Wrap),
        ),
    ];
    rows.extend(place_box(extra.scope, state, context));
    StackPanel::new().spacing(16.0).width(440.0).keyed_children(rows)
}

// Memória

pub fn memory(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let extensions = &state.extensions;
    let mut rows = Vec::new();
    let mut troubles = extensions.troubles("memory:");
    troubles.extend(extensions.troubles("notes:"));
    rows.extend(joined(&troubles));
    if let Some(writing) = state.unsaved() {
        let message = format!("Há mudanças que você não salvou em {}", writing.name);
        let resume =
            named_button(glyph::EDIT, "Continuar").on_click(context.message(Message::Open(Page::Write)));
        let discard =
            named_button(glyph::DELETE, "Descartar").on_click(context.message(Message::DiscardText));
        let actions = vec![keyed("resume", resume), keyed("discard", discard)];
        let notice = notice(&message, actions, palette).margin(Thickness::new(8.0, 0.0, 8.0, 8.0));
        rows.push(keyed("unsaved", notice));
    }
    let groups: [(&str, &[MemoryKind]); 3] = [
        ("Em todas as pastas", &[MemoryKind::Company, MemoryKind::User]),
        ("Do projeto", &[MemoryKind::Project]),
        ("Só suas, neste projeto", &[MemoryKind::Local]),
    ];
    for (title, kinds) in groups {
        let files = state.memory_files(kinds);
        if !files.is_empty() {
            rows.push(heading(title, rows.is_empty()));
        }
        rows.extend(files.into_iter().map(|file| {
            let key = format!("file:{}", file.file);
            keyed(key, memory_row(state, file, palette, context))
        }));
    }
    let notes = &state.memory().notes;
    if !notes.folder.is_empty() {
        rows.push(heading("Anotações do Claude", rows.is_empty()));
        rows.push(keyed("notes", notes_row(state, palette, context)));
        let files = state.memory_files(&[MemoryKind::Note]);
        rows.extend(files.into_iter().map(|file| {
            let key = format!("file:{}", file.file);
            keyed(key, memory_row(state, file, palette, context))
        }));
    }
    if rows.is_empty() && extensions.reading {
        rows.push(waiting("Procurando", palette));
    }
    rows.extend(untrusted(state, palette, context));
    let intro = "Textos que o Claude lê no começo de cada conversa, como as regras do seu projeto. Valem também no terminal";
    page(palette, intro, "Nenhuma instrução", rows)
}

/// Liga e desliga as anotações, em todas as pastas.
fn notes_row(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let notes = &state.memory().notes;
    let name = "Anotar o que aprende";
    let about = match &notes.decided {
        Some(who) => who.clone(),
        None => {
            "O Claude guarda decisões e preferências suas para as próximas conversas, só neste computador"
                .to_owned()
        }
    };
    let mut parts = Vec::new();
    if state.extensions.working("notes:").is_some() {
        parts.push(ring());
    }
    let switch = toggle(name, notes.on)
        .is_enabled(notes.decided.is_none())
        .on_toggled(context.callback(Message::SetNotes));
    parts.push(keyed("switch", switch));
    let folder = notes.folder.clone();
    let menu = Menu::new(
        [menus::item("reveal", glyph::OPEN_FOLDER, "Mostrar na pasta")],
        context.callback(move |_: Key| reveal(&folder)),
    );
    let title = line(name, BODY, palette.primary);
    let content = Border::new()
        .height(ROW)
        .padding(Thickness::new(8.0, 0.0, 0.0, 0.0))
        .content(entry_with(
            palette,
            glyph::EDIT,
            title,
            line(&about, CAPTION, palette.secondary),
            Grid::new(),
        ))
        .tooltip(about);
    line_with(content, parts, name, menu, palette)
}

fn memory_row(state: &State, file: &MemoryFile, palette: &Palette, context: &ViewContext<Chat>) -> View {
    let count = match file.lines {
        1 => "1 linha".to_owned(),
        count => format!("{count} linhas"),
    };
    let long = file.kind != MemoryKind::Note && file.lines > MOST_LINES;
    let about = if !file.exists {
        match file.kind {
            MemoryKind::User => "Ainda não existe. Suas preferências, em qualquer pasta",
            MemoryKind::Local => "Ainda não existe. Não deve ir para o git",
            _ => "Ainda não existe. Como o projeto funciona, para quem trabalhar nele",
        }
        .to_owned()
    } else if !file.only.is_empty() {
        format!("Só com os arquivos {}", file.only)
    } else if long {
        format!("Com mais de {MOST_LINES} linhas, o Claude segue menos o que está escrito")
    } else if !file.description.is_empty() {
        file.description.clone()
    } else {
        match file.kind {
            MemoryKind::Company => "Definido pela sua empresa",
            MemoryKind::Note if file.name == "MEMORY.md" => "O índice das anotações, lido em toda conversa",
            MemoryKind::Note => "Lido quando o assunto aparece",
            _ => "Lido em toda conversa",
        }
        .to_owned()
    };
    let title = line(&file.name, BODY, palette.primary);
    let color = if long { palette.caution } else { palette.secondary };
    let about = line(&about, CAPTION, color);
    let item = Extension::RemoveMemory(file.file.clone()).item();
    if !file.exists {
        let create = named_button(glyph::ADD, "Criar")
            .automation_name(format!("Criar {}", file.name))
            .on_click(context.message(Message::OpenText(file.file.clone(), file.name.clone())));
        return Border::new()
            .height(ROW)
            .padding(Thickness::xy(8.0, 0.0))
            .content(entry_with(palette, glyph::CREATE, title, about, create))
            .tooltip(&file.file);
    }
    let side = side(state, &item, &count, palette);
    let content = entry_with(palette, glyph::READ, title, about, side).height(ROW);
    let own = file.kind != MemoryKind::Company;
    let click = if own {
        context.message(Message::OpenText(file.file.clone(), file.name.clone()))
    } else {
        let file = file.file.clone();
        Callback::new(move |()| _ = open(&file))
    };
    let mut items = vec![menus::item("reveal", glyph::OPEN_FOLDER, "Mostrar na pasta")];
    if own {
        items.insert(0, menus::item("edit", glyph::EDIT, "Editar"));
        items.extend([
            MenuItem::separator("last"),
            menus::item("remove", glyph::DELETE, "Apagar"),
        ]);
    }
    let (path, name) = (file.file.clone(), file.name.clone());
    let menu = Menu::new(
        items,
        context.callback(move |key: Key| match key.as_str() {
            Some("edit") => Message::OpenText(path.clone(), name.clone()),
            Some("reveal") => reveal(&path),
            _ => ask(Extension::RemoveMemory(path.clone()), &name),
        }),
    );
    let line = row(&file.name, click, content).tooltip(&file.file);
    with_options(line, &file.name, menu, palette).into()
}

// Editor

pub fn write_actions(writing: &Writing, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let back = named_button(glyph::BACK, "Voltar").on_click(context.message(Message::Open(Page::Memory)));
    let ready = writing.is_changed() && !writing.saving && writing.clash.is_none();
    let save = named_button(glyph::DONE, "Salvar")
        .style(ButtonStyle::Accent)
        .is_enabled(ready)
        .on_click(context.message(Message::SaveText))
        .tooltip("Salvar (Ctrl+S)");
    vec![keyed("back", back), keyed("save", save)]
}

pub fn write(
    writing: &Writing,
    palette: &Palette,
    field: &ElementRef<TextBox>,
    context: &ViewContext<Chat>,
) -> Grid {
    let place = if writing.is_new() {
        format!("Arquivo novo em {}", writing.file)
    } else {
        writing.file.clone()
    };
    let place = line(&place, CAPTION, palette.secondary)
        .margin(Thickness::new(0.0, 0.0, 0.0, 12.0))
        .tooltip(&writing.file);
    let body: KeyedView = match &writing.clash {
        Some(clash) => {
            let message = if clash.is_gone() {
                "O arquivo foi apagado enquanto você escrevia"
            } else {
                "O arquivo mudou no disco enquanto você escrevia. Abaixo, o que muda se ficar a sua versão"
            };
            let button = |glyph, name: &str, message| {
                keyed(name, named_button(glyph, name).on_click(context.message(message)))
            };
            let theirs = if clash.is_gone() {
                "Deixar apagado"
            } else {
                "Ficar com a do disco"
            };
            let actions = StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.0)
                .margin(Thickness::xy(0.0, 12.0))
                .keyed_children([
                    button(glyph::DONE, "Salvar a minha", Message::KeepMine),
                    button(glyph::UNDO, theirs, Message::KeepTheirs),
                    button(glyph::EDIT, "Continuar escrevendo", Message::KeepWriting),
                ]);
            let blocks = clash.blocks.iter().take(MOST_BLOCKS).enumerate();
            let blocks = blocks.map(|(index, block)| keyed(index, change_block(block, palette)));
            let blocks = ScrollView::new()
                .grid_row(2)
                .content(StackPanel::new().keyed_children(blocks));
            let content = Grid::new()
                .rows([GridLength::Auto, GridLength::Auto, GridLength::STAR])
                .children((
                    text(message, BODY, palette.primary).text_wrapping(TextWrapping::Wrap),
                    actions.grid_row(1),
                    blocks,
                ));
            keyed("clash", content.grid_row(1))
        }
        None => {
            let field = TextBox::new()
                .element_ref(field)
                .automation_name(format!("Texto de {}", writing.name))
                .placeholder_text("Escreva em frases curtas o que o Claude deve saber ou fazer sempre")
                .accepts_return(true)
                .text_wrapping(TextWrapping::Wrap)
                .vertical_alignment(VerticalAlignment::Stretch)
                .text(&writing.text)
                .on_text_changed(context.callback(|text: Rc<str>| Message::WriteText(text.to_string())));
            keyed(writing.file.as_str(), field.grid_row(1))
        }
    };
    Grid::new()
        .rows([GridLength::Auto, GridLength::STAR])
        .max_width(PAGE)
        .margin(Thickness::new(MARGIN, 0.0, MARGIN, 24.0))
        .keyed_children([keyed("place", place), body])
}
