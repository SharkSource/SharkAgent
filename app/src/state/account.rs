//! O Claude, os modelos, o esforço e os limites de uso.

use super::{Commands, Conversation, State};
use crate::protocol::{Account, Command, ModelItem};
use std::time::{Duration, Instant};

/// Idade a partir da qual o uso do plano é perguntado de novo.
const LIMITS_AGE: Duration = Duration::from_secs(5 * 60);
/// O mesmo, quando o usuário abre o painel para ver.
const LIMITS_AGE_OPEN: Duration = Duration::from_secs(20);
/// Tempo que falta até uma hora, ex.: "1d 21h". As duas em segundos desde 1970.
pub fn remaining(until: u64, now: u64) -> Option<String> {
    let minutes = until.checked_sub(now)?.div_ceil(60);
    Some(match minutes {
        0 => return None,
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{}d {}h", minutes / 1440, minutes % 1440 / 60),
    })
}

impl State {
    pub fn selected_model(&self) -> Option<&ModelItem> {
        self.account.models.get(self.model?)
    }

    /// O modelo de uma conversa, pela lista do Claude Code. "default" é como ele chama o padrão
    /// da conta, que é o primeiro da lista.
    fn model_item(&self, conversation: &Conversation) -> Option<&ModelItem> {
        let (models, model) = (&self.account.models, &conversation.active_model);
        let listed = models.iter().find(|item| item.id == *model);
        listed.or_else(|| models.first().filter(|_| model == "default"))
    }

    /// O que o Claude Code informou ou, enquanto ele não responde, o nome da lista.
    pub fn model_name<'a>(&'a self, conversation: &'a Conversation) -> &'a str {
        if !conversation.status.model.is_empty() {
            return &conversation.status.model;
        }
        match (self.model_item(conversation), conversation.active_model.as_str()) {
            (Some(item), _) => &item.name,
            (None, "default") => "Claude",
            (None, model) => model,
        }
    }

    /// Esforço da conversa na tela ou da próxima; vazio se o modelo não aceita um.
    pub fn shown_effort(&self) -> Option<&str> {
        let (chosen, item) = match self.current() {
            Some(conversation) => {
                let chosen = conversation.status.effort.as_deref();
                if !conversation.status.model.is_empty() {
                    return chosen;
                }
                (chosen, self.model_item(conversation)?)
            }
            None => (self.effort.as_deref(), self.selected_model()?),
        };
        let usual = item.effort.as_deref()?;
        Some(chosen.unwrap_or(usual))
    }

    /// Atualiza o uso do plano, se o que há já estiver velho.
    pub(super) fn check_limits(&mut self) -> Commands {
        self.ask_limits(LIMITS_AGE)
    }

    /// O usuário abriu o painel de limites.
    pub fn view_limits(&mut self) -> Commands {
        self.ask_limits(LIMITS_AGE_OPEN)
    }

    /// Por que não há limites a mostrar.
    pub fn no_limits(&self) -> &'static str {
        if self.limits.is_some() {
            "Esta conta não tem limites de plano: o uso é cobrado pela chave de API."
        } else if self.account.problem.is_some() {
            "O Claude Code não está disponível. Veja em Ajustes, Conta."
        } else {
            "Consultando o Claude Code."
        }
    }

    fn ask_limits(&mut self, age: Duration) -> Commands {
        let recent = self.limits_asked.is_some_and(|asked| asked.elapsed() < age);
        if self.account.models.is_empty() || recent {
            return Vec::new();
        }
        self.limits_asked = Some(Instant::now());
        vec![Command::CheckLimits]
    }

    pub fn set_effort(&mut self, effort: String) -> Commands {
        self.effort = Some(effort.clone());
        let Some(conversation) = self.current_mut() else {
            return Vec::new();
        };
        conversation.status.effort = Some(effort.clone());
        vec![Command::SetEffort {
            session_id: conversation.item.session_id.clone(),
            effort,
        }]
    }

    pub fn check_account(&mut self) -> Commands {
        self.checking = true;
        self.error = None;
        vec![Command::CheckAccount]
    }

    pub fn select(&mut self, model: usize) -> Commands {
        self.model = Some(model);
        self.check_limits()
    }

    /// Atualizar a lista mantém a escolha atual ou, se ela saiu da lista, passa ao primeiro.
    pub(super) fn set_account(&mut self, account: Account) {
        self.checking = false;
        let previous = self.selected_model().map(|model| model.id.clone());
        let previous = previous.unwrap_or_else(|| self.preferred.clone());
        self.account = account;
        let models = &self.account.models;
        let kept = models.iter().position(|model| model.id == previous);
        self.model = kept.or((!models.is_empty()).then_some(0));
    }
}
