//! O menu "/": os comandos que o Claude Code informa e os que têm um lugar próprio no app.

use super::draft::{Act, Choice, Kind};
use super::{Commands, Dialog, Page, State, Target};
use crate::protocol::{Command, CommandItem, EFFORTS, ItemChange, Mode, Origin};

/// O que o app faz no lugar do Claude Code.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Own {
    New,
    Model,
    Effort,
    Style,
    Fast,
    Plan,
    Rename,
    Branch,
    Search,
    Settings,
    Account,
    Skills,
    Plugins,
    Agents,
    Servers,
    Rules,
    Memory,
    Changes,
    Back,
    Context,
}

/// Os nomes, com o principal em primeiro, e o que o menu diz de cada um.
const OWN: [(&[&str], Own, &str); 20] = [
    (
        &["clear", "new", "reset"],
        Own::New,
        "Começa uma conversa nova na mesma pasta. Esta continua na lateral",
    ),
    (&["model"], Own::Model, "Troca o modelo desta conversa"),
    (
        &["effort"],
        Own::Effort,
        "Muda quanto o modelo pensa antes de responder",
    ),
    (
        &["output-style", "style"],
        Own::Style,
        "Muda o estilo das respostas desta conversa",
    ),
    (&["fast"], Own::Fast, "Liga ou desliga o modo rápido"),
    (
        &["plan"],
        Own::Plan,
        "Passa para o modo Planejar. O que vier depois do nome é enviado",
    ),
    (&["rename", "name"], Own::Rename, "Muda o nome da conversa"),
    (
        &["branch"],
        Own::Branch,
        "Copia a conversa até aqui em outra, para tentar um caminho diferente",
    ),
    (
        &["resume", "continue"],
        Own::Search,
        "Procura uma conversa para continuar",
    ),
    (&["config", "settings"], Own::Settings, "Abre os ajustes do app"),
    (
        &["status", "login"],
        Own::Account,
        "Mostra a conta e a situação do Claude Code",
    ),
    (&["skills"], Own::Skills, "Mostra as skills"),
    (&["plugin", "plugins"], Own::Plugins, "Mostra os plugins"),
    (&["agents"], Own::Agents, "Mostra os agentes"),
    (&["mcp"], Own::Servers, "Mostra os servidores MCP"),
    (
        &["permissions", "allowed-tools", "hooks"],
        Own::Rules,
        "Mostra as regras de permissão, as pastas extras e os hooks",
    ),
    (
        &["memory"],
        Own::Memory,
        "Mostra os CLAUDE.md e o que o Claude anotou do projeto",
    ),
    (&["diff"], Own::Changes, "Mostra o que mudou nos arquivos"),
    (
        &["rewind", "checkpoint", "undo"],
        Own::Back,
        "Volta os arquivos ou a conversa para antes da sua última mensagem",
    ),
    (
        &["context"],
        Own::Context,
        "Mostra o que ocupa o contexto da conversa",
    ),
];

/// O que o menu diz dos comandos do próprio Claude Code, que os descreve em inglês.
const DESCRIPTIONS: [(&str, &str); 38] = [
    ("compact", "Resume a conversa para liberar contexto"),
    (
        "goal",
        "Define um objetivo, e o Claude trabalha até ele ser cumprido",
    ),
    ("usage", "Mostra o custo da conversa e o uso do plano"),
    ("code-review", "Procura erros nas alterações atuais"),
    (
        "security-review",
        "Procura falhas de segurança nas alterações do ramo",
    ),
    (
        "ultrareview",
        "Revisa o código a fundo, na nuvem. É cobrado à parte",
    ),
    ("simplify", "Revê o código alterado e aplica simplificações"),
    ("verify", "Abre o programa e confere se a alteração funciona"),
    ("run", "Abre o programa do projeto para ver uma alteração"),
    (
        "run-skill-generator",
        "Ensina ao /run e ao /verify como abrir o projeto",
    ),
    ("debug", "Liga o registro de depuração e investiga um problema"),
    (
        "batch",
        "Divide uma mudança grande em partes feitas ao mesmo tempo",
    ),
    (
        "loop",
        "Repete um pedido de tempos em tempos, com a conversa aberta",
    ),
    ("schedule", "Cria e mostra tarefas agendadas na nuvem"),
    (
        "init",
        "Cria o CLAUDE.md, com o que o Claude deve saber do projeto",
    ),
    ("doctor", "Confere a instalação e os ajustes e propõe correções"),
    (
        "update-config",
        "Muda os ajustes do Claude Code pelo que você descrever",
    ),
    (
        "fewer-permission-prompts",
        "Propõe regras para o Claude perguntar menos",
    ),
    (
        "auto-mode-setup",
        "Prepara as regras do modo Automático para o projeto",
    ),
    ("autocompact", "Define quando a conversa é resumida sozinha"),
    (
        "reload-skills",
        "Procura de novo as skills e os comandos no disco",
    ),
    ("reload-plugins", "Recarrega os plugins ligados"),
    (
        "skill-doctor",
        "Mostra quanto contexto cada skill ocupa e quanto é usada",
    ),
    ("insights", "Faz um relatório das suas conversas recentes"),
    ("recap", "Resume esta conversa em uma linha"),
    (
        "team-onboarding",
        "Escreve um guia para o time a partir do seu uso",
    ),
    ("list-agents", "Mostra os agentes com que o Claude pode falar"),
    ("import", "Traz ajustes do Codex, do Gemini CLI ou do Cursor"),
    ("advisor", "Liga ou desliga a consulta a um segundo modelo"),
    ("usage-credits", "Abre os créditos de uso no navegador"),
    ("extra-usage", "Abre os créditos de uso no navegador"),
    (
        "send-to-project",
        "Envia algo desta conversa a um projeto do claude.ai",
    ),
    ("claude-api", "Carrega a referência da API do Claude"),
    (
        "claude-approvals",
        "Escreve ou explica as regras do Claude Approvals",
    ),
    (
        "eval-builder",
        "Testa a revisão de código com erros antigos do projeto",
    ),
    ("dataviz", "Carrega o guia de gráficos e painéis"),
    ("design-sync", "Publica os componentes do projeto no claude.ai"),
    (
        "plugin-authoring",
        "Carrega a referência para criar mudanças no Claude Code",
    ),
];

/// O que o Claude Code informa e não serve para nada em uma janela: mudam só o terminal, ou são
/// peças internas dele.
const USELESS: [&str; 5] = [
    "color",
    "focus",
    "heapdump",
    "workflow-launch-exec",
    "__remote-workflow",
];

/// Os que pedem um terminal. O Claude Code não os informa, e recebidos daqui seriam só um texto
/// para o modelo. Os que ganharem uma tela no app saem desta lista.
const TERMINAL: [&str; 68] = [
    "access",
    "add-dir",
    "android",
    "app",
    "artifacts",
    "autofix-pr",
    "background",
    "bashes",
    "bg",
    "btw",
    "buddy",
    "bug",
    "cd",
    "changelog",
    "chrome",
    "copy",
    "desktop",
    "exit",
    "export",
    "feedback",
    "fork",
    "help",
    "ide",
    "install-github-app",
    "install-slack-app",
    "ios",
    "keybindings",
    "logout",
    "mobile",
    "notifications",
    "passes",
    "powerup",
    "privacy-settings",
    "project",
    "quit",
    "radio",
    "rate-limit-options",
    "rc",
    "release-notes",
    "remote-control",
    "remote-env",
    "restart",
    "sandbox",
    "scroll-speed",
    "setup-bedrock",
    "setup-vertex",
    "statusline",
    "stickers",
    "stop",
    "subtask",
    "tags",
    "tasks",
    "teleport",
    "terminal-setup",
    "theme",
    "tp",
    "tui",
    "upgrade",
    "vim",
    "voice",
    "web-setup",
    "workflows",
    // Não existem mais, mas ainda aparecem na documentação.
    "design-login",
    "pr-comments",
    "ultraplan",
    // Existem no terminal para algumas contas.
    "artifact-capabilities",
    "artifact-diagramming",
    "workflow-authoring",
];

/// Os estilos que vêm com o Claude Code. Os criados pelo usuário já têm o nome que ele deu.
const STYLES: [(&str, &str); 5] = [
    ("default", "Padrão"),
    ("Proactive", "Proativo"),
    ("Concise", "Conciso"),
    ("Explanatory", "Explicativo"),
    ("Learning", "Aprendizado"),
];

pub fn style_name(style: &str) -> &str {
    let known = STYLES.iter().find(|(id, _)| *id == style);
    known.map_or(style, |(_, name)| name)
}

fn own(name: &str) -> Option<Own> {
    let mut all = OWN.iter();
    all.find(|(names, ..)| names.contains(&name))
        .map(|(_, own, _)| *own)
}

fn origin(origin: &Origin) -> &str {
    match origin {
        Origin::ClaudeCode => "Claude Code",
        Origin::User => "Pessoal",
        Origin::Project => "Projeto",
        Origin::Account => "Sua conta",
        Origin::Plugin(name) => name,
    }
}

/// O quanto um nome combina com o que foi digitado: 0 é o melhor. As partes de um nome, como
/// em "code-review", também contam. O primeiro é o que aparece; os outros só ganham dele inteiros.
fn rank(names: &[&str], typed: &str) -> Option<u8> {
    let rank = |(index, name): (usize, &&str)| {
        let name = name.to_lowercase();
        if index > 0 && name != typed {
            return name.starts_with(typed).then_some(1);
        }
        let mut parts = name.match_indices(['-', ':', '_']);
        if name.starts_with(typed) {
            Some(0)
        } else if parts.any(|(at, _)| name[at + 1..].starts_with(typed)) {
            Some(1)
        } else {
            name.contains(typed).then_some(2)
        }
    };
    names.iter().enumerate().filter_map(rank).min()
}

/// Escolhas de um comando do app, ex.: os modelos de "/model".
fn option(own: Own, id: &str, name: &str, current: bool) -> Choice {
    Choice {
        kind: Kind::Option,
        title: name.to_owned(),
        origin: if current { "Atual" } else { "" }.to_owned(),
        detail: String::new(),
        act: Act::Apply(own, id.to_owned()),
    }
}

impl State {
    /// Os comandos que combinam com o que foi digitado depois da "/".
    pub(super) fn find_commands(&self, typed: &str) -> Vec<Choice> {
        let typed = typed.to_lowercase();
        let ours = OWN.iter().filter_map(|(names, own, description)| {
            let choice = Choice {
                kind: Kind::Command,
                title: format!("/{}", names[0]),
                origin: "SharkAgent".to_owned(),
                detail: (*description).to_owned(),
                act: match own {
                    Own::Model | Own::Effort | Own::Style | Own::Fast | Own::Plan | Own::Rename => {
                        Act::Insert(format!("/{}", names[0]))
                    }
                    _ => Act::Run(*own),
                },
            };
            Some((rank(names, &typed)?, choice))
        });
        let reported = self.catalog().into_iter().flat_map(|catalog| &catalog.commands);
        let reported = reported.filter(|item| own(&item.name).is_none() && !is_useless(&item.name));
        let reported = reported.filter_map(|item| {
            let names = [&item.name].into_iter().chain(&item.aliases);
            let names: Vec<_> = names.map(String::as_str).collect();
            Some((rank(&names, &typed)?, reported_choice(item)))
        });
        let mut found: Vec<_> = ours.chain(reported).collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().map(|(_, choice)| choice).collect()
    }

    /// As escolhas de um comando do app, se ele tem alguma.
    pub(super) fn find_options(&self, name: &str, typed: &str) -> Vec<Choice> {
        let Some(own) = own(name) else {
            return Vec::new();
        };
        let mut options = match own {
            Own::Model => {
                let shown = self.shown_model();
                let models = self.account.models.iter().enumerate();
                models
                    .map(|(index, model)| option(own, &model.id, &model.name, Some(index) == shown))
                    .collect()
            }
            Own::Effort => {
                let shown = self.shown_effort();
                let efforts = EFFORTS.iter().filter(|_| shown.is_some());
                efforts
                    .map(|(id, name)| option(own, id, name, Some(*id) == shown))
                    .collect()
            }
            Own::Style => {
                let shown = self.shown_style();
                let styles = self.styles().iter();
                styles
                    .map(|id| option(own, id, style_name(id), id == shown))
                    .collect()
            }
            Own::Fast if self.no_fast().is_none() && self.has_fast() => {
                let on = self.shown_fast();
                vec![
                    option(own, "on", "Ligado", on),
                    option(own, "off", "Desligado", !on),
                ]
            }
            _ => Vec::new(),
        };
        let typed = typed.trim().to_lowercase();
        options.retain(|choice| {
            let Act::Apply(_, id) = &choice.act else {
                return false;
            };
            rank(&[&choice.title, id], &typed).is_some()
        });
        options
    }

    /// O que foi escrito é um comando que o app atende sozinho, ou que não funciona aqui. A
    /// mensagem só é apagada se ele foi atendido.
    pub(super) fn run_typed(&mut self) -> Option<Commands> {
        let text = self.composing().text.trim().to_owned();
        let (name, args) = text
            .strip_prefix('/')
            .map(|text| text.split_once(char::is_whitespace).unwrap_or((text, "")))?;
        let args = args.trim();
        if let Some(own) = own(name) {
            return Some(self.run_with(own, name, args));
        }
        let reported = self.catalog();
        let reported = reported.is_some_and(|catalog| catalog.commands.iter().any(|item| item.name == name));
        if reported || !TERMINAL.contains(&name) {
            return None;
        }
        self.error = Some(format!(
            "/{name} não funciona nesta janela. Para usá-lo, escolha \"Abrir no terminal\" no menu da conversa"
        ));
        Some(Vec::new())
    }

    fn run_with(&mut self, own: Own, name: &str, args: &str) -> Commands {
        match own {
            Own::Model | Own::Effort | Own::Style | Own::Fast => {
                let options = self.find_options(name, args);
                if !args.is_empty()
                    && let Some(Choice {
                        act: Act::Apply(own, id),
                        ..
                    }) = options.into_iter().next()
                {
                    return self.apply(own, &id);
                }
                self.error = self.no_option(own, args);
                if self.error.is_none() {
                    // Sem dizer qual: mostra as escolhas.
                    self.composing_mut().text = format!("/{name} ");
                    self.look_at_end();
                }
                Vec::new()
            }
            Own::Plan => {
                let mut commands = self.set_mode(Mode::Plan);
                self.composing_mut().text = args.to_owned();
                commands.extend(self.send());
                commands
            }
            Own::Rename => {
                let Some(item) = self.current().map(|current| current.item.clone()) else {
                    self.error = Some("Esta conversa ainda não começou".to_owned());
                    return Vec::new();
                };
                self.composing_mut().text.clear();
                if !args.is_empty() {
                    return self.change(item.session_id, ItemChange::Rename(args.to_owned()));
                }
                self.dialog = Some(Dialog::Rename {
                    target: Target::Conversation(item.session_id),
                    title: item.title,
                });
                Vec::new()
            }
            _ => self.run(own),
        }
    }

    /// Um comando que não precisa de mais nada.
    pub(super) fn run(&mut self, own: Own) -> Commands {
        self.composing_mut().text.clear();
        let page = match own {
            Own::New => return self.new_conversation(None),
            Own::Branch => {
                let current = self.current().map(|current| current.item.session_id.clone());
                if current.is_none() {
                    self.error = Some("Esta conversa ainda não começou".to_owned());
                }
                let fork = current.map(|session_id| Command::ForkConversation { session_id });
                return fork.into_iter().collect();
            }
            Own::Changes => return self.view_changes(),
            Own::Back => return self.ask_last_back(),
            Own::Context => return self.show_context(),
            Own::Search => Page::Search,
            Own::Account => Page::Account,
            Own::Skills => Page::Skills,
            Own::Plugins => Page::Plugins,
            Own::Agents => Page::Agents,
            Own::Servers => Page::Servers,
            Own::Rules => Page::Rules,
            Own::Memory => Page::Memory,
            _ => Page::Settings,
        };
        self.show(page)
    }

    /// Aplica uma das escolhas de `find_options`.
    pub(super) fn apply(&mut self, own: Own, id: &str) -> Commands {
        self.composing_mut().text.clear();
        match own {
            Own::Model => {
                let index = self.account.models.iter().position(|model| model.id == id);
                index.map_or_else(Vec::new, |index| self.select(index))
            }
            Own::Effort => self.set_effort(id.to_owned()),
            Own::Style => self.set_style(id.to_owned()),
            _ => self.set_fast(id == "on"),
        }
    }

    /// Por que não há o que escolher; nada, se há.
    fn no_option(&self, own: Own, args: &str) -> Option<String> {
        let all = match own {
            Own::Model => "model",
            Own::Effort => "effort",
            Own::Style => "style",
            _ => "fast",
        };
        let none = self.find_options(all, "").is_empty();
        Some(match own {
            _ if !none && args.is_empty() => return None,
            _ if !none => format!("\"{args}\" não é uma das escolhas de /{all}"),
            Own::Model => "O Claude Code ainda não informou os modelos".to_owned(),
            Own::Effort => "Este modelo não tem níveis de esforço".to_owned(),
            Own::Style => "O Claude Code ainda não informou os estilos".to_owned(),
            _ => self
                .no_fast()
                .unwrap_or("Este modelo não tem modo rápido")
                .to_owned(),
        })
    }
}

fn is_useless(name: &str) -> bool {
    name.starts_with("__") || USELESS.contains(&name)
}

fn reported_choice(item: &CommandItem) -> Choice {
    let known = DESCRIPTIONS.iter().find(|(name, _)| *name == item.name);
    let known = known.filter(|_| item.origin == Origin::ClaudeCode);
    Choice {
        kind: Kind::Command,
        title: format!("/{}", item.name),
        origin: origin(&item.origin).to_owned(),
        detail: known.map_or_else(|| item.description.clone(), |(_, text)| (*text).to_owned()),
        act: Act::Insert(format!("/{}", item.name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Os comandos da documentação oficial em 30/12/2026, menos as skills, que só aparecem se o
    /// Claude Code as informar: https://code.claude.com/docs/en/commands
    const DOCUMENTED: &str = "access add-dir advisor agents artifacts auto-mode-setup autocompact autofix-pr \
        background branch btw buddy bug cd changelog chrome clear color compact config context copy cost \
        desktop diff effort exit export fast feedback focus fork goal heapdump help hooks ide import init \
        insights install-github-app install-slack-app keybindings list-agents login logout mcp memory mobile \
        model notifications output-style passes permissions plan plugin powerup pr-comments privacy-settings \
        project radio rate-limit-options recap release-notes reload-plugins reload-skills remote-control \
        remote-env rename restart resume rewind sandbox scroll-speed security-review setup-bedrock \
        setup-vertex skill-doctor skills stats status statusline stickers stop subtask tags tasks \
        team-onboarding teleport terminal-setup theme tui ultraplan ultrareview upgrade usage usage-credits \
        vim voice web-setup workflows";

    #[test]
    fn every_documented_command_has_a_place() {
        for name in DOCUMENTED.split_whitespace() {
            let described = DESCRIPTIONS.iter().any(|(known, _)| *known == name);
            // Outros nomes do /usage.
            let alias = ["cost", "stats"].contains(&name);
            let places = [
                own(name).is_some(),
                described || alias,
                is_useless(name),
                TERMINAL.contains(&name),
            ];
            let count = places.iter().filter(|place| **place).count();
            assert_eq!(count, 1, "/{name}: {places:?}");
        }
        for name in TERMINAL {
            assert!(own(name).is_none() && !is_useless(name), "/{name}");
        }
    }

    #[test]
    fn parts_of_a_name_are_found_too() {
        assert_eq!(rank(&["code-review"], "code"), Some(0));
        assert_eq!(rank(&["code-review"], "rev"), Some(1));
        assert_eq!(rank(&["kit:medir"], "med"), Some(1));
        assert_eq!(rank(&["code-review"], "view"), Some(2));
        assert_eq!(rank(&["clear", "new"], "new"), Some(0));
        assert_eq!(rank(&["resume", "continue"], "co"), Some(1));
        assert_eq!(rank(&["clear"], "x"), None);
    }
}
