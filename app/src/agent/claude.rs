//! Claude pelo Claude Code instalado na máquina: ferramentas, sessões, permissões e
//! configurações são as dele, com o CLAUDE.md, os hooks, as skills, os plugins e os servidores
//! do usuário. A biblioteca do SharkAgent se soma a isso. O que vem na pasta de trabalho só é
//! usado se o usuário confia nela; veja `trust`.
//!
//! Quem fala com ele é o Agent SDK, do outro lado da ponte; veja `bridge`. Aqui as
//! mensagens do SDK viram eventos.

use super::asks;
use super::attach::Attachments;
use super::bridge::{Chat, Incoming, Link};
use super::config::{Account, Paths};
use super::events::{AgentEvent, Emit, PermissionGate};
use super::library::{self, Delivery, Shelf};
use super::log::log;
use super::sessions::COMPACTED;
use super::trust;
use crate::protocol::{
    self, AgentItem, Answer, Catalog, CommandItem, Limit, Mode, ModelItem, Origin, Place, Status, Tune,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

const START_TIMEOUT: Duration = Duration::from_secs(60);
/// O SDK dá uns dois segundos para o Claude Code sair sozinho, e depois o encerra.
const EXIT_TIMEOUT: Duration = Duration::from_secs(3);
const CONSULT_TIMEOUT: Duration = Duration::from_secs(20);
/// Como o Claude Code chama o modelo padrão da conta.
pub const DEFAULT_MODEL: &str = "default";
/// O "modelo" do que o próprio Claude Code escreve, e o que ele escreve quando não há resposta.
pub const MADE_UP: &str = "<synthetic>";
pub const NOTHING: &str = "No response requested.";
/// A primeira versão que aceita os plugins sem ser pela linha de comando.
const OLDEST: [u32; 3] = [2, 1, 261];
const SIGNED_OUT: &str =
    "o Claude Code está sem uma conta; abra um terminal, rode \"claude auth login\" e tente de novo";

pub struct SessionConfig {
    pub account: Account,
    /// Vazio: o que o Claude Code escolher.
    pub model: String,
    pub work_dir: PathBuf,
    pub session_id: String,
    /// O Claude Code já conhece a conversa.
    pub resume: bool,
    /// O último conhecido; o esforço e o modo são os que a conversa deve usar.
    pub status: Status,
    pub paths: Paths,
}

/// Uma conversa com o Claude.
pub struct Claude {
    emit: Emit,
    permissions: PermissionGate,
    chat: Chat,
    ended: watch::Receiver<bool>,
    shelf: Shelf,
    paths: Paths,
    /// Skills que o Claude pode usar sem perguntar.
    free: Vec<String>,
    /// O processo foi aberto podendo passar para "Sem perguntas".
    can_unask: bool,
    state: Mutex<State>,
}

struct State {
    /// O Claude Code já conhece a conversa; antes disso, não há o que retomar.
    begun: bool,
    model: String,
    busy: bool,
    interrupted: bool,
    /// O usuário fechou a conversa; o fim dela não é um erro.
    leaving: bool,
    /// Skills que o usuário chamou na última mensagem.
    called: Vec<String>,
    status: Status,
    /// Nome de cada modelo e se aceita esforço, pelo identificador.
    models: HashMap<String, (String, bool)>,
    catalog: Catalog,
}

/// O instalador oficial não põe o `claude` no PATH de processos já abertos, então
/// a pasta dele também é conferida.
fn find_claude() -> Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        folders.push(PathBuf::from(home).join(".local").join("bin"));
    }
    folders
        .iter()
        .find_map(|folder| program_in(folder))
        .context("o Claude Code não foi encontrado; instale-o e faça login para usar o Claude")
}

/// O programa do Claude Code que o app usa.
pub fn program(paths: &Paths) -> Result<PathBuf> {
    paths.program.clone().map_or_else(find_claude, Ok)
}

fn program_in(folder: &Path) -> Option<PathBuf> {
    let file = |name: &str| Some(folder.join(name)).filter(|file| file.is_file());
    if !cfg!(windows) {
        return file("claude");
    }
    // Instalado pelo npm, o `claude.cmd` só chama este outro, e o SDK não abre um .cmd.
    let behind = || {
        file("claude.cmd")?;
        file("node_modules/@anthropic-ai/claude-code/bin/claude.exe")
    };
    file("claude.exe").or_else(behind)
}

/// As opções comuns a tudo que se pede ao SDK.
fn options(program: Option<&PathBuf>, work_dir: &Path) -> Result<Value> {
    let program = program.map_or_else(find_claude, |program| Ok(program.clone()))?;
    Ok(json!({
        "pathToClaudeCodeExecutable": program,
        "cwd": work_dir,
        "settingSources": ["user"],
        // Pela entrada do processo: na linha de comando, tudo isto ficaria à vista de outros
        // programas e poderia não caber.
        "settingsDelivery": "initialize",
        "pluginDelivery": "initialize",
    }))
}

/// O mesmo, com o que o usuário já aceitou nesta pasta e o que vem da biblioteca. Vale só para o
/// processo; as configurações do Claude Code não mudam.
fn folder_options(paths: &Paths, shelf: &Shelf, delivery: &Delivery) -> Result<Value> {
    let folders = delivery.folders.iter();
    let plugins: Vec<_> = folders
        .map(|folder| json!({ "type": "local", "path": folder }))
        .collect();
    let mut options = options(paths.program.as_ref(), &shelf.work_dir)?;
    if shelf.trusted {
        options["settingSources"] = json!(["user", "project", "local"]);
    }
    options["settings"] = delivery.settings.clone();
    options["plugins"] = plugins.into();
    Ok(options)
}

/// O que impede de usar este Claude Code, dito antes de o usuário mandar uma mensagem.
fn check(started: &Value, has_key: bool) -> Result<()> {
    let version = started["claude_code_version"].as_str().unwrap_or_default();
    let mut numbers = version.split('.').map_while(|number| number.parse::<u32>().ok());
    if let (Some(a), Some(b), Some(c)) = (numbers.next(), numbers.next(), numbers.next()) {
        ensure!(
            [a, b, c] >= OLDEST,
            "o Claude Code {version} é antigo demais; abra um terminal e rode \"claude update\""
        );
    }
    let account = &started["account"];
    let signed_out = account["tokenSource"] == "none" && account["apiKeySource"].is_null();
    ensure!(!signed_out || has_key, SIGNED_OUT);
    Ok(())
}

impl Claude {
    /// Abre a conversa e emite `Session`.
    pub async fn start(config: SessionConfig, link: &Link, emit: Emit) -> Result<Arc<Self>> {
        let shelf = Shelf::new(&config.paths, &config.work_dir);
        let delivery = library::delivery(&shelf);
        let mut options = folder_options(&config.paths, &shelf, &delivery)?;
        options["includePartialMessages"] = true.into();
        // Explícito: sem isto, valeria o modo padrão do usuário (que pode ser "auto").
        options["permissionMode"] = json!(config.status.mode);
        let can_unask = config.status.mode == Mode::Unasked;
        if can_unask {
            options["allowDangerouslySkipPermissions"] = true.into();
        }
        options[if config.resume { "resume" } else { "sessionId" }] = config.session_id.as_str().into();
        options["systemPrompt"] = json!({
            "type": "preset",
            "preset": "claude_code",
            "append": library::guide(&shelf),
            // Senão, a conversa retomada repetiria as instruções da primeira mensagem, e
            // ativar uma skill no projeto só valeria nas conversas novas.
            "snapshot": false,
        });
        if !config.model.is_empty() && config.model != DEFAULT_MODEL {
            options["model"] = config.model.as_str().into();
        }
        if let Some(effort) = &config.status.effort {
            options["effort"] = effort.as_str().into();
        }
        if let Some(style) = &config.status.style {
            options["settings"]["outputStyle"] = style.as_str().into();
        }
        if config.status.fast {
            options["settings"]["fastMode"] = true.into();
        }
        if let Some(servers) = delivery.servers {
            // O arquivo, e não o conteúdo: é o Claude Code que troca as `${VARIAVEIS}` dele.
            options["extraArgs"] = json!({ "mcp-config": servers });
        }

        let opening = link.open(options, config.account.api_key.as_deref());
        let (chat, incoming, started) = tokio::time::timeout(START_TIMEOUT, opening)
            .await
            .context("o Claude Code não respondeu ao iniciar")?
            .context("o Claude Code não abriu")?;
        check(&started, config.account.api_key.is_some())?;
        let (end, ended) = watch::channel(false);
        let this = Arc::new(Self {
            permissions: PermissionGate::new(Arc::clone(&emit)),
            emit,
            chat,
            ended,
            shelf,
            paths: config.paths,
            free: delivery.free,
            can_unask,
            state: Mutex::new(State {
                begun: config.resume,
                model: config.model,
                busy: false,
                interrupted: false,
                leaving: false,
                called: Vec::new(),
                status: config.status,
                models: names(&started),
                catalog: read_catalog(&started),
            }),
        });
        tokio::spawn(Arc::clone(&this).read(incoming, end));
        this.announce();
        let catalog = this.state().catalog.clone();
        (this.emit)(AgentEvent::Catalog(catalog));
        this.ask_status();
        this.ask_limits();
        Ok(this)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask_status(self: &Arc<Self>) {
        let this = Arc::clone(self);
        tokio::spawn(async move { this.read_status().await });
    }

    /// Pergunta o que está valendo, do modelo ao estilo. Não usa o modelo.
    async fn read_status(&self) {
        let Ok(answer) = self.chat.call("settings", json!([])).await else {
            return;
        };
        let (applied, settings) = (&answer["applied"], &answer["effective"]);
        let model = applied["model"].as_str().unwrap_or_default();
        self.change_status(|state| {
            let (name, thinks) = state.models.get(model).cloned().unwrap_or((String::new(), true));
            state.status.model = name;
            // O Claude Code informa um esforço até para os modelos que o ignoram.
            let effort = applied["effort"].as_str().filter(|_| thinks);
            state.status.effort = effort.map(str::to_owned);
            state.status.style = settings["outputStyle"].as_str().map(str::to_owned);
            state.status.fast = settings["fastMode"] == true;
        });
    }

    fn ask_limits(self: &Arc<Self>) {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            if let Ok(usage) = this.chat.call("usage", usage()).await {
                (this.emit)(AgentEvent::Limits(read_limits(&usage)));
            }
        });
    }

    fn change_status(&self, change: impl FnOnce(&mut State)) {
        let status = {
            let mut state = self.state();
            let before = state.status.clone();
            change(&mut state);
            (state.status != before).then(|| state.status.clone())
        };
        if let Some(status) = status {
            (self.emit)(AgentEvent::Status(status));
        }
    }

    /// A regra que vai ser gravada na pasta passa a ser algo que ela traz. Se o usuário já confia
    /// no que há ali agora, isso não é motivo para perguntar.
    fn keep_trust(&self) {
        let folder = &self.shelf.work_dir;
        if trust::is_trusted(&self.paths, folder)
            && let Err(error) = trust::answer(&self.paths, folder, true)
        {
            log(format!("{error:#}"));
        }
    }

    /// Guarda o modo que o Claude Code diz estar valendo; um que o app não conhece é ignorado.
    fn set_known_mode(&self, mode: &Value) {
        if let Ok(mode) = serde_json::from_value(mode.clone()) {
            self.change_status(|state| state.status.mode = mode);
        }
    }

    fn announce(&self) {
        let model = self.state().model.clone();
        (self.emit)(AgentEvent::Session { model });
    }

    fn fail(&self, message: String) {
        (self.emit)(AgentEvent::Error(message));
        self.end_turn(false);
    }

    fn end_turn(&self, ok: bool) {
        if std::mem::take(&mut self.state().busy) {
            (self.emit)(AgentEvent::TurnEnd { ok });
        }
    }

    async fn read(
        self: Arc<Self>,
        mut incoming: mpsc::UnboundedReceiver<Incoming>,
        end: watch::Sender<bool>,
    ) {
        let mut reason = None;
        while let Some(message) = incoming.recv().await {
            match message {
                Incoming::Message(message) => self.handle(message),
                Incoming::Ask {
                    id,
                    tool,
                    input,
                    details,
                } => self.decide(id, tool, input, details),
                // O Claude desistiu do pedido, por exemplo porque um hook respondeu antes.
                Incoming::AskClosed(id) => self.permissions.withdraw(&id),
                Incoming::Closed(why) => {
                    reason = why;
                    break;
                }
            }
        }
        end.send_replace(true);
        self.permissions.deny_all();
        let (busy, leaving) = {
            let state = self.state();
            (state.busy, state.leaving)
        };
        if busy && !leaving {
            let detail = reason.map(|reason| format!(" ({reason})")).unwrap_or_default();
            self.fail(format!(
                "o Claude Code encerrou no meio da resposta{detail}; envie outra mensagem para continuar"
            ));
        }
        self.end_turn(false);
    }

    fn handle(self: &Arc<Self>, mut message: Value) {
        match message["type"].as_str().unwrap_or_default() {
            "system" if message["subtype"] == "init" => {
                self.set_known_mode(&message["permissionMode"]);
                let model = message["model"].as_str().unwrap_or_default();
                let mut state = self.state();
                state.begun = true;
                // Só aqui se sabe o modelo real por trás de "default", "opus" etc.
                if !model.is_empty() && state.model != model {
                    state.model = model.to_owned();
                    drop(state);
                    self.announce();
                    self.ask_status();
                }
            }
            // O próprio Claude também muda o modo, como ao entrar em um plano.
            "system" if message["subtype"] == "status" => self.set_known_mode(&message["permissionMode"]),
            "system" if message["subtype"] == "compact_boundary" => {
                (self.emit)(AgentEvent::Notice(COMPACTED.into()));
            }
            "system" if message["subtype"] == "commands_changed" => {
                let commands = read_commands(&message["commands"]);
                let mut state = self.state();
                if state.catalog.commands != commands {
                    state.catalog.commands = commands;
                    let catalog = state.catalog.clone();
                    drop(state);
                    (self.emit)(AgentEvent::Catalog(catalog));
                }
            }
            "stream_event" => {
                // Texto de subagentes não faz parte da resposta ao usuário.
                let delta = &message["event"]["delta"];
                if message["parent_tool_use_id"].is_null()
                    && delta["type"] == "text_delta"
                    && let Some(text) = delta["text"].as_str()
                {
                    (self.emit)(AgentEvent::TextDelta(text.to_owned()));
                }
            }
            "assistant" => {
                if message["error"] == "authentication_failed" {
                    return self.fail(SIGNED_OUT.into());
                }
                // O texto já chegou via stream_event, menos o que o próprio Claude Code escreve,
                // como a resposta de um comando.
                let printed = message["message"]["model"] == MADE_UP
                    && message["error"].is_null()
                    && message["parent_tool_use_id"].is_null();
                for block in message["message"]["content"].as_array_mut().into_iter().flatten() {
                    if printed && let Some(text) = block["text"].as_str().filter(|text| *text != NOTHING) {
                        (self.emit)(AgentEvent::TextDelta(text.to_owned()));
                    }
                    if block["type"] == "tool_use" {
                        let name = block["name"].as_str().unwrap_or_default().to_owned();
                        let input = block["input"].take();
                        (self.emit)(AgentEvent::ToolUse { name, input });
                    }
                }
            }
            "result" => {
                let ok = message["subtype"] == "success" && message["is_error"] != true;
                let (busy, interrupted) = {
                    let state = self.state();
                    (state.busy, state.interrupted)
                };
                if !ok && busy && !interrupted {
                    (self.emit)(AgentEvent::Error(result_error(&message)));
                }
                self.ask_limits();
                self.end_turn(ok);
            }
            _ => {}
        }
    }

    /// Responde a um pedido do Claude, perguntando ao usuário quando for preciso.
    fn decide(self: &Arc<Self>, id: String, tool: String, input: Value, details: Value) {
        let this = Arc::clone(self);
        // Uma skill que o usuário liberou ou acabou de chamar não precisa de outra resposta.
        let skill = input["skill"].as_str().filter(|_| tool == "Skill");
        let known = |names: &[String]| skill.is_some_and(|skill| names.iter().any(|name| name == skill));
        let free = known(&self.free) || known(&self.state().called);
        let terms = asks::terms(&details, self.shelf.trusted);
        // Registrado antes de a próxima mensagem, que pode ser a desistência, ser lida.
        let asked = (!free).then(|| {
            self.permissions
                .ask(id.clone(), tool.clone(), input.clone(), terms.clone())
        });
        tokio::spawn(async move {
            let answer = match asked {
                Some(reply) => this.permissions.wait(id.clone(), reply).await,
                None => Answer::Allow,
            };
            let saves = terms
                .always
                .as_ref()
                .is_some_and(|always| !always.rules.is_empty());
            if saves && answer == Answer::Always(Place::Folder) {
                this.keep_trust();
            }
            let decision = asks::decision(answer, &tool, input, &details, &terms);
            this.chat.answer(&id, decision);
        });
    }
}

/// O pedido de uso do plano, sem a análise das conversas gravadas, que é demorada.
fn usage() -> Value {
    json!([{ "skipBehaviors": true }])
}

/// Nome para mostrar de cada modelo e se aceita esforço. O "default" aponta para um dos outros.
fn names(started: &Value) -> HashMap<String, (String, bool)> {
    let models = started["models"].as_array().into_iter().flatten();
    let models = models
        .filter(|model| model["value"] != DEFAULT_MODEL)
        .filter_map(|model| {
            let name = model["displayName"].as_str()?.to_owned();
            let thinks = model["supportsEffort"] == true;
            Some((model["resolvedModel"].as_str()?.to_owned(), (name, thinks)))
        });
    models.collect()
}

/// O que o Claude Code informa ao abrir.
fn read_catalog(started: &Value) -> Catalog {
    let agents = started["agents"].as_array().into_iter().flatten();
    let agents = agents.map(|agent| AgentItem {
        name: text(&agent["name"]),
        description: text(&agent["description"]),
    });
    let styles = started["available_output_styles"]
        .as_array()
        .into_iter()
        .flatten();
    Catalog {
        commands: read_commands(&started["commands"]),
        agents: agents.filter(|agent| !agent.name.is_empty()).collect(),
        styles: styles.map(text).collect(),
        style: text(&started["output_style"]),
    }
}

fn read_commands(commands: &Value) -> Vec<CommandItem> {
    let commands = commands.as_array().into_iter().flatten();
    let command = |command: &Value| {
        // De um plugin, o Claude Code só diz o nome dele, antes do da skill.
        let owner = command["name"].as_str().and_then(|name| name.split_once(':'));
        let owner = owner.filter(|_| command["builtin"] != true);
        let origin = match (owner, command["source"].as_str()) {
            (Some((plugin, _)), None) => Origin::Plugin(plugin.to_owned()),
            (_, Some("user")) => Origin::User,
            (_, Some("synced")) => Origin::Account,
            (_, Some("project" | "local")) => Origin::Project,
            _ => Origin::ClaudeCode,
        };
        // A do menu é mais curta, mas nem todos têm. O fim repete a origem.
        let described = command["description"].as_str().unwrap_or_default();
        let ending = command["descriptionEnding"].as_str().unwrap_or_default();
        let described = described.strip_suffix(ending).unwrap_or(described);
        let short = command["menuDescription"].as_str();
        let aliases = command["aliases"].as_array().into_iter().flatten();
        CommandItem {
            name: text(&command["name"]),
            aliases: aliases.map(text).collect(),
            description: short.unwrap_or(described).trim().to_owned(),
            hint: text(&command["argumentHint"]),
            origin,
        }
    };
    commands
        .map(command)
        .filter(|item| !item.name.is_empty())
        .collect()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn read_limits(usage: &Value) -> Vec<Limit> {
    let limits = [("five_hour", "5 horas"), ("seven_day", "Semanal")];
    let limits = limits.into_iter().filter_map(|(id, name)| {
        let limit = &usage["rate_limits"][id];
        Some(Limit {
            name: name.to_owned(),
            used: limit["utilization"].as_f64()?.round().clamp(0.0, 100.0) as u8,
            resets_at: limit["resets_at"].as_str().and_then(seconds),
        })
    });
    limits.collect()
}

/// Segundos desde 1970 de uma data como "2026-12-20T03:40:00+00:00", sempre em UTC.
fn seconds(date: &str) -> Option<u64> {
    let number = |start: usize, end: usize| date.get(start..end)?.parse::<u64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let utc = ["Z", "+00:00"].iter().any(|zone| date.ends_with(zone));
    if !utc || year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Contando de março, o dia bissexto fica no fim do ano.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    let days = days - 719_468;
    Some(((days * 24 + hour) * 60 + minute) * 60 + second)
}

/// Um Claude Code aberto só para perguntar algo, sem conversa e sem gastar a cota. Fecha ao
/// fim da consulta, mesmo abandonada.
async fn consult<T>(
    account: &Account,
    mut options: Value,
    link: &Link,
    questions: impl AsyncFnOnce(&Chat, Value) -> Result<T>,
) -> Result<T> {
    options["persistSession"] = false.into();
    // Para uma pergunta, nem os hooks nem os servidores do usuário precisam rodar.
    options["settings"]["disableAllHooks"] = true.into();
    options["strictMcpConfig"] = true.into();
    let key = account.api_key.as_deref();
    let consulting = async {
        // Fica até o fim: sem quem as receba, as mensagens se perderiam com um aviso.
        let (chat, _incoming, started) = link.open(options, key).await?;
        check(&started, key.is_some())?;
        questions(&chat, started).await
    };
    let answer = tokio::time::timeout(CONSULT_TIMEOUT, consulting).await;
    answer.context("o Claude Code não respondeu")?
}

/// Quanto do plano foi usado.
pub async fn limits(account: &Account, paths: &Paths, link: &Link) -> Result<Vec<Limit>> {
    let questions = async |chat: &Chat, _| Ok(read_limits(&chat.call("usage", usage()).await?));
    let options = options(paths.program.as_ref(), &std::env::temp_dir())?;
    consult(account, options, link, questions).await
}

/// O que há para usar em uma pasta, antes de haver uma conversa nela.
pub async fn catalog(account: &Account, paths: &Paths, work_dir: &Path, link: &Link) -> Result<Catalog> {
    ensure!(work_dir.is_dir(), "a pasta não existe");
    let shelf = Shelf::new(paths, work_dir);
    let options = folder_options(paths, &shelf, &library::delivery(&shelf))?;
    let questions = async |_: &Chat, started: Value| Ok(read_catalog(&started));
    consult(account, options, link, questions).await
}

/// Nunca falha: sem o Claude Code, traz o motivo e nenhum modelo.
pub async fn describe(account: &Account, paths: &Paths, link: &Link) -> protocol::Account {
    let found = models(account, paths, link).await.and_then(|(known, no_fast)| {
        ensure!(!known.is_empty(), "o Claude Code não informou nenhum modelo");
        Ok((choose(known, &account.models), no_fast))
    });
    let (models, no_fast, problem) = match found {
        Ok((models, no_fast)) => (models, no_fast, None),
        Err(error) => {
            log(format!("Claude indisponível: {error:#}"));
            (Vec::new(), None, Some(format!("{error:#}")))
        }
    };
    protocol::Account {
        models,
        has_key: account.api_key.is_some(),
        problem,
        no_fast,
    }
}

/// Os modelos da conta, com o padrão dela em primeiro, e o esforço que cada um usa. Diz também
/// por que ela não pode usar o modo rápido, se não puder.
async fn models(account: &Account, paths: &Paths, link: &Link) -> Result<(Vec<ModelItem>, Option<String>)> {
    let questions = async |chat: &Chat, started: Value| {
        let mut models = Vec::new();
        for (mut model, thinks) in offered(&started) {
            if thinks {
                chat.call("setModel", json!([model.id])).await?;
                let settings = chat.call("settings", json!([])).await?;
                model.effort = settings["applied"]["effort"].as_str().map(str::to_owned);
            }
            models.push(model);
        }
        let no_fast = started["fast_mode_disabled_reason"].as_str();
        Ok((models, no_fast.map(str::to_owned)))
    };
    let mut options = options(paths.program.as_ref(), &std::env::temp_dir())?;
    // Só ligado o Claude Code diz se a conta pode usá-lo. Nada é enviado ao modelo.
    options["settings"] = json!({ "fastMode": true });
    consult(account, options, link, questions).await
}

/// Os que o providers.json pede, ou todos. O "default" dele vira o modelo que está por trás,
/// o primeiro de `known`.
pub fn choose(known: Vec<ModelItem>, ids: &[String]) -> Vec<ModelItem> {
    if ids.is_empty() {
        return known;
    }
    let mut chosen: Vec<ModelItem> = Vec::new();
    for id in ids {
        let usual = known.first().filter(|_| id == DEFAULT_MODEL);
        let item = known.iter().find(|model| model.id == *id).or(usual).cloned();
        let item = item.unwrap_or_else(|| ModelItem::plain(id.clone()));
        if !chosen.iter().any(|other| other.id == item.id) {
            chosen.push(item);
        }
    }
    chosen
}

/// Os modelos que o Claude Code oferece e se aceitam esforço. O "default" é só outro nome
/// para um deles, que então vem primeiro. Os antigos ficam de fora, como no menu dele.
fn offered(started: &Value) -> Vec<(ModelItem, bool)> {
    let models = started["models"].as_array().into_iter().flatten();
    let mut models: Vec<_> = models.filter(|model| model["overflow"] != true).collect();
    let is_default = |model: &Value| model["value"] == DEFAULT_MODEL;
    let usual = models.iter().find(|model| is_default(model));
    let usual = usual.map(|model| model["resolvedModel"].clone());
    let same = |model: &Value| Some(&model["resolvedModel"]) == usual.as_ref();
    if models.iter().any(|model| !is_default(model) && same(model)) {
        models.retain(|model| !is_default(model));
    }
    models.sort_by_key(|model| !same(model));
    let item = |model: &Value| {
        let id = model["value"].as_str()?;
        // O nome do padrão não diz qual é o modelo, mas a descrição começa por ele.
        let described = model["description"]
            .as_str()
            .and_then(|text| text.split_once(" · "));
        let name = match described {
            Some((name, _)) if is_default(model) => name,
            _ => model["displayName"].as_str().unwrap_or(id),
        };
        let item = ModelItem {
            id: id.to_owned(),
            name: name.to_owned(),
            effort: None,
            fast: model["supportsFastMode"] == true,
        };
        Some((item, model["supportsEffort"] == true))
    };
    models.into_iter().filter_map(item).collect()
}

fn result_error(message: &Value) -> String {
    let errors = message["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let errors = errors.collect::<Vec<_>>().join("; ");
    let text = if errors.is_empty() {
        message["result"].as_str().unwrap_or_default()
    } else {
        &errors
    };
    if text.is_empty() {
        format!(
            "o Claude não concluiu a resposta ({})",
            message["subtype"].as_str().unwrap_or("sem motivo")
        )
    } else {
        text.to_owned()
    }
}

impl Claude {
    /// Inicia um turno e retorna sem esperar o fim dele. Todo turno termina com
    /// exatamente um `TurnEnd`, inclusive em erro ou interrupção.
    pub fn send(self: Arc<Self>, text: String, attachments: Attachments) {
        let (text, called) = library::command(&text, &self.shelf);
        let text = [text, attachments.text].join("\n\n");
        let text = text.trim();
        let content = if attachments.images.is_empty() {
            json!(text)
        } else {
            let images = attachments.images.iter().map(|image| {
                let source = json!({ "type": "base64", "media_type": image.media_type, "data": image.data });
                json!({ "type": "image", "source": source })
            });
            // O texto por último: é nele que o Claude Code procura um comando.
            images.chain([json!({ "type": "text", "text": text })]).collect()
        };
        {
            let mut state = self.state();
            (state.busy, state.interrupted, state.called) = (true, false, called);
        }
        if !self.chat.send(content) {
            self.fail("a conversa com o Claude Code fechou; envie outra mensagem para continuar".into());
        }
    }

    /// Falso se o Claude Code caiu: a próxima mensagem precisa abrir outro.
    pub fn is_alive(&self) -> bool {
        !*self.ended.borrow()
    }

    pub fn respond_permission(&self, id: &str, answer: Answer) {
        self.permissions.respond(id, answer);
    }

    /// Falso se o modo só pode ser escolhido ao abrir a conversa.
    pub fn accepts_mode(&self, mode: Mode) -> bool {
        mode != Mode::Unasked || self.can_unask
    }

    /// Vale na hora, também no meio de uma resposta.
    pub fn set_mode(self: Arc<Self>, mode: Mode) {
        tokio::spawn(async move {
            match self.chat.call("setMode", json!([mode])).await {
                Ok(answer) => self.set_known_mode(&answer["mode"]),
                Err(error) => log(format!("modo não mudou: {error:#}")),
            }
            // Mesmo sem mudança: a tela já mostra o que o usuário pediu.
            let status = self.state().status.clone();
            (self.emit)(AgentEvent::Status(status));
        });
    }

    /// Vale a partir da próxima resposta. Soma-se às configurações dadas ao abrir, e some com
    /// o processo.
    pub fn tune(self: Arc<Self>, tune: Tune) {
        let (method, argument) = match tune {
            Tune::Model(model) => ("setModel", model.into()),
            Tune::Effort(effort) => ("applySettings", json!({ "effortLevel": effort })),
            Tune::Style(style) => ("applySettings", json!({ "outputStyle": style })),
            Tune::Fast(on) => ("applySettings", json!({ "fastMode": on })),
        };
        tokio::spawn(async move {
            if let Err(error) = self.chat.call(method, json!([argument])).await {
                log(format!("a conversa não mudou: {error:#}"));
            }
            self.read_status().await;
            // Mesmo sem mudança: a tela já mostra o que o usuário pediu.
            let status = self.state().status.clone();
            (self.emit)(AgentEvent::Status(status));
        });
    }

    /// O Claude Code já guarda a conversa, e ela pode ser retomada.
    pub fn has_begun(&self) -> bool {
        self.state().begun
    }

    /// Interrompe o turno atual; a conversa continua utilizável.
    pub fn interrupt(&self) {
        {
            let mut state = self.state();
            if !state.busy {
                return;
            }
            state.interrupted = true;
        }
        self.permissions.deny_all();
        self.chat.tell("interrupt", json!([]));
    }

    /// Encerra a conversa e o processo dela.
    pub async fn dispose(&self) {
        self.interrupt();
        self.permissions.deny_all();
        self.state().leaving = true;
        self.chat.close();
        let mut ended = self.ended.clone();
        let end = ended.wait_for(|ended| *ended);
        _ = tokio::time::timeout(EXIT_TIMEOUT, end).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configured_default_becomes_the_model_behind_it() {
        let known = ["opus", "sonnet", "haiku"].map(|id| ModelItem {
            name: id.to_uppercase(),
            ..ModelItem::plain(id.to_owned())
        });
        let chosen = |ids: &[&str]| -> Vec<_> {
            let ids: Vec<_> = ids.iter().map(|id| id.to_string()).collect();
            let chosen = choose(known.to_vec(), &ids).into_iter();
            chosen.map(|model| model.name).collect()
        };
        assert_eq!(chosen(&["default", "opus", "haiku"]), ["OPUS", "HAIKU"]);
        assert_eq!(chosen(&["claude-x"]), ["claude-x"]);
        assert_eq!(chosen(&[]).len(), 3);
    }

    #[test]
    fn the_default_model_goes_by_its_name() {
        let model = |value: &str, resolved: &str, name: &str| {
            json!({ "value": value, "resolvedModel": resolved, "displayName": name,
                "description": "Opus 5.5 · Para tudo", "supportsEffort": value != "haiku",
                "overflow": value == "velho" })
        };
        let offered = |models: &[&Value]| -> Vec<_> {
            let models = offered(&json!({ "models": models })).into_iter();
            models
                .map(|(model, thinks)| (model.id, model.name, thinks))
                .collect()
        };
        let usual = model("default", "o", "Default (recommended)");
        let (haiku, old) = (model("haiku", "h", "Haiku 5.5"), model("velho", "v", "Opus 4"));
        let opus = model("opus", "o", "Opus 5.5");
        let item = |id: &str, name: &str, thinks| (id.to_owned(), name.to_owned(), thinks);
        assert_eq!(
            offered(&[&usual, &haiku, &old, &opus]),
            [item("opus", "Opus 5.5", true), item("haiku", "Haiku 5.5", false)]
        );
        assert_eq!(
            offered(&[&haiku, &usual]),
            [
                item("default", "Opus 5.5", true),
                item("haiku", "Haiku 5.5", false)
            ],
            "o padrão não está na lista com outro nome"
        );
    }

    #[test]
    fn reads_what_the_plan_reports() {
        let usage = json!({ "rate_limits_available": true, "rate_limits": {
            "five_hour": { "utilization": 84.7, "resets_at": "2026-12-20T03:40:00+00:00" },
            "seven_day": { "utilization": 74, "resets_at": null },
            "seven_day_opus": null,
        }});
        let limit = |name: &str, used, resets_at| Limit {
            name: name.into(),
            used,
            resets_at,
        };
        let expected = [
            limit("5 horas", 85, Some(1_797_738_000)),
            limit("Semanal", 74, None),
        ];
        assert_eq!(read_limits(&usage), expected);
        // Com chave de API não há plano.
        assert_eq!(read_limits(&json!({ "rate_limits": null })), []);
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2024-02-29T12:00:00+00:00"), Some(1_709_208_000));
        assert_eq!(seconds("2026-12-20T03:40:00-03:00"), None);
    }

    #[test]
    fn says_what_is_missing_before_the_first_message() {
        let account = |source: &str| json!({ "tokenSource": source });
        let started =
            |version: &str, account: Value| json!({ "claude_code_version": version, "account": account });
        assert!(check(&started("2.1.358", json!({ "email": "x" })), false).is_ok());
        assert!(check(&started("2.1.261", account("claude.ai")), false).is_ok());
        let old = check(&started("2.1.99", json!({})), false).unwrap_err();
        assert!(old.to_string().contains("claude update"));
        let out = check(&started("3.0.0", account("none")), false).unwrap_err();
        assert!(out.to_string().contains("auth login"));
        assert!(check(&started("3.0.0", account("none")), true).is_ok());
        let key = json!({ "tokenSource": "none", "apiKeySource": "ANTHROPIC_API_KEY" });
        assert!(check(&started("3.0.0", key), false).is_ok());
    }
}
