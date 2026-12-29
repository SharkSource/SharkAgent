//! Lê %APPDATA%\SharkAgent\providers.json. O arquivo é relido a cada uso, então
//! mudar uma chave ou um modelo não exige reiniciar o app. A tela de configurações
//! grava por aqui, sem passar a chave pelos canais de mensagens.

use super::source::GitHub;
use super::{protect, secrets};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderConfig {
    pub id: String,
    /// Veja `providers::Kind`.
    pub kind: String,
    pub name: String,
    /// Vazio: a lista é consultada no próprio provedor.
    pub models: Vec<String>,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
}

/// Onde ficam os arquivos que o agente usa.
#[derive(Debug, Clone)]
pub struct Paths {
    pub providers: PathBuf,
    pub conversations: PathBuf,
    /// Skills e plugins do SharkAgent; veja `collection`.
    pub library: PathBuf,
    /// Pasta de configuração do Claude Code, de onde se importam skills e plugins.
    pub claude: PathBuf,
    pub github: GitHub,
    /// Servidores MCP do usuário, com as chaves deles; veja `servers`.
    pub servers: PathBuf,
}

impl Paths {
    pub fn from_env() -> Self {
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        let home = || var("USERPROFILE").or_else(|| var("HOME")).unwrap_or_default();
        let app_data = || var("APPDATA").unwrap_or_else(|| home().join(".config"));
        Self::new(
            var("SHARKAGENT_CONFIG").unwrap_or_else(|| app_data().join("SharkAgent").join("providers.json")),
            var("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home().join(".claude")),
        )
    }

    pub fn new(providers: PathBuf, claude: PathBuf) -> Self {
        let conversations = providers.with_file_name("conversations");
        let library = providers.with_file_name("library");
        Self {
            servers: servers_file(&providers),
            library,
            providers,
            conversations,
            claude,
            github: GitHub::default(),
        }
    }
}

pub fn servers_file(providers: &Path) -> PathBuf {
    providers.with_file_name("mcp.json")
}

fn template() -> Value {
    json!({ "providers": [
        { "id": "claude", "type": "claude-code", "name": "Claude", "models": ["default", "opus", "sonnet", "haiku"] },
        { "id": "openai", "type": "openai", "name": "OpenAI", "apiKey": "", "models": [] },
        { "id": "gemini", "type": "google", "name": "Gemini", "apiKey": "", "models": [] },
        { "id": "ollama", "type": "openai-compatible", "name": "Ollama", "baseUrl": "http://localhost:11434/v1", "models": [] },
    ]})
}

/// Uma alteração por vez: a janela e o agente gravam o mesmo arquivo.
static WRITING: Mutex<()> = Mutex::new(());

/// Uma chave escrita à mão, ou por uma versão antiga, sai daqui já cifrada no arquivo.
pub fn load(path: &Path) -> Result<Vec<ProviderConfig>> {
    let (providers, plain) = read(path)?;
    if plain {
        // Num arquivo só de leitura a chave continua valendo, como está.
        _ = change(path, |_| Ok(()));
    }
    Ok(providers)
}

/// A lista e se há nela alguma chave sem cifra. Os erros citam só o caminho e o nome do campo: o
/// conteúdo pode ter chaves.
fn read(path: &Path) -> Result<(Vec<ProviderConfig>, bool)> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let text = format!("{:#}\n", template());
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(path, &text).context("não foi possível criar providers.json")?;
            text
        }
        Err(error) => return Err(error).context("não foi possível ler providers.json"),
    };
    let Ok(file) = serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}')) else {
        bail!("providers.json não é um JSON válido ({})", path.display());
    };
    let Some(items) = file["providers"].as_array() else {
        bail!(
            "providers.json não tem a lista \"providers\" ({})",
            path.display()
        );
    };
    let mut plain = false;
    let mut providers: Vec<ProviderConfig> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let mut item = item.clone();
        // A chave é registrada antes de qualquer validação poder falhar.
        if let Some(stored) = item["apiKey"].as_str() {
            plain |= is_plain(stored);
            let key = protect::reveal(stored).unwrap_or_default();
            secrets::register(&key);
            item["apiKey"] = key.into();
        }
        let provider = read_provider(&item).map_err(|field| {
            anyhow::anyhow!(
                "providers.json tem um campo inválido: providers.{index}.{field} ({})",
                path.display()
            )
        })?;
        if providers.iter().any(|other| other.id == provider.id) {
            bail!("providers.json repete o id \"{}\"", provider.id);
        }
        providers.push(provider);
    }
    Ok((providers, plain))
}

fn is_plain(key: &str) -> bool {
    !key.is_empty() && !protect::is_protected(key)
}

/// Alteração feita na tela de configurações.
pub struct ProviderEdit {
    /// `None` acrescenta um provedor.
    pub id: Option<String>,
    pub kind: String,
    pub name: String,
    pub base_url: String,
    /// `None` mantém a chave atual.
    pub api_key: Option<String>,
}

pub fn is_valid_url(text: &str) -> bool {
    reqwest::Url::parse(text.trim()).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

pub fn save(path: &Path, edit: &ProviderEdit) -> Result<()> {
    if let Some(key) = &edit.api_key {
        secrets::register(key.trim());
    }
    change(path, |items| {
        let position = match &edit.id {
            Some(id) => items
                .iter()
                .position(|item| item["id"] == id.as_str())
                .context("este provedor não existe mais em providers.json")?,
            None => {
                let id = new_id(&edit.name, items);
                items.push(json!({ "id": id, "type": edit.kind }));
                items.len() - 1
            }
        };
        let item = &mut items[position];
        item["name"] = edit.name.trim().into();
        if !edit.base_url.trim().is_empty() {
            item["baseUrl"] = edit.base_url.trim().into();
        }
        if let Some(key) = &edit.api_key {
            item["apiKey"] = key.trim().into();
        }
        Ok(())
    })
}

pub fn remove(path: &Path, id: &str) -> Result<()> {
    change(path, |items| {
        items.retain(|item| item["id"] != id);
        Ok(())
    })
}

/// Altera a lista, preservando os campos que o app não conhece, e cifra as chaves.
fn change(path: &Path, edit: impl FnOnce(&mut Vec<Value>) -> Result<()>) -> Result<()> {
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    read(path)?; // cria o arquivo, se preciso, e recusa um que esteja inválido
    let text = std::fs::read_to_string(path)?;
    let mut file: Value = serde_json::from_str(text.trim_start_matches('\u{FEFF}'))?;
    let items = file["providers"]
        .as_array_mut()
        .context("lista de provedores ausente")?;
    edit(items)?;
    for item in items {
        let plain = item["apiKey"].as_str().filter(|key| is_plain(key));
        if let Some(key) = plain.and_then(protect::protect) {
            item["apiKey"] = key.into();
        }
    }
    // Grava ao lado e renomeia, para uma queda no meio não perder as chaves.
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, format!("{file:#}\n"))
        .and_then(|()| std::fs::rename(&temporary, path))
        .context("não foi possível salvar providers.json")
}

fn new_id(name: &str, items: &[Value]) -> String {
    let words = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty());
    let base = words.collect::<Vec<_>>().join("-").to_lowercase();
    let base = if base.is_empty() {
        "provedor".to_owned()
    } else {
        base
    };
    let used = |id: &str| items.iter().any(|item| item["id"] == id);
    (2..)
        .map(|number| format!("{base}-{number}"))
        .find(|id| !used(id))
        .filter(|_| used(&base))
        .unwrap_or(base)
}

/// Em erro, devolve o nome do campo.
fn read_provider(item: &Value) -> Result<ProviderConfig, &'static str> {
    let optional = |field: &'static str| match &item[field] {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.clone()).filter(|text| !text.is_empty())),
        _ => Err(field),
    };
    let id = optional("id")?.ok_or("id")?;
    let base_url = optional("baseUrl")?;
    if base_url
        .as_ref()
        .is_some_and(|url| reqwest::Url::parse(url).is_err())
    {
        return Err("baseUrl");
    }
    let models = match &item["models"] {
        Value::Null => Vec::new(),
        Value::Array(models) => {
            let names = models
                .iter()
                .map(|name| name.as_str().filter(|name| !name.is_empty()).map(str::to_owned));
            names.collect::<Option<_>>().ok_or("models")?
        }
        _ => return Err("models"),
    };
    Ok(ProviderConfig {
        kind: optional("type")?.ok_or("type")?,
        name: optional("name")?.unwrap_or_else(|| id.clone()),
        models,
        api_key: optional("apiKey")?,
        base_url: base_url.map(|url| url.trim_end_matches('/').to_owned()),
        id,
    })
}
