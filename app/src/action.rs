//! Traduz uma chamada de ferramenta, do Claude Code ou nossa, para o que ela
//! faz: verbo, alvo e alteração. Usado no histórico e no pedido de permissão.

use crate::diff::{self, Block, Kind};
use serde_json::{Map, Value};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Read,
    Edit,
    Create,
    Run,
    Search,
    List,
    Web,
    /// Uma ação no navegador do Claude.
    Page,
    Other,
}

/// Em que pé está uma ação.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Feita ou em andamento.
    Done,
    /// Espera a permissão do usuário.
    Waiting,
    Denied,
    /// Tentou e não conseguiu, ou parou no meio.
    Failed,
    /// O usuário voltou os arquivos a antes dela.
    Undone,
}

// `Eq` permite a um `Rc` comparar só o endereço, sem percorrer a alteração.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub icon: Icon,
    pub verb: String,
    /// Em uma linha; caminhos dentro da pasta de trabalho ficam relativos.
    pub target: String,
    /// O arquivo lido, gravado ou editado, com o caminho completo.
    pub file: Option<String>,
    /// Linhas alteradas, quando a ferramenta mexe em texto.
    pub change: Vec<Block>,
    /// Comando completo, quando a ferramenta executa um.
    pub command: Option<String>,
    /// Campos que `target`, `change` e `command` não mostram por inteiro. Nada
    /// do pedido pode ficar de fora: é o que o usuário está autorizando.
    pub details: String,
    /// O pedido tem caracteres que não aparecem ou que trocam a ordem do texto. Nos campos
    /// acima, cada um aparece pelo código.
    pub disguised: bool,
}

impl Action {
    pub fn added(&self) -> usize {
        diff::count(&self.change, Kind::Added)
    }

    /// O que ela está fazendo, ex.: "Lendo a.txt".
    pub fn doing(&self) -> String {
        let verb = match self.icon {
            Icon::Read => "Lendo",
            Icon::Edit => "Editando",
            Icon::Create => "Gravando",
            Icon::Run => "Executando",
            Icon::Search => "Buscando",
            Icon::List => "Listando",
            Icon::Web => "Consultando",
            Icon::Page | Icon::Other => &self.verb,
        };
        format!("{verb} {}", self.target).trim_end().to_owned()
    }

    pub fn removed(&self) -> usize {
        diff::count(&self.change, Kind::Removed)
    }
}

const MAX_TARGET: usize = 120;

/// O arquivo em que a ação mexe, como foi pedido.
pub fn file(input: &Value) -> Option<&str> {
    input["path"].as_str().or(input["file_path"].as_str())
}

/// Caracteres que não aparecem na tela ou que trocam a ordem do que aparece. Um emoji composto
/// usa o U+200D entre as partes; ali ele não esconde nada.
fn is_disguise(c: char, before: Option<char>) -> bool {
    match c {
        '\u{200D}' => before.is_none_or(|before| before < '\u{2190}'),
        '\u{AD}'
        | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{2069}'
        | '\u{FEFF}'
        | '\u{E0000}'..='\u{E007F}' => true,
        _ => false,
    }
}

fn is_disguised(text: &str) -> bool {
    let mut before = None;
    !text.is_ascii() && text.chars().any(|c| is_disguise(c, before.replace(c)))
}

/// Troca cada caractere escondido pelo código dele, ex.: `[U+202E]`.
pub fn reveal(text: &str) -> String {
    let (mut shown, mut before) = (String::with_capacity(text.len()), None);
    for c in text.chars() {
        if is_disguise(c, before.replace(c)) {
            shown.push_str(&format!("[U+{:04X}]", u32::from(c)));
        } else {
            shown.push(c);
        }
    }
    shown
}

/// `input` com todos os textos revelados, e se havia o que revelar.
fn reveal_all(value: &Value) -> Option<Value> {
    match value {
        Value::String(text) => is_disguised(text).then(|| reveal(text).into()),
        Value::Array(items) => {
            let shown: Vec<_> = items.iter().map(reveal_all).collect();
            shown.iter().any(Option::is_some).then(|| {
                let items = shown.into_iter().zip(items);
                items
                    .map(|(shown, item)| shown.unwrap_or_else(|| item.clone()))
                    .collect()
            })
        }
        Value::Object(fields) => {
            let shown: Vec<_> = fields.iter().map(|(_, value)| reveal_all(value)).collect();
            let disguised = shown.iter().any(Option::is_some) || fields.keys().any(|key| is_disguised(key));
            disguised.then(|| {
                let fields = shown.into_iter().zip(fields);
                fields
                    .map(|(shown, (key, value))| (reveal(key), shown.unwrap_or_else(|| value.clone())))
                    .collect()
            })
        }
        _ => None,
    }
}

pub fn describe(name: &str, input: &Value, work_dir: &str) -> Action {
    let revealed = reveal_all(input);
    let disguised = revealed.is_some();
    let mut fields = revealed
        .as_ref()
        .unwrap_or(input)
        .as_object()
        .cloned()
        .unwrap_or_default();
    let (icon, verb, key) = match name {
        "read_file" | "Read" => (Icon::Read, "Ler", "path"),
        "write_file" | "Write" => (Icon::Create, "Gravar", "path"),
        "edit_file" | "Edit" => (Icon::Edit, "Editar", "path"),
        "NotebookEdit" => (Icon::Edit, "Editar", "notebook_path"),
        "run_command" | "Bash" | "PowerShell" => (Icon::Run, "Executar", "command"),
        "list_dir" => (Icon::List, "Listar", "path"),
        "search_text" => (Icon::Search, "Buscar", "text"),
        "Grep" | "Glob" => (Icon::Search, "Buscar", "pattern"),
        "WebFetch" => (Icon::Web, "Abrir", "url"),
        "mcp__sharkagent__browser_open" => (Icon::Page, "Abrir página", "url"),
        "mcp__sharkagent__browser_read" => (Icon::Page, "Ler página", "url"),
        "mcp__sharkagent__browser_click" => (Icon::Page, "Clicar em", "element"),
        "mcp__sharkagent__browser_write" => (Icon::Page, "Escrever em", "element"),
        "mcp__sharkagent__browser_key" => (Icon::Page, "Apertar", "key"),
        "mcp__sharkagent__browser_picture" => (Icon::Page, "Fotografar página", "url"),
        "mcp__sharkagent__browser_back" => (Icon::Page, "Voltar página", "url"),
        "WebSearch" => (Icon::Web, "Pesquisar", "query"),
        "Task" | "Agent" => (Icon::Other, "Delegar", "description"),
        "use_agent" => (Icon::Other, "Delegar", "agent"),
        "find_plugin_tools" => (Icon::Search, "Procurar nos plugins", "query"),
        "call_plugin_tool" => (Icon::Other, "Usar plugin", "tool"),
        "AskUserQuestion" => (Icon::Other, "Perguntar", ""),
        "ExitPlanMode" => (Icon::Other, "Apresentar o plano", ""),
        "EnterPlanMode" => (Icon::Other, "Passar a planejar", ""),
        "Skill" | "use_skill" => (Icon::Other, "Usar skill", "skill"),
        _ => (Icon::Other, name, ""),
    };

    let change = match name {
        "write_file" | "Write" => take(&mut fields, "content").map(|text| diff::diff("", &text)),
        "edit_file" => edit(&mut fields, "old_text", "new_text"),
        "Edit" => edit(&mut fields, "old_string", "new_string"),
        _ => None,
    };
    let command = (icon == Icon::Run)
        .then(|| take(&mut fields, "command"))
        .flatten();
    let full = match &command {
        Some(command) => Some(command.clone()),
        // O Claude chama de file_path o que as nossas ferramentas chamam de path.
        None if key == "path" => ["path", "file_path"]
            .iter()
            .find_map(|key| take(&mut fields, key)),
        None => take(&mut fields, key),
    };
    let file = full
        .as_ref()
        .filter(|_| matches!(icon, Icon::Read | Icon::Create | Icon::Edit))
        .map(|path| Path::new(work_dir).join(path).to_string_lossy().into_owned());
    let full = match full {
        Some(path) if key.ends_with("path") => relative(&path, work_dir),
        // O Claude vê as skills da biblioteca como sendo de um plugin chamado "shark".
        Some(skill) if key == "skill" => skill.strip_prefix("shark:").unwrap_or(&skill).to_owned(),
        other => other.unwrap_or_default(),
    };

    // O nosso vem em segundos, e o do Claude, em milésimos.
    let limit = [("timeout_seconds", 1000), ("timeout", 1)];
    let limit = limit
        .into_iter()
        .filter(|_| icon == Icon::Run)
        .find_map(|(key, unit)| {
            let time = fields.get(key)?.as_u64()?.checked_mul(unit)?;
            fields.remove(key);
            Some(format!("Tempo limite: {}", duration(time)))
        });

    let target = one_line(&full);
    if command.is_none() && target != full {
        fields.insert(key.into(), full.into());
    }
    Action {
        icon,
        verb: verb.to_owned(),
        target,
        file,
        change: change.unwrap_or_default(),
        command,
        details: limit
            .into_iter()
            .chain(Some(list_fields(&fields)).filter(|text| !text.is_empty()))
            .collect::<Vec<_>>()
            .join("\n"),
        disguised,
    }
}

/// Ex.: "2 min" ou "1 min 30 s".
pub fn duration(milliseconds: u64) -> String {
    let (seconds, rest) = (milliseconds / 1000, milliseconds % 1000);
    if rest > 0 {
        return format!("{milliseconds} ms");
    }
    match (seconds / 60, seconds % 60) {
        (0, seconds) => format!("{seconds} s"),
        (minutes, 0) => format!("{minutes} min"),
        (minutes, seconds) => format!("{minutes} min {seconds} s"),
    }
}

fn take(fields: &mut Map<String, Value>, key: &str) -> Option<String> {
    let text = fields.get(key)?.as_str()?.to_owned();
    fields.remove(key);
    Some(text)
}

fn edit(fields: &mut Map<String, Value>, old: &str, new: &str) -> Option<Vec<Block>> {
    let texts = (fields.get(old)?.as_str()?, fields.get(new)?.as_str()?);
    let change = diff::diff(texts.0, texts.1);
    // Diferenças só no fim de linha não aparecem no diff; aí os campos ficam à vista.
    if change.iter().any(|block| block.kind != Kind::Same) {
        fields.remove(old);
        fields.remove(new);
    }
    if fields.get("replace_all") == Some(&Value::Bool(false)) {
        fields.remove("replace_all");
    }
    Some(change)
}

/// Um caminho fora da pasta de trabalho continua absoluto, para chamar a atenção.
fn relative(path: &str, work_dir: &str) -> String {
    let inside = Path::new(path).strip_prefix(work_dir).ok();
    match inside.map(|path| path.to_string_lossy().into_owned()) {
        Some(inside) if inside.is_empty() => ".".into(),
        Some(inside) if !inside.contains("..") => inside,
        _ => path.to_owned(),
    }
}

fn one_line(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > MAX_TARGET {
        line.chars().take(MAX_TARGET - 1).chain(['…']).collect()
    } else {
        line
    }
}

fn list_fields(fields: &Map<String, Value>) -> String {
    let mut lines: Vec<String> = fields
        .iter()
        .map(|(key, value)| match value.as_str() {
            Some(text) if text.contains('\n') => format!("{key}:\n{text}"),
            Some(text) => format!("{key}: {text}"),
            None => format!("{key}: {value}"),
        })
        .collect();
    // Textos longos por último, para não esconder os curtos.
    lines.sort_by_key(|line| line.contains('\n') || line.len() > 200);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DIR: &str = r"C:\proj";

    #[test]
    fn describes_edits_from_both_agents() {
        let ours = json!({"path": "a.rs", "old_text": "x\ny", "new_text": "x\nz\nw"});
        let claude = json!({"file_path": r"C:\proj\a.rs", "old_string": "x\ny", "new_string": "x\nz\nw", "replace_all": false});
        for (name, input) in [("edit_file", ours), ("Edit", claude)] {
            let action = describe(name, &input, DIR);
            assert_eq!((action.verb.as_str(), action.target.as_str()), ("Editar", "a.rs"));
            assert_eq!((action.added(), action.removed()), (2, 1));
            assert_eq!(action.details, "");
        }
    }

    #[test]
    fn shows_characters_that_hide() {
        let input = json!({ "command": "echo ok\u{202E}\u{200B} #", "nested": { "a": ["\u{E0041}"] } });
        let action = describe("Bash", &input, DIR);
        assert!(action.disguised);
        assert_eq!(action.command.as_deref(), Some("echo ok[U+202E][U+200B] #"));
        assert!(action.details.contains("[U+E0041]"), "{}", action.details);
        for ordinary in ["echo ação 中文 👩\u{200D}💻", "echo a"] {
            let action = describe("Bash", &json!({ "command": ordinary }), DIR);
            assert!(!action.disguised, "{ordinary}");
            assert_eq!(action.command.as_deref(), Some(ordinary));
        }
    }

    #[test]
    fn never_hides_part_of_a_request() {
        let input = json!({"path": "a", "old_text": "x", "new_text": "y", "replace_all": true});
        assert_eq!(describe("edit_file", &input, DIR).details, "replace_all: true");

        let command = format!("echo {}\nrm -rf x", "a".repeat(200));
        let action = describe("Bash", &json!({"command": command, "timeout": 5}), DIR);
        assert_eq!(action.command.as_deref(), Some(command.as_str()));
        assert_eq!(action.details, "Tempo limite: 5 ms");
        for (field, value, shown) in [
            ("timeout_seconds", 120, "2 min"),
            ("timeout", 90_000, "1 min 30 s"),
            ("timeout_seconds", 45, "45 s"),
        ] {
            let input = json!({ "command": "a", field: value, "outro": 1 });
            let details = describe("run_command", &input, DIR).details;
            assert_eq!(details, format!("Tempo limite: {shown}\noutro: 1"));
        }

        let long = "p/".repeat(100);
        assert!(
            describe("read_file", &json!({"path": long}), DIR)
                .details
                .contains(&long)
        );
        let same = json!({"path": "a", "old_text": "x", "new_text": "x\r\n"});
        assert!(describe("edit_file", &same, DIR).details.contains("new_text"));
    }

    #[test]
    fn paths_outside_the_project_stay_absolute() {
        for path in [r"C:\outro\a", r"C:\proj\..\a", r"C:\projeto2\a"] {
            assert_eq!(describe("Read", &json!({"file_path": path}), DIR).target, path);
        }
    }

    #[test]
    fn unknown_tools_show_everything() {
        let action = describe("mcp__x__y", &json!({"a": 1, "b": "linha\noutra"}), DIR);
        assert_eq!(action.verb, "mcp__x__y");
        assert_eq!(action.details, "a: 1\nb:\nlinha\noutra");
    }
}
