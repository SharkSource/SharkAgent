//! Liga cada "type" do providers.json a um adaptador. Um provedor novo entra
//! aqui, sem nenhuma mudança na interface.

use super::adapter::{AgentAdapter, Emit, SessionConfig};
use super::bridge::Link;
use super::claude::{self, Claude};
use super::config::{Paths, ProviderConfig};
use super::generic::Generic;
use super::log::log;
use super::models::{Api, Model, http_error, network_error};
use crate::protocol::{Limit, ModelItem, Provider};
use anyhow::{Context, Result, bail, ensure};
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_REDIRECTS: usize = 5;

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
    let client = Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(Policy::custom(|attempt| {
            let last = attempt.previous().last();
            if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error("o servidor redireciona sem parar")
            } else if last.is_some_and(|last| stays_home(last, attempt.url())) {
                attempt.follow()
            } else {
                attempt.error("o servidor quis mandar o pedido, com a chave, para outro endereço")
            }
        }))
        .build();
    client.context("não foi possível preparar o acesso à rede")
}

/// O reqwest só retira as chaves dos cabeçalhos que conhece; as demais, como a do Gemini e as
/// dos servidores MCP, iriam junto para outro servidor ou sem criptografia.
fn stays_home(from: &Url, to: &Url) -> bool {
    let encrypted = to.scheme() == "https" || from.scheme() == to.scheme();
    let same_port = from.port_or_known_default() == to.port_or_known_default();
    from.host_str() == to.host_str() && encrypted && (same_port || from.scheme() != to.scheme())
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
        limits: Mutex::default(),
    })
}

pub async fn start(
    config: SessionConfig,
    client: &Client,
    link: &Link,
    emit: Emit,
) -> Result<Arc<dyn AgentAdapter>> {
    match kind(&config.provider)? {
        Kind::ClaudeCode => Claude::start(config, link, emit).await,
        Kind::Http(api) => {
            let model = model(&config.provider, api, &config.model, client)?;
            Generic::start(config, model, emit)
        }
    }
}

/// Quanto já foi usado do plano. Os provedores HTTP só informam isso junto com uma resposta.
pub async fn limits(provider: &ProviderConfig, paths: &Paths, link: &Link) -> Result<Vec<Limit>> {
    match kind(provider)? {
        Kind::ClaudeCode => claude::limits(provider, paths.program.as_ref(), link).await,
        Kind::Http(_) => bail!("{} só informa os limites ao responder", provider.name),
    }
}

/// Nunca falha: um provedor fora do ar aparece na lista, com o motivo e sem modelos.
pub async fn describe(provider: ProviderConfig, paths: Paths, client: Client, link: Arc<Link>) -> Provider {
    let (models, problem) = match list_models(&provider, &paths, &client, &link).await {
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

async fn list_models(
    provider: &ProviderConfig,
    paths: &Paths,
    client: &Client,
    link: &Link,
) -> Result<Vec<ModelItem>> {
    let api = match kind(provider)? {
        Kind::Http(api) => api,
        Kind::ClaudeCode => {
            let known = claude::models(provider, paths.program.as_ref(), link).await?;
            ensure!(!known.is_empty(), "o Claude Code não informou nenhum modelo");
            return Ok(claude::choose(known, &provider.models));
        }
    };
    // Confere a configuração mesmo quando não há o que perguntar ao servidor.
    _ = model(provider, api, "", client)?;
    let ids = if provider.models.is_empty() {
        discover(provider, api, client).await?
    } else {
        provider.models.clone()
    };
    Ok(ids.into_iter().map(ModelItem::plain).collect())
}

async fn discover(provider: &ProviderConfig, api: Api, client: &Client) -> Result<Vec<String>> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_do_not_follow_a_redirect_to_another_server() {
        let stays = |from: &str, to: &str| stays_home(&from.parse().unwrap(), &to.parse().unwrap());
        assert!(stays("https://a.com/v1", "https://a.com/v2"));
        assert!(stays("http://a.com/v1", "https://a.com/v1"));
        assert!(!stays("https://a.com/v1", "http://a.com/v1"));
        assert!(!stays("https://a.com/v1", "https://b.com/v1"));
        assert!(!stays("http://127.0.0.1:80/", "http://127.0.0.1:8080/"));
    }
}
