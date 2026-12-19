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
    // Valores muito curtos (ex.: "ollama") não são segredos e poluiriam o texto.
    if value.len() < 8 {
        return;
    }
    let quoted = serde_json::Value::from(value).to_string();
    let mut secrets = secrets();
    secrets.insert(quoted[1..quoted.len() - 1].to_owned()); // como aparece dentro de JSON
    secrets.insert(value.to_owned());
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
