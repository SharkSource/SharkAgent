//! Testes do estado da interface.

use super::*;
use crate::action::Stage;
use crate::protocol::{
    AgentItem, Always, Answer, BackFiles, Brought, Call, CommandItem, Display, Extension, Login, ModelItem,
    OldId, OldItem, OldKind, Origin, PLAN, Place, QUESTIONS, Scope, Server, ServerStage, Setup, Skill,
    SkillSource, SkillUse, Step as BridgeStep, StoreItem, Task, TaskStage, Terms, Tune, Way,
};
use serde_json::{Value, json};
use std::time::Duration;

#[test]
fn long_paths_lose_the_middle() {
    assert_eq!(short_path(r"D:\DEV\loja", 20), r"D:\DEV\loja");
    assert_eq!(
        short_path(r"C:\Users\Ana\projetos\loja", 20),
        r"C:\…\projetos\loja"
    );
    assert_eq!(
        short_path(r"C:\Users\pasta-de-nome-muito-comprido", 20),
        r"C:\…\pasta-de-nome-muito-comprido"
    );
    assert_eq!(short_path("", 20), "");
}

fn item(id: &str, work_dir: &str) -> ConversationItem {
    ConversationItem {
        session_id: id.into(),
        title: id.into(),
        model: "m1".into(),
        work_dir: work_dir.into(),
        updated_at: 1,
        ..ConversationItem::default()
    }
}

fn ready() -> State {
    let mut state = State::new(r"C:\proj".into());
    state.event(Event::Ready);
    let account = Account {
        models: ["m1", "m2"].map(|id| ModelItem::plain(id.into())).into(),
        ..Account::default()
    };
    state.event(Event::Account { account });
    state
}

fn started() -> State {
    let mut state = ready();
    state.set_draft("olá\rmundo ".into());
    state.send();
    state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    state
}

#[test]
fn first_message_starts_a_session_and_is_sent_after_it() {
    let mut state = ready();
    assert!(!state.can_send());
    state.set_draft("olá\rmundo ".into());
    let start = Command::StartSession {
        model: "m1".into(),
        work_dir: r"C:\proj".into(),
        effort: None,
        mode: Mode::Manual,
        style: None,
        fast: false,
        apart: false,
    };
    assert_eq!(state.send(), [start]);
    assert!(!state.can_send(), "não inicia duas vezes");
    let sent = state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    assert_eq!(unnamed(sent), [message("olá\nmundo")]);
    assert_eq!(state.page, Page::Conversation("s".into()));
    assert_eq!(state.signal("s"), Signal::Working);
}

#[test]
fn effort_and_limits_follow_the_conversation_on_screen() {
    let mut state = ready();
    state.set_effort("high".into());
    assert_eq!(state.shown_effort(), None, "o modelo não aceita esforço");
    for model in &mut state.account.models {
        (model.name, model.effort) = ("Opus 5.5".into(), Some("medium".into()));
    }
    state.effort = None;
    assert_eq!(state.shown_effort(), Some("medium"), "o padrão do modelo");
    state.set_effort("high".into());
    assert!(state.select(0).is_empty(), "acabou de perguntar");
    state.limits_asked = None;
    assert_eq!(state.select(0), [Command::CheckLimits]);
    assert!(state.no_limits().contains("Consultando"));
    state.event(Event::Limits { limits: Vec::new() });
    assert!(state.no_limits().contains("chave de API"));
    state.set_draft("olá".into());
    let sent = state.send();
    assert!(matches!(&sent[..], [Command::StartSession { effort: Some(effort), .. }] if effort == "high"));
    state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    assert_eq!(state.shown_effort(), Some("high"));
    let conversation = state.current_mut().unwrap();
    (conversation.status.effort, conversation.active_model) = (None, "default".into());
    assert_eq!(state.model_name(state.current().unwrap()), "Opus 5.5");
    assert_eq!(state.shown_effort(), Some("medium"));
    let change = Command::Tune {
        session_id: "s".into(),
        tune: Tune::Effort("max".into()),
    };
    assert_eq!(state.set_effort("max".into()), [change]);
    let status = Status {
        model: "Opus 5.5".into(),
        effort: Some("xhigh".into()),
        ..Status::default()
    };
    state.event(Event::Status {
        session_id: "s".into(),
        status: status.clone(),
    });
    assert_eq!(
        state.current().unwrap().status,
        status,
        "vale o que o Claude Code aplicou"
    );
    assert_eq!(
        state.effort.as_deref(),
        Some("max"),
        "a próxima começa com a última escolha"
    );
    assert_eq!(state.shown_effort(), Some("xhigh"));
    let status = Status {
        effort: None,
        ..status
    };
    state.event(Event::Status {
        session_id: "s".into(),
        status,
    });
    assert_eq!(state.shown_effort(), None, "o modelo não aceita esforço");
}

#[test]
fn tells_how_long_until_a_limit_resets() {
    let text = |seconds: u64| remaining(1000 + seconds, 1000);
    assert_eq!(text(1).as_deref(), Some("1m"));
    assert_eq!(text(20 * 60).as_deref(), Some("20m"));
    assert_eq!(text(3 * 3600 + 300).as_deref(), Some("3h 5m"));
    assert_eq!(text(45 * 3600).as_deref(), Some("1d 21h"));
    assert_eq!((text(0), remaining(1, 2)), (None, None));
}

fn delta(text: &str) -> Event {
    Event::TextDelta {
        session_id: "s".into(),
        text: text.into(),
    }
}

fn end(ok: bool) -> Event {
    Event::TurnEnd {
        session_id: "s".into(),
        ok,
    }
}

/// O que a voz receberia agora, separado por barras, e se a leitura acabou.
fn spoken(state: &mut State) -> (String, bool) {
    let (parts, done) = state.next_parts();
    let texts: Vec<_> = parts.into_iter().map(|part| part.text).collect();
    (texts.join("|"), done)
}

fn tool(id: &str, name: &str, input: Value) -> Event {
    Event::ToolUse {
        session_id: "s".into(),
        call: Call {
            id: id.into(),
            name: name.into(),
            input,
            ..Call::default()
        },
    }
}

#[test]
fn reads_along_while_the_agent_works() {
    let mut state = started();
    assert_eq!(state.reading, None, "só quando o usuário pede");
    state.event(end(true));
    (state.has_voice, state.read_aloud) = (true, true);
    state.set_draft("outra".into());
    state.send();
    assert_eq!(spoken(&mut state), ("".into(), false));
    state.event(delta("Vou olhar o arquivo. Depois eu corr"));
    assert_eq!(spoken(&mut state), ("Vou olhar o arquivo.".into(), false));
    state.event(delta("ijo"));
    assert_eq!(
        spoken(&mut state),
        ("".into(), false),
        "a frase ainda não terminou"
    );
    state.event(tool("1", "Read", json!({})));
    assert_eq!(spoken(&mut state), ("Depois eu corrijo.".into(), false));
    state.event(delta("Está tudo pronto"));
    state.event(end(true));
    assert_eq!(spoken(&mut state), ("Está tudo pronto.".into(), true));
    let last = state.current().unwrap().entries.len() - 1;
    assert!(state.reading_of(last).is_some());
    state.toggle_reading(last);
    assert_eq!(state.reading, None, "o botão da resposta para a leitura");
}

#[test]
fn voice_stops_when_it_would_be_in_the_way() {
    let mut state = started();
    state.event(delta("Uma resposta. Com duas frases."));
    state.event(end(true));
    let current = state.current().unwrap();
    assert!(current.ends_turn(1) && !current.ends_turn(0));
    state.toggle_reading(1);
    assert_eq!(
        spoken(&mut state),
        ("Uma resposta.|Com duas frases.".into(), true)
    );
    state.show(Page::Settings);
    assert_eq!(state.reading, None, "sair da conversa cala a voz");

    state.show(Page::Conversation("s".into()));
    (state.has_voice, state.read_aloud) = (true, true);
    state.set_draft("outra".into());
    state.send();
    state.event(delta("quase"));
    state.event(end(false));
    assert_eq!(state.reading, None, "resposta interrompida não é lida");

    state.toggle_reading(1);
    state.toggle_dictation();
    assert_eq!(state.reading, None, "o microfone não pode ouvir a voz");
}

#[test]
fn dictation_goes_to_the_message_where_it_started() {
    let mut state = started();
    state.event(end(true));
    state.set_draft("Corrija isto:".into());
    state.toggle_dictation();
    assert_eq!(state.dictation, Dictation::Listening);
    assert!(!state.can_send(), "o texto ditado ainda não chegou");
    state.toggle_dictation();
    assert_eq!(state.dictation, Dictation::Transcribing);
    state.show(Page::New);
    state.dictated("o total está errado.");
    assert_eq!(state.composing().text, "");
    state.show(Page::Conversation("s".into()));
    assert_eq!(state.composing().text, "Corrija isto: o total está errado.");
    assert!(state.can_send());

    state.toggle_dictation();
    state.show(Page::New);
    assert_eq!(
        state.dictation,
        Dictation::Off,
        "sair da tela descarta a gravação"
    );
}

fn message(text: &str) -> Command {
    Command::UserMessage {
        session_id: "s".into(),
        id: String::new(),
        text: text.into(),
        files: Vec::new(),
    }
}

/// Os comandos sem o identificador das mensagens, que é sorteado.
fn unnamed(mut commands: Commands) -> Commands {
    for command in &mut commands {
        if let Command::UserMessage { id, .. } = command {
            id.clear();
        }
    }
    commands
}

#[test]
fn talking_sends_each_sentence_and_reads_the_answer() {
    let mut state = ready();
    state.toggle_talk();
    assert_eq!(state.talk, None, "sem os modelos não há conversa");
    (state.has_voice, state.has_dictation) = (true, true);
    state.toggle_talk();
    assert_eq!(state.talk_status(), Some("Abrindo o microfone"));
    state.talk = Some(Talk::Listening);
    assert_eq!(state.talk_status(), Some("Pode falar"));
    assert_eq!(state.said("Olá.").len(), 1, "inicia a sessão");
    assert_eq!(state.talk_status(), Some("Pensando"));
    assert_eq!(
        state.said("Tudo bem?"),
        [],
        "completa a mensagem que ainda não saiu"
    );
    let sent = state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    assert_eq!(unnamed(sent), [message("Olá. Tudo bem?")]);
    state.event(delta("Está tudo ótimo por aqui. Depois eu corr"));
    assert_eq!(spoken(&mut state), ("Está tudo ótimo por aqui.".into(), false));

    // Falar por cima cala a voz e interrompe; a mensagem sai quando o agente parar.
    let stop = Command::Interrupt {
        session_id: "s".into(),
    };
    assert_eq!(state.said("Espere."), [stop]);
    assert_eq!(state.reading, None);
    assert_eq!(state.said("Faça outra coisa."), [], "não interrompe duas vezes");
    assert_eq!(
        unnamed(state.event(end(false))),
        [message("Espere. Faça outra coisa.")]
    );
    assert!(state.reading.is_some() && state.composing().is_empty());

    state.show(Page::Settings);
    assert_eq!(state.talk, None, "sair da conversa fecha o microfone");
    assert_eq!(state.said("atrasada"), []);
}

#[test]
fn voice_never_grants_a_permission() {
    let mut state = started();
    (state.has_voice, state.has_dictation) = (true, true);
    state.event(end(true));
    state.toggle_talk();
    state.said("Apague a pasta.");
    state.event(Event::PermissionRequest {
        session_id: "s".into(),
        id: "p".into(),
        call: String::new(),
        tool: "Bash".into(),
        input: json!({}),
        terms: Terms::default(),
    });
    let (warning, _) = spoken(&mut state);
    assert!(warning.starts_with("Preciso da sua permissão"), "{warning}");
    assert_eq!(spoken(&mut state).0, "", "avisa uma vez só");
    assert_eq!(state.said("Sim, pode."), []);
    assert_eq!(state.signal("s"), Signal::Waiting);
    assert_eq!(state.talk_status(), Some("Responda no cartão acima"));
}

#[test]
fn the_voice_reads_the_question_but_not_the_command() {
    let mut state = started();
    (state.has_voice, state.has_dictation) = (true, true);
    state.event(end(true));
    state.toggle_talk();
    state.said("Prepare o banco.");
    state.event(Event::Reading {
        session_id: "s".into(),
        id: None,
    });
    let request = |id: &str, tool: &str, input: Value| Event::PermissionRequest {
        session_id: "s".into(),
        id: id.into(),
        call: String::new(),
        tool: tool.into(),
        input,
        terms: Terms::default(),
    };
    state.event(request("p", "Bash", json!({ "command": "apagar segredo" })));
    let said = spoken(&mut state).0;
    assert!(
        said.contains("rodar um comando") && !said.contains("segredo"),
        "{said}"
    );
    state.current_mut().unwrap().front_since -= Duration::from_secs(1);
    assert_eq!(state.decide("p", Reply::Allow).len(), 1);

    let option = |label: &str| json!({ "label": label, "description": "só na tela" });
    let questions = json!({ "questions": [
        { "question": "Qual banco usar?", "header": "Banco", "options": [option("SQLite"), option("Postgres")] },
        { "question": "Qual nome dar?", "header": "Nome", "options": [] },
    ]});
    state.event(request("q", QUESTIONS, questions));
    let said = spoken(&mut state).0;
    let expected =
        "Tenho algumas perguntas.|Qual banco usar?|As opções são: SQLite, ou Postgres.|Responda na tela.";
    assert_eq!(said, expected);
    assert_eq!(spoken(&mut state).0, "", "uma vez só");
    state.pick("q", 0);
    state.respond("q");
    assert_eq!(spoken(&mut state).0, "Qual nome dar?|Responda na tela.");
    state.show_question("q", 0);
    assert_eq!(spoken(&mut state).0, "", "voltar não repete");

    // Um subagente que pede depois do fim da resposta também é ouvido.
    state.decline();
    state.event(end(true));
    state.reading = None;
    state.event(request("r", "Write", json!({ "file_path": "a.txt" })));
    assert!(
        spoken(&mut state)
            .0
            .starts_with("Preciso da sua permissão para gravar")
    );
}

#[test]
fn windows_is_told_only_what_happened() {
    let mut state = started();
    state.notices.clear();
    let told = |state: &mut State, event: Event| {
        state.event(event);
        let notices = std::mem::take(&mut state.notices);
        notices
            .into_iter()
            .map(|notice| (notice.title, notice.text))
            .collect::<Vec<_>>()
    };
    let title = "olá".to_owned();
    let request = Event::PermissionRequest {
        session_id: "s".into(),
        id: "p".into(),
        call: String::new(),
        tool: "Bash".into(),
        input: json!({ "command": "apagar segredo" }),
        terms: Terms::default(),
    };
    assert_eq!(
        told(&mut state, request),
        [(title.clone(), "O Claude espera a sua decisão")]
    );
    assert_eq!(told(&mut state, delta("segredo")), []);
    assert_eq!(
        told(&mut state, end(true)),
        [(title.clone(), "O Claude terminou")]
    );
    assert_eq!(told(&mut state, end(false)), [], "quem interrompeu foi o usuário");
    let failure = Event::Error {
        session_id: Some("s".into()),
        message: "segredo".into(),
    };
    assert_eq!(told(&mut state, failure), []);
    let failed = [(title, "O Claude parou por causa de um erro")];
    assert_eq!(told(&mut state, end(false)), failed);
}

#[test]
fn the_first_use_says_what_is_missing() {
    use super::setup::Stage;
    let mut state = State::new("C:/a".into());
    state.event(Event::Ready);
    assert!(state.lacking().is_none() && state.has_box(), "ainda não se sabe");
    let line = |item: Item| (item.stage, item.about, item.act);
    let working = |about: &str, act| (Stage::Working, about.to_owned(), act);
    let mut setup = Setup::default();
    state.event(Event::Setup { setup: setup.clone() });
    assert!(state.lacking().is_some() && !state.has_box());
    let missing = (
        Stage::Lacking,
        "Não está instalado".to_owned(),
        Some(Act::Install),
    );
    assert_eq!(line(state.program_item()), missing);
    assert_eq!(state.account_item().stage, Stage::Later);
    assert_eq!(state.bridge_item().stage, Stage::Working, "ainda baixa");

    // A instalação falha, depois dá certo, e a tela verifica de novo.
    assert_eq!(state.extend(Extension::InstallClaude).len(), 1);
    let installing = working(
        "Instalando, pode levar alguns minutos",
        Some(Act::Stop("claude:")),
    );
    assert_eq!(line(state.program_item()), installing);
    let ended = |item: &str, problem: Option<&str>| Event::Extended {
        item: item.into(),
        problem: problem.map(str::to_owned),
        news: None,
    };
    state.event(ended("claude:", Some("sem rede")));
    assert_eq!(state.program_item().about, "sem rede");
    state.extend(Extension::InstallClaude);
    assert_eq!(state.event(ended("claude:", None)), [Command::CheckAccount]);
    assert_eq!(line(state.program_item()), working("Verificando", None));
    (setup.version, setup.bridge) = (Some("2.1.358".into()), BridgeStep::Failed("sem rede".into()));
    state.event(Event::Setup { setup: setup.clone() });
    assert_eq!(state.program_item().stage, Stage::Done);
    assert_eq!(
        line(state.bridge_item()),
        (Stage::Lacking, "sem rede".into(), Some(Act::Retry))
    );
    let nobody = (
        Stage::Lacking,
        "Nenhuma conta conectada".to_owned(),
        Some(Act::SignIn),
    );
    assert_eq!(line(state.account_item()), nobody);
    state.extend(Extension::SignIn(Way::Plan));
    assert_eq!(state.account_item().act, Some(Act::Stop("account:")));
    let stop = Command::StopExtending {
        item: "account:".into(),
    };
    assert_eq!(state.stop_setup("account:"), [stop]);
    assert_eq!(state.event(ended("account:", None)), [Command::CheckAccount]);

    // Com tudo certo, a página dá lugar ao Início, e o que estava escrito continua lá.
    state.draft.text = "guardado".into();
    let login = Login {
        name: "ana@exemplo.test".into(),
        about: "Plano Pro".into(),
    };
    (setup.login, setup.bridge) = (Some(login), BridgeStep::Ready);
    state.event(Event::Error {
        session_id: None,
        message: "a lista não veio".into(),
    });
    assert_eq!(state.shown_error(), None, "a página já diz o motivo");
    let trust = FolderTrust {
        folder: "C:/a".into(),
        trusted: None,
        ..FolderTrust::default()
    };
    state.event(Event::Folder { trust });
    assert!(state.unanswered_folder().is_none(), "uma coisa por vez");
    state.show(Page::Rules);
    assert!(state.unanswered_folder().is_some(), "nos Ajustes, continua");
    state.show(Page::New);
    let asked = state.event(Event::Setup { setup });
    assert!(asked.contains(&Command::ListConversations) && state.error.is_none());
    assert_eq!(state.account_item().about, "Plano Pro");
    assert!(state.lacking().is_none() && state.has_box());
    assert_eq!(state.composing().text, "guardado");
}

#[test]
fn leaving_a_conversation_opens_a_new_one() {
    let conversation = |id: &str| Page::Conversation(id.into());
    let mut state = started();
    let items = ["s", "b", "c"].map(|id| item(id, r"C:\proj"));
    state.event(Event::Conversations { items: items.into() });
    // Ir a outra não interrompe nem esquece a primeira.
    state.show(conversation("b"));
    assert_eq!(state.signal("s"), Signal::Working);
    let delete = |id: &str| Command::DeleteConversation {
        session_id: id.into(),
    };
    assert_eq!(state.delete("c".into()), [delete("c")]);
    assert_eq!(state.page, conversation("b"), "a da tela continua");
    assert_eq!(state.delete("b".into()).last(), Some(&delete("b")));
    assert_eq!(state.page, Page::New);
}

#[test]
fn failed_start_gives_the_text_back() {
    let mut state = ready();
    state.set_draft("olá".into());
    state.send();
    // Outra falha, no meio do caminho, não desfaz o envio.
    state.event(Event::Error {
        session_id: None,
        message: "lista ilegível".into(),
    });
    assert!(state.starting.is_some());
    state.set_draft("e mais".into());
    state.event(Event::StartFailed {
        message: "sem chave".into(),
    });
    assert_eq!(
        (state.draft.text.as_str(), state.error.as_deref()),
        ("olá e mais", Some("sem chave"))
    );
    assert!(state.can_send());
    state.send();
    state.event(Event::Exited);
    assert_eq!(state.draft.text, "olá e mais", "o agente caiu antes de receber");
}

#[test]
fn a_step_shows_whether_it_was_done() {
    let mut state = started();
    let ask = |id: &str, call: &str| Event::PermissionRequest {
        session_id: "s".into(),
        id: id.into(),
        call: call.into(),
        tool: "Bash".into(),
        input: json!({}),
        terms: Terms::default(),
    };
    let close = |id: &str, denied| Event::PermissionClosed {
        session_id: "s".into(),
        id: id.into(),
        denied,
    };
    for call in ["a", "b", "c", "d"] {
        state.event(tool(call, "Bash", json!({})));
    }
    for (id, call) in [("1", "a"), ("2", "b"), ("3", "c"), ("4", "d")] {
        state.event(ask(id, call));
    }
    let stages = |state: &State| -> Vec<Stage> {
        let entries = state.current().unwrap().entries.iter();
        let steps = entries.filter_map(|entry| match entry {
            Entry::Tool(step) => Some(step.stage),
            _ => None,
        });
        steps.collect()
    };
    assert_eq!(stages(&state), [Stage::Waiting; 4]);
    permit(&mut state, Reply::Allow);
    permit(&mut state, Reply::Deny);
    // A confirmação do agente não mexe no pedido seguinte.
    state.event(close("1", false));
    state.event(close("2", true));
    assert_eq!(state.current().unwrap().permissions.len(), 2);
    // Resolvido sem o usuário: o cartão some.
    state.event(close("3", false));
    assert_eq!(state.current().unwrap().permissions.len(), 1);
    state.event(Event::ToolResult {
        session_id: "s".into(),
        id: "c".into(),
        output: "não deu".into(),
        failed: true,
    });
    state.event(close("4", true));
    state.event(end(false));
    assert_eq!(
        stages(&state),
        [Stage::Done, Stage::Denied, Stage::Failed, Stage::Denied]
    );
    assert!(state.current().unwrap().permissions.is_empty());
}

#[test]
fn background_conversation_keeps_receiving_and_signals() {
    let mut state = started();
    state.new_conversation(None);
    state.event(Event::TextDelta {
        session_id: "s".into(),
        text: "a".into(),
    });
    state.event(Event::TextDelta {
        session_id: "s".into(),
        text: "b".into(),
    });
    let request = |id: &str| Event::PermissionRequest {
        session_id: "s".into(),
        id: id.into(),
        call: String::new(),
        tool: "run_command".into(),
        input: json!({"command": "x"}),
        terms: Terms::default(),
    };
    state.event(request("1"));
    state.event(request("2"));
    assert_eq!(state.signal("s"), Signal::Waiting);
    assert!(
        permit(&mut state, Reply::Allow).is_empty(),
        "não responde a uma conversa que não está na tela"
    );

    state.show(Page::Conversation("s".into()));
    assert_eq!(state.current().unwrap().entries[1], Entry::Agent("ab".into()));
    assert_eq!(permit(&mut state, Reply::Allow), [response("1", Answer::Allow)]);
    assert_eq!(
        permit(&mut state, Reply::Deny),
        [response("2", Answer::Deny(String::new()))]
    );
    assert_eq!(state.signal("s"), Signal::Working);
    state.event(Event::TurnEnd {
        session_id: "s".into(),
        ok: true,
    });
    assert_eq!(state.signal("s"), Signal::None);
}

#[test]
fn searches_titles_and_folders() {
    let mut state = ready();
    let items = vec![item("Corrigir Frete", r"D:\loja"), item("Resumo", r"D:\site")];
    state.event(Event::Conversations { items });
    let mut found = |query: &str| {
        state.query = query.into();
        state.search().map(|item| item.title.clone()).collect::<Vec<_>>()
    };
    assert_eq!(found(" frete "), ["Corrigir Frete"]);
    assert_eq!(found("SITE"), ["Resumo"]);
    assert_eq!(found("").len(), 2);
    assert!(found("nada").is_empty());
}

fn with_skills(mut state: State) -> State {
    let work_dir = state.work_dir.clone();
    let skills = ["kit:revisar", "medir", "revisar"].map(|name| skill(name, None));
    state.event(extensions(&work_dir, skills.into(), Vec::new()));
    state
}

fn command(name: &str, origin: Origin) -> CommandItem {
    CommandItem {
        name: name.into(),
        description: format!("Sobre {name}"),
        origin,
        ..CommandItem::default()
    }
}

/// O que o Claude Code informou da pasta e os arquivos dela.
fn with_catalog(mut state: State) -> State {
    let agent = AgentItem {
        name: "revisor".into(),
        description: "Revisa".into(),
    };
    let catalog = Catalog {
        commands: vec![
            command("compact", Origin::ClaudeCode),
            command("heapdump", Origin::ClaudeCode),
            command("clear", Origin::ClaudeCode),
            command("cotar", Origin::User),
            command("kit:compor", Origin::Plugin("kit".into())),
            command("kit:minha", Origin::Plugin("kit".into())),
        ],
        agents: vec![agent],
        styles: ["default", "Concise", "Pirata"].map(str::to_owned).into(),
        style: "default".into(),
    };
    state.event(Event::Catalog {
        work_dir: "c:/proj/".into(),
        catalog: Some(catalog),
    });
    let files = ["leia me.md", "src/rede.rs", "src/ui/mod.rs"];
    state.event(Event::Files {
        work_dir: r"C:\proj".into(),
        files: files.map(str::to_owned).into(),
    });
    state
}

fn choices(state: &State) -> Vec<&str> {
    let mention = state.mention.iter().flat_map(|mention| &mention.choices);
    mention.map(|choice| choice.title.as_str()).collect()
}

fn text(state: &State) -> &str {
    &state.composing().text
}

#[test]
fn a_slash_at_the_start_lists_the_commands() {
    let mut state = with_catalog(started());
    state.set_draft("/".into());
    let all = choices(&state);
    for name in [
        "/compact",
        "/clear",
        "/cotar",
        "/kit:compor",
        "/kit:minha",
        "/model",
    ] {
        assert_eq!(all.iter().filter(|title| **title == name).count(), 1, "{name}");
    }
    assert!(!all.contains(&"/heapdump"), "só serve no terminal");
    let compact = &state.mention.as_ref().unwrap().choices;
    let compact = compact.iter().find(|choice| choice.title == "/compact").unwrap();
    assert_eq!(
        (compact.origin.as_str(), compact.detail.as_str()),
        ("Claude Code", "Resume a conversa para liberar contexto")
    );

    state.set_draft("/co".into());
    let found = choices(&state);
    assert_eq!(
        &found[..4],
        ["/config", "/context", "/compact", "/cotar"],
        "os que começam assim"
    );
    assert!(found.contains(&"/kit:compor"));
    state.set_draft("/cot".into());
    assert!(state.choose(0).is_empty(), "só completa");
    assert_eq!(text(&state), "/cotar ");
    assert!(state.mention.is_none());
    state.set_draft("/cotar rolamento".into());
    state.event(Event::TurnEnd {
        session_id: "s".into(),
        ok: true,
    });
    assert_eq!(unnamed(state.send()), [message("/cotar rolamento")]);

    for text in ["veja /co", "a/co", "/nada"] {
        state.set_draft(String::new());
        state.set_draft(text.into());
        assert!(state.mention.is_none(), "{text}");
    }
    state.set_draft("/co".into());
    state.close_mention();
    state.event(Event::Catalog {
        work_dir: r"C:\proj".into(),
        catalog: Some(Catalog::default()),
    });
    assert!(state.mention.is_none(), "fechada, só volta com outra letra");
}

#[test]
fn a_whole_command_is_sent_by_the_same_enter() {
    let mut state = with_catalog(started());
    state.event(end(true));
    state.set_draft("/compact".into());
    assert_eq!(unnamed(state.choose(0)), [message("/compact")]);
}

#[test]
fn some_commands_are_done_by_the_app() {
    let mut state = with_catalog(ready());
    let model = &mut state.account.models[0];
    (model.effort, model.fast) = (Some("medium".into()), true);
    state.set_draft("olá mundo".into());
    state.send();
    state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    let tune = |tune| Command::Tune {
        session_id: "s".into(),
        tune,
    };

    // A lista de um comando leva à das escolhas dele.
    state.set_draft("/mod".into());
    state.choose(0);
    assert_eq!(text(&state), "/model ");
    assert_eq!(choices(&state), ["m1", "m2"]);
    state.set_draft("/model 2".into());
    assert_eq!(choices(&state), ["m2"]);
    let commands = state.choose(0);
    assert!(commands.contains(&tune(Tune::Model("m2".into()))));
    assert_eq!(text(&state), "");
    assert_eq!(state.shown_model(), Some(1));
    assert_eq!(state.shown_effort(), None, "este não pensa");

    state.set_draft("/effort high".into());
    assert!(state.send().is_empty());
    assert!(state.error.take().unwrap().contains("não tem níveis"));
    state.select(0);
    for (typed, expected) in [
        ("/effort alto", Tune::Effort("high".into())),
        ("/output-style conciso", Tune::Style("Concise".into())),
        ("/style Pirata", Tune::Style("Pirata".into())),
        ("/fast on", Tune::Fast(true)),
        ("/fast desligado", Tune::Fast(false)),
    ] {
        state.set_draft(typed.into());
        assert_eq!(state.send(), [tune(expected)], "{typed}");
        assert_eq!(text(&state), "", "vale também no meio de uma resposta");
    }
    assert_eq!(state.shown_style(), "Pirata");
    state.set_draft("/effort zzz".into());
    assert!(state.send().is_empty() && state.error.take().is_some());
    assert_eq!(
        text(&state),
        "/effort zzz",
        "o que não deu certo fica para corrigir"
    );

    state.set_draft("/btw e o teste?".into());
    assert!(state.send().is_empty());
    assert!(state.error.take().unwrap().contains("Abrir no terminal"));
    state.set_draft("/rename Outro nome".into());
    assert!(matches!(&state.send()[..], [Command::ChangeConversation { .. }]));
    state.set_draft("/clear".into());
    state.choose(0);
    assert_eq!(state.page, Page::New);
    assert_eq!(text(&state), "");
}

#[test]
fn planning_by_command_sends_the_request() {
    let mut state = with_catalog(ready());
    state.set_draft("/plan trocar o banco".into());
    let start = state.send();
    assert!(
        matches!(&start[..], [Command::StartSession { mode: Mode::Plan, .. }]),
        "{start:?}"
    );
    let sent = state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    assert_eq!(unnamed(sent), [message("trocar o banco")]);
}

#[test]
fn the_next_conversation_takes_style_and_speed_only_once() {
    let mut state = with_catalog(ready());
    state.account.models[0].fast = true;
    state.set_style("Concise".into());
    state.set_fast(true);
    assert!(state.shown_fast());
    state.set_draft("olá mundo".into());
    let start = state.send();
    assert!(
        matches!(&start[..], [Command::StartSession { style: Some(style), fast: true, .. }] if style == "Concise")
    );
    state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    assert_eq!((state.shown_style(), state.shown_fast()), ("Concise", true));
    let slower = state.select(1);
    assert_eq!(slower.len(), 2, "o outro modelo não aceita: {slower:?}");
    assert!(!state.shown_fast());
    state.new_conversation(None);
    assert_eq!((state.shown_style(), state.shown_fast()), ("default", false));
    state.account.no_fast = Some("extra_usage_disabled".into());
    assert!(state.no_fast().unwrap().contains("créditos"));
    state.account.no_fast = Some("network_error".into());
    assert_eq!(state.no_fast(), None);
}

#[test]
fn an_at_sign_cites_files_folders_and_agents() {
    let mut state = with_catalog(started());
    let list = Command::ListFiles {
        work_dir: r"C:\proj".into(),
    };
    assert_eq!(state.set_draft("veja @".into()), [list], "podem ter mudado");
    assert_eq!(choices(&state), ["src", "leia me.md", "revisor"]);
    assert!(state.set_draft("veja @re".into()).is_empty());
    assert_eq!(choices(&state), ["rede.rs", "revisor"]);
    state.move_mention(false);
    assert_eq!(state.mention.as_ref().unwrap().selected, 1);
    state.move_mention(true);
    state.choose(0);
    assert_eq!(text(&state), "veja @src/rede.rs ");
    state.set_draft("veja @src/rede.rs ".into());
    assert!(
        state.mention.is_none(),
        "o aviso do próprio campo não reabre a lista"
    );

    // No meio do texto, com acentos por perto.
    state.set_draft("é @ já".into());
    state.set_draft("é @l já".into());
    state.choose(0);
    assert_eq!(text(&state), "é @\"leia me.md\" já");
    state.set_draft(String::new());
    state.set_draft("@rev".into());
    state.choose(0);
    assert_eq!(text(&state), "@agent-revisor ");
    for typed in ["a@s", "@nada", "@s x"] {
        state.set_draft(String::new());
        state.set_draft(typed.into());
        assert!(state.mention.is_none(), "{typed}");
    }
}

#[test]
fn the_list_opens_when_the_answer_arrives() {
    let mut state = started();
    let ask = Command::ListCatalog {
        work_dir: r"C:\proj".into(),
    };
    assert_eq!(state.set_draft("/cot".into()), std::slice::from_ref(&ask));
    assert!(state.set_draft("/cota".into()).is_empty(), "já perguntou");
    assert!(state.mention.is_none());
    state = with_catalog(state);
    assert_eq!(choices(&state), ["/cotar"]);

    state.set_skill("cotar", SkillSource::User, SkillUse::Off);
    assert_eq!(state.event(done("skill:cotar", None)), std::slice::from_ref(&ask));
    assert!(state.catalog().is_none(), "as skills mudaram");
    state.event(Event::Catalog {
        work_dir: r"C:\proj".into(),
        catalog: None,
    });
    assert_eq!(state.set_draft("/".into()), [ask], "tenta outra vez");
}

fn skill(name: &str, plugin: Option<&str>) -> Skill {
    let source = plugin.map_or(SkillSource::User, |_| SkillSource::Plugin);
    Skill {
        id: name.into(),
        name: name.into(),
        plugin: plugin.map(str::to_owned),
        source,
        ..Skill::default()
    }
}

fn plugin(name: &str, on: bool) -> Plugin {
    Plugin {
        id: format!("{name}@loja"),
        name: name.into(),
        on,
        ..Plugin::default()
    }
}

fn extensions(work_dir: &str, skills: Vec<Skill>, plugins: Vec<Plugin>) -> Event {
    Event::Extensions {
        work_dir: work_dir.into(),
        skills,
        plugins,
        agents: Vec::new(),
        problem: None,
    }
}

fn done(item: &str, problem: Option<&str>) -> Event {
    Event::Extended {
        item: item.into(),
        problem: problem.map(str::to_owned),
        news: None,
    }
}

#[test]
fn a_switch_asks_once_and_shows_what_went_wrong() {
    let mut state = ready();
    let work_dir = state.work_dir.clone();
    state.show(Page::Plugins);
    let skills = vec![skill("kit:medir", Some("kit")), skill("minha", None)];
    state.event(extensions(&work_dir, skills, vec![plugin("kit", true)]));
    let groups = state.skill_groups().into_iter();
    let groups: Vec<_> = groups.map(|(name, skills)| (name, skills.len())).collect();
    assert_eq!(groups, [("kit", 1), ("Suas", 1)]);

    let change = Extension::Plugin {
        id: "kit@loja".into(),
        scope: Scope::User,
        on: false,
    };
    let off = |state: &mut State| state.set_plugin("kit@loja", Scope::User, false);
    let asked = Command::Extend {
        change,
        work_dir: work_dir.clone(),
    };
    assert_eq!(off(&mut state), [asked]);
    assert!(
        off(&mut state).is_empty(),
        "o aviso do próprio botão não repete o pedido"
    );
    let item = "plugin:kit@loja";
    assert!(state.extensions.working(item).is_some());
    // O agente manda a lista antes de dizer que não deu certo.
    state.event(extensions(&work_dir, Vec::new(), vec![plugin("kit", true)]));
    state.event(done(item, Some("sem espaço")));
    assert!(state.extensions.working(item).is_none() && state.extensions.plugins[0].on);
    assert_eq!(state.extensions.trouble(item), Some("sem espaço"));
    assert_eq!(off(&mut state).len(), 1);
    assert_eq!(state.extensions.trouble(item), None, "outra tentativa");
}

#[test]
fn lists_of_another_folder_are_ignored() {
    let mut state = ready();
    state.event(extensions(r"E:\outra", vec![skill("medir", None)], Vec::new()));
    assert!(state.extensions.skills.is_empty());
}

#[test]
fn a_new_plugin_shows_what_it_brings_while_off() {
    let mut state = ready();
    let work_dir = state.work_dir.clone();
    state.show(Page::Store);
    let found = |query: &str| Event::Store {
        query: query.into(),
        items: vec![StoreItem {
            id: "kit@loja".into(),
            ..StoreItem::default()
        }],
        total: 1,
        stores: Vec::new(),
        problem: None,
    };
    state.search_store("ki".into());
    state.search_store("kit".into());
    state.event(found("ki"));
    assert!(state.extensions.shop.items.is_empty(), "a busca já é outra");
    state.event(found("kit"));
    let install = || Extension::InstallPlugin("kit@loja".into());
    assert_eq!(state.extend(install()).len(), 1);
    assert!(state.extend(install()).is_empty(), "um clique a mais não repete");
    state.event(extensions(&work_dir, Vec::new(), vec![plugin("kit", false)]));
    state.event(done("plugin:kit@loja", None));
    assert!(state.extensions.shop.items[0].installed);
    let Some(Dialog::Plugin {
        plugin: shown,
        arrived,
    }) = &state.dialog
    else {
        panic!("sem o que ele traz");
    };
    assert!(*arrived && !shown.on);

    // Em outra página, só um aviso.
    state.dialog = None;
    state.extend(install());
    state.show(Page::New);
    state.event(done("plugin:kit@loja", None));
    assert!(state.dialog.is_none() && state.done.as_ref().unwrap().contains("está desligado"));
}

#[test]
fn a_server_form_comes_back_when_refused() {
    let mut state = ready();
    let work_dir = state.work_dir.clone();
    state.show(Page::Servers);
    let list = |stage| Event::Servers {
        work_dir: work_dir.clone(),
        servers: vec![
            Server {
                name: "conta".into(),
                stage,
                ..Server::default()
            },
            Server {
                name: "plugin:kit:base".into(),
                scope: Scope::Other,
                ..Server::default()
            },
        ],
        problem: None,
    };
    state.event(list(ServerStage::Connected));
    assert_eq!(state.set_server("conta", false).len(), 1);
    assert!(
        state.set_server("conta", false).is_empty(),
        "o aviso do próprio botão não repete o pedido"
    );
    let again = Command::ListServers {
        work_dir: work_dir.clone(),
    };
    assert!(
        state
            .event(done("server:conta", Some("não deu")))
            .contains(&again)
    );
    state.event(list(ServerStage::Connected));
    assert_eq!(state.extensions.servers[0].stage, ServerStage::Connected);

    state.new_server();
    let Some(Dialog::Server(mut form)) = state.dialog.take() else {
        panic!("sem o formulário");
    };
    assert_eq!(form.taken, ["conta"], "o de um plugin tem outro nome");
    form.name = "nova".into();
    state.extensions.saving = Some(form.clone());
    assert!(state.server_saved(Some("recusado".into())).is_empty());
    assert_eq!(state.error.as_deref(), Some("recusado"));
    assert!(matches!(&state.dialog, Some(Dialog::Server(back)) if *back == form));
    state.extensions.saving = Some(form);
    let saved = Command::Extend {
        change: Extension::ServerSaved("nova".into()),
        work_dir: work_dir.clone(),
    };
    assert_eq!(state.server_saved(None), [saved]);
    assert!(state.event(done("server:nova", None)).contains(&again));

    let gone = Extension::RemoveServer {
        name: "conta".into(),
        scope: Scope::User,
    };
    state.extend(gone);
    state.event(done("server:conta", None));
    assert_eq!(state.extensions.servers.len(), 1);
}

#[test]
fn each_folder_waits_for_its_own_answer() {
    let mut state = ready();
    let trust = |folder: &str, trusted| Event::Folder {
        trust: FolderTrust {
            folder: folder.into(),
            brings: vec![Brought::default()],
            trusted,
            git: false,
        },
    };
    let here = state.work_dir.clone();
    state.event(trust(&here, None));
    state.event(trust(r"E:\outra", None));
    let waiting = |state: &State| state.unanswered_folder().map(|folder| folder.folder.clone());
    assert_eq!(waiting(&state), Some(here.clone()));
    let answer = Command::TrustFolder {
        work_dir: here.clone(),
        trusted: true,
    };
    assert_eq!(state.trust(true), [answer]);
    assert_eq!(
        state.event(trust(&here, Some(true))),
        [Command::ListCatalog {
            work_dir: here.clone()
        },],
        "o que ela oferece aparece"
    );
    assert_eq!(waiting(&state), None);

    // Em uma conversa vale a pasta dela, e não a das próximas.
    state.show(Page::Conversation("s".into()));
    let commands = state.event(Event::History {
        item: item("s", r"E:\outra"),
        busy: false,
        entries: Vec::new(),
        status: Status::default(),
    });
    let check = Command::CheckFolder {
        work_dir: r"E:\outra".into(),
    };
    assert!(commands.contains(&check));
    assert_eq!(waiting(&state).as_deref(), Some(r"E:\outra"));
}

#[test]
fn a_conversation_that_went_to_the_terminal_is_read_again() {
    let mut state = ready();
    let history = |text: &str| Event::History {
        item: item("s", r"C:\proj"),
        busy: false,
        entries: vec![HistoryEntry::Agent { text: text.into() }],
        status: Status::default(),
    };
    let list = |outside| Event::Conversations {
        items: vec![ConversationItem {
            outside,
            ..item("s", r"C:\proj")
        }],
    };
    state.show(Page::Conversation("s".into()));
    state.event(history("antes"));
    state.set_draft("rascunho".into());
    assert!(state.can_send());
    state.event(list(true));
    assert!(!state.can_send() && !state.has_box());
    assert_eq!(state.signal("s"), Signal::Outside);
    let open = Command::OpenConversation {
        session_id: "s".into(),
    };
    assert_eq!(state.event(list(false)), [open]);
    state.event(history("depois"));
    let current = state.current().unwrap();
    assert_eq!(current.entries, [Entry::Agent("depois".into())]);
    assert_eq!(current.draft.text, "rascunho");
    assert!(state.event(list(false)).is_empty(), "uma vez basta");
}

#[test]
fn what_programs_did_is_only_in_the_search() {
    let mut state = ready();
    let automatic = ConversationItem {
        automatic: true,
        ..item("robo", r"C:\temporaria")
    };
    let archived = ConversationItem {
        archived: true,
        ..item("guardada", r"C:\proj")
    };
    let items = vec![
        automatic,
        archived,
        item("sem-pasta", ""),
        item("minha", r"C:\proj"),
    ];
    state.event(Event::Conversations { items });
    let found: Vec<_> = state.search().map(|item| item.session_id.as_str()).collect();
    assert_eq!(found, ["sem-pasta", "minha", "guardada", "robo"]);
    let projects = state.all_projects();
    assert!(
        !projects
            .iter()
            .any(|project| project.work_dir.is_empty() || project.work_dir.contains("temp"))
    );
    state.list[3].title = "a/b: c?".into();
    assert_eq!(state.export_name("minha"), "a b c.md");
}

#[test]
fn skill_page_starts_a_message() {
    let mut state = with_skills(ready());
    state.set_draft("os testes".into());
    state.show(Page::Skills);
    state.use_skill("medir");
    assert_eq!(
        (state.page.clone(), state.draft.text.as_str()),
        (Page::New, "/medir os testes")
    );
}

#[test]
fn attachments_go_with_the_message() {
    let mut state = ready();
    let file = |path: &str| File {
        path: path.into(),
        ..File::default()
    };
    state.attach([r"C:\a.png", r"c:\A.png", r"C:\b.txt"].map(file).into());
    assert_eq!(
        state.draft.files,
        [r"C:\a.png", r"C:\b.txt"].map(file),
        "sem repetir"
    );
    state.detach(r"C:\a.png");
    assert!(state.can_send(), "um anexo basta");
    state.send();
    assert!(state.draft.is_empty());
    let sent = state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    assert!(matches!(&sent[0], Command::UserMessage { files, .. } if files == &[r"C:\b.txt"]));
    assert_eq!(state.current().unwrap().item.title, "b.txt");
}

#[test]
fn groups_conversations_by_folder() {
    let mut state = ready();
    let items = vec![
        item("1", r"D:\x\app"),
        item("2", r"d:\x\App\"),
        item("3", r"C:\proj"),
    ];
    state.event(Event::Conversations { items });
    let projects = state.projects();
    let summary: Vec<_> = projects
        .iter()
        .map(|p| (p.name.as_str(), p.conversations))
        .collect();
    assert_eq!(summary, [("app", 2), ("proj", 1)]);
    state.new_conversation(Some(r"E:\novo".into()));
    assert_eq!(state.projects()[0].name, "novo");
    assert_eq!(folder_name(r"C:\"), r"C:\");
}

#[test]
fn deleting_goes_back_to_a_new_conversation_in_the_same_folder() {
    let mut state = started();
    state.open.get_mut("s").unwrap().item.work_dir = r"D:\outro".into();
    assert_eq!(
        state.delete("s".into()),
        [
            Command::CheckFolder {
                work_dir: r"D:\outro".into()
            },
            Command::DeleteConversation {
                session_id: "s".into()
            }
        ]
    );
    assert_eq!(
        (state.page.clone(), state.work_dir.as_str()),
        (Page::New, r"D:\outro")
    );
    assert!(state.open.is_empty());
}

#[test]
fn acts_on_conversations_that_are_not_open() {
    let mut state = ready();
    state.event(Event::Conversations {
        items: vec![item("1", r"D:\x"), item("2", r"D:\x")],
    });
    state.ask_rename(Target::Conversation("1".into()));
    assert!(matches!(&state.dialog, Some(Dialog::Rename { title, .. }) if title == "1"));
    assert!(state.rename(Target::Conversation("1".into()), "  ").is_empty());
    let changed = |id: &str, change| Command::ChangeConversation {
        session_id: id.into(),
        change,
    };
    let rename = ItemChange::Rename("novo".into());
    assert_eq!(
        state.rename(Target::Conversation("1".into()), " novo "),
        [changed("1", rename)]
    );
    assert_eq!(state.list[0].title, "novo");
    let pin = ItemChange::Pin(true);
    assert_eq!(state.change("2".into(), pin.clone()), [changed("2", pin)]);
    assert!(state.list[1].pinned);
    state.show(Page::Conversation("2".into()));
    state.delete("1".into());
    assert_eq!(
        state.page,
        Page::Conversation("2".into()),
        "excluir outra não troca de tela"
    );
}

#[test]
fn organizes_conversations() {
    let mut state = ready();
    let items = ["1", "2", "3"].map(|id| item(id, r"D:\x")).to_vec();
    state.event(Event::Conversations { items });
    let found = |state: &State| -> Vec<_> {
        let ids = state.search().map(|item| item.session_id.clone());
        ids.collect()
    };
    state.add_section(Target::Conversation("1".into()), " Trabalho ");
    state.add_section(Target::Conversation("2".into()), "casa");
    state.change("3".into(), ItemChange::Section("Trabalho".into()));
    assert_eq!(state.places().sections, ["casa", "Trabalho"]);

    state.show(Page::Conversation("2".into()));
    state.change("2".into(), ItemChange::Archive(true));
    assert_eq!(state.page, Page::New);
    assert_eq!(state.places().sections, ["Trabalho"]);
    assert_eq!(found(&state), ["1", "3", "2"], "as arquivadas vão para o fim");
    assert_eq!(state.projects().last().unwrap().conversations, 2);

    state.change("1".into(), ItemChange::Unread(true));
    assert!(state.list[0].unread);
    let sent = state.show(Page::Conversation("1".into()));
    assert!(!state.list[0].unread && sent.len() == 2, "abrir marca como lida");

    state.change("1".into(), ItemChange::Move(r"D:\y".into()));
    assert_eq!(state.list[0].work_dir, r"D:\x", "o agente ainda pode recusar");
}

#[test]
fn organizes_projects() {
    let mut state = ready();
    let items = vec![item("1", r"D:\x"), item("2", r"d:\X\"), item("3", r"D:\y")];
    state.event(Event::Conversations { items });
    let names = |state: &State| -> Vec<_> {
        let projects = state.projects().into_iter();
        projects.map(|project| project.name).collect()
    };
    assert_eq!(names(&state), ["proj", "x", "y"]);
    let x = || Target::Project(r"D:\x".into());
    assert!(
        state.rename(x(), " Loja ").is_empty(),
        "o agente não precisa saber"
    );
    state.add_section(x(), "Trabalho");
    assert_eq!(names(&state), ["proj", "Loja", "y"]);
    assert_eq!(state.project_name(r"d:\x\"), "Loja");
    assert_eq!(state.places().sections, ["Trabalho"]);

    state.new_conversation(Some(r"D:\x".into()));
    let commands = state.change_project(r"D:\x".into(), ProjectChange::Archive(true));
    let archived = commands.iter().filter(|command| {
        matches!(command, Command::ChangeConversation { change, .. } if *change == ItemChange::Archive(true))
    });
    assert_eq!(archived.count(), 2);
    assert_eq!(
        (names(&state).as_slice(), state.work_dir.as_str()),
        (&["y".to_owned()][..], r"D:\y")
    );
    assert!(state.places().sections.is_empty());
    assert!(state.all_projects().last().unwrap().archived);
    state.change("1".into(), ItemChange::Archive(false));
    assert_eq!(names(&state), ["Loja", "y"], "volta com a primeira conversa");

    state.ask_delete_project(r"D:\x".into());
    assert!(matches!(
        &state.dialog,
        Some(Dialog::DeleteProject { conversations: 2, .. })
    ));
    let deleted = state.delete_project(r"D:\x");
    let deleted = deleted
        .iter()
        .filter(|c| matches!(c, Command::DeleteConversation { .. }));
    assert_eq!(deleted.count(), 2);
    assert_eq!(names(&state), ["y"]);
    assert!(state.marks.is_empty());
}

#[test]
fn starts_with_the_model_used_last_time() {
    let account = ready().account;
    for (used, expected) in [("m2", 1), ("gpt", 0)] {
        let mut state = State::new(String::new());
        state.preferred = used.into();
        state.event(Event::Account {
            account: account.clone(),
        });
        assert_eq!(state.model, Some(expected));
    }
}

#[test]
fn conversations_with_other_providers_are_only_read() {
    let mut state = ready();
    let old = ConversationItem {
        old: true,
        ..item("velha", r"C:\proj")
    };
    let history = |item| Event::History {
        item,
        busy: false,
        entries: Vec::new(),
        status: Status::default(),
    };
    state.show(Page::Conversation("velha".into()));
    state.event(history(old));
    (state.has_voice, state.has_dictation) = (true, true);
    state.set_draft("continue".into());
    assert!(!state.has_box() && !state.can_send() && state.send().is_empty());
    state.toggle_talk();
    assert_eq!(state.talk, None);
    assert_eq!(state.shown_effort(), None);
    state.show(Page::Conversation("nova".into()));
    state.event(history(item("nova", r"C:\proj")));
    assert!(state.has_box());
}

fn response(id: &str, answer: Answer) -> Command {
    Command::PermissionResponse {
        session_id: "s".into(),
        id: id.into(),
        answer,
    }
}

/// O cartão já está na tela há tempo de ser lido.
fn read_card(state: &mut State) {
    if let Some(conversation) = state.current_mut() {
        conversation.front_since -= Duration::from_secs(1);
    }
}

fn permit(state: &mut State, reply: Reply) -> Commands {
    read_card(state);
    let id = state
        .current()
        .and_then(|current| Some(current.deciding()?.id.clone()));
    id.map_or_else(Vec::new, |id| state.decide(&id, reply))
}

fn asks(state: &mut State, id: &str, tool: &str, input: Value, always: Option<Always>) {
    state.event(Event::PermissionRequest {
        session_id: "s".into(),
        id: id.into(),
        // Cada pedido é de uma ação.
        call: format!("ação {id}"),
        tool: tool.into(),
        input,
        terms: Terms {
            always,
            ..Terms::default()
        },
    });
}

fn npm() -> Option<Always> {
    Some(Always {
        rules: vec!["Bash(npm test *)".into()],
        places: vec![Place::Folder, Place::User],
        ..Always::default()
    })
}

#[test]
fn a_stray_key_or_click_grants_nothing() {
    let mut state = started();
    asks(&mut state, "1", "Bash", json!({ "command": "npm test" }), npm());
    asks(&mut state, "2", "Bash", json!({ "command": "npm test" }), npm());
    assert!(state.card_has_keys());
    read_card(&mut state);
    assert_eq!(state.confirm(), [], "nada vem escolhido");
    assert_eq!(state.decline(), [], "Esc só vale para perguntas");
    state.move_choice(true);
    assert_eq!(state.confirm(), [response("1", Answer::Allow)]);
    // O segundo clique de um duplo não vale para o cartão que apareceu no lugar.
    assert_eq!(state.decide("2", Reply::Allow), []);
    assert_eq!(state.confirm(), []);
    assert_eq!(state.decide("1", Reply::Allow), [], "o pedido já saiu da frente");
    assert_eq!(state.current().unwrap().permissions.len(), 1);

    // Quem já escreve uma mensagem continua escrevendo.
    state.set_draft("espere".into());
    assert!(!state.card_has_keys());
    // Escrever no cartão destaca a recusa, e nunca uma permissão.
    state.write_note("2", "use pnpm".into());
    assert_eq!(state.confirm(), [response("2", Answer::Deny("use pnpm".into()))]);
}

#[test]
fn permitting_always_shows_the_rule_and_where_it_lasts() {
    let mut state = started();
    asks(&mut state, "1", "Bash", json!({ "command": "npm test" }), npm());
    let row = |state: &State| state.current().unwrap().deciding().unwrap().rows()[1].clone();
    assert_eq!(row(&state).grants, ["npm test *"]);
    assert_eq!(
        row(&state).legend,
        "Todo comando que começa assim, nesta pasta, também no terminal"
    );
    state.set_place("1", Place::Session);
    assert!(row(&state).legend.contains("nesta pasta"), "não foi oferecido");
    state.set_place("1", Place::User);
    assert!(row(&state).legend.contains("em todas as pastas"));
    assert_eq!(
        permit(&mut state, Reply::Always),
        [response("1", Answer::Always(Place::User))]
    );

    let edits = Always {
        edits: true,
        folders: vec!["C:\\fora\u{202E}".into()],
        ..Always::default()
    };
    asks(&mut state, "2", "Edit", json!({ "file_path": "a" }), Some(edits));
    assert_eq!(row(&state).grants, [r"C:\fora[U+202E]"]);
    asks(&mut state, "3", "Edit", json!({ "file_path": "a" }), None);
    permit(&mut state, Reply::Deny);
    let rows = state.current().unwrap().deciding().unwrap().rows();
    assert_eq!(
        rows.iter().map(|row| row.reply).collect::<Vec<_>>(),
        [Reply::Allow, Reply::Deny]
    );
}

#[test]
fn questions_are_answered_one_at_a_time() {
    let mut state = started();
    let option = |label: &str| json!({ "label": label, "description": "" });
    let input = json!({ "questions": [
        { "question": "Cor?", "header": "Cor", "options": [option("Azul"), option("Verde")], "multiSelect": false },
        { "question": "Frutas?", "header": "", "options": [option("Uva"), option("Pera")], "multiSelect": true },
    ]});
    asks(&mut state, "1", QUESTIONS, input.clone(), None);
    let form = |state: &State| match &state.current().unwrap().deciding().unwrap().kind {
        Kind::Questions(form) => form.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(form(&state).questions[1].header, "Pergunta 2");
    assert_eq!(state.confirm(), [], "sem resposta, Enter não faz nada");
    state.write_note("1", "Roxo".into());
    state.move_choice(true);
    assert_eq!(
        form(&state).current().other,
        "",
        "escolha única: a opção troca o texto"
    );
    state.move_choice(true);
    assert_eq!(state.confirm(), [], "falta uma pergunta");
    assert_eq!(form(&state).at, 1);
    state.move_choice(true);
    state.toggle_choice();
    state.pick("1", 1);
    state.write_note("1", " Caju ".into());
    let answers = [("Cor?", "Verde"), ("Frutas?", "Uva, Pera, Caju")];
    let answers: Vec<_> = answers.map(|(a, b)| (a.to_owned(), b.to_owned())).into();
    let answer = Answer::Answers(answers.iter().cloned().collect());
    assert_eq!(state.confirm(), [response("1", answer)]);
    let last = state.current().unwrap().entries.last().cloned().unwrap();
    assert!(matches!(last, Entry::Tool(step) if step.said == Some(Said::Questions(answers))));

    asks(&mut state, "2", QUESTIONS, input, None);
    assert_eq!(state.decline(), [response("2", Answer::Deny(String::new()))]);
    // Um pedido sem perguntas ainda tem uma tela.
    asks(&mut state, "3", QUESTIONS, json!({ "questions": [] }), None);
    assert_eq!(state.current().unwrap().deciding().unwrap().rows().len(), 2);
}

#[test]
fn a_plan_stays_in_the_conversation() {
    let mut state = started();
    let input = json!({ "plan": "# Plano" });
    state.event(tool("ação 1", PLAN, input.clone()));
    asks(&mut state, "1", PLAN, input.clone(), None);
    let stages = |state: &State| -> Vec<Stage> {
        let entries = state.current().unwrap().entries.iter();
        let plans = entries.filter_map(|entry| match entry {
            Entry::Tool(step) if step.said == Some(Said::Plan("# Plano".into())) => Some(step.stage),
            _ => None,
        });
        plans.collect()
    };
    assert_eq!(stages(&state), [Stage::Waiting]);
    state.write_note("1", "menor".into());
    assert_eq!(state.confirm(), [response("1", Answer::Deny("menor".into()))]);
    asks(&mut state, "2", PLAN, input, None);
    assert_eq!(
        stages(&state),
        [Stage::Denied, Stage::Waiting],
        "o plano nunca falta na tela"
    );
    assert_eq!(
        permit(&mut state, Reply::ApproveEdits),
        [response("2", Answer::Approve(Mode::AcceptEdits))]
    );
    assert_eq!(stages(&state), [Stage::Denied, Stage::Done]);
}

#[test]
fn the_mode_follows_the_conversation_on_screen() {
    let mut state = ready();
    assert_eq!(state.set_mode(Mode::Unasked), []);
    assert_eq!(
        state.shown_mode(),
        Mode::Manual,
        "escondido até ser ligado nos ajustes"
    );
    assert_eq!(state.modes().count(), 4);
    state.allow_unasked(true);
    assert_eq!(state.modes().count(), 5);
    state.set_mode(Mode::Unasked);
    state.set_draft("olá".into());
    let sent = state.send();
    assert!(matches!(
        &sent[..],
        [Command::StartSession {
            mode: Mode::Unasked,
            ..
        }]
    ));
    state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    assert_eq!((state.shown_mode(), state.mode), (Mode::Unasked, Mode::Manual));
    let set = |mode| Command::SetMode {
        session_id: "s".into(),
        mode,
    };
    assert_eq!(state.allow_unasked(false), [set(Mode::Manual)]);
    for mode in [Mode::AcceptEdits, Mode::Plan, Mode::Auto, Mode::Manual] {
        assert_eq!(
            state.next_mode(),
            [set(mode)],
            "Shift+Tab não chega a Sem perguntas"
        );
    }
    // O Claude entrou em um plano sozinho: só esta conversa muda.
    let status = Status {
        mode: Mode::Plan,
        ..Status::default()
    };
    state.event(Event::Status {
        session_id: "s".into(),
        status,
    });
    assert_eq!((state.shown_mode(), state.mode), (Mode::Plan, Mode::Manual));
}

#[test]
fn messages_wait_until_the_claude_reads_them() {
    let mut state = started();
    let queue = |state: &State| -> Vec<String> {
        let queue = state.current().unwrap().queue.iter();
        queue.map(|queued| queued.message.text.clone()).collect()
    };
    let ask = |state: &mut State, text: &str| {
        state.set_draft(text.into());
        match &state.send()[..] {
            [Command::UserMessage { id, .. }] => id.clone(),
            other => panic!("{other:?}"),
        }
    };
    let (first, second) = (ask(&mut state, "um"), ask(&mut state, "dois"));
    let third = ask(&mut state, "três");
    assert_eq!(queue(&state), ["um", "dois", "três"]);
    assert_eq!(
        state.current().unwrap().entries.len(),
        1,
        "ainda não faz parte da conversa"
    );

    let read = |id: &str| Event::Reading {
        session_id: "s".into(),
        id: Some(id.into()),
    };
    state.event(delta("respondendo"));
    state.event(read(&first));
    assert_eq!(queue(&state), ["dois", "três"]);
    let user = |text: &str| Entry::User {
        id: first.clone(),
        text: text.into(),
        files: Vec::new(),
    };
    assert_eq!(state.current().unwrap().entries[2], user("um"));
    // Uma que já está na conversa não se repete.
    state.event(read(&first));
    assert_eq!(state.current().unwrap().entries.len(), 3);

    // Ao parar, o que não foi lido volta para a caixa, sem apagar o que há nela.
    state.set_draft("quatro".into());
    for id in [second, third] {
        state.event(Event::Withdrawn {
            session_id: "s".into(),
            id,
        });
    }
    state.event(end(false));
    assert!(queue(&state).is_empty());
    assert_eq!(state.composing().text, "quatro\n\ndois\n\ntrês");
}

#[test]
fn an_answer_nobody_asked_for_is_shown() {
    let mut state = started();
    state.event(delta("pronto"));
    state.event(end(true));
    let reading = Event::Reading {
        session_id: "s".into(),
        id: None,
    };
    state.event(reading);
    assert_eq!(state.signal("s"), Signal::Working);
    state.event(Event::Notice {
        session_id: "s".into(),
        text: "Terminou em segundo plano: x".into(),
    });
    state.event(delta("mais"));
    state.event(end(true));
    let current = state.current().unwrap();
    assert!(current.ends_turn(1) && current.ends_turn(3));
    assert_eq!(state.signal("s"), Signal::None);
}

#[test]
fn thinking_is_one_line_until_it_ends() {
    let mut state = started();
    let think = |text: &str, seconds| Event::Thinking {
        session_id: "s".into(),
        text: text.into(),
        seconds,
    };
    for event in [think("um ", None), think("dois", None), think("", Some(3))] {
        state.event(event);
    }
    state.event(think("outro", None));
    let entry = |text: &str, seconds| Entry::Thinking {
        text: text.into(),
        seconds,
    };
    let entries = &state.current().unwrap().entries[1..];
    assert_eq!(entries, [entry("um dois", Some(3)), entry("outro", None)]);
}

#[test]
fn a_subagent_has_its_own_card() {
    let mut state = started();
    state.event(tool("a", "Agent", json!({ "description": "Ler vendas" })));
    let inside = |call: &str, entry| Event::Inside {
        session_id: "s".into(),
        call: call.into(),
        entry,
    };
    let call = |id: &str, name: &str| {
        HistoryEntry::Tool(Call {
            id: id.into(),
            name: name.into(),
            input: json!({ "file_path": "a.csv" }),
            ..Call::default()
        })
    };
    let said = |text: &str| HistoryEntry::Agent { text: text.into() };
    state.event(inside("a", said("vou ler")));
    state.event(inside("a", call("b", "Read")));
    state.event(inside("a", call("c", "Agent")));
    // O que fez um subagente dele conta como dele, mas o que disse, não.
    state.event(inside("c", call("d", "Read")));
    state.event(inside("c", said("de dentro")));
    let task = |stage, ended| Event::Task {
        session_id: "s".into(),
        task: Task {
            id: "t".into(),
            call: "a".into(),
            helper: true,
            stage,
            ended,
            ..Task::default()
        },
    };
    state.event(task(TaskStage::Running, None));
    let helper = |state: &State| match state.current().unwrap().entries.last() {
        Some(Entry::Helper(helper)) => helper.clone(),
        other => panic!("{other:?}"),
    };
    let current = state.current().unwrap();
    assert_eq!(current.entries.len(), 2, "o que ele fez não aparece na conversa");
    assert!(current.task_of(&helper(&state).step).unwrap().is_running());
    assert_eq!(
        (helper(&state).name(), helper(&state).inside.len()),
        ("Ler vendas", 3)
    );
    assert_eq!(helper(&state).report(true), "");
    assert_eq!(helper(&state).report(false), "vou ler");

    state.event(Event::ToolResult {
        session_id: "s".into(),
        id: "a".into(),
        output: "relatório".into(),
        failed: false,
    });
    assert_eq!(helper(&state).report(false), "relatório");
    // Terminada, a tarefa some da lista com a mensagem seguinte.
    state.event(task(TaskStage::Done, Some(1)));
    state.event(end(true));
    state.set_draft("outra".into());
    state.send();
    assert_eq!(state.current().unwrap().shown_tasks().count(), 0);
}

#[test]
fn what_an_old_subagent_did_is_read_on_demand() {
    let mut state = ready();
    let call = Call {
        id: "a".into(),
        name: "Agent".into(),
        helper: "x".into(),
        ..Call::default()
    };
    state.show(Page::Conversation("s".into()));
    state.event(Event::History {
        item: item("s", r"C:\proj"),
        busy: false,
        entries: vec![HistoryEntry::Tool(call)],
        status: Status::default(),
    });
    let read = Command::ReadHelper {
        session_id: "s".into(),
        call: "a".into(),
        helper: "x".into(),
    };
    assert_eq!(state.open_helper("a"), [read]);
    assert_eq!(state.open_helper("a"), [], "uma vez só");
    state.event(Event::Helper {
        session_id: "s".into(),
        call: "a".into(),
        entries: vec![HistoryEntry::Agent { text: "fim".into() }],
    });
    match &state.current().unwrap().entries[0] {
        Entry::Helper(helper) => assert_eq!((helper.report(false), helper.loading), ("fim", false)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn long_conversations_start_from_the_end() {
    let mut state = started();
    for index in 0..200 {
        state.event(tool(&format!("a{index}"), "Read", json!({})));
        state.event(tool(&format!("b{index}"), "Read", json!({})));
        state.event(delta("x"));
    }
    let shown = |state: &State| {
        let (parts, hidden) = state.current().unwrap().parts();
        (parts.len(), hidden, parts[0].0)
    };
    let (count, hidden, first) = shown(&state);
    // A mensagem do usuário e, a cada volta, as ações juntas e a resposta.
    assert_eq!(count + hidden, 401);
    assert_eq!(first, state.current().unwrap().entries.len() - count / 2 * 3);
    state.show_earlier();
    assert_eq!(shown(&state).0, count * 2);
    (0..10).for_each(|_| state.show_earlier());
    assert_eq!(shown(&state), (401, 0, 0));
}

#[test]
fn each_conversation_has_its_display() {
    let mut state = started();
    let change = |display| {
        vec![Command::ChangeConversation {
            session_id: "s".into(),
            change: ItemChange::Display(display),
        }]
    };
    assert_eq!(state.next_display(), change(Display::Thinking));
    assert_eq!(state.next_display(), change(Display::Full));
    assert_eq!(state.next_display(), change(Display::Brief));
    state.show(Page::Settings);
    assert_eq!(state.next_display(), []);
}

#[test]
fn the_answer_ends_with_what_was_made_for_it() {
    let mut state = started();
    let asked = |text: &str| Entry::User {
        id: String::new(),
        text: text.into(),
        files: Vec::new(),
    };
    let act = |id: &str, name: &str, file: &str| tool(id, name, json!({ "file_path": file }));
    let current = state.current_mut().unwrap();
    current.entries = vec![asked("antes")];
    state.event(act("0", "Write", r"C:\loja\velho.png"));
    state.current_mut().unwrap().entries.push(asked("agora"));
    for (id, name, file) in [
        ("1", "Read", r"C:\loja\foto.jpg"),
        ("2", "Read", r"C:\loja\nota.pdf"),
        ("3", "Write", r"C:\loja\vendas.html"),
        ("4", "Write", r"C:\loja\src\a.ts"),
        ("5", "Edit", r"C:\loja\vendas.html"),
    ] {
        state.event(act(id, name, file));
    }
    let current = state.current_mut().unwrap();
    current.entries.push(Entry::Agent("pronto".into()));
    let last = current.entries.len() - 1;
    assert_eq!(current.made(last), [r"C:\loja\foto.jpg", r"C:\loja\vendas.html"]);
}

/// Uma edição pronta, com a resposta que o Claude Code dá.
fn edited(state: &mut State, id: &str, name: &str, input: Value, output: &str) {
    state.event(tool(id, name, input));
    state.event(Event::ToolResult {
        session_id: "s".into(),
        id: id.into(),
        output: output.into(),
        failed: false,
    });
}

/// Uma conversa que criou `novo.txt` e editou `a.txt`, com a resposta já dada.
fn with_changes() -> (State, String) {
    let mut state = started();
    let created = json!({ "file_path": r"C:\proj\src\novo.txt", "content": "um\ndois" });
    edited(
        &mut state,
        "1",
        "Write",
        created,
        "File created successfully at: x",
    );
    let edit =
        |old: &str, new: &str| json!({ "file_path": r"C:\proj\a.txt", "old_string": old, "new_string": new });
    edited(
        &mut state,
        "2",
        "Edit",
        edit("x", "y\nz"),
        "The file has been updated",
    );
    edited(
        &mut state,
        "3",
        "Edit",
        edit("z", "w"),
        "The file has been updated",
    );
    state.event(delta("pronto"));
    state.event(end(true));
    let id = match &state.current().unwrap().entries[0] {
        Entry::User { id, .. } => id.clone(),
        other => panic!("{other:?}"),
    };
    (state, id)
}

fn changed(state: &State) -> Vec<(&str, bool, usize, usize)> {
    let changes = state.current().unwrap().changes.iter();
    changes
        .map(|file| (&*file.path, file.is_new, file.added, file.removed))
        .collect()
}

#[test]
fn a_conversation_adds_up_what_it_changed() {
    let (mut state, _) = with_changes();
    let both = [("a.txt", false, 3, 2), ("src/novo.txt", true, 2, 0)];
    assert_eq!(changed(&state), both);
    // O que falhou, o que foi negado e o que só foi lido não mudam nada.
    let edit = json!({ "file_path": r"C:\proj\b.txt", "old_string": "x", "new_string": "y" });
    state.event(tool("4", "Edit", edit.clone()));
    state.event(Event::ToolResult {
        session_id: "s".into(),
        id: "4".into(),
        output: "não achei".into(),
        failed: true,
    });
    edited(&mut state, "5", "Read", json!({ "file_path": "c.txt" }), "texto");
    assert_eq!(changed(&state), both);
    // O de um subagente também conta.
    state.event(tool("6", "Agent", json!({ "description": "x" })));
    state.event(Event::Inside {
        session_id: "s".into(),
        call: "6".into(),
        entry: HistoryEntry::Tool(Call {
            id: "7".into(),
            name: "Edit".into(),
            input: edit,
            output: "feito".into(),
            ..Call::default()
        }),
    });
    assert_eq!(changed(&state).len(), 3);
}

fn back(state: &State) -> &Back {
    match &state.dialog {
        Some(Dialog::Back(back)) => back,
        _ => panic!("a janela não está aberta"),
    }
}

fn found(id: &str, count: usize, changed: bool) -> Event {
    let files = [r"C:\proj\src\novo.txt", r"C:\proj\a.txt", r"D:\fora.txt"];
    Event::Back {
        session_id: "s".into(),
        id: id.into(),
        files: Ok(BackFiles {
            files: files[..count].iter().map(|file| (*file).into()).collect(),
            added: 1,
            removed: 4,
            left: 0,
        }),
        changed,
    }
}

#[test]
fn going_back_shows_everything_before_and_starts_with_no_choice() {
    let (mut state, id) = with_changes();
    assert_eq!(state.ask_back(&id).len(), 1);
    assert_eq!(
        (back(&state).said.as_str(), back(&state).leaving),
        ("olá mundo", 2)
    );
    // Antes de se saber o que muda, só dá para voltar a conversa.
    let can = |state: &State| back(state).rows().map(|(.., can)| can);
    assert_eq!(can(&state), [false, false, true]);
    state.event(found("outra", 1, false));
    assert_eq!(can(&state), [false, false, true], "a resposta de outra pergunta");
    state.event(found(&id, 2, false));
    assert_eq!(can(&state), [true, true, true]);
    let rows = back(&state).rows();
    assert_eq!(rows[0].2, "2 arquivos mudam (+1 \u{2212}4), e 2 mensagens saem");
    let names = [("src/novo.txt".to_owned(), true), ("a.txt".to_owned(), false)];
    assert_eq!(back(&state).names(), names);
    assert!(!back(&state).can_go(), "nada vem escolhido");

    state.choose_back(Part::Files);
    assert!(back(&state).can_go());
    let Some(Dialog::Back(chosen)) = state.dialog.take() else {
        panic!()
    };
    let [
        Command::GoBack {
            files: Some(files),
            talk: false,
            ..
        },
    ] = &chosen.go()[..]
    else {
        panic!("só os arquivos")
    };
    assert_eq!(files.files.len(), 2);

    // Mudaram enquanto isso: pergunta-se de novo, sem escolha.
    state.event(found(&id, 1, true));
    assert!(back(&state).changed && !back(&state).can_go());
    state.choose_back(Part::Talk);
    let Some(Dialog::Back(chosen)) = state.dialog.take() else {
        panic!()
    };
    assert!(matches!(
        &chosen.go()[..],
        [Command::GoBack {
            files: None,
            talk: true,
            ..
        }]
    ));

    // Durante uma resposta, não.
    state.set_draft("mais".into());
    state.send();
    assert!(state.ask_back(&id).is_empty() && state.dialog.is_none());
}

#[test]
fn the_message_returns_to_the_box() {
    let (mut state, id) = with_changes();
    state.set_draft("rascunho".into());
    let went = |talk, whole| Event::WentBack {
        session_id: "s".into(),
        id: id.clone(),
        files: true,
        talk,
        whole,
    };
    let read = |commands: &Commands| {
        let mut commands = commands.iter();
        commands.any(|command| matches!(command, Command::OpenConversation { .. }))
    };
    let sent = state.event(went(false, false));
    assert!(read(&sent) && state.composing().text == "rascunho");
    let sent = state.event(went(true, false));
    assert!(read(&sent));
    assert_eq!(state.composing().text, "olá\nmundo\n\nrascunho");
    state.event(Event::Status {
        session_id: "s".into(),
        status: Status {
            effort: Some("high".into()),
            ..Status::default()
        },
    });
    // A releitura troca o que está na tela, e o rascunho fica.
    state.event(Event::History {
        item: item("s", r"C:\proj"),
        busy: false,
        entries: Vec::new(),
        status: Status::default(),
    });
    assert!(state.current().unwrap().entries.is_empty() && changed(&state).is_empty());
    assert!(state.composing().text.starts_with("olá"));
    let status = &state.current().unwrap().status;
    assert_eq!(status.effort.as_deref(), Some("high"), "o que já se sabia");

    // A primeira mensagem: começa outra conversa, na mesma pasta.
    let (mut state, id) = with_changes();
    state.event(Event::WentBack {
        session_id: "s".into(),
        id,
        files: false,
        talk: true,
        whole: true,
    });
    assert_eq!(
        (&state.page, state.draft.text.as_str()),
        (&Page::New, "olá\nmundo")
    );
}

fn repository(folder: &str) -> Event {
    Event::Folder {
        trust: FolderTrust {
            folder: folder.into(),
            brings: Vec::new(),
            trusted: Some(true),
            git: true,
        },
    }
}

#[test]
fn the_changes_tab_asks_the_git_only_when_seen() {
    let (mut state, _) = with_changes();
    assert!(state.view_changes().is_empty(), "as da conversa já se sabem");
    assert!(
        state.choose_changes(true).is_empty(),
        "sem git, não há o que perguntar"
    );
    state.event(repository(r"C:\proj"));
    let list = Command::ListChanges {
        work_dir: r"C:\proj".into(),
    };
    assert_eq!(state.choose_changes(true), std::slice::from_ref(&list));
    assert!(state.folder_changes().is_none());
    state.event(Event::Changes {
        work_dir: r"C:\outra".into(),
        files: Ok(Vec::new()),
    });
    assert!(state.folder_changes().is_none(), "de outra pasta");
    state.event(Event::Changes {
        work_dir: r"C:\proj".into(),
        files: Ok(Vec::new()),
    });
    assert!(state.folder_changes().is_some());
    // Depois de uma resposta, a lista é renovada; escondida, não.
    assert_eq!(state.event(end(true)), [list]);
    state.toggle_viewer();
    assert!(state.event(end(true)).is_empty());
    assert!(!state.tabs().any(|tab| tab.loading), "não é uma página");
}

#[test]
fn the_context_is_asked_with_the_limits() {
    let mut state = started();
    state.event(end(true));
    let asks = |commands: &Commands| {
        let mut commands = commands.iter();
        commands.any(|command| matches!(command, Command::CheckContext { .. }))
    };
    assert!(asks(&state.view_limits()));
    state.event(Event::Context {
        session_id: "s".into(),
        context: Err("x".into()),
    });
    assert!(state.current().unwrap().context.is_some());
    state.set_draft("/context".into());
    assert!(asks(&state.send()));
    assert!(matches!(state.dialog, Some(Dialog::Context)) && state.composing().text.is_empty());
    let sent = state.compact();
    assert!(matches!(&sent[..], [Command::UserMessage { text, .. }] if text == "/compact"));
    state.new_conversation(None);
    assert!(!asks(&state.view_limits()));
}

#[test]
fn a_separate_copy_belongs_to_its_project() {
    let mut state = ready();
    state.set_apart(true);
    assert!(!state.starts_apart(), "sem git, não dá");
    state.event(repository(r"C:\proj"));
    assert!(state.starts_apart());
    state.set_draft("oi".into());
    let sent = state.send();
    assert!(matches!(&sent[..], [Command::StartSession { apart: true, .. }]));
    state.event(Event::Copied {
        folder: r"D:\copias\proj-1".into(),
    });
    let sent = state.event(Event::Session {
        session_id: "s".into(),
        model: "m1".into(),
    });
    let check = Command::CheckFolder {
        work_dir: r"D:\copias\proj-1".into(),
    };
    assert!(sent.contains(&check), "para saber que ela tem git");
    let item = state.current().unwrap().item.clone();
    assert_eq!(
        (&*item.work_dir, item.project()),
        (r"D:\copias\proj-1", r"C:\proj")
    );
    assert_eq!(state.folder_label(&item.work_dir), "proj, cópia separada");
    state.event(Event::Conversations { items: vec![item] });
    let projects = state.projects();
    assert_eq!((projects.len(), &*projects[0].work_dir), (1, r"C:\proj"));
    // A próxima começa no projeto, e não na cópia.
    state.new_conversation(None);
    assert_eq!(state.work_dir, r"C:\proj");
    assert!(!state.starts_apart(), "vale só para uma");
}

fn text_of(content: &str, name: &str) -> crate::agent::memory::Text {
    let file = std::env::temp_dir().join(format!("sharkagent-{name}-{}.md", std::process::id()));
    std::fs::write(&file, content).unwrap();
    let text = crate::agent::memory::load(&file).unwrap().unwrap();
    std::fs::remove_file(file).unwrap();
    text
}

#[test]
fn an_unsaved_text_is_never_lost_in_silence() {
    use crate::agent::memory::Saved;
    let mut state = ready();
    state.show(Page::Memory);
    assert!(state.can_write("a.md", "a"));
    let before = text_of("um\ndois\n", "antes");
    state.open_text("a.md".into(), "a".into(), Ok(Some(before.clone())));
    assert_eq!(state.page, Page::Write);
    // O WinUI devolve o próprio texto, com o separador dele.
    state.write("um\rdois\r".into());
    assert!(state.unsaved().is_none() && state.save_text().is_none());

    state.write("um\rtrês\r".into());
    state.show(Page::New);
    assert!(
        state.unsaved().is_some(),
        "sair da página guarda o que foi escrito"
    );
    assert!(!state.can_write("a.md", "a"));
    assert_eq!(state.page, Page::Write, "volta ao mesmo texto");
    assert!(!state.can_write("b.md", "b"));
    assert!(matches!(&state.dialog, Some(Dialog::Discard { file, .. }) if file == "b.md"));
    state.dialog = None;

    let (_, base, content) = state.save_text().unwrap();
    assert_eq!((base, content.as_str()), (Some(before), "um\ntrês\n"));
    assert!(state.save_text().is_none(), "uma gravação de cada vez");
    // O arquivo mudou enquanto isso: o usuário escolhe.
    let theirs = text_of("um\nquatro\n", "deles");
    state.text_saved("a.md", Ok(Saved::Changed(Some(theirs.clone()))));
    let clash = state.writing.as_ref().unwrap().clash.as_ref().unwrap();
    let kinds: Vec<_> = clash.blocks.iter().map(|block| block.kind).collect();
    use crate::diff::Kind;
    assert_eq!(kinds, [Kind::Same, Kind::Removed, Kind::Added]);
    assert!(state.save_text().is_none(), "nada é gravado antes da escolha");

    let mut other = state.writing.clone();
    std::mem::swap(&mut state.writing, &mut other);
    state.keep_theirs();
    assert_eq!(state.writing.as_ref().unwrap().text, "um\rquatro\r");
    assert!(state.unsaved().is_none());

    state.writing = other;
    let (_, base, content) = state.keep_mine().unwrap();
    assert_eq!((base, content.as_str()), (Some(theirs), "um\ntrês\n"));
    let commands = state.text_saved("a.md", Ok(Saved::Done(text_of("um\ntrês\n", "fim"))));
    let saved = Extension::MemorySaved("a.md".into());
    assert!(matches!(&commands[..], [Command::Extend { change, .. }] if *change == saved));
    assert!(state.unsaved().is_none());
    state.show(Page::New);
    assert!(state.writing.is_none());
}

#[test]
fn a_deleted_text_can_stay_deleted() {
    use crate::agent::memory::Saved;
    let mut state = ready();
    let before = text_of("um\n", "apagado");
    state.open_text("a.md".into(), "a".into(), Ok(Some(before)));
    state.write("dois".into());
    state.save_text().unwrap();
    state.text_saved("a.md", Ok(Saved::Changed(None)));
    state.keep_theirs();
    assert!(state.writing.is_none());
    assert_eq!(state.page, Page::Memory);
}

#[test]
fn rules_are_grouped_and_never_repeated() {
    use crate::agent::rules::RuleForm;
    use crate::protocol::{Effect, Rule, RuleBook};
    let mut state = ready();
    let work_dir = state.work_dir.clone();
    let commands = state.show(Page::Rules);
    assert!(commands.contains(&Command::ListRules {
        work_dir: work_dir.clone()
    }));
    let rule = |effect, text: &str| Rule {
        effect,
        text: text.into(),
        scope: Scope::User,
    };
    let rules = vec![
        rule(Effect::Allow, "Bash(ls)"),
        rule(Effect::Allow, "PowerShell(ls)"),
        rule(Effect::Deny, "Read(.env)"),
    ];
    let book = |rules: Vec<Rule>| Event::Rules {
        work_dir: work_dir.clone(),
        book: RuleBook {
            rules,
            ..RuleBook::default()
        },
        problem: None,
    };
    state.event(book(rules.clone()));
    let groups = state.rule_groups().into_iter();
    let groups: Vec<_> = groups.map(|(effect, rules)| (effect, rules.len())).collect();
    assert_eq!(groups, [(Effect::Deny, 1), (Effect::Allow, 2)]);

    let mut form = RuleForm::new(Scope::User);
    assert!(state.rule_problem(&form).is_some(), "ainda vazio");
    (form.text, form.whole) = ("ls".into(), false);
    assert_eq!(state.rule_problem(&form), Some("Esta regra já existe"));
    form.whole = true;
    assert_eq!(state.rule_problem(&form), None);
    assert_eq!(state.save_rule(&form).len(), 1);

    let form = RuleForm::open(&rules[0]);
    assert!(state.save_rule(&form).is_empty(), "nada mudou");
}

#[test]
fn old_data_is_offered_once_and_only_what_can_be_copied() {
    let item = |kind, id: &str, on, present| OldItem {
        id: OldId { kind, id: id.into() },
        name: id.into(),
        on,
        present,
        ..OldItem::default()
    };
    let list = |copied| Event::Old {
        items: vec![
            item(OldKind::Skill, "medir", true, copied),
            item(OldKind::Skill, "parada", false, false),
            item(OldKind::Skill, "repetida", true, true),
            OldItem {
                problem: Some("quebrado".into()),
                ..item(OldKind::Plugin, "kit", true, false)
            },
            item(OldKind::Server, "notas", true, copied),
        ],
        keys: Vec::new(),
    };
    let mut state = State::new("C:/a".into());
    let asked = state.event(Event::Ready);
    assert!(asked.iter().any(|command| matches!(command, Command::ListOld)));
    assert!(state.extensions.old.is_empty() && state.extensions.old.notice().is_none());
    state.event(list(false));
    let notice = "A versão antiga do SharkAgent deixou 2 skills e 1 servidor neste computador";
    assert_eq!(state.extensions.old.notice().as_deref(), Some(notice));
    state.show(Page::Old);
    assert_eq!(state.extensions.old.notice(), None, "já viu");

    let id = |kind, id: &str| OldId { kind, id: id.into() };
    state.extensions.old.choose(id(OldKind::Skill, "medir"), false);
    state.event(list(false));
    assert_eq!(state.extensions.old.chosen(), 1, "a escolha continua");
    state.extensions.old.choose(id(OldKind::Skill, "medir"), true);
    let commands = state.bring_old();
    let [
        Command::Extend {
            change: Extension::BringOld(items),
            ..
        },
    ] = &commands[..]
    else {
        panic!("{commands:?}");
    };
    assert_eq!(
        items[..],
        [id(OldKind::Skill, "medir"), id(OldKind::Server, "notas")]
    );
    assert!(state.bring_old().is_empty(), "um clique a mais não repete");
    state.event(list(true));
    state.event(Event::Extended {
        item: "old:".into(),
        problem: None,
        news: None,
    });
    assert_eq!(state.extensions.old.chosen(), 0);
    assert!(state.bring_old().is_empty());
}
