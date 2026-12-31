//! O acesso à rede: o cliente HTTP e os erros dele, ditos de forma que dê para resolver.

use anyhow::{Context, Result, anyhow};
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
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
