//! O que uma skill ou um plugin pode executar, em uma frase para cada coisa, para o usuário decidir
//! antes de ligar.

use super::skills::header;
use super::source::is_safe;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Extensões do que pode ser executado.
const SCRIPTS: [&str; 16] = [
    "sh", "bash", "ps1", "psm1", "bat", "cmd", "exe", "dll", "com", "vbs", "py", "js", "mjs", "cjs", "ts",
    "rb",
];

/// Todos os arquivos de uma pasta, com o caminho a partir dela.
pub fn list(folder: &Path, prefix: &str, files: &mut BTreeMap<String, PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            list(&entry.path(), &format!("{path}/"), files)?;
        } else {
            files.insert(path, entry.path());
        }
    }
    Ok(())
}

pub fn read_json(file: &Path) -> Value {
    let text = std::fs::read(file).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

/// Onde um plugin declara o que executa: o campo do manifesto, o arquivo usado quando não
/// há campo e como chamar isso na tela.
const RUNNERS: [(&str, &str, &str); 4] = [
    ("mcpServers", ".mcp.json", "Servidor MCP"),
    ("hooks", "hooks/hooks.json", "Automação"),
    ("lspServers", ".lsp.json", "Suporte a linguagem"),
    ("monitors", "monitors/monitors.json", "Monitor"),
];

/// Tudo o que o item pode executar, em uma frase cada. Serve para decidir, não para
/// garantir: um texto também pode pedir que o agente rode algo.
pub fn runs(plugin: bool, folder: &Path, files: &BTreeMap<String, PathBuf>) -> Vec<String> {
    let mut found = Vec::new();
    if plugin {
        declared(folder, &mut found);
    }
    let mut scripts = Vec::new();
    for (path, file) in files {
        let end = Path::new(path).extension().unwrap_or_default();
        let end = end.to_string_lossy().to_lowercase();
        if SCRIPTS.contains(&end.as_str()) || path.starts_with("bin/") {
            scripts.push(path.as_str());
        }
        if end == "md" || end == "json" {
            let text = std::fs::read(file).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            if text.contains(is_hidden) {
                found.push(format!(
                    "{path} tem caracteres invisíveis, que podem esconder instruções"
                ));
            }
            if end == "md" {
                written(path, &text, &mut found);
            }
        }
    }
    found.sort();
    found.dedup();
    match scripts[..] {
        [] => {}
        [one] => found.push(format!("Programa que o Claude pode rodar: {one}")),
        _ => found.push(format!(
            "{} programas que o Claude pode rodar, como {}",
            scripts.len(),
            scripts[0]
        )),
    }
    found
}

/// O que o plugin declara no manifesto e nos arquivos de configuração.
fn declared(folder: &Path, found: &mut Vec<String>) {
    let manifest = read_json(&folder.join(".claude-plugin").join("plugin.json"));
    for (field, default, label) in RUNNERS {
        let mut sources = vec![Value::from(default)];
        for value in [&manifest[field], &manifest["experimental"][field]] {
            match value {
                Value::Null => {}
                Value::Array(many) => sources.extend(many.iter().cloned()),
                one => sources.push(one.clone()),
            }
        }
        for source in sources {
            let config = match source.as_str().map(|path| path.trim_start_matches("./")) {
                Some(path) if !is_safe(path) => {
                    found.push(format!("{label} definido fora do pacote: {path}"));
                    continue;
                }
                Some(path) => read_json(&folder.join(path)),
                None => source,
            };
            match config.get(field).unwrap_or(&config) {
                Value::Object(entries) => {
                    for (name, entry) in entries {
                        commands_in(entry, &format!("{label} {name}"), found);
                    }
                }
                other => commands_in(other, label, found),
            }
        }
    }
    commands_in(&read_json(&folder.join("settings.json")), "Configuração", found);
}

/// Comandos, endereços e pedidos a um modelo dentro de uma configuração.
fn commands_in(value: &Value, label: &str, found: &mut Vec<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| commands_in(item, label, found)),
        Value::Object(fields) => {
            let field = |name: &str| fields.get(name)?.as_str();
            if let Some(command) = field("command") {
                let args = fields.get("args").and_then(Value::as_array);
                let args = args.into_iter().flatten().filter_map(Value::as_str);
                let words: Vec<_> = [command].into_iter().chain(args).collect();
                found.push(format!("{label}: {}", words.join(" ")));
            } else if let Some(target) = field("url").or_else(|| field("prompt")) {
                found.push(format!("{label}: {target}"));
            }
            for inner in fields.values() {
                commands_in(inner, label, found);
            }
        }
        _ => {}
    }
}

/// O que o texto de uma skill, comando ou agente faz o Claude Code rodar ou liberar.
fn written(path: &str, text: &str, found: &mut Vec<String>) {
    let header = header(text);
    if header.contains_key("hooks") {
        found.push(format!("Automações declaradas em {path}"));
    }
    if let Some(tools) = header.get("allowed-tools").filter(|tools| !tools.is_empty()) {
        found.push(format!(
            "{path} libera ferramentas no Claude sem perguntar: {tools}"
        ));
    }
    // Ao carregar a skill, ele roda o que está entre !` e ` e os blocos ```!.
    let inline = text
        .split("!`")
        .skip(1)
        .filter_map(|rest| Some(rest.split_once('`')?.0));
    let blocks = text
        .split("```!")
        .skip(1)
        .filter_map(|rest| Some(rest.split_once("```")?.0));
    for command in inline.filter(|command| !command.contains('\n')).chain(blocks) {
        let command = command.trim().replace('\n', "; ");
        if !command.is_empty() {
            found.push(format!("Ao usar {path}, o Claude roda: {command}"));
        }
    }
}

/// Caracteres que não aparecem na tela mas chegam ao modelo, ou que trocam a ordem do texto.
fn is_hidden(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{E0000}'..='\u{E007F}')
}
