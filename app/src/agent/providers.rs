//! Liga cada "type" do providers.json a um adaptador. Um provedor novo entra
//! aqui, sem nenhuma mudança na interface.

use super::adapter::{AgentAdapter, Emit, SessionConfig};
use super::claude::{Claude, find_claude};
use super::config::ProviderConfig;
use super::generic::Generic;
use super::log::log;
use super::models::{Api, Model, http_error, network_error};
use crate::protocol::Provider;
use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(4);

enum Kind {
    ClaudeCode,
    Http(Api),
}

fn kind(provider: &ProviderConfig) -> Result<Kind> {
    Ok(match provider.kind.as_str() {
        "claude-code" => Kind::ClaudeCode,
        "openai" => Kind::Http(Api::Responses),
        "google" => Kind::Http(Api::Gemini),
        // Ollama, LM Studio, OpenRouter e outros que falam o formato da OpenAI.
        "openai-compatible" => Kind::Http(Api::Chat),
        other => bail!(
            "tipo \"{other}\" desconhecido em providers.json (use claude-code, openai, google ou openai-compatible)"
        ),
    })
}

pub fn http_client() -> Result<Client> {
    // Sem limite para a resposta: modelos locais podem demorar a começar.
    let client = Client::builder().connect_timeout(CONNECT_TIMEOUT).build();
    client.context("não foi possível preparar o acesso à rede")
}

fn model(provider: &ProviderConfig, api: Api, name: &str, client: &Client) -> Result<Model> {
    let default_url = match api {
        Api::Chat => None,
        Api::Responses => Some("https://api.openai.com/v1"),
        Api::Gemini => Some("https://generativelanguage.googleapis.com/v1beta"),
    };
    if api != Api::Chat && provider.api_key.is_none() {
        bail!("falta a chave de API de {}", provider.name);
    }
    let base_url = provider.base_url.as_deref().or(default_url);
    Ok(Model {
        api,
        base_url: base_url
            .with_context(|| format!("falta o endereço de {}", provider.name))?
            .to_owned(),
        api_key: provider.api_key.clone(),
        name: name.to_owned(),
        client: client.clone(),
    })
}

pub async fn start(config: SessionConfig, client: &Client, emit: Emit) -> Result<Arc<dyn AgentAdapter>> {
    match kind(&config.provider)? {
        Kind::ClaudeCode => Claude::start(config, emit).await,
        Kind::Http(api) => {
            let model = model(&config.provider, api, &config.model, client)?;
            Generic::start(config, model, emit)
        }
    }
}

/// Nunca falha: um provedor fora do ar aparece na lista, com o motivo e sem modelos.
pub async fn describe(provider: ProviderConfig, client: Client) -> Provider {
    let (models, problem) = match list_models(&provider, &client).await {
        Ok(models) if models.is_empty() => (models, Some("nenhum modelo disponível".to_owned())),
        Ok(models) => (models, None),
        Err(error) => {
            log(format!("modelos de \"{}\" indisponíveis: {error:#}", provider.id));
            (Vec::new(), Some(format!("{error:#}")))
        }
    };
    Provider {
        id: provider.id,
        kind: provider.kind,
        name: provider.name,
        models,
        base_url: provider.base_url.unwrap_or_default(),
        has_key: provider.api_key.is_some(),
        problem,
    }
}

async fn list_models(provider: &ProviderConfig, client: &Client) -> Result<Vec<String>> {
    match kind(provider)? {
        Kind::ClaudeCode => _ = find_claude()?,
        Kind::Http(api) => _ = model(provider, api, "", client)?,
    }
    if provider.models.is_empty() {
        discover(provider, client).await
    } else {
        Ok(provider.models.clone())
    }
}

async fn discover(provider: &ProviderConfig, client: &Client) -> Result<Vec<String>> {
    let Kind::Http(api) = kind(provider)? else {
        return Ok(["default", "opus", "sonnet", "haiku"].map(str::to_owned).to_vec());
    };
    let model = model(provider, api, "", client)?;
    let query = if api == Api::Gemini { "?pageSize=1000" } else { "" };
    let request = client
        .get(format!("{}/models{query}", model.base_url))
        .timeout(DISCOVERY_TIMEOUT);
    let response = model.authorize(request).send().await.map_err(network_error)?;
    if !response.status().is_success() {
        return Err(http_error(response).await);
    }
    let body: Value = response.json().await.context("lista de modelos ilegível")?;

    let list = |field: &str| body[field].as_array().cloned().unwrap_or_default();
    let name = |item: &Value, field: &str| item[field].as_str().unwrap_or_default().to_owned();
    if api == Api::Gemini {
        let generates = |item: &Value| {
            let methods = item["supportedGenerationMethods"].as_array();
            methods.is_some_and(|methods| methods.iter().any(|method| method == "generateContent"))
        };
        let models = list("models").into_iter().filter(generates);
        return Ok(models
            .map(|item| name(&item, "name").trim_start_matches("models/").to_owned())
            .collect());
    }
    let mut models: Vec<String> = list("data").iter().map(|item| name(item, "id")).collect();
    if api == Api::Responses {
        models.retain(|id| is_openai_chat(id));
    }
    models.sort();
    Ok(models)
}

/// A lista da OpenAI mistura modelos de áudio, imagem e embeddings.
fn is_openai_chat(id: &str) -> bool {
    let reasoning = id
        .strip_prefix('o')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    let other = ["audio", "image", "realtime", "transcribe", "tts", "instruct"];
    (reasoning || id.starts_with("gpt") || id.starts_with("codex"))
        && !other.iter().any(|word| id.contains(word))
}
