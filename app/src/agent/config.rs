//! Lê %APPDATA%\SharkAgent\providers.json. O arquivo é relido a cada uso, então
//! mudar uma chave ou um modelo não exige reiniciar o app. A tela de configurações
//! grava por aqui, sem passar a chave pelos canais de mensagens.

use super::secrets;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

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
    /// Plugins ligados ou desligados pelo usuário neste provedor.
    pub plugins: BTreeMap<String, bool>,
}

/// Onde ficam os arquivos que o agente usa.
#[derive(Debug, Clone)]
pub struct Paths {
    pub providers: PathBuf,
    pub conversations: PathBuf,
    /// Pasta de configuração do Claude Code, com skills e plugins.
    pub claude: PathBuf,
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
        Self {
            providers,
            conversations,
            claude,
        }
    }
}

fn template() -> Value {
    json!({ "providers": [
        { "id": "claude", "type": "claude-code", "name": "Claude", "models": ["default", "opus", "sonnet", "haiku"] },
        { "id": "openai", "type": "openai", "name": "OpenAI", "apiKey": "", "models": [] },
        { "id": "gemini", "type": "google", "name": "Gemini", "apiKey": "", "models": [] },
        { "id": "ollama", "type": "openai-compatible", "name": "Ollama", "baseUrl": "http://localhost:11434/v1", "models": [] },
    ]})
}

/// Os erros citam só o caminho e o nome do campo: o conteúdo pode ter chaves.
pub fn load(path: &Path) -> Result<Vec<ProviderConfig>> {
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
    let mut providers: Vec<ProviderConfig> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        // A chave é registrada antes de qualquer validação poder falhar.
        if let Some(key) = item["apiKey"].as_str() {
            secrets::register(key);
        }
        let provider = read_provider(item).map_err(|field| {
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
    Ok(providers)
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

pub fn set_plugin(path: &Path, provider: &str, plugin: &str, enabled: bool) -> Result<()> {
    change(path, |items| {
        let item = items.iter_mut().find(|item| item["id"] == provider);
        item.context("este provedor não existe mais em providers.json")?["plugins"][plugin] = enabled.into();
        Ok(())
    })
}

pub fn remove(path: &Path, id: &str) -> Result<()> {
    change(path, |items| {
        items.retain(|item| item["id"] != id);
        Ok(())
    })
}

/// Altera a lista, preservando os campos que o app não conhece.
fn change(path: &Path, edit: impl FnOnce(&mut Vec<Value>) -> Result<()>) -> Result<()> {
    load(path)?; // cria o arquivo, se preciso, e recusa um que esteja inválido
    let text = std::fs::read_to_string(path)?;
    let mut file: Value = serde_json::from_str(text.trim_start_matches('\u{FEFF}'))?;
    edit(
        file["providers"]
            .as_array_mut()
            .context("lista de provedores ausente")?,
    )?;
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
    let plugins = match &item["plugins"] {
        Value::Null => BTreeMap::new(),
        plugins => serde_json::from_value(plugins.clone()).map_err(|_| "plugins")?,
    };
    Ok(ProviderConfig {
        plugins,
        kind: optional("type")?.ok_or("type")?,
        name: optional("name")?.unwrap_or_else(|| id.clone()),
        models,
        api_key: optional("apiKey")?,
        base_url: base_url.map(|url| url.trim_end_matches('/').to_owned()),
        id,
    })
}
