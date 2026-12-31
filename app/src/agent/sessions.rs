//! As conversas que o Claude Code guarda, as de todas as pastas, inclusive as feitas no terminal.
//! O app não as copia: a lista fica na memória e as mensagens são lidas ao abrir. No
//! `sessions.json` ficam só as marcas que o Claude Code não tem onde guardar.

use super::bridge::Link;
use super::claude::{MADE_UP, NOTHING};
use super::config::Paths;
use super::log::log;
use super::store::{CLAUDE, Conversation};
use super::{disk, paths};
use crate::protocol::{
    Answers, Call, ConversationItem, Display, HistoryEntry, Mode, PLAN, QUESTIONS, Status, edits_files,
    find_call, keep_answers, opens_helper,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_TITLE: usize = 60;
/// Como começa a parte da mensagem que o app acrescenta quando há anexos; veja `attach`.
pub const ATTACHED: &str =
    "Arquivos anexados pelo usuário (abra com as ferramentas os que vierem sem conteúdo):";
/// O que o Claude recebe quando o usuário nega uma ação aqui.
pub const DENIED: &str = "O usuário negou esta ação.";
/// O mesmo, para um plano e para perguntas.
pub const PLAN_DENIED: &str = "O usuário não aprovou o plano.";
pub const UNANSWERED: &str = "O usuário preferiu não responder.";
/// Quanto guardar do que uma ação devolveu, em letras: o começo e o fim.
const MAX_OUTPUT: usize = 20_000;
/// No lugar do resumo, que é longo e escrito para o Claude.
pub const COMPACTED: &str = "O Claude Code resumiu a conversa até aqui";
/// O mesmo, no terminal.
const DENIED_THERE: &str = "The user doesn't want to";
const INTERRUPTED: &str = "[Request interrupted by user";

/// O que o app sabe de uma conversa e o Claude Code não guarda.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mark {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub section: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    /// Foi usada neste app. O Claude Code trata as que nascem aqui como feitas por um programa.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub used: bool,
    /// Pasta em que o agente trabalha, se não for a de onde a conversa começou.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub work_dir: String,
    /// O modelo escolhido aqui; sem ele, vale o que o Claude Code usar.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fast: bool,
    /// O último modo; "Sem perguntas" nunca fica aqui.
    #[serde(skip_serializing_if = "Mode::is_manual")]
    pub mode: Mode,
    #[serde(skip_serializing_if = "Display::is_brief")]
    pub display: Display,
    /// A cópia separada em que ela trabalha.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy: Option<Copy>,
    /// O usuário voltou a conversa, e o Claude Code só vai saber na próxima mensagem.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut: Option<Cut>,
    /// As ações desfeitas, pelo `Call::id`.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub undone: BTreeSet<String>,
    /// Nome dado em uma versão 1.x. Vale enquanto o Claude Code não tiver um.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Copy {
    pub folder: String,
    /// O projeto copiado.
    pub of: String,
}

/// Até onde a conversa vale, pelos UUIDs das mensagens dela.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cut {
    /// A última que fica.
    pub keep: String,
    /// A última que havia. Se já não for a última, alguém continuou a conversa depois, aqui ou no
    /// terminal, e o corte não vale mais.
    pub last: String,
}

impl Cut {
    /// Quantas mensagens ficam.
    fn holds(&self, messages: &[Value]) -> Option<usize> {
        let is_last = messages.last()?["uuid"] == self.last;
        let at = messages.iter().position(|message| message["uuid"] == self.keep);
        at.filter(|_| is_last).map(|at| at + 1)
    }
}

/// O que a lista do Claude Code diz de uma conversa.
struct Known {
    /// Dado pelo usuário ou pelo Claude Code; vazio se só há a primeira mensagem.
    name: String,
    summary: String,
    work_dir: String,
    archived: bool,
    updated_at: u64,
    /// Feita por um programa, e não por alguém no terminal.
    automatic: bool,
}

pub struct Sessions {
    link: Arc<Link>,
    file: PathBuf,
    marks: BTreeMap<String, Mark>,
    known: HashMap<String, Known>,
}

impl Sessions {
    pub fn new(paths: &Paths, link: Arc<Link>) -> Self {
        let file = paths.sessions.clone();
        // Ilegível vale como sem marcas; quem tenta mudar uma recebe o erro.
        let marks = read_marks(&file).unwrap_or_else(|error| {
            log(format!("{error:#}"));
            BTreeMap::new()
        });
        Self {
            link,
            file,
            marks,
            known: HashMap::new(),
        }
    }

    /// Pergunta de novo ao Claude Code quais conversas existem.
    pub async fn refresh(&mut self) -> Result<()> {
        let list = |all: bool| {
            self.link
                .sessions("listSessions", json!([{ "includeProgrammatic": all }]))
        };
        let (all, typed) = tokio::try_join!(list(true), list(false))
            .context("não foi possível listar as conversas do Claude Code")?;
        let id = |info: &Value| info["sessionId"].as_str().map(str::to_owned);
        let typed: std::collections::HashSet<_> =
            typed.as_array().into_iter().flatten().filter_map(id).collect();
        let known = all.as_array().into_iter().flatten().filter_map(|info| {
            let id = id(info)?;
            let text = |field: &str| info[field].as_str().unwrap_or_default().to_owned();
            let known = Known {
                name: text("customTitle"),
                summary: text("summary"),
                work_dir: text("cwd"),
                archived: info["archived"] == true,
                updated_at: info["lastModified"].as_f64().unwrap_or_default() as u64,
                automatic: !typed.contains(&id),
            };
            Some((id, known))
        });
        self.known = known.collect();
        Ok(())
    }

    pub fn has(&self, id: &str) -> bool {
        self.known.contains_key(id)
    }

    pub fn mark(&self, id: &str) -> Mark {
        self.marks.get(id).cloned().unwrap_or_default()
    }

    /// O projeto de que a pasta é uma cópia separada.
    pub fn copied_from(&self, folder: &str) -> Option<String> {
        let mut copies = self.marks.values().filter_map(|mark| mark.copy.as_ref());
        let copy = copies.find(|copy| paths::same(&copy.folder, folder))?;
        Some(copy.of.clone())
    }

    /// Alguma conversa trabalha nesta cópia.
    pub fn uses(&self, copy: &Copy) -> bool {
        let copies = self.marks.values().filter_map(|mark| mark.copy.as_ref());
        copies.into_iter().any(|other| other.folder == copy.folder)
    }

    pub fn is_marked(&self, id: &str) -> bool {
        self.marks.contains_key(id)
    }

    pub fn items(&self) -> Vec<ConversationItem> {
        self.known.keys().filter_map(|id| self.item(id)).collect()
    }

    pub fn item(&self, id: &str) -> Option<ConversationItem> {
        let known = self.known.get(id)?;
        let mark = self.mark(id);
        let names = [&known.name, &mark.title, &known.summary];
        let name = names.into_iter().find(|name| !name.trim().is_empty());
        let work_dir = Some(mark.work_dir).filter(|folder| !folder.is_empty());
        let work_dir = work_dir.unwrap_or_else(|| known.work_dir.clone());
        let copy = mark.copy.filter(|copy| paths::same(&copy.folder, &work_dir));
        Some(ConversationItem {
            session_id: id.to_owned(),
            title: name.map_or_else(|| "Conversa sem título".into(), |name| title_of(name)),
            provider: CLAUDE.into(),
            model: mark.model,
            work_dir,
            copy_of: copy.map(|copy| copy.of).unwrap_or_default(),
            pinned: mark.pinned,
            section: mark.section,
            archived: known.archived,
            unread: mark.unread,
            automatic: known.automatic && !mark.used,
            display: mark.display,
            updated_at: known.updated_at,
            ..ConversationItem::default()
        })
    }

    /// Muda uma marca. O arquivo é relido antes: outro SharkAgent pode tê-lo mudado.
    pub fn change(&mut self, id: &str, change: impl FnOnce(&mut Mark)) -> Result<()> {
        let mut marks = read_marks(&self.file)?;
        let mark = marks.entry(id.to_owned()).or_default();
        let before = mark.clone();
        change(mark);
        let same = *mark == before;
        if *mark == Mark::default() {
            marks.remove(id);
        }
        self.marks = marks;
        if same { Ok(()) } else { self.save() }
    }

    fn save(&self) -> Result<()> {
        let text = serde_json::to_string_pretty(&self.marks)?;
        disk::replace(&self.file, text).context("não foi possível salvar sessions.json")
    }

    /// A conversa inteira, como o Claude Code a guarda.
    pub async fn read(&self, id: &str) -> Result<Conversation> {
        let mut item = self
            .item(id)
            .context("esta conversa não existe mais no Claude Code")?;
        let mark = self.mark(id);
        let (messages, cut) = self.messages(id).await?;
        let History { mut entries, model } = history(&messages);
        undo(&mut entries, &|call| mark.undone.contains(&call.id));
        let status = Status {
            model: model_name(&model),
            effort: mark.effort,
            mode: mark.mode,
            style: mark.style,
            fast: mark.fast,
        };
        if item.model.is_empty() {
            item.model = model;
        }
        Ok(Conversation {
            item,
            entries,
            state: resumable(id, cut.as_ref()),
            status,
        })
    }

    /// As mensagens que ainda valem e, se o usuário voltou a conversa, o corte.
    async fn messages(&self, id: &str) -> Result<(Vec<Value>, Option<Cut>)> {
        let messages = self
            .link
            .sessions(
                "getSessionMessages",
                json!([id, { "includeSystemMessages": true }]),
            )
            .await
            .context("não foi possível ler esta conversa no Claude Code")?;
        let Value::Array(mut messages) = messages else {
            return Ok((Vec::new(), None));
        };
        let cut = self.mark(id).cut;
        let kept = cut.as_ref().and_then(|cut| cut.holds(&messages));
        if let Some(kept) = kept {
            messages.truncate(kept);
        }
        Ok((messages, cut.filter(|_| kept.is_some())))
    }

    /// Como retomar uma conversa que o Claude Code já guarda.
    pub async fn resume(&mut self, id: &str) -> Result<Value> {
        if self.mark(id).cut.is_none() {
            return Ok(resumable(id, None));
        }
        let (_, cut) = self.messages(id).await?;
        if cut.is_none() {
            // Já há algo depois do corte: a conversa seguiu.
            self.change(id, |mark| mark.cut = None)?;
        }
        Ok(resumable(id, cut.as_ref()))
    }

    /// O corte para voltar a antes de uma mensagem; nada, se ela é a primeira.
    pub async fn cut_before(&self, id: &str, message: &str) -> Result<Option<Cut>> {
        let (messages, before) = self.messages(id).await?;
        let uuid = |message: &Value| message["uuid"].as_str().map(str::to_owned);
        let own = messages
            .iter()
            .filter(|message| message["parent_tool_use_id"].is_null());
        let own: Vec<_> = own.collect();
        let at = own.iter().position(|other| other["uuid"] == message);
        let at = at.context("o Claude Code não guarda mais este ponto da conversa")?;
        // Um aviso antes dela não é uma conversa a continuar.
        let has_talk = own[..at].iter().any(|message| message["type"] == "assistant");
        let keep = own[..at].iter().rev().find_map(|message| uuid(message));
        let last = before
            .map(|cut| cut.last)
            .or_else(|| messages.last().and_then(uuid));
        Ok(keep
            .filter(|_| has_talk)
            .zip(last)
            .map(|(keep, last)| Cut { keep, last }))
    }

    pub async fn rename(&self, id: &str, title: &str) -> Result<()> {
        self.link
            .sessions("renameSession", json!([id, title]))
            .await
            .context("não foi possível mudar o nome da conversa")?;
        Ok(())
    }

    pub async fn archive(&self, id: &str, on: bool) -> Result<()> {
        let method = if on { "archiveSession" } else { "unarchiveSession" };
        self.link
            .sessions(method, json!([id]))
            .await
            .context("não foi possível arquivar ou desarquivar a conversa")?;
        Ok(())
    }

    /// Copia a conversa em outra, que começa igual e segue separada. Devolve a nova.
    pub async fn fork(&mut self, id: &str, reason: &str) -> Result<String> {
        let title = self.item(id).map(|item| item.title).unwrap_or_default();
        let title = format!("{title} ({reason})");
        let mut options = json!({ "title": title });
        let state = self.resume(id).await?;
        if let Some(at) = state["at"].as_str() {
            options["upToMessageId"] = at.into();
        }
        let answer = self
            .link
            .sessions("forkSession", json!([id, options]))
            .await
            .context("não foi possível ramificar a conversa")?;
        let copy = answer["sessionId"]
            .as_str()
            .context("o Claude Code não disse qual é a conversa nova")?
            .to_owned();
        let mark = Mark {
            pinned: false,
            unread: false,
            used: true,
            title: String::new(),
            cut: None,
            ..self.mark(id)
        };
        self.change(&copy, |new| *new = mark)?;
        Ok(copy)
    }

    /// Apaga do Claude Code, e não só daqui.
    pub async fn remove(&mut self, id: &str) -> Result<()> {
        if self.has(id) {
            self.link
                .sessions("deleteSession", json!([id]))
                .await
                .context("não foi possível apagar a conversa")?;
            self.known.remove(id);
        }
        self.change(id, |mark| *mark = Mark::default())
    }
}

/// O estado de uma conversa que o Claude Code já guarda.
fn resumable(id: &str, cut: Option<&Cut>) -> Value {
    json!({ "sessionId": id, "at": cut.map(|cut| &cut.keep) })
}

/// Marca como desfeitas as ações que mudaram arquivos e que atendem à condição, também as dos
/// subagentes. Devolve o `Call::id` delas.
pub fn undo(entries: &mut [HistoryEntry], which: &dyn Fn(&Call) -> bool) -> Vec<String> {
    let mut undone = Vec::new();
    for entry in entries {
        let HistoryEntry::Tool(call) = entry else { continue };
        // Também o subagente: o que ele fez pode ainda não ter sido lido.
        if (edits_files(&call.name) || opens_helper(&call.name)) && which(call) {
            call.undone = true;
            undone.push(call.id.clone());
        }
        undone.extend(undo(&mut call.inside, which));
    }
    undone
}

fn read_marks(file: &Path) -> Result<BTreeMap<String, Mark>> {
    match std::fs::read(file) {
        Ok(text) => serde_json::from_slice(&text).context("sessions.json não pôde ser lido"),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error).context("sessions.json não pôde ser lido"),
    }
}

/// Título de uma conversa a partir da primeira mensagem dela.
pub fn title_from(text: &str, files: &[String]) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty());
    let file = || {
        Some(
            Path::new(files.first()?)
                .file_name()?
                .to_string_lossy()
                .into_owned(),
        )
    };
    let title = line.map(str::to_owned).or_else(file);
    let title = title.unwrap_or_else(|| "Conversa sem título".into());
    if title.chars().count() <= MAX_TITLE {
        return title;
    }
    let short: String = title.chars().take(MAX_TITLE - 1).collect();
    format!("{}…", short.trim_end())
}

fn title_of(text: &str) -> String {
    let (text, files) = without_attachments(text);
    title_from(&text, &files)
}

/// Separa o que o usuário escreveu dos anexos que o app pôs na mensagem.
fn without_attachments(text: &str) -> (String, Vec<String>) {
    let Some((said, attached)) = text.split_once(ATTACHED) else {
        return (text.trim().to_owned(), Vec::new());
    };
    let starts = ["<imagem caminho=\"", "<arquivo caminho=\""];
    let mut files = Vec::new();
    // Dentro de um arquivo pode haver uma linha parecida: só valem as que estão fora de um.
    let mut inside = false;
    for line in attached.lines() {
        if inside {
            inside = line != "</arquivo>";
            continue;
        }
        let path = starts.iter().find_map(|start| line.strip_prefix(start));
        if let Some((path, end)) = path.and_then(|rest| rest.split_once('"')) {
            files.push(path.to_owned());
            inside = end == ">";
        }
    }
    (said.trim().to_owned(), files)
}

/// "claude-opus-5-6" vira "Opus 5.6", para mostrar antes de o Claude Code dizer o nome.
fn model_name(id: &str) -> String {
    let name = id.strip_prefix("claude-").unwrap_or(id);
    let name = name.split('[').next().unwrap_or(name);
    let is_date = |part: &str| part.len() == 8 && part.chars().all(|c| c.is_ascii_digit());
    let is_number = |part: &str| part.chars().all(|c| c.is_ascii_digit());
    let parts: Vec<_> = name.split('-').filter(|part| !is_date(part)).collect();
    let (numbers, words): (Vec<_>, Vec<_>) = parts.into_iter().partition(|part| is_number(part));
    let words = words.into_iter().map(|word| {
        let mut letters = word.chars();
        let first = letters.next().map(|first| first.to_uppercase().to_string());
        first.unwrap_or_default() + letters.as_str()
    });
    let words: Vec<_> = words.collect();
    format!("{} {}", words.join(" "), numbers.join("."))
        .trim()
        .to_owned()
}

struct History {
    entries: Vec<HistoryEntry>,
    /// O da última resposta; vazio se não houve nenhuma.
    model: String,
}

/// As mensagens do Claude Code no formato do app.
fn history(messages: &[Value]) -> History {
    let messages = messages
        .iter()
        // O que um subagente fez é lido à parte, por `helper`.
        .filter(|message| message["parent_tool_use_id"].is_null());
    translate(messages)
}

fn translate<'a>(messages: impl Iterator<Item = &'a Value>) -> History {
    let mut entries: Vec<HistoryEntry> = Vec::new();
    let mut model = String::new();
    for message in messages {
        if message["isCompactSummary"] == true {
            entries.push(notice(COMPACTED));
            continue;
        }
        if message["is_meta"] == true {
            continue;
        }
        let content = &message["message"]["content"];
        let blocks = match content {
            Value::String(text) => vec![json!({ "type": "text", "text": text })],
            Value::Array(blocks) => blocks.clone(),
            _ => continue,
        };
        if message["type"] == "assistant" {
            let from = message["message"]["model"].as_str().unwrap_or_default();
            let made_up = from == MADE_UP;
            if !made_up && !from.is_empty() {
                from.clone_into(&mut model);
            }
            for mut block in blocks {
                match block["type"].as_str().unwrap_or_default() {
                    "text" => answer(&mut entries, block["text"].as_str().unwrap_or_default(), made_up),
                    // Vazio quando o Claude Code não foi aberto para mostrá-lo.
                    "thinking"
                        if block["thinking"]
                            .as_str()
                            .is_some_and(|text| !text.trim().is_empty()) =>
                    {
                        entries.push(HistoryEntry::Thinking {
                            text: text(&block["thinking"]),
                            seconds: None,
                        });
                    }
                    "tool_use" => {
                        let (id, name) = (text(&block["id"]), text(&block["name"]));
                        entries.push(HistoryEntry::Tool(Call {
                            // Nem todo subagente diz qual é o dele; `helper` então o procura.
                            helper: if opens_helper(&name) {
                                id.clone()
                            } else {
                                String::new()
                            },
                            id,
                            name,
                            input: block["input"].take(),
                            ..Call::default()
                        }));
                    }
                    _ => {}
                }
            }
            continue;
        }
        if message["type"] != "user" {
            continue;
        }
        let mut said = Vec::new();
        let mut images = 0;
        for block in &blocks {
            match block["type"].as_str().unwrap_or_default() {
                "text" => said.push(text(&block["text"])),
                "image" => images += 1,
                "tool_result" => {
                    let id = block["tool_use_id"].as_str().unwrap_or_default();
                    if let Some(call) = find_call(&mut entries, id) {
                        let failed = block["is_error"] == true;
                        let result = result_text(&block["content"]);
                        let asked = call.name == QUESTIONS;
                        // Estas duas só terminam bem com o sim do usuário.
                        call.denied = failed && (asked || call.name == PLAN || refused(result));
                        if asked && !failed {
                            let answers = read_answers(&call.input["questions"], result);
                            keep_answers(&mut call.input, &answers);
                        }
                        finish(call, output(&block["content"]), failed);
                    }
                }
                _ => {}
            }
        }
        let mut said = said_by_user(&said.join("\n\n"), images);
        if let Some(HistoryEntry::User { id, .. }) = &mut said {
            *id = text(&message["uuid"]);
        }
        entries.extend(said);
    }
    History { entries, model }
}

/// O que fez um subagente. `helper` é o identificador dele ou, sem um, o da ação que o abriu.
pub async fn helper(link: &Link, session: &str, call: &str, helper: &str) -> Result<Vec<HistoryEntry>> {
    let read = async |id: &str| link.sessions("getSubagentMessages", json!([session, id])).await;
    let messages = if helper == call {
        let all = link.sessions("listSubagents", json!([session])).await?;
        let mut found = Value::Null;
        for id in all.as_array().into_iter().flatten().filter_map(Value::as_str) {
            let messages = read(id).await?;
            if messages[0]["parent_tool_use_id"] == call {
                found = messages;
                break;
            }
        }
        found
    } else {
        read(helper).await?
    };
    let mut entries = translate(messages.as_array().into_iter().flatten()).entries;
    // A primeira mensagem é o pedido, que já está na ação.
    if matches!(entries.first(), Some(HistoryEntry::User { .. })) {
        entries.remove(0);
    }
    Ok(entries)
}

/// Guarda o que a ação devolveu.
pub fn finish(call: &mut Call, output: String, failed: bool) {
    call.failed = failed && !call.denied;
    if call.denied {
        return;
    }
    call.output = output;
    if opens_helper(&call.name) {
        let (report, helper) = read_report(&call.output);
        call.output = report;
        // Já se sabe o que ele fez quando o app acompanhou.
        if let Some(helper) = helper.filter(|_| call.inside.is_empty()) {
            call.helper = helper;
        }
    }
}

/// O que um subagente respondeu e o identificador dele, do texto que o Claude Code monta.
fn read_report(text: &str) -> (String, Option<String>) {
    let helper = text.split_once("agentId: ").map(|(_, rest)| {
        let end = rest.find(|c: char| !c.is_ascii_alphanumeric());
        rest[..end.unwrap_or(rest.len())].to_owned()
    });
    // O que está em segundo plano só começou.
    if text.starts_with("Async agent launched") {
        return (String::new(), helper);
    }
    let framed = text.split_once("The report follows:\n");
    let (_, report) = framed.unwrap_or(("", text));
    let report = report.split("\nagentId: ").next().unwrap_or_default();
    let lines = report.lines().map(|line| match framed {
        Some(_) => line.strip_prefix("  ").unwrap_or(line),
        None => line,
    });
    (lines.collect::<Vec<_>>().join("\n").trim().to_owned(), helper)
}

/// O que uma ação devolveu, como texto e sem o que não interessa a quem lê.
pub fn output(result: &Value) -> String {
    if is_interrupted(result) {
        return "Interrompida".into();
    }
    let text = match result {
        Value::Array(blocks) => {
            let blocks = blocks.iter().map(|block| match block["type"].as_str() {
                Some("image") => "(imagem)",
                _ => block["text"].as_str().unwrap_or_default(),
            });
            blocks.collect::<Vec<_>>().join("\n")
        }
        _ => result.as_str().unwrap_or_default().to_owned(),
    };
    let text = without_colors(&without_reminders(&text));
    let count = text.chars().count();
    if count <= MAX_OUTPUT {
        return text;
    }
    let half = MAX_OUTPUT / 2;
    let start: String = text.chars().take(half).collect();
    let end: String = text.chars().skip(count - half).collect();
    format!("{start}\n… {} letras não mostradas …\n{end}", count - 2 * half)
}

/// A ação parou no meio porque alguém mandou.
pub fn is_interrupted(result: &Value) -> bool {
    let result = result_text(result);
    refused(result) || result.starts_with(INTERRUPTED)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn notice(text: &str) -> HistoryEntry {
    HistoryEntry::Notice { text: text.into() }
}

fn result_text(result: &Value) -> &str {
    let first = result.as_str().or_else(|| result[0]["text"].as_str());
    first.unwrap_or_default()
}

fn refused(result: &str) -> bool {
    result.starts_with(DENIED) || result.starts_with(DENIED_THERE)
}

/// As respostas, tiradas do texto que o Claude recebeu: `"pergunta"="resposta"`, separadas por
/// vírgulas. Uma resposta pode ter aspas; o que a encerra é a pergunta seguinte ou a frase final.
fn read_answers(questions: &Value, result: &str) -> Answers {
    let questions = questions.as_array().into_iter().flatten();
    let questions: Vec<_> = questions
        .filter_map(|question| question["question"].as_str())
        .collect();
    let start = |question: &str| format!("\"{question}\"=\"");
    let answer = |question: &&str| {
        let (_, rest) = result.split_once(&start(question))?;
        let next = questions.iter().map(|other| format!("\", {}", start(other)));
        let ends = next.filter_map(|next| rest.find(&next)).min();
        let end = ends.or_else(|| rest.rfind("\". ")).or_else(|| rest.rfind('"'))?;
        Some(((*question).to_owned(), rest[..end].to_owned()))
    };
    questions.iter().filter_map(answer).collect()
}

/// `made_up` é o que o próprio Claude Code escreveu no lugar do modelo, como um erro.
fn answer(entries: &mut Vec<HistoryEntry>, text: &str, made_up: bool) {
    if text.trim().is_empty() || made_up && text == NOTHING {
        return;
    }
    if made_up {
        return entries.push(HistoryEntry::Error { text: text.into() });
    }
    match entries.last_mut() {
        Some(HistoryEntry::Agent { text: last }) => {
            last.push_str("\n\n");
            last.push_str(text);
        }
        _ => entries.push(HistoryEntry::Agent { text: text.into() }),
    }
}

/// O conteúdo de uma marca como `<nome>…</nome>`.
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{name}>"))?;
    let (inside, _) = rest.split_once(&format!("</{name}>"))?;
    Some(inside.trim())
}

/// Uma mensagem com o papel do usuário. Nem tudo foi ele que escreveu: o Claude Code usa o mesmo
/// papel para avisos e para os comandos.
fn said_by_user(text: &str, images: usize) -> Option<HistoryEntry> {
    let text = without_reminders(text);
    let text = text.trim();
    if text.starts_with(INTERRUPTED) {
        return Some(notice("Resposta interrompida"));
    }
    let user = |text: String, files| {
        let id = String::new();
        Some(HistoryEntry::User { id, text, files })
    };
    if let Some(command) = tag(text, "command-name") {
        let request = tag(text, "command-args").unwrap_or_default();
        // Também é assim que ele anota uma troca feita pelo menu do app.
        if command == "/model" && !request.is_empty() {
            return Some(notice(&format!("O modelo passou a ser {request}")));
        }
        return user(format!("{command} {request}").trim().to_owned(), Vec::new());
    }
    if let Some(command) = tag(text, "bash-input") {
        return user(format!("!{command}"), Vec::new());
    }
    let printed = ["local-command-stdout", "local-command-stderr", "bash-stdout"];
    if let Some(printed) = printed.iter().find_map(|name| tag(text, name)) {
        let printed = without_colors(printed);
        // Estes dois já têm um aviso.
        let known = printed == "Compacted" || printed.starts_with("Set model to ");
        return (!printed.is_empty() && !known).then(|| HistoryEntry::Agent {
            text: format!("```\n{printed}\n```"),
        });
    }
    if text.starts_with("<task-notification>") {
        let summary = tag(text, "summary").unwrap_or("Uma tarefa em segundo plano terminou");
        return Some(notice(summary));
    }
    if text.starts_with("<local-command-caveat>") {
        return None;
    }
    let (said, mut files) = without_attachments(text);
    // As imagens coladas no terminal não têm um arquivo; as anexadas aqui já estão em `files`.
    if files.is_empty() && images > 0 {
        files = (1..=images).map(|index| format!("Imagem {index}")).collect();
    }
    if said.is_empty() && files.is_empty() {
        return None;
    }
    user(said, files)
}

fn without_reminders(text: &str) -> String {
    let (start, end) = ("<system-reminder>", "</system-reminder>");
    let mut text = text.to_owned();
    while let Some(from) = text.find(start) {
        let to = text[from..].find(end).map(|to| from + to + end.len());
        text.replace_range(from..to.unwrap_or(text.len()), "");
    }
    text
}

/// Tira as cores que o terminal usa.
fn without_colors(text: &str) -> String {
    let mut parts = text.split("\u{1b}[");
    let mut clean = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part.find(|c: char| c.is_ascii_alphabetic());
        clean.push_str(end.map_or("", |end| &part[end + 1..]));
    }
    clean.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(messages: Value) -> Vec<HistoryEntry> {
        history(messages.as_array().unwrap()).entries
    }

    fn user(text: &str, files: &[&str]) -> HistoryEntry {
        HistoryEntry::User {
            id: String::new(),
            text: text.into(),
            files: files.iter().map(|file| (*file).into()).collect(),
        }
    }

    fn agent(text: &str) -> HistoryEntry {
        HistoryEntry::Agent { text: text.into() }
    }

    #[test]
    fn reads_a_conversation_made_in_the_terminal() {
        let said = |content: Value| json!({ "type": "user", "message": { "content": content } });
        let answered = |content: Value| json!({ "type": "assistant", "message": { "model": "claude-opus-5-6", "content": content } });
        let messages = json!([
            said(json!("arrume o teste<system-reminder>\nnão mostrar</system-reminder>")),
            answered(json!([{ "type": "thinking", "thinking": "x" }])),
            answered(json!([{ "type": "thinking", "thinking": "" }])),
            answered(json!([{ "type": "text", "text": "Vou ver." }])),
            answered(json!([
                { "type": "tool_use", "id": "1", "name": "Bash", "input": { "command": "a" } },
                { "type": "tool_use", "id": "2", "name": "Bash", "input": { "command": "b" } },
                { "type": "tool_use", "id": "3", "name": "Bash", "input": { "command": "c" } },
            ])),
            said(json!([
                { "type": "tool_result", "tool_use_id": "1", "content": "erro 1", "is_error": true },
                { "type": "tool_result", "tool_use_id": "2", "is_error": true,
                    "content": [{ "type": "text", "text": "The user doesn't want to proceed with this tool use." }] },
                { "type": "tool_result", "tool_use_id": "3", "content": DENIED, "is_error": true },
            ])),
            said(json!([{ "type": "text", "text": "[Request interrupted by user for tool use]" }])),
            { "type": "user", "is_meta": true, "message": { "content": "instruções de uma skill" } },
            { "type": "user", "parent_tool_use_id": "9", "message": { "content": "de um subagente" } },
            { "type": "system", "uuid": "sem mensagem" },
            { "type": "user", "isCompactSummary": true, "is_meta": true, "message": { "content": "This session is…" } },
            said(json!("<command-name>/compact</command-name>\n<command-args></command-args>")),
            said(json!("<local-command-stdout>Compacted </local-command-stdout>")),
            said(json!("<command-name>/model</command-name>\n<command-args>sonnet</command-args>")),
            said(json!("<local-command-stdout>Set model to `sonnet`</local-command-stdout>")),
            said(json!("<command-name>/effort</command-name>\n<command-args>high</command-args>")),
            said(json!("<local-command-stdout>\u{1b}[1mpronto\u{1b}[22m</local-command-stdout>")),
            said(json!("<task-notification>\n<summary>Terminou</summary></task-notification>")),
            said(json!([{ "type": "image", "source": {} }, { "type": "text", "text": "veja" }])),
            { "type": "assistant", "message": { "model": "<synthetic>", "content": [{ "type": "text", "text": "API Error" }] } },
            answered(json!([{ "type": "text", "text": "um" }])),
            answered(json!([{ "type": "text", "text": "dois" }])),
        ]);
        let step = |id: &str, command: &str, output: &str| {
            HistoryEntry::Tool(Call {
                id: id.into(),
                name: "Bash".into(),
                input: json!({ "command": command }),
                denied: output.is_empty(),
                failed: !output.is_empty(),
                output: output.into(),
                ..Call::default()
            })
        };
        let expected = [
            user("arrume o teste", &[]),
            HistoryEntry::Thinking {
                text: "x".into(),
                seconds: None,
            },
            agent("Vou ver."),
            step("1", "a", "erro 1"),
            step("2", "b", ""),
            step("3", "c", ""),
            notice("Resposta interrompida"),
            notice("O Claude Code resumiu a conversa até aqui"),
            user("/compact", &[]),
            notice("O modelo passou a ser sonnet"),
            user("/effort high", &[]),
            agent("```\npronto\n```"),
            notice("Terminou"),
            user("veja", &["Imagem 1"]),
            HistoryEntry::Error {
                text: "API Error".into(),
            },
            agent("um\n\ndois"),
        ];
        assert_eq!(read(messages), expected);
    }

    #[test]
    fn a_subagent_keeps_only_its_report() {
        let framed = "[Subagent hand-back] The text below… The report follows:\n  # Fim\n    x\nagentId: a1b2 (use SendMessage)";
        let id = Some("a1b2".to_owned());
        assert_eq!(read_report(framed), ("# Fim\n  x".into(), id.clone()));
        let started = "Async agent launched successfully.\nagentId: a1b2 (internal ID)";
        assert_eq!(read_report(started), (String::new(), id));
        assert_eq!(read_report("só um texto"), ("só um texto".into(), None));
    }

    #[test]
    fn outputs_are_readable_and_not_endless() {
        let blocks = json!([{ "type": "text", "text": "a\u{1b}[1mb\u{1b}[0m" }, { "type": "image" }]);
        assert_eq!(output(&blocks), "ab\n(imagem)");
        assert_eq!(output(&json!("[Request interrupted by user]")), "Interrompida");
        let long = output(&json!(format!("início{}fim", "é".repeat(MAX_OUTPUT))));
        assert!(long.starts_with("início") && long.ends_with("fim"));
        assert!(
            long.contains("… 9 letras não mostradas …"),
            "{}",
            &long[long.len() / 2..]
        );
    }

    #[test]
    fn attachments_go_back_to_being_files() {
        let text = format!(
            "resuma\n\n{ATTACHED}\n\n<arquivo caminho=\"C:\\a.md\">\n<arquivo caminho=\"falso\">\n</arquivo>\n\n<imagem caminho=\"C:\\b.png\" />"
        );
        let (said, files) = without_attachments(&text);
        assert_eq!(
            (said.as_str(), files),
            ("resuma", vec!["C:\\a.md".into(), "C:\\b.png".into()])
        );
        assert_eq!(title_of(&text), "resuma");
        assert_eq!(
            title_of(&format!("{ATTACHED}\n\n<imagem caminho=\"C:\\b.png\" />")),
            "b.png"
        );
    }

    #[test]
    fn model_names_are_readable() {
        for (id, name) in [
            ("claude-opus-5-6", "Opus 5.6"),
            ("claude-haiku-4-5-20251001", "Haiku 4.5"),
            ("claude-fable-5[1m]", "Fable 5"),
            ("sonnet", "Sonnet"),
            ("", ""),
        ] {
            assert_eq!(model_name(id), name);
        }
    }
}
