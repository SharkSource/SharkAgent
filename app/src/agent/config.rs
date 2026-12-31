//! As pastas do app e a conta do Claude. A chave de API e a lista de modelos, as duas opcionais,
//! ficam em %APPDATA%\SharkAgent\providers.json, relido a cada uso. O arquivo vem das versões 1.x,
//! que tinham outros provedores: o que há neles é preservado e não é usado. A tela de ajustes
//! grava por aqui, sem passar a chave pelos canais de mensagens.

use super::migration::backup;
use super::source::GitHub;
use super::{disk, protect, secrets};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// O "type" do Claude no providers.json.
const CLAUDE: &str = "claude-code";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Account {
    /// Sem ela, vale a conta com que o usuário entrou no Claude Code.
    pub api_key: Option<String>,
    /// Vazia: todos os que o Claude Code oferece.
    pub models: Vec<String>,
}

/// Onde ficam os arquivos que o agente usa.
#[derive(Debug, Clone)]
pub struct Paths {
    pub providers: PathBuf,
    /// Conversas das versões 1.x, só para ler.
    pub conversations: PathBuf,
    /// Marcas das conversas do Claude Code; veja `sessions`.
    pub sessions: PathBuf,
    /// As pastas em que o usuário confia; veja `trust`.
    pub trust: PathBuf,
    /// De onde vieram as skills instaladas pelo app; veja `skills`.
    pub skills: PathBuf,
    /// Onde uma skill espera o usuário conferi-la.
    pub incoming: PathBuf,
    /// Pasta de configuração do Claude Code.
    pub claude: PathBuf,
    /// O arquivo em que ele guarda os servidores MCP, com as chaves deles.
    pub state: PathBuf,
    /// As cópias separadas dos projetos; veja `git`.
    pub copies: PathBuf,
    pub github: GitHub,
    /// A ponte com o Claude Code e o SDK dela; veja `bridge`.
    pub bridge: PathBuf,
    /// O programa do Claude Code; sem isto, ele é procurado.
    pub program: Option<PathBuf>,
    /// O programa que o instala; sem isto, o instalador oficial.
    pub installer: Option<PathBuf>,
    /// Há uma janela, e nela o Claude pode usar páginas; veja `browser`.
    pub window: bool,
}

/// A pasta do usuário.
pub fn home() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    home.map(PathBuf::from).unwrap_or_default()
}

impl Paths {
    pub fn from_env() -> Self {
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        let app_data = || var("APPDATA").unwrap_or_else(|| home().join(".config"));
        let mut paths = Self::new(
            var("SHARKAGENT_CONFIG").unwrap_or_else(|| app_data().join("SharkAgent").join("providers.json")),
            var("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home().join(".claude")),
        );
        if var("CLAUDE_CONFIG_DIR").is_none() {
            // Na pasta de sempre, este arquivo fica ao lado dela, e não dentro.
            paths.state = home().join(".claude.json");
        }
        if cfg!(debug_assertions) {
            // Para testar a janela sem instalar nada.
            paths.installer = var("SHARKAGENT_INSTALLER");
        }
        paths
    }

    pub fn new(providers: PathBuf, claude: PathBuf) -> Self {
        Self {
            state: claude.join(".claude.json"),
            skills: providers.with_file_name("skills.json"),
            incoming: providers.with_file_name("incoming"),
            bridge: providers.with_file_name("bridge"),
            program: None,
            installer: None,
            window: false,
            copies: providers.with_file_name("copies"),
            conversations: providers.with_file_name("conversations"),
            sessions: providers.with_file_name("sessions.json"),
            trust: providers.with_file_name("trust.json"),
            providers,
            claude,
            github: GitHub::default(),
        }
    }
}

/// Os servidores MCP das versões 1.x, com as chaves deles.
pub fn servers_file(providers: &Path) -> PathBuf {
    providers.with_file_name("mcp.json")
}

/// Uma alteração por vez: a janela e o agente gravam o mesmo arquivo.
static WRITING: Mutex<()> = Mutex::new(());

/// Uma chave escrita à mão, ou por uma versão antiga, sai daqui já cifrada no arquivo.
pub fn load(path: &Path) -> Result<Account> {
    let Some(file) = read(path)? else {
        return Ok(Account::default());
    };
    let items = file["providers"].as_array().into_iter().flatten();
    let mut plain = false;
    for key in items.filter_map(|item| item["apiKey"].as_str()) {
        plain |= is_plain(key);
        secrets::register(&protect::reveal(key).unwrap_or_default());
    }
    if plain {
        // Num arquivo só de leitura a chave continua valendo, como está.
        _ = change(path, |_| ());
    }
    let items = file["providers"].as_array().into_iter().flatten().enumerate();
    let Some((index, item)) = claude(items) else {
        return Ok(Account::default());
    };
    // O erro cita só o caminho e o nome do campo: o conteúdo pode ter chaves.
    let invalid = |field: &str| {
        format!(
            "providers.json tem um campo inválido: providers.{index}.{field} ({})",
            path.display()
        )
    };
    let api_key = match &item["apiKey"] {
        Value::Null => None,
        Value::String(key) => protect::reveal(key).filter(|key| !key.is_empty()),
        _ => bail!(invalid("apiKey")),
    };
    let models = match &item["models"] {
        Value::Null => Vec::new(),
        Value::Array(models) => {
            let names = models.iter().map(|name| name.as_str().map(str::to_owned));
            let names: Option<Vec<_>> = names.collect();
            names.with_context(|| invalid("models"))?
        }
        _ => bail!(invalid("models")),
    };
    Ok(Account { api_key, models })
}

/// As versões 1.x aceitavam mais de um; vale o que elas criavam ou, sem ele, o primeiro.
fn claude<'a>(items: impl Iterator<Item = (usize, &'a Value)>) -> Option<(usize, &'a Value)> {
    let mut found = None;
    for (index, item) in items.filter(|(_, item)| item["type"] == CLAUDE) {
        if item["id"] == "claude" {
            return Some((index, item));
        }
        found = found.or(Some((index, item)));
    }
    found
}

/// Nada, se o arquivo não existe.
fn read(path: &Path) -> Result<Option<Value>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("não foi possível ler providers.json"),
    };
    let Ok(file) = serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}')) else {
        bail!("providers.json não é um JSON válido ({})", path.display());
    };
    if !file["providers"].is_array() {
        bail!(
            "providers.json não tem a lista \"providers\" ({})",
            path.display()
        );
    }
    Ok(Some(file))
}

fn is_plain(key: &str) -> bool {
    !key.is_empty() && !protect::is_protected(key)
}

pub fn is_valid_url(text: &str) -> bool {
    reqwest::Url::parse(text.trim()).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

/// Guarda a chave de API do Claude ou, sem uma, apaga a que houver.
pub fn save_key(path: &Path, key: Option<&str>) -> Result<()> {
    let key = key.map(str::trim).filter(|key| !key.is_empty());
    if let Some(key) = key {
        secrets::register(key);
    }
    // A de antes não pode sobrar na cópia de segurança.
    let kept = backup(path).join(path.file_name().unwrap_or_default());
    if kept.is_file() {
        change(&kept, |items| {
            let at = claude(items.iter().enumerate()).map(|(index, _)| index);
            if let Some(index) = at {
                items[index]["apiKey"] = "".into();
            }
        })?;
    }
    change(path, |items| {
        let at = claude(items.iter().enumerate()).map(|(index, _)| index);
        let at = at.unwrap_or_else(|| {
            items.push(json!({ "id": "claude", "type": CLAUDE, "name": "Claude", "models": [] }));
            items.len() - 1
        });
        items[at]["apiKey"] = key.unwrap_or_default().into();
    })
}

/// Os provedores das versões 1.x que ainda têm uma chave, pelo nome.
pub fn other_keys(path: &Path) -> Vec<String> {
    let Ok(Some(file)) = read(path) else {
        return Vec::new();
    };
    let items = file["providers"].as_array().into_iter().flatten().enumerate();
    let ours = claude(items.clone()).map(|(index, _)| index);
    items
        .filter(|(index, item)| Some(*index) != ours && has_key(item))
        .map(|(_, item)| {
            let name = item["name"].as_str().or(item["id"].as_str());
            name.unwrap_or("Outro provedor").to_owned()
        })
        .collect()
}

fn has_key(item: &Value) -> bool {
    item["apiKey"].as_str().is_some_and(|key| !key.is_empty())
}

/// Apaga as chaves deles. A do Claude fica.
pub fn erase_other_keys(path: &Path) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    change(path, |items| {
        let ours = claude(items.iter().enumerate()).map(|(index, _)| index);
        for (index, item) in items.iter_mut().enumerate() {
            if Some(index) != ours && has_key(item) {
                item["apiKey"] = "".into();
            }
        }
    })
}

/// Altera a lista, preservando o que o app não conhece, e cifra as chaves.
fn change(path: &Path, edit: impl FnOnce(&mut Vec<Value>)) -> Result<()> {
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut file = read(path)?.unwrap_or_else(|| json!({ "providers": [] }));
    let items = file["providers"].as_array_mut().expect("conferida em read");
    edit(items);
    for item in items {
        let plain = item["apiKey"].as_str().filter(|key| is_plain(key));
        if let Some(key) = plain.and_then(protect::protect) {
            item["apiKey"] = key.into();
        }
    }
    disk::replace(path, format!("{file:#}\n")).context("não foi possível salvar a chave")
}
