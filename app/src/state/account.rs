//! O Claude, os modelos, o esforço e os limites de uso.

use super::{Commands, Conversation, State};
use crate::protocol::{Account, Command, ModelItem, Tune};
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
        // Depois da primeira resposta, `active_model` é o identificador completo, que a lista não tem.
        let named = || models.iter().find(|item| item.name == conversation.status.model);
        let listed = listed.or_else(named);
        listed.or_else(|| models.first().filter(|_| model == "default"))
    }

    /// O modelo da conversa na tela ou da próxima.
    fn model_here(&self) -> Option<&ModelItem> {
        match self.current() {
            Some(conversation) => self.model_item(conversation),
            None => self.selected_model(),
        }
    }

    /// O mesmo, pela posição na lista.
    pub fn shown_model(&self) -> Option<usize> {
        let id = &self.model_here()?.id;
        self.account.models.iter().position(|model| model.id == *id)
    }

    /// O estilo da conversa na tela ou da próxima.
    pub fn shown_style(&self) -> &str {
        let chosen = match self.current() {
            Some(conversation) => conversation.status.style.as_deref(),
            None => self.style.as_deref(),
        };
        let usual = self.catalog().map(|catalog| catalog.style.as_str());
        chosen
            .or(usual)
            .filter(|style| !style.is_empty())
            .unwrap_or("default")
    }

    pub fn styles(&self) -> &[String] {
        self.catalog().map_or(&[], |catalog| &catalog.styles)
    }

    pub fn shown_fast(&self) -> bool {
        self.current()
            .map_or(self.fast, |conversation| conversation.status.fast)
    }

    /// O modelo da tela aceita o modo rápido.
    pub fn has_fast(&self) -> bool {
        self.model_here().is_some_and(|model| model.fast)
    }

    /// Por que a conta não pode usar o modo rápido.
    pub fn no_fast(&self) -> Option<&'static str> {
        Some(match self.account.no_fast.as_deref()? {
            "extra_usage_disabled" => "O modo rápido usa créditos extras, que estão desligados na sua conta",
            "free" => "O modo rápido precisa de um plano pago",
            "not_first_party" => "O modo rápido só existe com uma conta da Anthropic",
            "preference" | "disabled_by_env" | "model_not_allowed" => {
                "O modo rápido está desligado na configuração do Claude Code"
            }
            // Faltou a resposta da rede: quem diz é o Claude Code, ao usar.
            _ => return None,
        })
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
        let mut commands = self.ask_limits(LIMITS_AGE_OPEN);
        commands.extend(self.check_context());
        commands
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
        self.tune(Tune::Effort(effort))
    }

    /// Vale só para a conversa na tela, ou para a próxima.
    pub fn set_style(&mut self, style: String) -> Commands {
        let Some(conversation) = self.current_mut() else {
            self.style = Some(style);
            return Vec::new();
        };
        conversation.status.style = Some(style.clone());
        self.tune(Tune::Style(style))
    }

    /// O mesmo. Como pode ser cobrado à parte, nunca passa de uma conversa para outra.
    pub fn set_fast(&mut self, on: bool) -> Commands {
        let Some(conversation) = self.current_mut() else {
            self.fast = on;
            return Vec::new();
        };
        conversation.status.fast = on;
        self.tune(Tune::Fast(on))
    }

    fn tune(&self, tune: Tune) -> Commands {
        let current = self.current().map(|current| current.item.session_id.clone());
        let command = current.map(|session_id| Command::Tune { session_id, tune });
        command.into_iter().collect()
    }

    pub fn check_account(&mut self) -> Commands {
        (self.checking, self.looking) = (true, true);
        self.error = None;
        vec![Command::CheckAccount]
    }

    /// Troca o modelo da próxima conversa e o da que está na tela, a partir da próxima mensagem.
    pub fn select(&mut self, model: usize) -> Commands {
        let Some(item) = self.account.models.get(model).cloned() else {
            return Vec::new();
        };
        self.model = Some(model);
        let Some(conversation) = self.current_mut() else {
            self.fast &= item.fast;
            return self.check_limits();
        };
        conversation.item.model.clone_from(&item.id);
        conversation.active_model.clone_from(&item.id);
        let status = &mut conversation.status;
        status.model = item.name;
        // Sem um escolhido, o do modelo; um que não pensa não tem nenhum.
        status.effort = item.effort.map(|usual| status.effort.take().unwrap_or(usual));
        let slow = status.fast && !item.fast;
        let mut commands = self.tune(Tune::Model(item.id));
        if slow {
            commands.extend(self.set_fast(false));
        }
        commands.extend(self.check_limits());
        commands
    }

    /// Atualizar a lista mantém a escolha atual ou, se ela saiu da lista, passa ao primeiro.
    pub(super) fn set_account(&mut self, account: Account) {
        (self.checking, self.looking) = (false, false);
        let previous = self.selected_model().map(|model| model.id.clone());
        let previous = previous.unwrap_or_else(|| self.preferred.clone());
        self.account = account;
        let models = &self.account.models;
        let kept = models.iter().position(|model| model.id == previous);
        self.model = kept.or((!models.is_empty()).then_some(0));
    }
}
