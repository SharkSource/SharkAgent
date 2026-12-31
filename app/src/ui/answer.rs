//! O que o agente disse e fez: respostas em Markdown e ações agrupadas.

use super::files::{self, gallery};
use super::sidebar::ago;
use super::theme::{
    BODY, CAPTION, Palette, SUBTITLE, card, code_family, code_weight, glyph, icon, icon_button, labeled,
    line, mono, prose, quiet_button, text, with_fallback,
};
use crate::action::{Action, Icon, Stage};
use crate::content::{self, Found, Kind};
use crate::markdown::{self, Block, Span};
use crate::viewer::{self, Shown};
use crate::{dress, links};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;
use windows_reactor::*;

/// Só abre a página: nada da conversa vai junto, e quem relata decide o que escrever.
const REPORT: &str = "https://github.com/SharkSource/SharkAgent/issues/new/choose";
const COPIED_FOR: Duration = Duration::from_millis(1500);
const SIZE: f64 = BODY;
/// Um código maior que isto começa recolhido, com as primeiras linhas à mostra.
const LONG: usize = 16;
const LINES: usize = 12;
const LETTERS: usize = 4000;
/// Uma tabela com mais colunas rola para o lado em vez de espremer cada uma.
const COLUMNS: usize = 4;
const COLUMN: f64 = 140.0;
/// Quantos nomes citados em uma resposta são procurados no disco.
const MAX_CITED: usize = 200;

pub struct Answer {
    /// O que acabou de ser copiado: um bloco ou, com `None` dentro, a resposta.
    copied: Option<Option<usize>>,
    /// Descartar o timer o cancelaria.
    timer: Option<ComponentTimer>,
    /// Os arquivos citados que existem, pelo nome escrito na resposta.
    found: HashMap<String, Found>,
    /// O que já foi procurado.
    asked: Vec<String>,
    /// Os códigos longos que o usuário abriu, pela posição.
    open: HashSet<usize>,
    /// As imagens que o Windows não conseguiu desenhar.
    broken: HashSet<String>,
    /// As imagens da internet que o usuário mandou carregar, pelo endereço.
    loaded: HashMap<String, Loaded>,
}

#[derive(Clone)]
pub enum Loaded {
    Waiting,
    Ready(Found),
    Failed(String),
}

#[derive(Clone, PartialEq)]
pub struct AnswerInput {
    pub text: String,
    /// A pasta da conversa, de onde partem os caminhos citados.
    pub work_dir: String,
    /// Ainda está sendo escrita.
    pub live: bool,
    /// Arquivos feitos para chegar a esta resposta, que aparecem no fim dela.
    pub made: Vec<String>,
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
    Found(HashMap<String, Found>),
    /// Abre ou recolhe o código da posição informada.
    Unfold(usize),
    Broken(String),
    /// Busca a imagem do endereço informado.
    Load(String),
    Loaded(String, Loaded),
}

impl AnswerInput {
    /// Uma resposta já pronta, sem nada embaixo.
    pub fn quiet(text: String, work_dir: String, palette: Palette) -> Self {
        Self {
            text,
            work_dir,
            live: false,
            made: Vec::new(),
            palette,
            finished: None,
            voice: None,
            on_listen: Callback::new(|()| {}),
        }
    }
}

/// O nome do arquivo que um trecho cita, se for o caso.
fn cited(span: &Span) -> Option<(String, Option<u32>)> {
    match &span.link {
        Some(link) if markdown::is_site(link) => None,
        Some(link) => content::mention(&links::decode(link)),
        None if span.code => content::mention(&span.text),
        None => None,
    }
}

/// Os trechos com texto de um bloco.
fn spans_of(block: &Block) -> Vec<&Span> {
    match block {
        Block::Paragraph(spans) | Block::Heading(spans) | Block::Quote(spans) | Block::Item { spans, .. } => {
            spans.iter().collect()
        }
        Block::Table(rows) => rows.iter().flatten().flatten().collect(),
        Block::Code { .. } | Block::Rule => Vec::new(),
    }
}

impl Component for Answer {
    type Input = AnswerInput;
    type Message = AnswerMessage;

    fn create(input: &AnswerInput, context: &ComponentContext<Self>) -> Self {
        let mut answer = Self {
            copied: None,
            timer: None,
            found: HashMap::new(),
            asked: Vec::new(),
            open: HashSet::new(),
            broken: HashSet::new(),
            loaded: HashMap::new(),
        };
        answer.search(input, context);
        answer
    }

    fn input_changed(&mut self, input: &AnswerInput, context: &ComponentContext<Self>) {
        self.search(input, context);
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
            AnswerMessage::Found(found) => self.found = found,
            AnswerMessage::Unfold(index) => {
                if !self.open.remove(&index) {
                    self.open.insert(index);
                }
            }
            AnswerMessage::Broken(path) => _ = self.broken.insert(path),
            AnswerMessage::Load(address) => {
                self.loaded.insert(address.clone(), Loaded::Waiting);
                _ = context.spawn_background(move |_| {
                    let loaded = match crate::picture::fetch(&address) {
                        Ok(found) => Loaded::Ready(found),
                        Err(error) => Loaded::Failed(format!("Não foi possível carregar: {error}")),
                    };
                    AnswerMessage::Loaded(address, loaded)
                });
            }
            AnswerMessage::Loaded(address, loaded) => _ = self.loaded.insert(address, loaded),
        }
    }

    fn view(&self, input: &AnswerInput, context: &mut ViewContext<Self>) -> View {
        let palette = &input.palette;
        let mut after_item = false;
        let parsed = markdown::parse(&input.text);
        let files = self.files(&parsed, input);
        let pictures: Vec<_> = parsed
            .iter()
            .flat_map(spans_of)
            .filter(|span| span.image)
            .filter_map(|span| Some((span.text.clone(), span.site()?.to_owned())))
            .collect();
        let count = parsed.len();
        let mut blocks: Vec<_> = parsed
            .into_iter()
            .enumerate()
            .map(|(index, block)| {
                // Os itens ficam mais juntos entre si do que do que vem antes da lista.
                let is_item = matches!(block, Block::Item { .. });
                let above = if is_item && after_item { -4.0 } else { 0.0 };
                after_item = is_item;
                let view = Border::new()
                    .margin(Thickness::new(0.0, above, 0.0, 0.0))
                    // O último, enquanto é escrito, ainda muda: as cores esperam.
                    .content(self.block(index, block, input.live && index + 1 == count, palette, context));
                keyed(index, view)
            })
            .collect();
        for (index, (about, address)) in pictures.into_iter().enumerate() {
            let state = match self.loaded.get(&address) {
                None => "new",
                Some(Loaded::Waiting) => "waiting",
                Some(Loaded::Ready(_)) => "ready",
                Some(Loaded::Failed(_)) => "failed",
            };
            let picture = self.web_picture(&about, address, palette, context);
            blocks.push(keyed(format!("web-{index}-{state}"), picture));
        }
        if !files.is_empty() {
            let failed = |path: String| context.callback(move |()| AnswerMessage::Broken(path.clone()));
            blocks.push(keyed("files", gallery(&files, &self.broken, failed, palette)));
        }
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
    /// Procura no disco os arquivos citados, quando a resposta está pronta.
    fn search(&mut self, input: &AnswerInput, context: &ComponentContext<Self>) {
        if input.live {
            return;
        }
        let blocks = markdown::parse(&input.text);
        let named = blocks.iter().flat_map(spans_of).filter_map(cited);
        let mut names: Vec<_> = named.map(|(name, _)| name).take(MAX_CITED).collect();
        names.extend(input.made.iter().cloned());
        if names.is_empty() || names == self.asked {
            return;
        }
        self.asked = names.clone();
        let work_dir = input.work_dir.clone();
        _ = context.spawn_background(move |_| {
            let found = names.into_iter().filter_map(|name| {
                let found = files::find(&work_dir, &name)?;
                Some((name, found))
            });
            AnswerMessage::Found(found.collect())
        });
    }

    /// Os arquivos que ganham miniatura ou cartão: os feitos e os citados, menos os de texto.
    fn files(&self, blocks: &[Block], input: &AnswerInput) -> Vec<Found> {
        let named = blocks.iter().flat_map(spans_of).filter_map(cited);
        let names = named.map(|(name, _)| name).chain(input.made.iter().cloned());
        let mut files: Vec<Found> = Vec::new();
        for found in names.filter_map(|name| self.found.get(&name)) {
            if found.kind != Kind::Text && !files.iter().any(|other| other.path == found.path) {
                files.push(found.clone());
            }
        }
        files
    }

    /// Uma imagem da internet só é buscada quando o usuário pede: carregar sozinha diria ao site que
    /// ele a viu.
    fn web_picture(
        &self,
        about: &str,
        address: String,
        palette: &Palette,
        context: &ViewContext<Self>,
    ) -> View {
        let loaded = self.loaded.get(&address);
        if let Some(Loaded::Ready(found)) = loaded {
            let failed = |path: String| context.callback(move |()| AnswerMessage::Broken(path.clone()));
            return gallery(std::slice::from_ref(found), &self.broken, failed, palette).into();
        }
        let host = markdown::destination("", &address).unwrap_or_default().to_owned();
        let name = if about.is_empty() { "Imagem" } else { about };
        let detail = match loaded {
            Some(Loaded::Failed(reason)) => reason.clone(),
            _ => host,
        };
        let waiting = matches!(loaded, Some(Loaded::Waiting));
        let button = Button::new()
            .grid_column(2)
            .is_enabled(!waiting)
            .content(if waiting {
                "Carregando…"
            } else {
                "Carregar imagem"
            })
            .on_click(context.message(AnswerMessage::Load(address.clone())));
        card()
            .max_width(480.0)
            .horizontal_alignment(HorizontalAlignment::Left)
            .padding(Thickness::xy(12.0, 8.0))
            .content(
                Grid::new()
                    .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
                    .column_spacing(12.0)
                    .children((
                        icon(glyph::PICTURE, palette.secondary),
                        StackPanel::new().grid_column(1).children((
                            line(name, BODY, palette.primary),
                            prose(detail, CAPTION, palette.secondary),
                        )),
                        button,
                    )),
            )
            .tooltip(address)
    }

    fn block(
        &self,
        index: usize,
        block: Block,
        unfinished: bool,
        palette: &Palette,
        context: &ViewContext<Self>,
    ) -> View {
        let rich = |spans: &[Span]| rich(spans, &self.found);
        match block {
            Block::Paragraph(spans) => rich(&spans).into(),
            Block::Heading(spans) => {
                let title: String = spans.iter().map(|span| span.text.as_str()).collect();
                prose(title, SUBTITLE, palette.primary)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .margin(Thickness::new(0.0, 8.0, 0.0, 0.0))
                    .into()
            }
            Block::Item {
                level,
                marker,
                done,
                spans,
            } => {
                let marker: View = match done {
                    Some(done) => {
                        let (glyph, name) = if done {
                            (glyph::BOX_ON, "Feita")
                        } else {
                            (glyph::BOX_OFF, "Por fazer")
                        };
                        icon(glyph, palette.secondary)
                            .automation_name(name)
                            .horizontal_alignment(HorizontalAlignment::Left)
                            .vertical_alignment(VerticalAlignment::Top)
                            .margin(Thickness::new(0.0, 2.0, 0.0, 0.0))
                            .into()
                    }
                    None => text(marker, SIZE, palette.secondary)
                        .vertical_alignment(VerticalAlignment::Top)
                        .into(),
                };
                Grid::new()
                    .columns([GridLength::Pixel(24.0), GridLength::STAR])
                    .margin(Thickness::new(level as f64 * 24.0, 0.0, 0.0, 0.0))
                    .children((marker, rich(&spans).grid_column(1)))
                    .into()
            }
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
            Block::Table(rows) => table(&rows, &self.found, palette),
            Block::Code { language, text } => self.code(index, &language, text, unfinished, palette, context),
        }
    }

    fn code(
        &self,
        index: usize,
        language: &str,
        content: String,
        unfinished: bool,
        palette: &Palette,
        context: &ViewContext<Self>,
    ) -> View {
        let (glyph, name) = if self.copied == Some(Some(index)) {
            (glyph::DONE, "Copiado")
        } else {
            (glyph::COPY, "Copiar")
        };
        let count = content.lines().count();
        let is_long = count > LONG || content.len() > LETTERS;
        let open = self.open.contains(&index);
        let shown = if is_long && !open {
            first_lines(&content)
        } else {
            &content
        };
        if !unfinished {
            dress::code(shown, language, palette.is_dark());
        }
        let body = mono(shown, palette.primary)
            .line_height(20.0)
            .text_wrapping(TextWrapping::Wrap)
            .is_text_selection_enabled(true)
            .margin(Thickness::new(16.0, 12.0, 16.0, 16.0));
        // As cores são de um texto só: outro texto, ou outro tema, é outro controle.
        let look = (shown.len(), unfinished, open, palette.is_dark());
        let mut parts = vec![keyed(format!("{look:?}"), body)];
        if is_long {
            let name = match (open, count > LINES) {
                (true, _) => "Mostrar menos".to_owned(),
                (false, true) => format!("Mostrar as {count} linhas"),
                (false, false) => "Mostrar tudo".to_owned(),
            };
            let more = quiet_button()
                .margin(Thickness::new(8.0, -8.0, 8.0, 8.0))
                .content(line(name, BODY, palette.primary))
                .on_click(context.message(AnswerMessage::Unfold(index)));
            parts.push(keyed("more", more));
        }
        let shown = |drawing: bool| {
            let (language, text) = (language.to_owned(), content.clone());
            let shown = if drawing {
                Shown::Drawing { language, text }
            } else {
                Shown::Code { language, text }
            };
            move || links::show(shown.clone())
        };
        let mut buttons = Vec::new();
        if viewer::is_drawing(language) && !unfinished {
            let draw = quiet_button()
                .automation_name("Ver desenho")
                .content(labeled(glyph::PICTURE, "Ver desenho", palette.secondary))
                .on_click(shown(true));
            buttons.push(keyed("draw", draw));
        }
        let copy = quiet_button()
            .automation_name("Copiar código")
            .content(labeled(glyph, name, palette.secondary))
            .on_click(context.message(AnswerMessage::Copy(Some(index), content.clone())));
        buttons.push(keyed("copy", copy));
        let view = icon_button(glyph::MAXIMIZE, "Ver no Visor", palette.secondary)
            .on_click(shown(false))
            .tooltip("Ver no Visor, com os números das linhas");
        buttons.push(keyed("view", view));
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
                        StackPanel::new()
                            .grid_column(1)
                            .orientation(Orientation::Horizontal)
                            .keyed_children(buttons),
                    )),
            );
        let body = StackPanel::new().keyed_children(parts);
        card().content(StackPanel::new().children((header, body))).into()
    }
}

/// O começo de um código longo.
fn first_lines(content: &str) -> &str {
    let end = content.match_indices('\n').nth(LINES - 1);
    let end = end.map_or(content.len(), |(end, _)| end);
    &content[..content.floor_char_boundary(end.min(LETTERS))]
}

fn table(rows: &[Vec<Vec<Span>>], found: &HashMap<String, Found>, palette: &Palette) -> View {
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
                .content(
                    rich(&spans, found)
                        .font_size(BODY)
                        .horizontal_alignment(if numeric {
                            HorizontalAlignment::Right
                        } else {
                            HorizontalAlignment::Stretch
                        }),
                );
            cells.push(keyed(format!("{row}/{column}"), cell));
        }
    }
    let grid = Grid::new()
        .columns(vec![GridLength::STAR; columns])
        .rows(vec![GridLength::Auto; rows.len()])
        .keyed_children(cells);
    if columns <= COLUMNS {
        return card().content(grid).into();
    }
    let strip = ScrollView::new()
        .horizontal_scroll_bar_visibility(ScrollingScrollBarVisibility::Auto)
        .vertical_scroll_bar_visibility(ScrollingScrollBarVisibility::Hidden)
        .content_orientation(ScrollingContentOrientation::Horizontal)
        .content(grid.min_width(COLUMN * columns as f64));
    card().content(strip).into()
}

/// Números, com moeda, sinal ou porcentagem, ficam à direita, como em uma planilha.
fn is_number(text: &str) -> bool {
    let text = text.trim().trim_start_matches("R$").trim_start();
    text.contains(|c: char| c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || ".,%+-\u{2212} ".contains(c))
}

/// `found` diz quais dos arquivos citados existem: só eles viram links.
fn rich(spans: &[Span], found: &HashMap<String, Found>) -> RichTextBlock {
    let mut inlines = Vec::new();
    let (mut texts, mut struck) = (Vec::new(), Vec::new());
    let mut has_links = false;
    for span in spans {
        let file = cited(span).filter(|(name, _)| found.contains_key(name));
        let uri = match (span.site(), &file) {
            (Some(site), _) => Some(site.to_owned()),
            (None, Some((name, line))) => found.get(name).map(|found| links::file(&found.path, *line)),
            _ => None,
        };
        let name = match (&*span.text, span.image) {
            ("", _) => "imagem",
            (name, _) => name,
        };
        if let Some(uri) = uri {
            inlines.push(RichTextInline::Hyperlink(RichTextHyperlink {
                text: name.to_owned(),
                uri: uri.clone(),
            }));
            has_links = true;
            if let Some(host) = span.site().and_then(|_| markdown::destination(name, &uri)) {
                let host = format!(" ({host})");
                texts.push(host.clone());
                inlines.push(RichTextInline::Run(RichTextRun::plain(host)));
            }
            continue;
        }
        for (index, line) in name.split('\n').enumerate() {
            if index > 0 {
                inlines.push(RichTextInline::LineBreak);
            }
            let mut run = RichTextRun::plain(line);
            // Não há como trocar só a letra: código entre crases vira negrito.
            run.is_bold = span.bold || span.code || span.link.is_some();
            run.is_italic = span.italic;
            if span.struck {
                struck.push(texts.len());
            }
            texts.push(line.to_owned());
            inlines.push(RichTextInline::Run(run));
        }
    }
    if has_links {
        dress::links();
    }
    dress::struck(&texts.iter().map(String::as_str).collect::<Vec<_>>(), struck);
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
        Stage::Undone => text("Desfeita", CAPTION, palette.secondary).into(),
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
            Grid::new()
                .grid_column(2)
                .children((target(action, stage, palette),)),
            Grid::new().grid_column(3).children((end,)),
        ))
}

/// O que a ação leu, mudou ou executou. Um arquivo abre no Visor com um clique.
fn target(action: &Action, stage: Stage, palette: &Palette) -> View {
    let name = line(&action.target, CAPTION, palette.secondary)
        .font_family(with_fallback(code_family()))
        .font_weight(code_weight(code_family()));
    match &action.file {
        Some(file) if stage == Stage::Done => {
            let address = links::file(file, None);
            Button::new()
                .style(ButtonStyle::Subtle)
                .height(24.0)
                .padding(Thickness::xy(4.0, 0.0))
                .margin(Thickness::new(-4.0, 0.0, 0.0, 0.0))
                .horizontal_alignment(HorizontalAlignment::Left)
                .automation_name(format!("Ver {}", action.target))
                .on_click(move || links::open(&address))
                .content(name)
                .tooltip(file)
        }
        _ => name.tooltip(&action.target),
    }
}

/// Linhas acrescentadas e removidas.
pub fn counts(action: &Action, palette: &Palette) -> StackPanel {
    tally(action.added(), action.removed(), palette)
}

pub fn tally(added: usize, removed: usize, palette: &Palette) -> StackPanel {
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
            count("+", added, palette.added),
            count("\u{2212}", removed, palette.removed),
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
        Icon::Web | Icon::Page => glyph::WEB,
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
        (Icon::Page, "fez", "passo no navegador"),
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
        (Stage::Undone, "ação desfeita", "ações desfeitas", ""),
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
    fn only_code_and_links_cite_files() {
        let names = |text: &str| {
            let blocks = markdown::parse(text);
            let cited = blocks.iter().flat_map(spans_of).filter_map(cited);
            cited.map(|(name, _)| name).collect::<Vec<_>>()
        };
        let text = "Veja `src/a.rs:4`, [o plano](docs/Plano%20novo.md), b.rs e https://x.dev/c.js";
        assert_eq!(names(text), ["src/a.rs", "docs/Plano novo.md"]);
        assert_eq!(names("| a |\n|---|\n| `x.png` |"), ["x.png"]);
        assert_eq!(names("![vendas](out/v.png) `npm test`"), ["out/v.png"]);
    }

    #[test]
    fn a_long_code_starts_with_the_first_lines() {
        let code: Vec<_> = (1..=40).map(|line| line.to_string()).collect();
        assert_eq!(first_lines(&code.join("\n")).lines().count(), LINES);
        assert_eq!(first_lines("a\nb"), "a\nb");
        assert!(first_lines(&"é".repeat(LETTERS)).len() <= LETTERS);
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
