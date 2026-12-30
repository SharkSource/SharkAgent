//! O que o Claude faz além de responder: o raciocínio, os subagentes, as tarefas, as ações por
//! inteiro e as mensagens que ainda vai ler.

use super::answer::{Answer, AnswerInput, Steps, StepsInput, fold, inset, step};
use super::chat::change_block;
use super::theme::{
    BODY, CAPTION, Palette, card, glyph, icon, icon_button, line, mono, prose, quiet_button, text,
};
use super::{Chat, Message};
use crate::action::{Action, Stage, duration};
use crate::agent::now;
use crate::diff::Block;
use crate::protocol::{Task, TaskStage};
use crate::state::{Conversation, Helper};
use std::rc::Rc;
use std::time::Duration;
use windows_reactor::*;

/// Largura do painel de tarefas.
const PANEL: f64 = 360.0;
/// Quanto de uma ação aparece antes de o usuário pedir o resto.
const LINES: usize = 12;
const LETTERS: usize = 1200;

/// O tempo entre dois instantes, em segundos inteiros.
fn lasted(from: u64, to: u64) -> String {
    duration(to.saturating_sub(from) / 1000 * 1000)
}

/// Um texto com o tempo que passou, que anda sozinho: redesenhar a janela a cada segundo pesaria.
struct Elapsed {
    /// Descartar o timer o cancelaria.
    _timer: ComponentTimer,
}

#[derive(Clone, PartialEq)]
struct ElapsedInput {
    since: u64,
    before: &'static str,
    after: String,
    palette: Palette,
}

impl Component for Elapsed {
    type Input = ElapsedInput;
    type Message = ();

    fn create(_: &ElapsedInput, context: &ComponentContext<Self>) -> Self {
        Self {
            _timer: context.set_timeout(Duration::from_secs(1), ()),
        }
    }

    fn update(&mut self, (): (), context: &ComponentContext<Self>) {
        self._timer = context.set_timeout(Duration::from_secs(1), ());
    }

    fn view(&self, input: &ElapsedInput, _: &mut ViewContext<Self>) -> View {
        let time = lasted(input.since, now());
        let content = format!("{}{time}{}", input.before, input.after);
        line(&content, CAPTION, input.palette.secondary).tooltip(content)
    }
}

/// O raciocínio: uma linha que se abre.
pub struct Thought {
    open: Option<bool>,
}

#[derive(Clone, PartialEq)]
pub struct ThoughtInput {
    pub text: String,
    pub seconds: Option<u64>,
    /// Ainda está pensando.
    pub live: bool,
    pub open: bool,
    pub palette: Palette,
}

fn thought(seconds: Option<u64>, live: bool) -> String {
    match seconds {
        None if live => "Pensando".to_owned(),
        None => "Pensou".to_owned(),
        Some(1) => "Pensou por 1 segundo".to_owned(),
        Some(seconds @ 0..60) => format!("Pensou por {seconds} segundos"),
        Some(seconds) => format!("Pensou por {}", duration(seconds * 1000)),
    }
}

impl Component for Thought {
    type Input = ThoughtInput;
    /// Abrir ou fechar.
    type Message = bool;

    fn create(_: &ThoughtInput, _: &ComponentContext<Self>) -> Self {
        Self { open: None }
    }

    fn update(&mut self, open: bool, _: &ComponentContext<Self>) {
        self.open = Some(open);
    }

    fn view(&self, input: &ThoughtInput, context: &mut ViewContext<Self>) -> View {
        let palette = &input.palette;
        let open = self.open.unwrap_or(input.open);
        let title = thought(input.seconds, input.live);
        let header = fold(&title, open, palette).on_click(context.message(!open));
        let mut parts = vec![keyed("header", header)];
        if open {
            // O resumo vem em Markdown, mas só com negritos.
            let content = input.text.replace("**", "");
            let content = prose(content.trim(), BODY, palette.secondary).line_height(20.0);
            parts.push(keyed("text", inset(content, palette)));
        }
        StackPanel::new().spacing(4.0).keyed_children(parts).into()
    }
}

/// Um subagente: o que ele está fazendo e, aberto, o que fez e respondeu.
pub struct HelperCard {
    open: Option<bool>,
}

#[derive(Clone, PartialEq)]
pub struct HelperInput {
    pub helper: Rc<Helper>,
    pub task: Option<Task>,
    /// A resposta continua, e ele pode ainda não ter terminado.
    pub live: bool,
    pub open: bool,
    pub palette: Palette,
    pub on_open: Callback<()>,
    pub on_stop: Callback<()>,
}

/// Como mostrar o andamento de algo.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mark {
    Running,
    Done,
    Problem,
    Waiting,
}

fn mark(mark: Mark, palette: &Palette) -> View {
    match mark {
        Mark::Running => ProgressRing::new()
            .is_active(true)
            .width(16.0)
            .height(16.0)
            .into(),
        Mark::Done => icon(glyph::DONE, palette.added).into(),
        Mark::Problem => icon(glyph::CLOSE, palette.removed).into(),
        Mark::Waiting => icon(glyph::WARNING, palette.caution).into(),
    }
}

/// O andamento de uma tarefa. Em curso, `doing` diz o que ela faz agora.
fn progress(task: &Task, before: &'static str, doing: &str, palette: &Palette) -> (Mark, View) {
    if task.is_running() {
        let after = if doing.is_empty() {
            String::new()
        } else {
            format!(". {doing}")
        };
        let elapsed = View::component::<Elapsed>(ElapsedInput {
            since: task.started,
            before,
            after,
            palette: *palette,
        });
        return (Mark::Running, elapsed);
    }
    let content = format!("{before}{}", ending(task, before.is_empty()));
    let kind = match task.stage {
        TaskStage::Failed | TaskStage::Stopped => Mark::Problem,
        TaskStage::Done | TaskStage::Running => Mark::Done,
    };
    (kind, line(content, CAPTION, palette.secondary).into())
}

/// Ex.: "Terminou em 48 s, 9 ações".
fn ending(task: &Task, starts: bool) -> String {
    // "0 s" pareceria um erro.
    let ended = task.ended.unwrap_or_default().max(task.started + 1000);
    let time = lasted(task.started, ended);
    let what = match (task.stage, starts) {
        (TaskStage::Failed, true) => "Falhou depois de",
        (TaskStage::Failed, false) => "falhou depois de",
        (TaskStage::Stopped, true) => "Parou depois de",
        (TaskStage::Stopped, false) => "parou depois de",
        (_, true) => "Terminou em",
        (_, false) => "terminou em",
    };
    format!("{what} {time}{}", actions(task.actions))
}

fn actions(count: u64) -> String {
    match count {
        0 => String::new(),
        1 => ", 1 ação".to_owned(),
        count => format!(", {count} ações"),
    }
}

/// O que o subagente está fazendo agora.
fn doing(helper: &Helper) -> String {
    helper
        .inside
        .last()
        .map_or_else(|| "Começando".to_owned(), |step| step.action.doing())
}

fn standing(input: &HelperInput) -> (Mark, View) {
    let (helper, palette) = (&*input.helper, &input.palette);
    let waits = [&helper.step]
        .into_iter()
        .chain(&helper.inside)
        .any(|step| step.stage == Stage::Waiting);
    let say = |mark: Mark, content: &str| (mark, line(content, CAPTION, palette.secondary).into());
    if waits {
        return say(Mark::Waiting, "Aguardando sua permissão");
    }
    if let Some(task) = &input.task {
        return progress(task, "", &doing(helper), palette);
    }
    match helper.step.stage {
        Stage::Denied => say(Mark::Problem, "Negado"),
        Stage::Failed => say(Mark::Problem, "Não terminou"),
        _ if input.live && helper.step.output.is_empty() => say(Mark::Running, "Começando"),
        _ => say(
            Mark::Done,
            &format!("Terminou{}", actions(helper.inside.len() as u64)),
        ),
    }
}

impl Component for HelperCard {
    type Input = HelperInput;
    /// Abrir ou fechar.
    type Message = bool;

    fn create(_: &HelperInput, _: &ComponentContext<Self>) -> Self {
        Self { open: None }
    }

    fn update(&mut self, open: bool, _: &ComponentContext<Self>) {
        self.open = Some(open);
    }

    fn view(&self, input: &HelperInput, context: &mut ViewContext<Self>) -> View {
        let (helper, palette) = (&*input.helper, &input.palette);
        // O que ainda não foi lido só é pedido com o clique.
        let open = self.open.unwrap_or(input.open && !helper.is_unread());
        let running = input.task.as_ref().is_some_and(Task::is_running);
        let (kind, standing) = standing(input);
        let arrow = if open { glyph::EXPANDED } else { glyph::COLLAPSED };
        let (sender, on_open) = (context.sender(), input.on_open.clone());
        let header = Button::new()
            .style(ButtonStyle::Subtle)
            .padding(Thickness::xy(11.0, 7.0))
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .horizontal_content_alignment(HorizontalAlignment::Stretch)
            .automation_name(format!("Subagente {}", helper.name()))
            .on_click(move || {
                if !open {
                    on_open.call(());
                }
                _ = sender.send(!open);
            })
            .content(
                Grid::new()
                    .column_spacing(12.0)
                    .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
                    .children((
                        mark(kind, palette),
                        StackPanel::new()
                            .grid_column(1)
                            .children((line(helper.name(), BODY, palette.primary), standing)),
                        icon(arrow, palette.secondary).font_size(12.0).grid_column(2),
                    )),
            );
        let mut top = vec![keyed("header", header)];
        if running {
            let on_stop = input.on_stop.clone();
            let stop = Button::new()
                .content("Parar")
                .automation_name(format!("Parar {}", helper.name()))
                .margin(Thickness::new(4.0, 0.0, 12.0, 0.0))
                .on_click(move || on_stop.call(()))
                .grid_column(1);
            top.push(keyed("stop", stop));
        }
        let top = Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .keyed_children(top);
        let mut parts = vec![keyed("top", top)];
        if open {
            parts.push(keyed("body", body(helper, running, palette)));
        }
        card().content(StackPanel::new().keyed_children(parts)).into()
    }
}

fn body(helper: &Helper, running: bool, palette: &Palette) -> Border {
    let mut parts = Vec::new();
    if !helper.inside.is_empty() {
        let steps = helper.inside.iter();
        let steps = View::component::<Steps>(StepsInput {
            actions: steps.map(|step| (Rc::clone(&step.action), step.stage)).collect(),
            palette: *palette,
            live: false,
        });
        parts.push(keyed("steps", steps));
    }
    let report = helper.report(running);
    if !report.is_empty() {
        let report = View::component::<Answer>(AnswerInput {
            text: report.to_owned(),
            palette: *palette,
            finished: None,
            voice: None,
            on_listen: Callback::new(|()| {}),
        });
        parts.push(keyed("report", report));
    }
    if parts.is_empty() {
        let empty = match (helper.loading, running) {
            (true, _) => "Lendo o que ele fez",
            (_, true) => "Ainda não fez nada",
            _ => "O Claude Code não guardou o que ele fez",
        };
        parts.push(keyed("empty", text(empty, CAPTION, palette.secondary)));
    }
    Border::new()
        .border_brush(palette.hairline)
        .border_thickness(Thickness::new(0.0, 1.0, 0.0, 0.0))
        .padding(Thickness::new(40.0, 8.0, 16.0, 12.0))
        .content(StackPanel::new().spacing(8.0).keyed_children(parts))
}

/// No alto da conversa: quantas tarefas há e, com um clique, quais.
pub fn tasks_button(
    conversation: &Conversation,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Option<View> {
    let tasks: Vec<_> = conversation.shown_tasks().collect();
    let running = tasks.iter().filter(|task| task.is_running()).count();
    let name = match (tasks.len(), running) {
        (0, _) => return None,
        (_, 0) => "Tarefas".to_owned(),
        (_, 1) => "1 tarefa".to_owned(),
        (_, running) => format!("{running} tarefas"),
    };
    let rows = tasks.iter().rev().map(|task| {
        let row = task_row(conversation, task, palette, context);
        keyed(task.id.as_str(), row)
    });
    let panel = StackPanel::new().width(PANEL).spacing(12.0).children((
        line("Tarefas", BODY, palette.primary)
            .font_weight(FontWeight::SEMI_BOLD)
            .max_width(PANEL),
        ScrollView::new()
            .max_height(400.0)
            .content(StackPanel::new().spacing(12.0).keyed_children(rows)),
    ));
    let mut content = Vec::new();
    if running > 0 {
        content.push(keyed("ring", mark(Mark::Running, palette)));
    }
    content.push(keyed("name", line(&name, BODY, palette.primary)));
    let content = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .keyed_children(content);
    let button = quiet_button()
        .automation_name(name)
        .content(content)
        .flyout_with(Flyout::rich(panel).placement(FlyoutPlacement::BottomEdgeAlignedRight))
        .tooltip("Subagentes e comandos em segundo plano");
    Some(button)
}

fn task_row(
    conversation: &Conversation,
    task: &Task,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Grid {
    let now_doing = conversation.helper_of(task).map(doing);
    let kind = if task.helper { "Subagente, " } else { "Comando, " };
    let (state, standing) = progress(task, kind, &now_doing.unwrap_or_default(), palette);
    let mut parts = vec![
        keyed("mark", mark(state, palette)),
        keyed(
            "name",
            StackPanel::new()
                .grid_column(1)
                .children((line(&task.name, BODY, palette.primary), standing)),
        ),
    ];
    if task.is_running() {
        let stop = Button::new()
            .content("Parar")
            .automation_name(format!("Parar {}", task.name))
            .on_click(context.message(Message::StopTask(task.id.clone())))
            .grid_column(2);
        parts.push(keyed("stop", stop));
    }
    Grid::new()
        .column_spacing(12.0)
        .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
        .keyed_children(parts)
}

/// Acima da caixa: o que o Claude ainda não leu.
pub fn queue(
    conversation: &Conversation,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Option<StackPanel> {
    let rows = conversation.queue.iter().map(|queued| {
        let files = match queued.message.files.len() {
            0 => String::new(),
            1 => ", 1 anexo".to_owned(),
            count => format!(", {count} anexos"),
        };
        let remove = icon_button(glyph::CLOSE, "Retirar da fila", palette.secondary)
            .on_click(context.message(Message::Withdraw(queued.id.clone())))
            .tooltip("Retirar da fila e voltar para a caixa");
        let content = Grid::new()
            .column_spacing(8.0)
            .columns([GridLength::STAR, GridLength::Auto])
            .children((
                StackPanel::new().children((
                    text(format!("Na fila{files}"), CAPTION, palette.secondary),
                    prose(&queued.message.text, BODY, palette.primary)
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .max_lines(3),
                )),
                Border::new().grid_column(1).content(remove),
            ));
        let row = card()
            .padding(Thickness::new(16.0, 8.0, 8.0, 8.0))
            .content(content);
        keyed(queued.id.as_str(), row)
    });
    let rows: Vec<_> = rows.collect();
    (!rows.is_empty()).then(|| StackPanel::new().spacing(4.0).keyed_children(rows))
}

/// Uma ação por inteiro, com o que entrou e o que saiu.
pub struct FullStep {
    /// Mostra também o que passa de `LINES`.
    all: bool,
}

#[derive(Clone, PartialEq)]
pub struct FullStepInput {
    pub action: Rc<Action>,
    pub stage: Stage,
    pub output: Rc<str>,
    pub palette: Palette,
}

/// O começo de um texto e se algo ficou de fora.
fn excerpt(text: &str) -> (&str, bool) {
    let lines = text.match_indices('\n').nth(LINES - 1).map(|(at, _)| at);
    let letters = text.char_indices().nth(LETTERS).map(|(at, _)| at);
    match lines.into_iter().chain(letters).min() {
        Some(end) => (&text[..end], true),
        None => (text, false),
    }
}

impl Component for FullStep {
    type Input = FullStepInput;
    /// Mostrar tudo ou só o começo.
    type Message = bool;

    fn create(_: &FullStepInput, _: &ComponentContext<Self>) -> Self {
        Self { all: false }
    }

    fn update(&mut self, all: bool, _: &ComponentContext<Self>) {
        self.all = all;
    }

    fn view(&self, input: &FullStepInput, context: &mut ViewContext<Self>) -> View {
        let (action, palette) = (&*input.action, &input.palette);
        let mut hidden = false;
        let mut cut = |text: &str| {
            let (start, more) = excerpt(text);
            hidden |= more;
            if self.all {
                text.to_owned()
            } else {
                start.to_owned()
            }
        };
        let block = |content: String, color| {
            mono(content, color)
                .line_height(20.0)
                .text_wrapping(TextWrapping::Wrap)
                .is_text_selection_enabled(true)
                .margin(Thickness::xy(12.0, 8.0))
        };
        let mut parts = Vec::new();
        // O alvo já está na primeira linha; só interessa o comando que não coube nela.
        if let Some(command) = action
            .command
            .as_ref()
            .filter(|command| **command != action.target)
        {
            parts.push(keyed("command", block(cut(command), palette.primary)));
        }
        for (index, change) in action.change.iter().enumerate() {
            let change = Block {
                kind: change.kind,
                text: cut(&change.text),
            };
            parts.push(keyed(format!("change/{index}"), change_block(&change, palette)));
        }
        if !action.details.is_empty() {
            parts.push(keyed("details", block(cut(&action.details), palette.secondary)));
        }
        if !input.output.is_empty() {
            let line = Border::new()
                .border_brush(palette.hairline)
                .border_thickness(Thickness::new(
                    0.0,
                    if parts.is_empty() { 0.0 } else { 1.0 },
                    0.0,
                    0.0,
                ));
            let output = block(cut(&input.output), palette.secondary);
            parts.push(keyed("output", line.content(output)));
        }
        if hidden {
            let name = if self.all { "Mostrar menos" } else { "Mostrar tudo" };
            let more = quiet_button()
                .margin(4.0)
                .content(line(name, BODY, palette.primary))
                .on_click(context.message(!self.all));
            parts.push(keyed("more", more));
        }
        let mut rows = vec![keyed("step", step(action, input.stage, palette))];
        if !parts.is_empty() {
            let content = StackPanel::new().keyed_children(parts);
            rows.push(keyed("content", card().content(content)));
        }
        StackPanel::new().spacing(4.0).keyed_children(rows).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_how_long_the_claude_thought() {
        assert_eq!(thought(None, true), "Pensando");
        assert_eq!(thought(None, false), "Pensou");
        assert_eq!(thought(Some(1), false), "Pensou por 1 segundo");
        assert_eq!(thought(Some(12), true), "Pensou por 12 segundos");
        assert_eq!(thought(Some(72), false), "Pensou por 1 min 12 s");
    }

    #[test]
    fn tells_how_a_task_ended() {
        let mut task = Task {
            stage: TaskStage::Done,
            started: 1_000,
            ended: Some(49_700),
            actions: 9,
            ..Task::default()
        };
        assert_eq!(ending(&task, true), "Terminou em 48 s, 9 ações");
        (task.stage, task.actions) = (TaskStage::Failed, 0);
        assert_eq!(ending(&task, false), "falhou depois de 48 s");
    }

    #[test]
    fn long_outputs_start_short() {
        assert_eq!(excerpt("um\ndois"), ("um\ndois", false));
        let lines = "linha\n".repeat(30);
        let (start, more) = excerpt(&lines);
        assert_eq!((start.lines().count(), more), (LINES, true));
        let line = "é".repeat(LETTERS + 1);
        let (start, more) = excerpt(&line);
        assert_eq!((start.chars().count(), more), (LETTERS, true));
    }
}
