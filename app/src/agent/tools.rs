//! Ferramentas dos provedores sem agente próprio. As que alteram algo, e
//! qualquer acesso fora da pasta de trabalho, exigem permissão.

use super::adapter::Cancel;
use super::paths::{self, Protected, canonical};
use super::shell;
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const MAX_OUTPUT: usize = 30_000;
const MAX_FILE_BYTES: u64 = 5_000_000;
const MAX_SEARCH_BYTES: u64 = 1_000_000;
const MAX_MATCHES: usize = 200;
const MAX_ENTRIES: usize = 500;
const IGNORED_DIRS: [&str; 7] = [
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "__pycache__",
];

pub struct Context {
    pub work_dir: PathBuf,
    /// O providers.json. Nenhuma ferramenta pode abri-lo, nem o mcp.json ao lado dele.
    pub protected: PathBuf,
}

impl Context {
    /// Caminho real. `allowed` diz se o usuário permitiu este acesso; sem isso, uma pasta
    /// trocada por um atalho depois da checagem levaria a ferramenta para fora.
    fn resolve(&self, path: &str, allowed: bool) -> Result<PathBuf> {
        let found = paths::resolve(&self.work_dir, path, &self.protected)?;
        ensure!(
            allowed || !found.outside,
            "o caminho mudou e agora está fora da pasta de trabalho: {path}"
        );
        Ok(found.path)
    }
}

fn here() -> String {
    ".".into()
}

fn default_timeout() -> u64 {
    120
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "name", content = "input", rename_all = "snake_case")]
pub enum Tool {
    ReadFile {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },
    WriteFile {
        path: String,
        content: String,
    },
    EditFile {
        path: String,
        old_text: String,
        new_text: String,
        #[serde(default)]
        replace_all: bool,
    },
    ListDir {
        #[serde(default = "here")]
        path: String,
    },
    SearchText {
        text: String,
        #[serde(default = "here")]
        path: String,
        #[serde(default)]
        ignore_case: bool,
    },
    RunCommand {
        command: String,
        #[serde(default = "default_timeout")]
        timeout_seconds: u64,
    },
}

/// Nome, descrição e parâmetros em JSON Schema, só com o que todos os provedores aceitam.
pub type Definition = (&'static str, String, Value);

pub fn definitions() -> Vec<Definition> {
    let text = |description: &str| json!({ "type": "string", "description": description });
    let path = text("Caminho relativo à pasta de trabalho, ou absoluto");
    let schema = |properties: Value, required: &[&str]| json!({ "type": "object", "properties": properties, "required": required });
    vec![
        (
            "read_file",
            "Lê um arquivo de texto. Use offset e limit (em linhas) para arquivos longos.".into(),
            schema(
                json!({
                    "path": path,
                    "offset": { "type": "integer", "description": "Primeira linha, a partir de 1" },
                    "limit": { "type": "integer", "description": "Quantidade de linhas" },
                }),
                &["path"],
            ),
        ),
        (
            "write_file",
            "Cria um arquivo ou substitui todo o conteúdo dele. Para mudanças pontuais, prefira edit_file.".into(),
            schema(json!({ "path": path, "content": text("Conteúdo completo") }), &["path", "content"]),
        ),
        (
            "edit_file",
            "Troca um trecho exato de um arquivo. old_text precisa ser único, a menos que replace_all seja true.".into(),
            schema(
                json!({
                    "path": path,
                    "old_text": text("Trecho exato, com a indentação original"),
                    "new_text": text("Texto que entra no lugar"),
                    "replace_all": { "type": "boolean", "description": "Troca todas as ocorrências" },
                }),
                &["path", "old_text", "new_text"],
            ),
        ),
        (
            "list_dir",
            "Lista arquivos e pastas (pastas terminam com /).".into(),
            schema(json!({ "path": text("Pasta; padrão: a de trabalho") }), &[]),
        ),
        (
            "search_text",
            "Busca um texto literal nos arquivos de uma pasta, recursivamente. Retorna caminho:linha: conteúdo.".into(),
            schema(
                json!({
                    "text": text("Texto literal, sem regex"),
                    "path": text("Pasta ou arquivo; padrão: a pasta de trabalho"),
                    "ignore_case": { "type": "boolean", "description": "Ignora maiúsculas e minúsculas" },
                }),
                &["text"],
            ),
        ),
        (
            "run_command",
            format!("Executa um comando na pasta de trabalho, em {}. Não aceita comandos interativos.", shell::NAME),
            schema(
                json!({
                    "command": text("Comando a executar"),
                    "timeout_seconds": { "type": "integer", "description": "De 1 a 600; padrão: 120" },
                }),
                &["command"],
            ),
        ),
    ]
}

impl Tool {
    pub fn parse(name: &str, input: &Value) -> Result<Self> {
        let tool: Self = serde_json::from_value(json!({ "name": name, "input": input }))
            .map_err(|error| anyhow::anyhow!("chamada inválida de {name}: {error}"))?;
        let valid = match &tool {
            Self::ReadFile { offset, limit, .. } => *offset != Some(0) && *limit != Some(0),
            Self::EditFile { old_text, .. } => !old_text.is_empty(),
            Self::SearchText { text, .. } => !text.is_empty(),
            Self::RunCommand {
                command,
                timeout_seconds,
            } => !command.trim().is_empty() && (1..=600).contains(timeout_seconds),
            _ => true,
        };
        ensure!(valid, "chamada inválida de {name}: valor vazio ou fora do limite");
        Ok(tool)
    }

    /// Argumentos completos, já com os valores padrão.
    pub fn input(&self) -> Value {
        serde_json::to_value(self)
            .map(|mut tool| tool["input"].take())
            .unwrap_or_default()
    }

    pub fn needs_permission(&self, context: &Context) -> Result<bool> {
        match self {
            Self::ReadFile { path, .. } | Self::ListDir { path } | Self::SearchText { path, .. } => {
                paths::needs_permission(&context.work_dir, path, &context.protected)
            }
            Self::WriteFile { .. } | Self::EditFile { .. } | Self::RunCommand { .. } => Ok(true),
        }
    }

    /// `allowed`: o usuário permitiu esta chamada.
    pub async fn run(self, context: Arc<Context>, cancel: Cancel, allowed: bool) -> Result<String> {
        if let Self::RunCommand {
            command,
            timeout_seconds,
        } = self
        {
            let timeout = Duration::from_secs(timeout_seconds);
            let output = shell::run(&command, &context.work_dir, timeout, &cancel).await?;
            let status = match output.exit_code {
                _ if output.timed_out => format!("encerrado após {timeout_seconds}s"),
                Some(code) => format!("código de saída {code}"),
                None => "encerrado".to_owned(),
            };
            let text = format!("{}\n[{status}]", shorten(output.text.trim_end(), output.omitted));
            return Ok(text.trim_start().to_owned());
        }
        tokio::task::spawn_blocking(move || self.run_on_files(&context, &cancel, allowed)).await?
    }

    fn run_on_files(self, context: &Context, cancel: &Cancel, allowed: bool) -> Result<String> {
        match self {
            Self::ReadFile { path, offset, limit } => {
                read_file(&context.resolve(&path, allowed)?, offset, limit)
            }
            Self::WriteFile { path, content } => {
                let target = context.resolve(&path, allowed)?;
                if let Some(folder) = target.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                std::fs::write(target, content)?;
                Ok(format!("Arquivo gravado: {path}"))
            }
            Self::EditFile {
                path,
                old_text,
                new_text,
                replace_all,
            } => {
                let target = context.resolve(&path, allowed)?;
                let (text, count) = edit(&read_text(&target)?, old_text, new_text, replace_all)?;
                std::fs::write(target, text)?;
                Ok(format!("{count} trecho(s) alterado(s) em {path}"))
            }
            Self::ListDir { path } => list_dir(&context.resolve(&path, allowed)?),
            Self::SearchText {
                text,
                path,
                ignore_case,
            } => {
                let root = context.resolve(&path, allowed)?;
                let mut search = Search {
                    needle: if ignore_case { text.to_lowercase() } else { text },
                    ignore_case,
                    base: canonical(&context.work_dir)?,
                    protected: Protected::new(&context.protected)?,
                    cancel,
                    matches: Vec::new(),
                };
                search.run(&root)
            }
            Self::RunCommand { .. } => unreachable!("tratado em `run`"),
        }
    }
}

pub fn truncate(text: &str) -> String {
    shorten(text, 0)
}

/// `omitted` conta o que já ficou de fora do meio do texto.
fn shorten(text: &str, omitted: usize) -> String {
    let count = text.chars().count();
    if count <= MAX_OUTPUT {
        return text.to_owned();
    }
    let half = MAX_OUTPUT / 2;
    let start: String = text.chars().take(half).collect();
    let end: String = text.chars().skip(count - half).collect();
    format!(
        "{start}\n\n[... {} caracteres omitidos ...]\n\n{end}",
        count - MAX_OUTPUT + omitted
    )
}

fn read_text(path: &Path) -> Result<String> {
    let info = std::fs::metadata(path).context("não foi possível abrir o arquivo")?;
    ensure!(info.is_file(), "não é um arquivo");
    ensure!(
        info.len() <= MAX_FILE_BYTES,
        "arquivo grande demais ({} bytes)",
        info.len()
    );
    String::from_utf8(std::fs::read(path)?).map_err(|_| anyhow::anyhow!("o arquivo não é texto UTF-8"))
}

fn read_file(path: &Path, offset: Option<usize>, limit: Option<usize>) -> Result<String> {
    let text = read_text(path)?;
    if text.is_empty() {
        return Ok("(arquivo vazio)".into());
    }
    if offset.is_none() && limit.is_none() {
        return Ok(truncate(&text));
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let first = offset.unwrap_or(1) - 1;
    if first >= lines.len() {
        return Ok(format!("(o arquivo tem só {} linhas)", lines.len()));
    }
    let end = limit.map_or(lines.len(), |limit| first.saturating_add(limit).min(lines.len()));
    Ok(truncate(&lines[first..end].join("\n")))
}

fn edit(text: &str, mut from: String, mut to: String, replace_all: bool) -> Result<(String, usize)> {
    if !text.contains(&from) && text.contains("\r\n") {
        // Modelos costumam escrever \n mesmo quando o arquivo usa \r\n.
        let crlf = |text: String| text.replace("\r\n", "\n").replace('\n', "\r\n");
        (from, to) = (crlf(from), crlf(to));
    }
    match text.matches(&from).count() {
        0 => bail!("old_text não foi encontrado no arquivo"),
        count if count > 1 && !replace_all => bail!("old_text aparece {count} vezes; inclua mais contexto"),
        count => Ok((text.replace(&from, &to), count)),
    }
}

fn list_dir(path: &Path) -> Result<String> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(path).context("não foi possível abrir a pasta")? {
        let entry = entry?;
        let slash = if entry.file_type()?.is_dir() { "/" } else { "" };
        names.push(format!("{}{slash}", entry.file_name().to_string_lossy()));
    }
    if names.is_empty() {
        return Ok("(pasta vazia)".into());
    }
    names.sort();
    let extra = names.len().saturating_sub(MAX_ENTRIES);
    names.truncate(MAX_ENTRIES);
    if extra > 0 {
        names.push(format!("[... mais {extra} itens]"));
    }
    Ok(names.join("\n"))
}

struct Search<'a> {
    needle: String,
    ignore_case: bool,
    /// Os resultados são relativos a esta pasta.
    base: PathBuf,
    protected: Protected,
    cancel: &'a Cancel,
    matches: Vec<String>,
}

impl Search<'_> {
    fn run(&mut self, root: &Path) -> Result<String> {
        if std::fs::metadata(root)
            .context("caminho não encontrado")?
            .is_dir()
        {
            self.folder(root);
        } else {
            self.file(root);
        }
        if self.matches.is_empty() {
            return Ok("Nenhuma ocorrência.".into());
        }
        if self.matches.len() >= MAX_MATCHES {
            self.matches
                .push(format!("[limite de {MAX_MATCHES} ocorrências atingido]"));
        }
        Ok(truncate(&self.matches.join("\n")))
    }

    fn folder(&mut self, folder: &Path) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if self.cancel.is_cancelled() || self.matches.len() >= MAX_MATCHES {
                return;
            }
            // Links não são seguidos: poderiam sair da pasta ou formar um ciclo.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    if !IGNORED_DIRS.iter().any(|name| entry.file_name() == *name) {
                        self.folder(&entry.path());
                    }
                }
                Ok(kind) if kind.is_file() => self.file(&entry.path()),
                _ => {}
            }
        }
    }

    fn file(&mut self, path: &Path) {
        let small = std::fs::metadata(path).is_ok_and(|info| info.len() <= MAX_SEARCH_BYTES);
        if !small || self.protected.has(path) {
            return;
        }
        let Ok(bytes) = std::fs::read(path) else { return };
        if bytes.contains(&0) {
            return; // binário
        }
        let name = path
            .strip_prefix(&self.base)
            .unwrap_or(path)
            .display()
            .to_string();
        for (index, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
            if self.matches.len() >= MAX_MATCHES {
                return;
            }
            let found = if self.ignore_case {
                line.to_lowercase().contains(&self.needle)
            } else {
                line.contains(&self.needle)
            };
            if found {
                let line: String = line.trim().chars().take(300).collect();
                self.matches.push(format!("{name}:{}: {line}", index + 1));
            }
        }
    }
}
