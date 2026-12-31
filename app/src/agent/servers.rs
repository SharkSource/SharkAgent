//! Os servidores MCP do Claude Code: o que ele diz de cada um, e o formulário para adicionar ou
//! mudar um. Como a chave de API, a janela grava por aqui, sem passar as chaves pelos canais de
//! mensagens, e os erros nunca citam o conteúdo.

use super::cli::Cli;
use super::config::{Paths, is_valid_url};
use super::runs::read_json;
use super::{paths, secrets, trust};
use crate::protocol::{Scope, Server, ServerStage};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::path::Path;

/// O que o Claude Code diz de um servidor, sem nada que possa ser uma chave.
pub fn describe(status: &Value) -> Option<Server> {
    let full = status["name"].as_str()?;
    let config = &status["config"];
    hide_secrets(config);
    let source = status["source"].as_str().or(status["scope"].as_str());
    // Os de um plugin se chamam "plugin:nome do plugin:nome".
    let plugin = full.strip_prefix("plugin:").filter(|_| source == Some("plugin"));
    let plugin = plugin.and_then(|rest| rest.split_once(':'));
    Some(Server {
        name: full.to_owned(),
        plugin: plugin.map(|(plugin, _)| plugin.to_owned()),
        scope: serde_json::from_value(json!(source)).unwrap_or(Scope::Other),
        address: address(config),
        remote: config["url"].is_string(),
        stage: match status["status"].as_str() {
            Some("connected") => ServerStage::Connected,
            Some("failed") => ServerStage::Failed,
            Some("needs-auth") => ServerStage::NeedsLogin,
            Some("disabled") => ServerStage::Off,
            _ => ServerStage::Connecting,
        },
        tools: status["tools"].as_array().map_or(0, Vec::len),
        problem: status["error"].as_str().map(str::to_owned),
    })
}

/// Onde um servidor foi guardado e com que configuração. As chaves passam a ser escondidas.
fn find(paths: &Paths, work_dir: &Path, name: &str, scope: Scope) -> Option<Value> {
    let servers = match scope {
        Scope::User => read_json(&paths.state)["mcpServers"].take(),
        Scope::Local => {
            let mut projects = read_json(&paths.state)["projects"].take();
            // O Claude Code guarda pela raiz do repositório, com as barras ao contrário.
            let above: Vec<_> = work_dir.ancestors().map(paths::key).collect();
            let projects = projects.as_object_mut()?.iter_mut();
            let mut ours: Vec<_> = projects
                .filter_map(|(folder, project)| {
                    let folder = paths::key(&std::path::absolute(folder).ok()?);
                    let far = above.iter().position(|above| *above == folder)?;
                    Some((far, project["mcpServers"].take()))
                })
                .collect();
            ours.sort_by_key(|(far, _)| *far);
            let mut ours = ours.into_iter().map(|(_, servers)| servers);
            ours.find(|servers| !servers[name].is_null())?
        }
        Scope::Project => {
            let files = work_dir.ancestors().map(|folder| folder.join(".mcp.json"));
            let mut servers = files.map(|file| read_json(&file)["mcpServers"].take());
            servers.find(|servers| !servers[name].is_null())?
        }
        Scope::Other => return None,
    };
    let config = servers.get(name)?.clone();
    hide_secrets(&config);
    Some(config)
}

/// O que o Claude Code aceita como nome.
pub fn is_name(name: &str) -> bool {
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    !name.is_empty() && name.chars().all(allowed)
}

pub async fn remove(cli: &Cli, name: &str, scope: Scope) -> Result<()> {
    let scope = scope
        .word()
        .context("este servidor não foi adicionado por você")?;
    cli.run(&["mcp", "remove", "-s", scope, "--", name], None).await?;
    Ok(())
}

pub async fn add(cli: &Cli, name: &str, scope: Scope, config: &Value) -> Result<()> {
    let scope = scope.word().context("não dá para guardar um servidor aqui")?;
    // Pela entrada: na linha de comando, as chaves ficariam à vista de outros programas.
    let args = ["mcp", "add-json", "-s", scope, "--", name, "-"];
    cli.run(&args, Some(&config.to_string())).await?;
    Ok(())
}

fn arguments(config: &Value) -> impl Iterator<Item = &str> {
    let args = config["args"].as_array().into_iter().flatten();
    args.filter_map(Value::as_str)
}

/// Além das variáveis e dos cabeçalhos, há servidores que recebem a chave como argumento
/// ou no endereço.
pub fn hide_secrets(config: &Value) {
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

/// Esvazia o que `hide_secrets` esconde. Diz se havia algo.
pub fn strip_secrets(config: &mut Value) -> bool {
    let mut found = false;
    let mut empty = |value: &mut Value, with: String| {
        found |= !with.is_empty() || value.as_str().is_some_and(|text| !text.is_empty());
        *value = with.into();
    };
    for field in ["env", "headers"] {
        for (name, value) in config
            .get_mut(field)
            .and_then(Value::as_object_mut)
            .into_iter()
            .flatten()
        {
            if secrets::is_secret_field(name, value.as_str().unwrap_or_default()) {
                empty(value, String::new());
            }
        }
    }
    let mut option = String::new();
    for value in config
        .get_mut("args")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let word = value.as_str().unwrap_or_default().to_owned();
        let named = word.split_once('=').filter(|(name, _)| name.starts_with('-'));
        if let Some((name, secret)) = named {
            if secrets::is_secret_name(name) && !secret.is_empty() {
                empty(value, format!("{name}="));
            }
        } else if secrets::is_secret_name(&option) && !word.starts_with('-') {
            empty(value, String::new());
        } else if let Some(url) = strip_url(&word) {
            empty(value, url);
        }
        // Em "--chave=valor", o que vem depois já é outra coisa.
        option = if word.starts_with('-') && !word.contains('=') {
            word
        } else {
            String::new()
        };
    }
    if let Some(url) = config["url"].as_str().and_then(strip_url) {
        empty(&mut config["url"], url);
    }
    found
}

/// O endereço sem a senha e sem o valor dos campos que `hide_url` esconde; nada, se não os tem.
fn strip_url(text: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(text).ok()?;
    let mut found = url.password().is_some();
    let fields: Vec<_> = url
        .query_pairs()
        .map(|(name, value)| {
            let secret = secrets::is_secret_name(&name) && !value.is_empty();
            found |= secret;
            let value = if secret { String::new() } else { value.into_owned() };
            (name.into_owned(), value)
        })
        .collect();
    if !found {
        return None;
    }
    _ = url.set_password(None);
    if !fields.is_empty() {
        url.query_pairs_mut().clear().extend_pairs(fields);
    }
    Some(url.to_string())
}

/// O campo que ficou vazio, por exemplo depois de `strip_secrets`: sem ele, o servidor não abre.
pub fn missing(config: &Value) -> Option<String> {
    let mut fields = ["env", "headers"]
        .into_iter()
        .flat_map(|field| config[field].as_object().into_iter().flatten());
    if let Some((name, _)) = fields.find(|(_, value)| *value == "") {
        return Some(name.clone());
    }
    let mut option = "";
    for word in arguments(config) {
        match word.split_once('=') {
            _ if word.is_empty() && !option.is_empty() => return Some(option.to_owned()),
            Some((name, "")) if name.starts_with('-') => return Some(name.to_owned()),
            _ => option = if word.starts_with('-') { word } else { "" },
        }
    }
    let texts = arguments(config).chain(config["url"].as_str());
    texts
        .filter_map(|text| reqwest::Url::parse(text).ok())
        .find_map(|url| {
            let mut fields = url.query_pairs();
            let empty = fields.find(|(name, value)| secrets::is_secret_name(name) && value.is_empty());
            empty.map(|(name, _)| name.into_owned())
        })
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
    /// Em todas as pastas ou só na de trabalho.
    pub scope: Scope,
    pub work_dir: String,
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
    pub taken: Vec<String>,
}

impl ServerForm {
    /// Formulário de um servidor novo.
    pub fn new(work_dir: &str, taken: Vec<String>) -> Self {
        Self {
            work_dir: work_dir.to_owned(),
            taken,
            ..Self::default()
        }
    }

    /// Formulário para mudar um servidor que já existe.
    pub fn open(paths: &Paths, work_dir: &str, name: &str, scope: Scope) -> Result<Self> {
        let config = find(paths, Path::new(work_dir), name, scope);
        let config = config.context("este servidor não está mais no Claude Code")?;
        let mut form = Self {
            old: Some(name.to_owned()),
            name: name.to_owned(),
            scope,
            work_dir: work_dir.to_owned(),
            remote: config["url"].is_string(),
            ..Self::default()
        };
        form.target = match config["url"].as_str() {
            Some(url) => url.to_owned(),
            None => command_line(&config),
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
        if !is_name(name) {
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
            config["type"] = "stdio".into();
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

/// Entrega o servidor ao Claude Code. Ele não tem um comando para mudar um: o de antes é retirado e,
/// se o novo for recusado, volta.
pub async fn save(paths: &Paths, form: &ServerForm) -> Result<()> {
    if let Some(problem) = form.problem() {
        bail!(problem);
    }
    let work_dir = Path::new(&form.work_dir);
    let cli = if form.scope == Scope::User {
        Cli::outside(paths)?
    } else {
        ensure!(!form.work_dir.is_empty(), "escolha antes uma pasta");
        ensure!(
            trust::is_trusted(paths, work_dir),
            "você ainda não confia nesta pasta"
        );
        Cli::new(paths, work_dir)?
    };
    let before = match &form.old {
        Some(old) => {
            let config = find(paths, work_dir, old, form.scope);
            Some((old, config.context("este servidor não está mais no Claude Code")?))
        }
        None => None,
    };
    let mut config = before
        .as_ref()
        .map_or_else(|| json!({}), |(_, config)| config.clone());
    form.apply(&mut config)?;
    hide_secrets(&config);
    if let Some((old, _)) = &before {
        remove(&cli, old, form.scope).await?;
    }
    let added = add(&cli, form.name.trim(), form.scope, &config).await;
    if let (Err(_), Some((old, config))) = (&added, &before) {
        add(&cli, old, form.scope, config)
            .await
            .context("o servidor de antes também não pôde ser posto de volta")?;
    }
    added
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
    fn stripped_servers_keep_everything_but_the_keys() {
        let kept = json!({
            "command": "npx", "args": ["-y", "pacote", "https://h.com/x?lang=pt"],
            "env": { "PASTA": "C:\\dados", "NODE_ENV": "production" },
        });
        let mut same = kept.clone();
        assert!(!strip_secrets(&mut same) && same == kept);
        assert_eq!(missing(&kept), None);
        for (config, expected, name) in [
            (
                json!({ "command": "a", "env": { "API_KEY": "x1", "PASTA": "D:\\x" } }),
                json!({ "command": "a", "env": { "API_KEY": "", "PASTA": "D:\\x" } }),
                Some("API_KEY"),
            ),
            (
                json!({ "command": "a", "args": ["--token", "x1", "--key=x2", "fim"] }),
                json!({ "command": "a", "args": ["--token", "", "--key=", "fim"] }),
                Some("--token"),
            ),
            (
                json!({ "url": "https://u:p@h.com/mcp?key=x1&lang=pt" }),
                json!({ "url": "https://u@h.com/mcp?key=&lang=pt" }),
                Some("key"),
            ),
            (
                json!({ "command": "pg", "args": ["postgres://u:p@h/db"] }),
                json!({ "command": "pg", "args": ["postgres://u@h/db"] }),
                None,
            ),
        ] {
            let mut config = config;
            assert!(strip_secrets(&mut config));
            assert_eq!(config, expected);
            assert_eq!(missing(&config).as_deref(), name);
            assert!(!strip_secrets(&mut config), "não sobrou nada");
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
