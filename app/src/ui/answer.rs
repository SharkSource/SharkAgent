//! O que o agente disse e fez: respostas em Markdown e ações agrupadas.

use super::sidebar::ago;
use super::theme::{
    BODY, CAPTION, Palette, SUBTITLE, card, code_family, glyph, icon, icon_button, labeled, line, mono,
    prose, quiet_button, text, with_fallback,
};
use crate::action::{Action, Icon, Stage};
use crate::markdown::{self, Block, Span};
use std::rc::Rc;
use std::time::Duration;
use windows_reactor::*;

/// Só abre a página: nada da conversa vai junto, e quem relata decide o que escrever.
const REPORT: &str = "https://github.com/SharkSource/SharkAgent/issues/new/choose";
const COPIED_FOR: Duration = Duration::from_millis(1500);
const SIZE: f64 = BODY;

pub struct Answer {
    /// O que acabou de ser copiado: um bloco ou, com `None` dentro, a resposta.
    copied: Option<Option<usize>>,
    /// Descartar o timer o cancelaria.
    timer: Option<ComponentTimer>,
}

#[derive(Clone, PartialEq)]
pub struct AnswerInput {
    pub text: String,
    pub palette: Palette,
    /// Presente na resposta que encerra um pedido: quando ela terminou ou, nas
    /// antigas, de que não se guarda a hora, zero.
    pub finished: Option<u64>,
    /// Sem o modelo de voz não há o que oferecer.
    pub voice: Option<Voice>,
    pub on_listen: Callback<()>,
}

/// O que a voz está fazendo com esta resposta.
#[derive(Clone, Copy, PartialEq)]
pub enum Voice {
    Quiet,
    Preparing,
    Speaking,
}

#[derive(Clone)]
pub enum AnswerMessage {
    Copy(Option<usize>, String),
    Report,
    Forget,
}

impl Component for Answer {
    type Input = AnswerInput;
    type Message = AnswerMessage;

    fn create(_: &AnswerInput, _: &ComponentContext<Self>) -> Self {
        Self {
            copied: None,
            timer: None,
        }
    }

    fn update(&mut self, message: AnswerMessage, context: &ComponentContext<Self>) {
        match message {
            AnswerMessage::Copy(source, text) => {
                if crate::clipboard::copy(&text) {
                    self.copied = Some(source);
                    self.timer = Some(context.set_timeout(COPIED_FOR, AnswerMessage::Forget));
                }
            }
            AnswerMessage::Report => crate::update::open(REPORT),
            AnswerMessage::Forget => self.copied = None,
        }
    }

    fn view(&self, input: &AnswerInput, context: &mut ViewContext<Self>) -> View {
        let palette = &input.palette;
        let mut after_item = false;
        let mut blocks: Vec<_> = markdown::parse(&input.text)
            .into_iter()
            .enumerate()
            .map(|(index, block)| {
                // Os itens ficam mais juntos entre si do que do que vem antes da lista.
                let is_item = matches!(block, Block::Item { .. });
                let above = if is_item && after_item { -4.0 } else { 0.0 };
                after_item = is_item;
                let view = Border::new()
                    .margin(Thickness::new(0.0, above, 0.0, 0.0))
                    .content(self.block(index, block, palette, context));
                keyed(index, view)
            })
            .collect();
        if let Some(finished) = input.finished {
            let time = match input.voice {
                Some(Voice::Preparing) => "Preparando a voz".to_owned(),
                _ if finished > 0 => ago(finished),
                _ => String::new(),
            };
            let (glyph, name) = if self.copied == Some(None) {
                (glyph::DONE, "Copiado")
            } else {
                (glyph::COPY, "Copiar resposta")
            };
            let copy = icon_button(glyph, name, palette.secondary)
                .on_click(context.message(AnswerMessage::Copy(None, input.text.clone())))
                .tooltip(name);
            let mut controls = vec![keyed("copy", copy)];
            if let Some(voice) = input.voice {
                let (glyph, name) = if voice == Voice::Quiet {
                    (glyph::LISTEN, "Ouvir resposta")
                } else {
                    (glyph::STOP, "Parar leitura")
                };
                let on_listen = input.on_listen.clone();
                let listen = icon_button(glyph, name, palette.secondary)
                    .on_click(move || on_listen.call(()))
                    .tooltip(name);
                controls.push(keyed("listen", listen));
            }
            let report = icon_button(glyph::REPORT, "Relatar resposta", palette.secondary)
                .on_click(context.message(AnswerMessage::Report))
                .tooltip("Relatar resposta");
            controls.push(keyed("report", report));
            controls.push(keyed("time", text(time, CAPTION, palette.secondary)));
            let footer = StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(4.0)
                // Alinha o ícone, e não a borda do botão, com o texto.
                .margin(Thickness::new(-8.0, 0.0, 0.0, 0.0))
                .keyed_children(controls);
            blocks.push(keyed("footer", footer));
        }
        StackPanel::new().spacing(12.0).keyed_children(blocks).into()
    }
}

impl Answer {
    fn block(&self, index: usize, block: Block, palette: &Palette, context: &ViewContext<Self>) -> View {
        match block {
            Block::Paragraph(spans) => rich(&spans).into(),
            Block::Heading(spans) => {
                let title: String = spans.iter().map(|span| span.text.as_str()).collect();
                prose(title, SUBTITLE, palette.primary)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .margin(Thickness::new(0.0, 8.0, 0.0, 0.0))
                    .into()
            }
            Block::Item { level, marker, spans } => Grid::new()
                .columns([GridLength::Pixel(24.0), GridLength::STAR])
                .margin(Thickness::new(level as f64 * 24.0, 0.0, 0.0, 0.0))
                .children((
                    text(marker, SIZE, palette.secondary).vertical_alignment(VerticalAlignment::Top),
                    rich(&spans).grid_column(1),
                ))
                .into(),
            Block::Quote(spans) => Border::new()
                .border_brush(palette.hairline)
                .border_thickness(Thickness::new(3.0, 0.0, 0.0, 0.0))
                .padding(Thickness::new(16.0, 2.0, 0.0, 2.0))
                .content(rich(&spans))
                .into(),
            Block::Rule => Border::new()
                .height(1.0)
                .background(palette.hairline)
                .margin(Thickness::xy(0.0, 4.0))
                .into(),
            Block::Table(rows) => table(&rows, palette),
            Block::Code { language, text } => self.code(index, &language, text, palette, context),
        }
    }

    fn code(
        &self,
        index: usize,
        language: &str,
        content: String,
        palette: &Palette,
        context: &ViewContext<Self>,
    ) -> View {
        let (glyph, name) = if self.copied == Some(Some(index)) {
            (glyph::DONE, "Copiado")
        } else {
            (glyph::COPY, "Copiar")
        };
        let body = mono(&content, palette.primary)
            .line_height(20.0)
            .text_wrapping(TextWrapping::Wrap)
            .is_text_selection_enabled(true)
            .margin(Thickness::new(16.0, 12.0, 16.0, 16.0));
        let language = if language.is_empty() { "código" } else { language };
        let header = Border::new()
            .border_brush(palette.hairline)
            .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
            .padding(Thickness::new(16.0, 4.0, 4.0, 4.0))
            .content(
                Grid::new()
                    .columns([GridLength::STAR, GridLength::Auto])
                    .children((
                        text(language, CAPTION, palette.secondary),
                        quiet_button()
                            .automation_name("Copiar código")
                            .content(labeled(glyph, name, palette.secondary))
                            .on_click(context.message(AnswerMessage::Copy(Some(index), content)))
                            .grid_column(1),
                    )),
            );
        card().content(StackPanel::new().children((header, body))).into()
    }
}

fn table(rows: &[Vec<Vec<Span>>], palette: &Palette) -> View {
    let columns = rows.iter().map(Vec::len).max().unwrap_or_default();
    let mut cells = Vec::new();
    let numeric: Vec<bool> = (0..columns)
        .map(|column| {
            let values = rows.iter().skip(1).filter_map(|row| row.get(column));
            let mut values =
                values.map(|spans| spans.iter().map(|span| span.text.as_str()).collect::<String>());
            rows.len() > 1 && values.all(|value| is_number(&value))
        })
        .collect();
    for (row, values) in rows.iter().enumerate() {
        let last = row + 1 == rows.len();
        for (column, &numeric) in numeric.iter().enumerate() {
            let mut spans = values.get(column).cloned().unwrap_or_default();
            if row == 0 {
                spans.iter_mut().for_each(|span| span.bold = true);
            }
            let cell = Border::new()
                .border_brush(palette.hairline)
                .border_thickness(Thickness::new(0.0, 0.0, 0.0, if last { 0.0 } else { 1.0 }))
                .padding(Thickness::xy(12.0, 8.0))
                .grid_row(row as i32)
                .grid_column(column as i32)
                .content(rich(&spans).font_size(BODY).horizontal_alignment(if numeric {
                    HorizontalAlignment::Right
                } else {
                    HorizontalAlignment::Stretch
                }));
            cells.push(keyed(format!("{row}/{column}"), cell));
        }
    }
    card()
        .content(
            Grid::new()
                .columns(vec![GridLength::STAR; columns])
                .rows(vec![GridLength::Auto; rows.len()])
                .keyed_children(cells),
        )
        .into()
}

/// Números, com moeda, sinal ou porcentagem, ficam à direita, como em uma planilha.
fn is_number(text: &str) -> bool {
    let text = text.trim().trim_start_matches("R$").trim_start();
    text.contains(|c: char| c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || ".,%+-\u{2212} ".contains(c))
}

fn rich(spans: &[Span]) -> RichTextBlock {
    let mut inlines = Vec::new();
    for span in spans {
        if let Some(uri) = &span.link {
            inlines.push(RichTextInline::Hyperlink(RichTextHyperlink {
                text: span.text.clone(),
                uri: uri.clone(),
            }));
            if let Some(host) = markdown::destination(&span.text, uri) {
                inlines.push(RichTextInline::Run(RichTextRun::plain(format!(" ({host})"))));
            }
            continue;
        }
        for (index, line) in span.text.split('\n').enumerate() {
            if index > 0 {
                inlines.push(RichTextInline::LineBreak);
            }
            let mut run = RichTextRun::plain(line);
            run.is_bold = span.bold;
            inlines.push(RichTextInline::Run(run));
        }
    }
    RichTextBlock::new()
        .font_size(SIZE)
        .text_wrapping(TextWrapping::Wrap)
        .is_text_selection_enabled(true)
        .paragraphs(RichText::single_paragraph(inlines))
}

/// O que o agente fez entre uma fala e outra. Aberto enquanto trabalha; depois,
/// só o resumo, até o usuário querer ver.
pub struct Steps {
    /// Escolha do usuário, que vale mais que o padrão.
    open: Option<bool>,
}

#[derive(Clone, PartialEq)]
pub struct StepsInput {
    pub actions: Vec<(Rc<Action>, Stage)>,
    pub palette: Palette,
    pub live: bool,
}

impl Component for Steps {
    type Input = StepsInput;
    /// Abrir ou fechar.
    type Message = bool;

    fn create(_: &StepsInput, _: &ComponentContext<Self>) -> Self {
        Self { open: None }
    }

    fn update(&mut self, open: bool, _: &ComponentContext<Self>) {
        self.open = Some(open);
    }

    fn view(&self, input: &StepsInput, context: &mut ViewContext<Self>) -> View {
        let palette = &input.palette;
        let open = self.open.unwrap_or(input.live);
        let header = fold(&summary(&input.actions), open, palette).on_click(context.message(!open));
        let mut parts = vec![keyed("header", header)];
        if open {
            let rows = input.actions.iter().enumerate();
            let rows = rows.map(|(index, (action, stage))| keyed(index, step(action, *stage, palette)));
            let rows = StackPanel::new().spacing(4.0).keyed_children(rows);
            parts.push(keyed("steps", inset(rows, palette)));
        }
        StackPanel::new().spacing(4.0).keyed_children(parts).into()
    }
}

/// Linha que abre e fecha o que vem embaixo dela.
pub fn fold(title: &str, open: bool, palette: &Palette) -> Button {
    let arrow = if open { glyph::EXPANDED } else { glyph::COLLAPSED };
    quiet_button()
        .automation_name(title)
        .margin(Thickness::new(-8.0, 0.0, 0.0, 0.0))
        .content(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(8.0)
                .children((
                    text(title, BODY, palette.secondary),
                    icon(arrow, palette.secondary).font_size(12.0),
                )),
        )
}

/// O que uma dessas linhas abre, com um traço à esquerda.
pub fn inset(content: impl Into<View>, palette: &Palette) -> Border {
    Border::new()
        .border_brush(palette.hairline)
        .border_thickness(Thickness::new(1.0, 0.0, 0.0, 0.0))
        .margin(Thickness::new(7.0, 0.0, 0.0, 0.0))
        .padding(Thickness::new(16.0, 0.0, 0.0, 0.0))
        .content(content)
}

pub fn step(action: &Action, stage: Stage, palette: &Palette) -> Grid {
    let end: View = match stage {
        Stage::Done => counts(action, palette).into(),
        Stage::Waiting => text("Aguardando", CAPTION, palette.secondary).into(),
        Stage::Denied => text("Negada", CAPTION, palette.removed).into(),
        Stage::Failed => text("Falhou", CAPTION, palette.removed).into(),
    };
    Grid::new()
        .height(28.0)
        .column_spacing(8.0)
        .columns([
            GridLength::Pixel(16.0),
            GridLength::Auto,
            GridLength::STAR,
            GridLength::Auto,
        ])
        .children((
            icon(icon_glyph(action.icon), palette.secondary),
            // Largura do verbo mais longo, para os alvos começarem na mesma coluna.
            text(&action.verb, CAPTION, palette.secondary)
                .min_width(64.0)
                .grid_column(1),
            line(&action.target, CAPTION, palette.secondary)
                .font_family(with_fallback(code_family()))
                .grid_column(2)
                .tooltip(&action.target),
            Grid::new().grid_column(3).children((end,)),
        ))
}

/// Linhas acrescentadas e removidas.
pub fn counts(action: &Action, palette: &Palette) -> StackPanel {
    let count = |sign: &str, count: usize, color| {
        mono(
            if count > 0 {
                format!("{sign}{count}")
            } else {
                String::new()
            },
            color,
        )
        .font_size(CAPTION)
    };
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(4.0)
        .children((
            count("+", action.added(), palette.added),
            count("\u{2212}", action.removed(), palette.removed),
        ))
}

fn icon_glyph(icon: Icon) -> &'static str {
    match icon {
        Icon::Read => glyph::READ,
        Icon::Edit => glyph::EDIT,
        Icon::Create => glyph::CREATE,
        Icon::Run => glyph::RUN,
        Icon::Search => glyph::SEARCH,
        Icon::List => glyph::FOLDER,
        Icon::Web => glyph::WEB,
        Icon::Other => glyph::OTHER,
    }
}

/// Ex.: "Leu 2 arquivos, editou 1 arquivo, executou 1 comando". O que não foi feito é dito
/// à parte.
fn summary(actions: &[(Rc<Action>, Stage)]) -> String {
    let kinds = [
        (Icon::Read, "leu", "arquivo"),
        (Icon::List, "listou", "pasta"),
        (Icon::Search, "fez", "busca"),
        (Icon::Web, "fez", "consulta na web"),
        (Icon::Edit, "editou", "arquivo"),
        (Icon::Create, "gravou", "arquivo"),
        (Icon::Run, "executou", "comando"),
        (Icon::Other, "usou", "ferramenta"),
    ];
    let parts = kinds.into_iter().filter_map(|(icon, verb, noun)| {
        let done = actions.iter().filter(|(_, stage)| *stage == Stage::Done);
        let count = done.filter(|(action, _)| action.icon == icon).count();
        let (first, rest) = noun.split_once(' ').map_or((noun, ""), |(a, b)| (a, b));
        let plural = if count > 1 { "s" } else { "" };
        let space = if rest.is_empty() { "" } else { " " };
        (count > 0).then(|| format!("{verb} {count} {first}{plural}{space}{rest}"))
    });
    let pending = [
        (Stage::Waiting, "ação aguarda", "ações aguardam", "sua permissão"),
        (Stage::Denied, "ação negada", "ações negadas", ""),
        (Stage::Failed, "ação falhou", "ações falharam", ""),
    ];
    let pending = pending.into_iter().filter_map(|(stage, one, many, rest)| {
        let count = actions.iter().filter(|(_, other)| *other == stage).count();
        let name = if count > 1 { many } else { one };
        (count > 0).then(|| format!("{count} {name} {rest}").trim_end().to_owned())
    });
    let summary = parts.chain(pending).collect::<Vec<_>>().join(", ");
    let mut chars = summary.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + chars.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tells_numbers_from_text() {
        for number in ["48", "-1.250,5", "+12%", "R$ 10,00", " 7 "] {
            assert!(is_number(number), "{number}");
        }
        for text in ["", "-", "v2", "3 dias", "pedido.ts"] {
            assert!(!is_number(text), "{text}");
        }
    }

    #[test]
    fn summarizes_actions_in_one_sentence() {
        let action = |name: &str| {
            let action = crate::action::describe(name, &json!({ "path": "a" }), "C:\\x");
            (Rc::new(action), Stage::Done)
        };
        let actions = ["Read", "Edit", "Read", "WebFetch", "WebSearch", "Bash"].map(action);
        assert_eq!(
            summary(&actions),
            "Leu 2 arquivos, fez 2 consultas na web, editou 1 arquivo, executou 1 comando"
        );
        assert_eq!(summary(&[action("list_dir")]), "Listou 1 pasta");
        let mut actions = actions.to_vec();
        for (index, stage) in [(1, Stage::Denied), (3, Stage::Denied), (5, Stage::Waiting)] {
            actions[index].1 = stage;
        }
        assert_eq!(
            summary(&actions),
            "Leu 2 arquivos, fez 1 consulta na web, 1 ação aguarda sua permissão, 2 ações negadas"
        );
        assert_eq!(summary(&actions[5..]), "1 ação aguarda sua permissão");
    }
}
