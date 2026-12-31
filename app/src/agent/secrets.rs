//! Última barreira contra vazamento de chaves: tudo que sai do agente (eventos,
//! logs, conversas salvas) e todo resultado de ferramenta passa por `redact`.

use crate::protocol::Event;
use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

static SECRETS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn secrets() -> MutexGuard<'static, BTreeSet<String>> {
    SECRETS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn register(value: &str) {
    // Valores muito curtos (ex.: "x") não são segredos e poluiriam o texto.
    if value.len() < 8 {
        return;
    }
    let quoted = serde_json::Value::from(value).to_string();
    let mut secrets = secrets();
    secrets.insert(quoted[1..quoted.len() - 1].to_owned()); // como aparece dentro de JSON
    secrets.insert(value.to_owned());
}

/// O nome de uma variável, opção ou cabeçalho sugere uma chave.
pub fn is_secret_name(name: &str) -> bool {
    const PARTS: [&str; 12] = [
        "key", "token", "secret", "pass", "pwd", "auth", "cred", "cookie", "session", "dsn", "url", "conn",
    ];
    let name = name.to_lowercase();
    PARTS.iter().any(|part| name.contains(part))
}

/// Registra o valor de uma variável ou de um cabeçalho. Só fica de fora o que claramente não
/// é uma chave: esconder um caminho ou "production" atrapalharia as conversas.
pub fn register_field(name: &str, value: &str) {
    if !is_secret_field(name, value) {
        return;
    }
    register(value);
    // Em "Bearer chave", também a chave sozinha.
    if let Some((_, token)) = value.split_once(' ') {
        register(token);
    }
}

pub fn is_secret_field(name: &str, value: &str) -> bool {
    let drive = value.get(1..3).is_some_and(|start| matches!(start, ":\\" | ":/"));
    let is_path = drive || value.starts_with(['/', '.', '~']);
    let is_word = value.len() <= 32 && value.chars().all(|c| c.is_alphabetic() || "/-+".contains(c));
    is_secret_name(name) || !is_path && !is_word
}

pub fn redact(text: &str) -> String {
    let mut text = text.to_owned();
    for secret in secrets().iter().rev() {
        if text.contains(secret) {
            text = text.replace(secret, "[REDACTED]");
        }
    }
    text
}

pub fn redact_event(event: Event) -> Event {
    let Ok(json) = serde_json::to_string(&event) else {
        return event;
    };
    let clean = redact(&json);
    if clean == json {
        return event;
    }
    serde_json::from_str(&clean).unwrap_or_else(|_| Event::Error {
        session_id: None,
        message: "um evento foi descartado porque continha uma chave".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_keys_but_not_ordinary_values() {
        register_field("X_API_KEY", "chavesemnumeros");
        register_field("VALOR", "k9-valor-qualquer");
        register_field("Authorization", "Bearer ficha-do-servidor");
        for (name, value) in [
            ("MODO", "experimentacao"),
            ("PASTA", r"D:\dados\x1"),
            ("Accept", "application/json"),
        ] {
            register_field(name, value);
            assert_eq!(redact(value), value);
        }
        for hidden in ["chavesemnumeros", "k9-valor-qualquer", "ficha-do-servidor"] {
            assert_eq!(redact(hidden), "[REDACTED]");
        }
    }
}
