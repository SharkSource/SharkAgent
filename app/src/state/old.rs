//! O que uma versão 1.x deixou: o aviso no Início e a escolha do que copiar para o Claude Code.

use super::{Commands, State};
use crate::protocol::{Extension, OldId, OldItem, OldKind};
use std::collections::HashSet;

#[derive(Default)]
pub struct Old {
    pub items: Vec<OldItem>,
    /// De quem são as chaves que ficaram nos arquivos antigos.
    pub keys: Vec<String>,
    /// O usuário já abriu a página, ou fechou o aviso.
    pub seen: bool,
    chosen: HashSet<OldId>,
    listed: bool,
}

/// Ainda pode ser copiado.
fn can_bring(item: &OldItem) -> bool {
    !item.present && item.problem.is_none()
}

fn amount(count: usize, one: &str, many: &str) -> Option<String> {
    (count > 0).then(|| format!("{count} {}", if count == 1 { one } else { many }))
}

/// Ex.: "a, b e c".
pub fn joined(parts: &[String]) -> String {
    match parts {
        [first @ .., last] if !first.is_empty() => format!("{} e {last}", first.join(", ")),
        parts => parts.concat(),
    }
}

impl Old {
    pub(super) fn set(&mut self, items: Vec<OldItem>, keys: Vec<String>) {
        if !self.listed {
            // Começa marcado o que o usuário usava.
            let used = items.iter().filter(|item| item.on);
            self.chosen = used.map(|item| item.id.clone()).collect();
        }
        self.listed = true;
        let can = |id: &OldId| items.iter().any(|item| item.id == *id && can_bring(item));
        self.chosen.retain(can);
        (self.items, self.keys) = (items, keys);
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.keys.is_empty()
    }

    pub fn is_chosen(&self, item: &OldItem) -> bool {
        self.chosen.contains(&item.id)
    }

    pub fn chosen(&self) -> usize {
        self.chosen.len()
    }

    pub fn choose(&mut self, id: OldId, on: bool) {
        if on {
            self.chosen.insert(id);
        } else {
            self.chosen.remove(&id);
        }
    }

    /// O que o Início diz, uma vez, a quem veio da 1.x.
    pub fn notice(&self) -> Option<String> {
        let count = |kind| {
            let items = self.items.iter().filter(|item| can_bring(item));
            items.filter(|item| item.id.kind == kind).count()
        };
        let parts = [
            amount(count(OldKind::Skill), "skill", "skills"),
            amount(count(OldKind::Plugin), "plugin", "plugins"),
            amount(count(OldKind::Server), "servidor", "servidores"),
        ];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        if self.seen || parts.is_empty() {
            return None;
        }
        let what = joined(&parts);
        Some(format!(
            "A versão antiga do SharkAgent deixou {what} neste computador"
        ))
    }
}

impl State {
    /// Copia o que está marcado, na ordem da lista.
    pub fn bring_old(&mut self) -> Commands {
        let old = &self.extensions.old;
        let chosen = old.items.iter().filter(|item| old.is_chosen(item));
        let chosen: Vec<_> = chosen.map(|item| item.id.clone()).collect();
        if chosen.is_empty() {
            return Vec::new();
        }
        self.extend(Extension::BringOld(chosen))
    }
}
