//! Traduz uma chamada de ferramenta, do Claude Code ou nossa, para o que ela
//! faz: verbo, alvo e alteração. Usado no histórico e no pedido de permissão.

use crate::diff::{self, Block, Kind};
use serde_json::{Map, Value};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Icon {
    Read,
    Edit,
    Create,
    Run,
    Search,
    List,
    Web,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub icon: Icon,
    pub verb: String,
    /// Em uma linha; caminhos dentro da pasta de trabalho ficam relativos.
    pub target: String,
    /// Linhas alteradas, quando a ferramenta mexe em texto.
    pub change: Vec<Block>,
    /// Comando completo, quando a ferramenta executa um.
    pub command: Option<String>,
    /// Campos que `target`, `change` e `command` não mostram por inteiro. Nada
    /// do pedido pode ficar de fora: é o que o usuário está autorizando.
    pub details: String,
}

impl Action {
    pub fn added(&self) -> usize {
        diff::count(&self.change, Kind::Added)
    }

    pub fn removed(&self) -> usize {
        diff::count(&self.change, Kind::Removed)
    }
}

const MAX_TARGET: usize = 120;

pub fn describe(name: &str, input: &Value, work_dir: &str) -> Action {
    let mut fields = input.as_object().cloned().unwrap_or_default();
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
        "WebSearch" => (Icon::Web, "Pesquisar", "query"),
        "Task" | "Agent" => (Icon::Other, "Delegar", "description"),
        "use_agent" => (Icon::Other, "Delegar", "agent"),
        "find_plugin_tools" => (Icon::Search, "Procurar nos plugins", "query"),
        "call_plugin_tool" => (Icon::Other, "Usar plugin", "tool"),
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
    let full = match full {
        Some(path) if key.ends_with("path") => relative(&path, work_dir),
        // O Claude vê as skills da biblioteca como sendo de um plugin chamado "shark".
        Some(skill) if key == "skill" => skill.strip_prefix("shark:").unwrap_or(&skill).to_owned(),
        other => other.unwrap_or_default(),
    };

    let target = one_line(&full);
    if command.is_none() && target != full {
        fields.insert(key.into(), full.into());
    }
    Action {
        icon,
        verb: verb.to_owned(),
        target,
        change: change.unwrap_or_default(),
        command,
        details: list_fields(&fields),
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
    fn never_hides_part_of_a_request() {
        let input = json!({"path": "a", "old_text": "x", "new_text": "y", "replace_all": true});
        assert_eq!(describe("edit_file", &input, DIR).details, "replace_all: true");

        let command = format!("echo {}\nrm -rf x", "a".repeat(200));
        let action = describe("Bash", &json!({"command": command, "timeout": 5}), DIR);
        assert_eq!(action.command.as_deref(), Some(command.as_str()));
        assert_eq!(action.details, "timeout: 5");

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
