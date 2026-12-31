//! Os arquivos citados na conversa: as imagens, os vídeos e os áudios, que aparecem nela, e um cartão
//! para cada um dos outros.

use super::theme::{BODY, CAPTION, CORNER, Palette, card, glyph, icon, icon_button, labeled, line};
use crate::agent::config::Paths;
use crate::content::{self, Found, Kind};
use crate::links;
use crate::media::{self, Place};
use crate::state::folder_name;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_reactor::*;

/// O maior tamanho de uma imagem na conversa: anexada ou ao lado de outras, e sozinha.
const SMALL: (f64, f64) = (240.0, 160.0);
const LARGE: (f64, f64) = (480.0, 360.0);
/// A maior imagem que vale a pena abrir na conversa.
const MAX_PICTURE: u64 = 20_000_000;
/// A altura do lugar de um vídeo e a de um áudio.
const PLAYER: (f64, f64) = (270.0, 72.0);
const CARD: f64 = 320.0;
/// Acima disto, os outros arquivos são só contados.
const MAX_SHOWN: usize = 8;

/// Os arquivos anexados a uma mensagem do usuário. Aparecem pelo nome até serem achados no disco.
pub struct Files {
    found: Vec<Option<Found>>,
    broken: HashSet<String>,
}

#[derive(Clone, PartialEq)]
pub struct FilesInput {
    pub work_dir: String,
    pub files: Vec<String>,
    pub palette: Palette,
}

#[derive(Clone)]
pub enum FilesMessage {
    Found(Vec<Option<Found>>),
    /// A imagem do caminho informado não pôde ser desenhada.
    Broken(String),
}

impl Component for Files {
    type Input = FilesInput;
    type Message = FilesMessage;

    fn create(input: &FilesInput, context: &ComponentContext<Self>) -> Self {
        let (work_dir, files) = (input.work_dir.clone(), input.files.clone());
        _ = context.spawn_background(move |_| {
            FilesMessage::Found(files.iter().map(|file| find(&work_dir, file)).collect())
        });
        Self {
            found: Vec::new(),
            broken: HashSet::new(),
        }
    }

    fn update(&mut self, message: FilesMessage, _: &ComponentContext<Self>) {
        match message {
            FilesMessage::Found(found) => self.found = found,
            FilesMessage::Broken(path) => _ = self.broken.insert(path),
        }
    }

    fn view(&self, input: &FilesInput, context: &mut ViewContext<Self>) -> View {
        let files = input.files.iter().enumerate();
        let files = files.map(|(index, file)| {
            let palette = &input.palette;
            let found = self.found.get(index).and_then(Option::as_ref);
            let view: View = match found {
                Some(found) => {
                    let path = found.path.clone();
                    let failed = context.callback(move |()| FilesMessage::Broken(path.clone()));
                    view(found, self.broken.contains(&found.path), SMALL, failed, palette)
                }
                None => labeled(glyph::READ, folder_name(file), palette.secondary).tooltip(file),
            };
            keyed(format!("{index}/{}", found.is_some()), view)
        });
        StackPanel::new().spacing(8.0).keyed_children(files).into()
    }
}

/// Procura no disco um arquivo citado em uma conversa da pasta `work_dir`.
pub fn find(work_dir: &str, file: &str) -> Option<Found> {
    content::find(Path::new(work_dir), file, &Paths::from_env().providers)
}

/// Os arquivos de uma resposta: as imagens lado a lado e, embaixo, o tocador ou o cartão dos outros.
pub fn gallery(
    files: &[Found],
    broken: &HashSet<String>,
    failed: impl Fn(String) -> Callback<()>,
    palette: &Palette,
) -> StackPanel {
    let is_broken = |found: &Found| broken.contains(&found.path);
    let shown = files.iter().take(MAX_SHOWN);
    let (pictures, others): (Vec<_>, Vec<_>) = shown.partition(|found| is_picture(found, is_broken(found)));
    let most = if pictures.len() > 1 { SMALL } else { LARGE };
    let show = |found: &Found| {
        let view = view(found, is_broken(found), most, failed(found.path.clone()), palette);
        keyed(format!("{}/{}", found.path, is_broken(found)), view)
    };
    let mut rows = Vec::new();
    if !pictures.is_empty() {
        let pictures = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(8.0)
            .keyed_children(pictures.into_iter().map(show));
        let strip = ScrollView::new()
            .horizontal_scroll_bar_visibility(ScrollingScrollBarVisibility::Auto)
            .vertical_scroll_bar_visibility(ScrollingScrollBarVisibility::Hidden)
            .content_orientation(ScrollingContentOrientation::Horizontal)
            .content(pictures);
        rows.push(keyed("pictures", strip));
    }
    rows.extend(others.into_iter().map(show));
    if files.len() > MAX_SHOWN {
        let more = format!("E mais {}", files.len() - MAX_SHOWN);
        rows.push(keyed("more", line(more, CAPTION, palette.secondary)));
    }
    StackPanel::new().spacing(8.0).keyed_children(rows)
}

fn is_picture(found: &Found, broken: bool) -> bool {
    found.kind == Kind::Image && !broken && found.size <= MAX_PICTURE
}

/// Uma imagem, que vai para a tela inteira com um clique nela ou no botão do canto.
fn picture(found: &Found, most: (f64, f64), failed: Callback<()>, palette: &Palette) -> Option<View> {
    let image = Image::new().source_file(&found.path).ok()?;
    let name = found.name();
    let (address, again) = (links::file(&found.path, None), links::file(&found.path, None));
    let whole = Button::new()
        .style(ButtonStyle::Subtle)
        .padding(0.0)
        .automation_name(format!("Ver {name} em tela inteira"))
        .on_click(move || links::open(&address))
        .content(
            image
                .stretch(Stretch::Uniform)
                .max_width(most.0)
                .max_height(most.1)
                .on_failed(move || failed.call(())),
        )
        .tooltip(&found.path);
    // Um fundo próprio, para aparecer sobre qualquer imagem.
    let expand = Border::new()
        .background(palette.field)
        .corner_radius(CORNER)
        .margin(8.0)
        .horizontal_alignment(HorizontalAlignment::Right)
        .vertical_alignment(VerticalAlignment::Top)
        .content(
            icon_button(glyph::MAXIMIZE, &format!("Expandir {name}"), palette.primary)
                .on_click(move || links::open(&again))
                .tooltip("Tela inteira"),
        );
    let both = Grid::new()
        .horizontal_alignment(HorizontalAlignment::Left)
        .children((whole, expand));
    Some(both.into())
}

/// O lugar de um tocador, com o texto escondido que `media` procura.
pub fn place(found: &Found, place: Place) -> Grid {
    let mark = TextBlock::new()
        .text(media::wanted(&found.path, place))
        .automation_name(found.name())
        .opacity(0.0)
        .max_height(0.0);
    Grid::new().children((mark,))
}

/// O tocador de um vídeo ou de um áudio, que `media` põe no lugar, e o nome dele.
fn player(found: &Found, palette: &Palette) -> View {
    let video = found.kind == Kind::Video;
    let about = format!("{} · {}", found.name(), found.about());
    let address = links::file(&found.path, None);
    let expand = icon_button(
        glyph::MAXIMIZE,
        &format!("Expandir {}", found.name()),
        palette.primary,
    )
    .on_click(move || links::open(&address))
    .tooltip("Tela inteira (Esc para sair)");
    let about = Grid::new()
        .columns([GridLength::Auto, GridLength::Auto, GridLength::STAR])
        .column_spacing(4.0)
        .children((
            line(about, CAPTION, palette.secondary),
            Grid::new().grid_column(1).children((expand,)),
            outside(found, palette).grid_column(2),
        ));
    StackPanel::new()
        .spacing(4.0)
        .children((
            place(found, if video { Place::Video } else { Place::Audio }).min_height(if video {
                PLAYER.0
            } else {
                PLAYER.1
            }),
            about,
        ))
        .into()
}

fn view(found: &Found, broken: bool, most: (f64, f64), failed: Callback<()>, palette: &Palette) -> View {
    let name = found.name();
    let address = links::file(&found.path, None);
    if is_picture(found, broken)
        && let Some(picture) = picture(found, most, failed, palette)
    {
        return picture;
    }
    if found.plays {
        return player(found, palette);
    }
    let about = StackPanel::new()
        .grid_column(1)
        .vertical_alignment(VerticalAlignment::Center)
        .children((
            line(&name, BODY, palette.primary),
            line(found.about(), CAPTION, palette.secondary),
        ));
    let content = Grid::new()
        .columns([GridLength::Pixel(16.0), GridLength::STAR])
        .column_spacing(12.0)
        .children((icon(file_glyph(found.kind), palette.secondary), about));
    if found.has_view() {
        return Button::new()
            .width(CARD)
            .padding(Thickness::xy(12.0, 8.0))
            .horizontal_alignment(HorizontalAlignment::Left)
            .horizontal_content_alignment(HorizontalAlignment::Stretch)
            .automation_name(format!("Ver {name}"))
            .on_click(move || links::open(&address))
            .content(content)
            .tooltip(&found.path);
    }
    // O que o Visor não mostra só sai do app por um destes botões.
    card()
        .width(CARD)
        .padding(Thickness::new(12.0, 8.0, 4.0, 8.0))
        .horizontal_alignment(HorizontalAlignment::Left)
        .content(
            Grid::new()
                .columns([GridLength::STAR, GridLength::Auto])
                .column_spacing(8.0)
                .children((content, outside(found, palette).grid_column(1))),
        )
        .tooltip(&found.path)
}

/// Os botões que levam o arquivo para fora do app. Um programa nunca é aberto por aqui.
fn outside(found: &Found, palette: &Palette) -> StackPanel {
    let mut buttons = Vec::new();
    if found.can_launch() {
        let file = found.clone();
        let launch = icon_button(glyph::OUTSIDE, "Abrir no Windows", palette.primary)
            .on_click(move || launch(&file))
            .tooltip("Abrir no Windows");
        buttons.push(keyed("launch", launch));
    }
    let path = found.path.clone();
    let reveal = icon_button(glyph::FOLDER, "Mostrar na pasta", palette.primary)
        .on_click(move || reveal(&path))
        .tooltip("Mostrar na pasta");
    buttons.push(keyed("reveal", reveal));
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .keyed_children(buttons)
}

pub fn file_glyph(kind: Kind) -> &'static str {
    match kind {
        Kind::Image => glyph::PICTURE,
        Kind::Video => glyph::VIDEO,
        Kind::Audio => glyph::LISTEN,
        Kind::Pdf => glyph::PDF,
        Kind::Page => glyph::WEB,
        Kind::Program => glyph::PROGRAM,
        Kind::Text | Kind::Document | Kind::Unknown => glyph::READ,
    }
}

/// Abre o arquivo com o programa do Windows, se isso só o mostrar.
pub fn launch(found: &Found) {
    if found.can_launch() {
        explorer(format!("\"{}\"", found.path));
    }
}

/// Abre a pasta com o arquivo selecionado.
pub fn reveal(path: &str) {
    explorer(format!("/select,\"{path}\""));
}

/// O `explorer.exe` tem regras próprias para as aspas: a linha vai pronta. Um caminho do Windows
/// não pode ter aspas.
fn explorer(argument: String) {
    use std::os::windows::process::CommandExt;
    let explorer = std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("explorer.exe"));
    let explorer = explorer.unwrap_or_else(|| "explorer.exe".into());
    if !argument
        .trim_start_matches("/select,")
        .trim_matches('"')
        .contains('"')
    {
        _ = Command::new(explorer).raw_arg(argument).spawn();
    }
}
