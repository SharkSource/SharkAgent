//! O acesso à rede: o cliente HTTP e os erros dele, ditos de forma que dê para resolver.

use anyhow::{Context, Result, anyhow, bail};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, Url};
use serde_json::Value;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_REDIRECTS: usize = 5;

pub fn client() -> Result<Client> {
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

/// O reqwest só retira as chaves dos cabeçalhos que conhece; as demais, como as dos servidores
/// MCP, iriam junto para outro servidor ou sem criptografia.
fn stays_home(from: &Url, to: &Url) -> bool {
    let encrypted = to.scheme() == "https" || from.scheme() == to.scheme();
    let same_port = from.port_or_known_default() == to.port_or_known_default();
    from.host_str() == to.host_str() && encrypted && (same_port || from.scheme() != to.scheme())
}

pub fn network_error(error: reqwest::Error) -> anyhow::Error {
    let host = error
        .url()
        .and_then(|url| url.host_str())
        .unwrap_or("o servidor")
        .to_owned();
    // A causa mais interna é a que diz algo útil, ex.: "conexão recusada".
    if error.is_connect() {
        return anyhow!("não foi possível conectar a {host}; confira se o serviço está ligado");
    }
    if error.is_timeout() {
        return anyhow!("{host} demorou demais para responder");
    }
    let error = error.without_url();
    let mut cause: &dyn std::error::Error = &error;
    while let Some(source) = cause.source() {
        cause = source;
    }
    anyhow!("falha na comunicação com {host}: {cause}")
}

pub async fn http_error(response: Response) -> anyhow::Error {
    let status = response.status();
    let body: Value = response.json().await.unwrap_or_default();
    let message =
        error_message(&body).unwrap_or_else(|| status.canonical_reason().unwrap_or("erro").to_owned());
    anyhow!("{message} (HTTP {})", status.as_u16())
}

fn error_message(body: &Value) -> Option<String> {
    let error = &body["error"];
    let text = error["message"]
        .as_str()
        .or(error.as_str())
        .or(body["message"].as_str());
    text.map(str::to_owned)
}

/// Lê um corpo `text/event-stream`, devolvendo o JSON de cada evento.
pub struct Events {
    response: Response,
    buffer: Vec<u8>,
    data: String,
    ended: bool,
}

impl Events {
    pub fn new(response: Response) -> Self {
        Self {
            response,
            buffer: Vec::new(),
            data: String::new(),
            ended: false,
        }
    }

    pub async fn next(&mut self) -> Result<Option<Value>> {
        loop {
            while let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                if let Some(event) = self.line(String::from_utf8_lossy(&line).trim_end())? {
                    return Ok(Some(event));
                }
            }
            if self.ended {
                return Ok(None);
            }
            match self.response.chunk().await.map_err(network_error)? {
                Some(chunk) => self.buffer.extend_from_slice(&chunk),
                None => {
                    self.ended = true;
                    // Fecha um último evento que tenha vindo sem a linha em branco.
                    self.buffer.extend_from_slice(b"\n\n");
                }
            }
        }
    }

    fn line(&mut self, line: &str) -> Result<Option<Value>> {
        if let Some(data) = line.strip_prefix("data:") {
            self.data.push_str(data.trim_start());
            return Ok(None);
        }
        if !line.is_empty() || self.data.is_empty() {
            return Ok(None);
        }
        let data = std::mem::take(&mut self.data);
        let event: Value = serde_json::from_str(&data).context("o servidor enviou uma resposta ilegível")?;
        if !event["error"].is_null()
            && let Some(message) = error_message(&event)
        {
            bail!(message);
        }
        Ok(Some(event))
    }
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
