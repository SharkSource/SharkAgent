//! Servidores MCP que o usuário adicionou, no `mcp.json`, ao lado do providers.json. O
//! formato é o do Claude Code, que lê este mesmo arquivo; os desligados ficam em um campo
//! que ele ignora. Como a chave de API, a janela grava por aqui, sem passar as chaves pelos
//! canais de mensagens, e os erros nunca citam o conteúdo.

use super::config::is_valid_url;
use super::{disk, secrets};
use crate::protocol::ServerChange;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::io::ErrorKind;
use std::path::Path;

const ON: &str = "mcpServers";
const OFF: &str = "disabledMcpServers";
const MISSING: &str = "este servidor não está mais em mcp.json";

type File = Map<String, Value>;

pub struct Entry {
    pub name: String,
    pub on: bool,
    pub config: Value,
}

fn load(path: &Path) -> Result<File> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(File::new()),
        Err(error) => return Err(error).context("não foi possível ler mcp.json"),
    };
    let valid = |file: &File| {
        let mut fields = [ON, OFF].into_iter();
        fields.all(|field| file.get(field).is_none_or(Value::is_object))
    };
    match serde_json::from_str(text.trim_start_matches('\u{FEFF}')) {
        Ok(Value::Object(file)) if valid(&file) => Ok(file),
        _ => bail!("mcp.json não é um arquivo válido ({})", path.display()),
    }
}

fn store(path: &Path, file: File) -> Result<()> {
    disk::replace(path, format!("{:#}\n", Value::Object(file))).context("não foi possível salvar mcp.json")
}

/// Os servidores, inclusive os desligados. As chaves deles passam a ser escondidas.
pub fn read(path: &Path) -> Result<Vec<Entry>> {
    let file = load(path)?;
    let mut entries = Vec::new();
    for (field, on) in [(ON, true), (OFF, false)] {
        for (name, config) in file.get(field).and_then(Value::as_object).into_iter().flatten() {
            hide_secrets(config);
            entries.push(Entry {
                name: name.clone(),
                on,
                config: config.clone(),
            });
        }
    }
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    Ok(entries)
}

fn arguments(config: &Value) -> impl Iterator<Item = &str> {
    let args = config["args"].as_array().into_iter().flatten();
    args.filter_map(Value::as_str)
}

/// Além das variáveis e dos cabeçalhos, há servidores que recebem a chave como argumento
/// ou no endereço.
fn hide_secrets(config: &Value) {
    for field in ["env", "headers"] {
        for (name, value) in config[field].as_object().into_iter().flatten() {
            secrets::register_field(name, value.as_str().unwrap_or_default());
        }
    }
    let mut option = "";
    for word in arguments(config) {
        let named = word.split_once('=').filter(|(name, _)| name.starts_with('-'));
        let (name, value) = named.unwrap_or((option, word));
        if secrets::is_secret_name(name) {
            secrets::register(value);
        }
        hide_url(word);
        option = if word.starts_with('-') { word } else { "" };
    }
    hide_url(config["url"].as_str().unwrap_or_default());
}

fn hide_url(text: &str) {
    let Ok(url) = reqwest::Url::parse(text) else {
        return;
    };
    secrets::register(url.password().unwrap_or_default());
    for (name, value) in url.query_pairs() {
        if secrets::is_secret_name(&name) {
            secrets::register(&value);
        }
    }
}

/// O endereço ou o programa, para mostrar: sem o que possa ter uma chave.
pub fn address(config: &Value) -> String {
    if let Some(url) = config["url"].as_str() {
        let Ok(mut url) = reqwest::Url::parse(url) else {
            return String::new();
        };
        _ = url.set_username("");
        _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        return url.to_string();
    }
    let program = config["command"].as_str().unwrap_or_default();
    // Com o npx, o que identifica o servidor é o pacote.
    let first = arguments(config).find(|word| !matches!(*word, "-y" | "--yes"));
    let first = first.filter(|word| !word.starts_with('-') && !word.contains("://"));
    format!("{program} {}", first.unwrap_or_default())
        .trim_end()
        .to_owned()
}

/// O endereço ou a linha de comando inteira, para o usuário decidir se confia. As chaves passam a
/// ser escondidas de tudo o que sai do agente.
pub fn whole_address(config: &Value) -> String {
    if config["url"].is_string() {
        return address(config);
    }
    hide_secrets(config);
    command_line(config)
}

/// Formulário de um servidor. Sem `Debug`: pode conter uma chave recém-digitada.
#[derive(Clone, Default, PartialEq)]
pub struct ServerForm {
    /// Nome atual; `None` em um servidor novo.
    pub old: Option<String>,
    pub name: String,
    /// Responde em um endereço, em vez de ser um programa deste computador.
    pub remote: bool,
    /// Endereço ou linha de comando.
    pub target: String,
    /// Cabeçalhos ou variáveis de ambiente, um por linha. Os já salvos vêm sem o valor, e
    /// deixá-los assim o mantém.
    pub fields: String,
    /// Nomes dos que já têm valor salvo.
    saved: Vec<String>,
    /// Nomes dos outros servidores.
    taken: Vec<String>,
}

impl ServerForm {
    /// Formulário para um servidor novo ou, com o nome, para um que já existe.
    pub fn open(path: &Path, name: Option<&str>) -> Result<Self> {
        let entries = read(path)?;
        let others = entries.iter().filter(|entry| Some(entry.name.as_str()) != name);
        let mut form = Self {
            taken: others.map(|entry| entry.name.clone()).collect(),
            ..Self::default()
        };
        let Some(name) = name else { return Ok(form) };
        let entry = entries.iter().find(|entry| entry.name == name);
        let config = &entry.context(MISSING)?.config;
        form.old = Some(name.to_owned());
        form.name = name.to_owned();
        form.remote = config["url"].is_string();
        form.target = match config["url"].as_str() {
            Some(url) => url.to_owned(),
            None => command_line(config),
        };
        let saved = config[form.field()].as_object().into_iter().flatten();
        form.saved = saved.map(|(name, _)| name.clone()).collect();
        let lines = form
            .saved
            .iter()
            .map(|name| format!("{name}{}", form.separator()));
        // O campo do WinUI separa as linhas com "\r".
        form.fields = lines.collect::<Vec<_>>().join("\r");
        Ok(form)
    }

    fn field(&self) -> &'static str {
        if self.remote { "headers" } else { "env" }
    }

    fn separator(&self) -> char {
        if self.remote { ':' } else { '=' }
    }

    /// Nome e valor de cada linha; nada, se alguma não tem a forma certa.
    fn pairs(&self) -> Option<Vec<(&str, &str)>> {
        let lines = self.fields.split(['\r', '\n']).map(str::trim);
        let pairs = lines.filter(|line| !line.is_empty()).map(|line| {
            let (name, value) = line.split_once(self.separator())?;
            let name = name.trim();
            let valid = !name.is_empty() && !name.contains(char::is_whitespace);
            valid.then_some((name, value.trim()))
        });
        pairs.collect()
    }

    /// Por que ainda não dá para salvar.
    pub fn problem(&self) -> Option<String> {
        let (name, target) = (self.name.trim(), self.target.trim());
        let allowed = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if name.is_empty() || !name.chars().all(allowed) {
            return Some("O nome só pode ter letras sem acento, números, hífen e sublinhado".into());
        }
        if self.taken.iter().any(|taken| taken.eq_ignore_ascii_case(name)) {
            return Some(format!("Já existe um servidor chamado {name}"));
        }
        if self.remote && !is_valid_url(target) {
            return Some("O endereço precisa começar com http:// ou https://".into());
        }
        // Um programa sem nome, como em `"" x`, também não serve.
        let program = || split(target)?.into_iter().next().filter(|word| !word.is_empty());
        if !self.remote && program().is_none() {
            return Some("Falta o comando, ou há aspas que não fecham".into());
        }
        let Some(pairs) = self.pairs() else {
            let example = if self.remote { "Nome: valor" } else { "NOME=valor" };
            return Some(format!("Cada linha precisa ter a forma {example}"));
        };
        let is_saved = |name: &str| self.saved.iter().any(|saved| saved == name);
        let missing = pairs
            .iter()
            .find(|(name, value)| value.is_empty() && !is_saved(name));
        missing.map(|(name, _)| format!("Falta o valor de {name}"))
    }

    fn apply(&self, config: &mut Value) -> Result<()> {
        let target = self.target.trim();
        if self.remote {
            config["url"] = target.into();
            if config["type"].is_null() {
                config["type"] = "http".into();
            }
        } else if target != command_line(config) {
            let mut words = split(target).unwrap_or_default().into_iter();
            config["command"] = words.next().unwrap_or_default().into();
            config["args"] = words.collect();
        }
        let saved = config[self.field()].take();
        let mut values = Map::new();
        for (name, value) in self.pairs().unwrap_or_default() {
            let value = if value.is_empty() {
                saved[name].clone()
            } else {
                value.into()
            };
            ensure!(!value.is_null(), "falta o valor de {name}");
            values.insert(name.to_owned(), value);
        }
        config[self.field()] = values.into();
        Ok(())
    }
}

/// Tira o servidor do arquivo e diz em que campo ele estava.
fn take(file: &mut File, name: &str) -> Result<(&'static str, Value)> {
    let found = [ON, OFF].into_iter().find_map(|field| {
        let servers = file.get_mut(field)?.as_object_mut()?;
        Some((field, servers.remove(name)?))
    });
    found.context(MISSING)
}

fn put(file: &mut File, field: &str, name: &str, config: Value) {
    let servers = file.entry(field).or_insert_with(|| json!({}));
    servers[name] = config;
}

pub fn save(path: &Path, form: &ServerForm) -> Result<()> {
    if let Some(problem) = form.problem() {
        bail!(problem);
    }
    let mut file = load(path)?;
    let (field, mut config) = match &form.old {
        Some(old) => take(&mut file, old)?,
        None => (ON, json!({})),
    };
    form.apply(&mut config)?;
    hide_secrets(&config);
    let name = form.name.trim();
    // O arquivo pode ter mudado com o formulário aberto.
    let exists = take(&mut file, name).is_ok();
    ensure!(!exists, "já existe um servidor chamado {name}");
    put(&mut file, field, name, config);
    store(path, file)
}

pub fn change(path: &Path, change: ServerChange) -> Result<()> {
    let mut file = load(path)?;
    match change {
        // Já gravado por `save`.
        ServerChange::Saved => return Ok(()),
        ServerChange::Switch { name, on } => {
            let (_, config) = take(&mut file, &name)?;
            put(&mut file, if on { ON } else { OFF }, &name, config);
        }
        ServerChange::Remove(name) => _ = take(&mut file, &name)?,
    }
    store(path, file)
}

/// Separa uma linha de comando. A barra invertida é só uma letra, por causa dos caminhos do
/// Windows. Nada, se as aspas não fecham.
fn split(line: &str) -> Option<Vec<String>> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    for c in line.chars() {
        match quote {
            Some(end) if c == end => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            // O apóstrofo pode fazer parte de um nome; só abre no começo.
            None if c == '"' || (c == '\'' && word.is_none()) => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// O comando como o usuário o escreveria.
fn command_line(config: &Value) -> String {
    let quoted = |word: &str| {
        if word.contains('"') {
            format!("'{word}'")
        } else if word.is_empty() || word.contains(char::is_whitespace) || word.starts_with('\'') {
            format!("\"{word}\"")
        } else {
            word.to_owned()
        }
    };
    let program = config["command"].as_str().into_iter();
    let words = program.chain(arguments(config)).map(quoted);
    words.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_survive_the_round_trip() {
        for (line, expected) in [
            (
                r"npx -y pacote C:\pasta\x",
                vec!["npx", "-y", "pacote", r"C:\pasta\x"],
            ),
            (
                r#""C:\Meus Programas\a.exe" --x "" "#,
                vec![r"C:\Meus Programas\a.exe", "--x", ""],
            ),
            (r#"node '{"a": 1}' d'agua"#, vec!["node", r#"{"a": 1}"#, "d'agua"]),
        ] {
            let words = split(line).unwrap();
            assert_eq!(words, expected);
            let config = json!({ "command": words[0], "args": words[1..] });
            assert_eq!(split(&command_line(&config)).unwrap(), expected);
        }
        assert!(split(r#"node "aberta"#).is_none());
    }

    #[test]
    fn address_leaves_out_what_may_be_a_key() {
        for (config, expected) in [
            (
                json!({ "command": "npx", "args": ["-y", "pacote", "x"] }),
                "npx pacote",
            ),
            (json!({ "command": "a.exe", "args": ["--token", "x"] }), "a.exe"),
            (json!({ "command": "pg", "args": ["postgres://u:p@h/db"] }), "pg"),
            (
                json!({ "url": "https://u:p@h.com/mcp?key=x#y" }),
                "https://h.com/mcp",
            ),
        ] {
            assert_eq!(address(&config), expected);
        }
    }

    #[test]
    fn form_says_what_is_missing() {
        let form = |name: &str, remote, target: &str, fields: &str| ServerForm {
            name: name.into(),
            remote,
            target: target.into(),
            fields: fields.into(),
            saved: vec!["SALVA".into()],
            taken: vec!["outro".into()],
            ..ServerForm::default()
        };
        for right in [
            form("a", false, "npx x", "SALVA=\rNOVA=a=b\r"),
            form("a", true, "https://x/mcp", "Authorization: Bearer x"),
        ] {
            assert_eq!(right.problem(), None);
        }
        for wrong in [
            form("", false, "npx", ""),
            form("a:b", false, "npx", ""),
            form("Outro", false, "npx", ""),
            form("a", false, " ", ""),
            form("a", false, "\"\" x", ""),
            form("a", true, "x.com", ""),
            form("a", false, "npx", "NOVA="),
            form("a", false, "npx", "sem separador"),
        ] {
            assert!(wrong.problem().is_some());
        }
    }
}
