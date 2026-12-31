//! As regras de permissão, as pastas extras e os hooks do Claude Code. Ele não tem um comando para
//! mudar as regras: o app mexe só nas listas delas, e o resto do arquivo fica como estava.

use super::config::Paths;
use super::fields::{Fields, files};
use crate::protocol::{Effect, ExtraFolder, Hook, Rule, RuleBook, Scope};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const PERMISSIONS: &str = "permissions";
const FOLDERS: &str = "additionalDirectories";

/// O que vale em uma pasta. `company` é o que o Agent SDK diz das configurações da empresa. Devolve
/// também o que não pôde ser lido.
pub fn read(paths: &Paths, work_dir: &Path, company: &Value) -> (RuleBook, Option<String>) {
    let mut book = RuleBook::default();
    let mut problems = Vec::new();
    let sources = company["sources"].as_array().into_iter().flatten();
    for source in sources.filter(|source| source["source"] == "managed") {
        collect(&source["settings"], Scope::Other, "", &mut book);
    }
    for (scope, file) in files(paths, work_dir) {
        match Fields::read(&file) {
            Ok(fields) => {
                let mut settings = json!({});
                for name in [PERMISSIONS, "hooks", "disableAllHooks"] {
                    settings[name] = fields.get(name).unwrap_or_default();
                }
                collect(&settings, scope, &file.display().to_string(), &mut book);
            }
            Err(error) => problems.push(format!("{error:#}: {}", file.display())),
        }
    }
    (book, (!problems.is_empty()).then(|| problems.join("\n")))
}

fn collect(settings: &Value, scope: Scope, file: &str, book: &mut RuleBook) {
    let texts = |list: &Value| -> Vec<String> {
        let list = list.as_array().into_iter().flatten();
        list.filter_map(Value::as_str).map(str::to_owned).collect()
    };
    let permissions = &settings[PERMISSIONS];
    for effect in Effect::ALL {
        let rules = texts(&permissions[effect.word()]).into_iter();
        book.rules.extend(rules.map(|text| Rule { effect, text, scope }));
    }
    let folders = texts(&permissions[FOLDERS]).into_iter();
    book.folders
        .extend(folders.map(|folder| ExtraFolder { folder, scope }));
    book.hooks_off |= settings["disableAllHooks"] == true;
    for (event, groups) in settings["hooks"].as_object().into_iter().flatten() {
        for group in groups.as_array().into_iter().flatten() {
            for hook in group["hooks"].as_array().into_iter().flatten() {
                let mut runs = ["command", "url", "prompt"].iter();
                let runs = runs.find_map(|field| hook[field].as_str());
                book.hooks.push(Hook {
                    event: event.clone(),
                    matcher: group["matcher"].as_str().unwrap_or_default().to_owned(),
                    runs: runs.unwrap_or("um programa").to_owned(),
                    scope,
                    file: file.to_owned(),
                });
            }
        }
    }
}

/// O arquivo em que se grava o que vale em um lugar.
fn file_of(paths: &Paths, work_dir: &Path, scope: Scope) -> Result<PathBuf> {
    ensure!(scope != Scope::Other, "esta regra é da sua empresa");
    let mut files = files(paths, work_dir).into_iter();
    let file = files.find(|(place, _)| *place == scope).map(|(_, file)| file);
    file.context("isto é só desta pasta, e você ainda não confia nela")
}

/// Muda as listas de `permissions`, e só elas, em uma gravação.
fn change(file: &Path, change: impl FnOnce(&mut Fields) -> Result<()>) -> Result<()> {
    let mut fields = Fields::read(file)?;
    let mut permissions = fields.inner(PERMISSIONS)?;
    change(&mut permissions)?;
    fields.set_inner(PERMISSIONS, &permissions)?;
    fields.write(file)
}

fn put(permissions: &mut Fields, list: &str, items: Vec<Value>) -> Result<()> {
    let value = Value::from(items);
    // Uma lista vazia sai do arquivo.
    permissions.set(list, (value != json!([])).then_some(&value), 1)
}

fn take_out(permissions: &mut Fields, list: &str, text: &str, gone: &'static str) -> Result<()> {
    let mut items: Vec<Value> = permissions.get(list).unwrap_or_default();
    let count = items.len();
    items.retain(|item| *item != text);
    ensure!(items.len() < count, gone);
    put(permissions, list, items)
}

fn take_rule(permissions: &mut Fields, rule: &Rule) -> Result<()> {
    take_out(
        permissions,
        rule.effect.word(),
        &rule.text,
        "esta regra não existe mais",
    )
}

/// Grava as regras, todas com o mesmo efeito e no mesmo lugar. `old` é a que elas substituem.
pub fn save(paths: &Paths, work_dir: &Path, rules: &[Rule], old: Option<&Rule>) -> Result<()> {
    let Some(first) = rules.first() else {
        return Ok(());
    };
    let (scope, effect) = (first.scope, first.effect);
    for rule in rules {
        ensure!(
            (rule.scope, rule.effect) == (scope, effect),
            "as regras não são do mesmo lugar"
        );
        if let Some(problem) = problem(&rule.text, effect) {
            anyhow::bail!(problem);
        }
    }
    if old.is_some_and(|old| rules.contains(old)) {
        return Ok(());
    }
    let file = file_of(paths, work_dir, scope)?;
    // Antes de gravar: a regra nova já muda o que a pasta traz, e com isso a confiança nela.
    let elsewhere = old.filter(|old| old.scope != scope);
    let elsewhere = elsewhere.map(|old| Ok::<_, anyhow::Error>((file_of(paths, work_dir, old.scope)?, old)));
    let elsewhere = elsewhere.transpose()?;
    change(&file, |permissions| {
        let mut items: Vec<Value> = permissions.get(effect.word()).unwrap_or_default();
        // No mesmo lugar da lista, se a de antes estava nela.
        let old = old.filter(|old| old.scope == scope);
        let same = old.filter(|old| old.effect == effect);
        let at = same.and_then(|old| items.iter().position(|item| *item == old.text.as_str()));
        let mut at = at.unwrap_or(items.len());
        for rule in rules {
            if !items.iter().any(|item| *item == rule.text.as_str()) {
                items.insert(at, json!(rule.text));
                at += 1;
            }
        }
        put(permissions, effect.word(), items)?;
        old.map_or(Ok(()), |old| take_rule(permissions, old))
    })?;
    // Por último: se algo falhar antes, a de antes continua valendo.
    match elsewhere {
        Some((file, old)) => change(&file, |permissions| take_rule(permissions, old)),
        None => Ok(()),
    }
}

pub fn remove(paths: &Paths, work_dir: &Path, rule: &Rule) -> Result<()> {
    change(&file_of(paths, work_dir, rule.scope)?, |permissions| {
        take_rule(permissions, rule)
    })
}

pub fn add_folder(paths: &Paths, work_dir: &Path, extra: &ExtraFolder) -> Result<()> {
    change(&file_of(paths, work_dir, extra.scope)?, |permissions| {
        let mut items: Vec<Value> = permissions.get(FOLDERS).unwrap_or_default();
        if !items.iter().any(|item| *item == extra.folder.as_str()) {
            items.push(json!(extra.folder));
        }
        put(permissions, FOLDERS, items)
    })
}

pub fn remove_folder(paths: &Paths, work_dir: &Path, extra: &ExtraFolder) -> Result<()> {
    change(&file_of(paths, work_dir, extra.scope)?, |permissions| {
        let gone = "esta pasta não está mais na lista";
        take_out(permissions, FOLDERS, &extra.folder, gone)
    })
}

// O texto de uma regra

/// A ferramenta e o que está entre parênteses.
fn split(text: &str) -> (&str, Option<&str>) {
    let parts = text.strip_suffix(')').and_then(|text| text.split_once('('));
    parts.map_or((text, None), |(tool, content)| (tool, Some(content)))
}

/// Entre parênteses, eles e a barra invertida levam uma barra antes.
fn escape(text: &str) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        if matches!(c, '(' | ')' | '\\') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

fn unescape(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        plain.push(
            match next.filter(|next| c == '\\' && matches!(next, '(' | ')' | '\\')) {
                Some(next) => {
                    chars.next();
                    next
                }
                None => c,
            },
        );
    }
    plain
}

/// Por que o Claude Code ignoraria a regra.
pub fn problem(text: &str, effect: Effect) -> Option<&'static str> {
    let (tool, content) = split(text);
    let allowed = |c: char| c.is_ascii_alphanumeric() || "_-*.".contains(c);
    if tool.is_empty() || text.contains(['\n', '\r']) || !tool.chars().all(allowed) {
        return Some("A regra precisa ter a forma Ferramenta ou Ferramenta(o que ela pode fazer)");
    }
    if content.is_some_and(|content| content.trim().is_empty()) {
        return Some("Falta o que está entre parênteses");
    }
    let server = tool.strip_prefix("mcp__");
    if server.is_none() && tool.starts_with(|c: char| c.is_ascii_lowercase()) {
        return Some("O nome de uma ferramenta começa com maiúscula, como Bash e Read");
    }
    let whole = |server: &str| {
        let parts = server.split_once("__");
        parts.is_none_or(|(_, tool)| tool.contains('*'))
    };
    match (server, content) {
        (Some(_), Some(_)) if effect == Effect::Allow => {
            Some("Para permitir, a regra de um servidor MCP não leva parênteses")
        }
        (Some(server), Some(_)) if whole(server) => {
            Some("Com parênteses, a regra precisa dizer qual ferramenta do servidor")
        }
        (Some(server), None) if effect == Effect::Allow => {
            let (name, _) = server.split_once("__").unwrap_or((server, ""));
            name.contains('*')
                .then_some("Para permitir, a regra precisa dizer qual é o servidor MCP")
        }
        (None, _) if effect == Effect::Allow && tool.contains('*') => {
            Some("O nome da ferramenta só pode ter * para negar ou perguntar")
        }
        (None, Some(content)) => match tool {
            "Write" | "NotebookEdit" if content != "*" => {
                Some("O Claude Code só confere o caminho em Edit, que vale para toda alteração")
            }
            "Glob" | "Grep" if content != "*" => {
                Some("O Claude Code só confere o caminho em Read, que vale para toda leitura")
            }
            "Bash" | "PowerShell" if content.starts_with("command:") => {
                Some("Escreva o comando direto, como Bash(npm test:*)")
            }
            _ => None,
        },
        _ => None,
    }
}

/// O que a regra diz, em poucas palavras.
pub fn describe(text: &str) -> String {
    let (tool, content) = split(text);
    let content = content.filter(|content| *content != "*").map(unescape);
    if let Some(server) = tool.strip_prefix("mcp__") {
        return match server.split_once("__").filter(|(_, tool)| *tool != "*") {
            Some((server, tool)) => format!("Usar {tool} do servidor {server}"),
            None if server == "*" => "Usar qualquer servidor MCP".to_owned(),
            None => format!("Usar o servidor {}", server.trim_end_matches("__*")),
        };
    }
    let Some(content) = content else {
        return match tool {
            "*" => "Usar qualquer ferramenta".to_owned(),
            "Bash" | "PowerShell" => "Rodar qualquer comando".to_owned(),
            "Read" => "Ler qualquer arquivo".to_owned(),
            "Edit" | "Write" => "Alterar qualquer arquivo".to_owned(),
            "WebFetch" => "Abrir qualquer site".to_owned(),
            "WebSearch" => "Pesquisar na internet".to_owned(),
            "Agent" | "Task" => "Usar qualquer agente".to_owned(),
            "Skill" => "Usar qualquer skill".to_owned(),
            tool => format!("Usar {tool}"),
        };
    };
    let path = |content: &str| match content.strip_suffix("/**") {
        Some("") => "tudo na pasta".to_owned(),
        Some(folder) => format!("tudo em {}", shown_path(folder)),
        None => shown_path(content),
    };
    match tool {
        "Bash" | "PowerShell" => match open_end(&content) {
            Some("") => "Rodar qualquer comando".to_owned(),
            Some(start) => format!("Rodar comandos que começam com {start}"),
            None => format!("Rodar {content}"),
        },
        "Read" => format!("Ler {}", path(&content)),
        "Edit" => format!("Alterar {}", path(&content)),
        "WebFetch" => match content.strip_prefix("domain:") {
            Some("*") => "Abrir qualquer site".to_owned(),
            Some(site) => format!("Abrir {site}"),
            None => format!("Abrir {content}"),
        },
        "Skill" => format!("Usar a skill {}", content.trim_start_matches("skill:")),
        "Agent" | "Task" => format!("Usar o agente {content}"),
        tool => format!("Usar {tool} com {content}"),
    }
}

/// O começo de um comando que aceita qualquer continuação.
fn open_end(command: &str) -> Option<&str> {
    let start = command
        .strip_suffix(":*")
        .or_else(|| command.strip_suffix(" *"))?;
    (!start.contains('*')).then_some(start)
}

/// Como o Windows escreve um caminho de uma regra.
fn shown_path(path: &str) -> String {
    match path.strip_prefix("//").and_then(|path| path.split_once('/')) {
        Some((drive, rest)) if drive.len() == 1 => {
            format!("{}:\\{}", drive.to_uppercase(), rest.replace('/', "\\"))
        }
        _ => path.to_owned(),
    }
}

/// O caminho como o Claude Code o espera: com barras comuns, e duas delas antes da unidade.
fn rule_path(path: &str) -> Result<String, &'static str> {
    if path.starts_with(r"\\") {
        return Err("Para um caminho de rede, escreva a regra à mão");
    }
    let path = path.trim_matches('"').replace('\\', "/");
    let mut chars = path.chars();
    Ok(match (chars.next(), chars.next()) {
        (Some(drive), Some(':')) if drive.is_ascii_alphabetic() => {
            let rest = path[2..].trim_start_matches('/');
            format!("//{}/{rest}", drive.to_ascii_lowercase())
        }
        _ => path,
    })
}

// O formulário

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RuleKind {
    #[default]
    Command,
    Read,
    Edit,
    Site,
    Server,
    /// A regra escrita à mão.
    Written,
}

impl RuleKind {
    pub const ALL: [Self; 6] = [
        Self::Command,
        Self::Read,
        Self::Edit,
        Self::Site,
        Self::Server,
        Self::Written,
    ];
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuleForm {
    /// A que está sendo mudada.
    pub old: Option<Rule>,
    pub effect: Effect,
    pub kind: RuleKind,
    pub text: String,
    /// Um comando com qualquer continuação, ou uma pasta com tudo o que há nela.
    pub whole: bool,
    pub scope: Scope,
    /// O interpretador da regra que está sendo mudada. Uma nova vale para os dois.
    shell: Option<&'static str>,
}

const SHELLS: [&str; 2] = ["Bash", "PowerShell"];

impl RuleForm {
    pub fn new(scope: Scope) -> Self {
        Self {
            whole: true,
            scope,
            ..Self::default()
        }
    }

    /// Uma que o formulário não saberia escrever igual é mostrada como está.
    pub fn open(rule: &Rule) -> Self {
        let (tool, content) = split(&rule.text);
        let content = content.map(unescape).unwrap_or_default();
        let shell = SHELLS.into_iter().find(|shell| *shell == tool);
        let (kind, text, whole) = match tool {
            _ if shell.is_some() => match content.strip_suffix(":*") {
                Some(start) => (RuleKind::Command, start.to_owned(), true),
                None => (RuleKind::Command, content, false),
            },
            "Read" | "Edit" => {
                let kind = if tool == "Read" {
                    RuleKind::Read
                } else {
                    RuleKind::Edit
                };
                match content.strip_suffix("/**") {
                    Some(folder) => (kind, shown_path(folder), true),
                    None => (kind, shown_path(&content), false),
                }
            }
            "WebFetch" => {
                let site = content.trim_start_matches("domain:").to_owned();
                (RuleKind::Site, site, false)
            }
            _ => {
                let server = tool.strip_prefix("mcp__").unwrap_or_default();
                let text = match server.split_once("__") {
                    Some((server, "*")) => server.to_owned(),
                    Some((server, tool)) => format!("{server}/{tool}"),
                    None => String::new(),
                };
                (RuleKind::Server, text, false)
            }
        };
        let form = Self {
            old: Some(rule.clone()),
            effect: rule.effect,
            kind,
            text,
            whole,
            scope: rule.scope,
            shell,
        };
        if form.texts().is_ok_and(|texts| texts == [rule.text.as_str()]) {
            return form;
        }
        Self {
            kind: RuleKind::Written,
            text: rule.text.clone(),
            whole: false,
            ..form
        }
    }

    /// O que estava escrito era para outra coisa.
    pub fn set_kind(&mut self, kind: RuleKind) {
        if self.kind != kind {
            self.kind = kind;
            self.text.clear();
            self.whole = kind == RuleKind::Command;
        }
    }

    /// As regras como serão gravadas, ou o que falta.
    pub fn texts(&self) -> Result<Vec<String>, &'static str> {
        let text = self.text.trim();
        if text.is_empty() {
            return Err("Falta dizer com o que a regra vale");
        }
        let texts = match self.kind {
            RuleKind::Written => vec![text.to_owned()],
            RuleKind::Command => {
                let command = if self.whole {
                    format!("{}:*", open_end(text).unwrap_or(text))
                } else {
                    text.to_owned()
                };
                let shells = self.shell.map_or(SHELLS.to_vec(), |shell| vec![shell]);
                let command = escape(&command);
                shells.iter().map(|shell| format!("{shell}({command})")).collect()
            }
            RuleKind::Read | RuleKind::Edit => {
                let path = rule_path(text)?;
                let path = match path.trim_end_matches('/') {
                    folder if self.whole => format!("{folder}/**"),
                    _ => path,
                };
                let tool = if self.kind == RuleKind::Read {
                    "Read"
                } else {
                    "Edit"
                };
                vec![format!("{tool}({})", escape(&path))]
            }
            RuleKind::Site => {
                let site = text.split_once("://").map_or(text, |(_, rest)| rest);
                let site = site.split(['/', '?', '#']).next().unwrap_or_default();
                let site = site.split(':').next().unwrap_or_default().to_lowercase();
                if site.is_empty() || site.contains(char::is_whitespace) {
                    return Err("Escreva o endereço do site, como exemplo.com");
                }
                vec![format!("WebFetch(domain:{site})")]
            }
            RuleKind::Server => {
                let clean = |name: &str| {
                    let valid = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
                    let name = name.trim().chars();
                    name.map(|c| if valid(c) { c } else { '_' }).collect::<String>()
                };
                match text.split_once('/') {
                    Some((server, tool)) if !server.trim().is_empty() && !tool.trim().is_empty() => {
                        vec![format!("mcp__{}__{}", clean(server), clean(tool))]
                    }
                    Some(_) => return Err("Escreva o servidor, ou servidor/ferramenta"),
                    None => vec![format!("mcp__{}__*", clean(text))],
                }
            }
        };
        match texts.iter().find_map(|text| problem(text, self.effect)) {
            Some(problem) => Err(problem),
            None => Ok(texts),
        }
    }

    pub fn rules(&self) -> Result<Vec<Rule>, &'static str> {
        let rule = |text| Rule {
            effect: self.effect,
            text,
            scope: self.scope,
        };
        Ok(self.texts()?.into_iter().map(rule).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(kind: RuleKind, text: &str, whole: bool) -> RuleForm {
        RuleForm {
            kind,
            text: text.into(),
            whole,
            ..RuleForm::default()
        }
    }

    #[test]
    fn the_form_writes_what_claude_code_reads() {
        use RuleKind::{Command, Edit, Read, Server, Site, Written};
        for (kind, text, whole, expected) in [
            (Read, r"D:\Fotos de casa", true, "Read(//d/Fotos de casa/**)"),
            (Read, ".env", false, "Read(.env)"),
            (Edit, r"src\", true, "Edit(src/**)"),
            (Edit, r"~\notas.md", false, "Edit(~/notas.md)"),
            (
                Site,
                "https://Exemplo.com:8080/a?b",
                false,
                "WebFetch(domain:exemplo.com)",
            ),
            (Server, "plugin:kit:base", false, "mcp__plugin_kit_base__*"),
            (Server, "github/create_issue", false, "mcp__github__create_issue"),
            (Written, " Skill(rever) ", false, "Skill(rever)"),
        ] {
            assert_eq!(form(kind, text, whole).texts().unwrap(), [expected]);
        }
        let both = form(Command, "npm test *", true).texts().unwrap();
        assert_eq!(both, ["Bash(npm test:*)", "PowerShell(npm test:*)"]);
        let exact = form(Command, "node -e \"f(1)\"", false).texts().unwrap();
        assert_eq!(exact[0], r#"Bash(node -e "f\(1\)")"#);
        for (kind, text) in [
            (Command, " "),
            (Read, r"\\servidor\pasta"),
            (Site, "dois nomes"),
            (Server, "github/"),
            (Written, "bash(ls)"),
        ] {
            assert!(form(kind, text, false).texts().is_err(), "{text}");
        }
    }

    #[test]
    fn an_opened_rule_never_changes_by_itself() {
        for (text, kind) in [
            ("Bash(npm test:*)", RuleKind::Command),
            ("PowerShell(git status)", RuleKind::Command),
            (r#"Bash(node -e "f\(1\)")"#, RuleKind::Command),
            ("Read(//d/Fotos/**)", RuleKind::Read),
            ("Edit(src/**)", RuleKind::Edit),
            ("WebFetch(domain:exemplo.com)", RuleKind::Site),
            ("mcp__github__*", RuleKind::Server),
            ("mcp__github", RuleKind::Written),
            ("Bash", RuleKind::Written),
            ("Read(//D/Fotos)", RuleKind::Written),
            ("Skill(rever)", RuleKind::Written),
        ] {
            let rule = Rule {
                text: text.into(),
                ..Rule::default()
            };
            let form = RuleForm::open(&rule);
            assert_eq!(form.kind, kind, "{text}");
            assert_eq!(form.rules().unwrap(), [rule]);
        }
    }

    #[test]
    fn rules_that_do_nothing_are_pointed_out() {
        use Effect::{Allow, Ask, Deny};
        for (text, effect) in [
            ("", Allow),
            ("Read()", Deny),
            ("Bash(a", Allow),
            ("Write(src/**)", Allow),
            ("Bash(command:rm *)", Deny),
            ("mcp__*", Allow),
            ("mcp__github__x(repo:a)", Allow),
            ("mcp__github(repo:a)", Ask),
            ("*", Allow),
        ] {
            assert!(problem(text, effect).is_some(), "{text}");
        }
        for (text, effect) in [
            ("Bash", Allow),
            ("Write", Allow),
            ("*", Deny),
            ("mcp__*", Deny),
            ("mcp__github__*", Allow),
            ("mcp__github__x(repo:a)", Deny),
            ("Agent(model:opus)", Ask),
        ] {
            assert_eq!(problem(text, effect), None, "{text}");
        }
    }

    #[test]
    fn rules_are_said_in_words() {
        for (text, expected) in [
            ("Bash(npm test:*)", "Rodar comandos que começam com npm test"),
            ("Bash(git * main)", "Rodar git * main"),
            ("PowerShell(*)", "Rodar qualquer comando"),
            ("Read(//d/Fotos/**)", r"Ler tudo em D:\Fotos"),
            ("Edit(.env)", "Alterar .env"),
            ("WebFetch(domain:a.com)", "Abrir a.com"),
            ("mcp__github", "Usar o servidor github"),
            ("mcp__github__*", "Usar o servidor github"),
            ("mcp__github__abrir", "Usar abrir do servidor github"),
            ("Skill(rever)", "Usar a skill rever"),
            ("Monitor", "Usar Monitor"),
        ] {
            assert_eq!(describe(text), expected);
        }
    }
}
