//! O Fluent Design do Windows 11: a escala tipográfica, as cores e os cantos do WinUI 3,
//! com os valores dos recursos dele, que o windows-reactor quase não expõe.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use windows_reactor::*;

/// Escala tipográfica do Fluent. Títulos e destaques usam o peso semibold.
pub const CAPTION: f64 = 12.0;
pub const BODY: f64 = 14.0;
pub const SUBTITLE: f64 = 20.0;
pub const TITLE: f64 = 28.0;

/// Letras que o usuário pode escolher; a primeira, a do Windows 11, é a padrão. Só a
/// Inter não vem com ele, que usa a Segoe UI quando não a encontra.
pub const FONTS: [&str; 11] = [
    WINDOWS,
    "Segoe UI",
    "Inter",
    "Verdana",
    "Tahoma",
    "Trebuchet MS",
    "Calibri",
    "Arial",
    "Bahnschrift",
    "Georgia",
    "Comic Sans MS",
];
const WINDOWS: &str = "Segoe UI Variable";
/// Para os trechos de código, do mesmo jeito. Só a JetBrainsMono não vem com o Windows.
pub const CODE_FONTS: [&str; 4] = [
    "Cascadia Mono",
    "JetBrainsMono Nerd Font",
    "Consolas",
    "Lucida Console",
];

static FONT: AtomicUsize = AtomicUsize::new(0);
static CODE_FONT: AtomicUsize = AtomicUsize::new(0);
/// Os recursos do WinUI já têm uma letra posta por nós.
static APPLIED: AtomicBool = AtomicBool::new(false);

/// Um nome desconhecido vale como a letra padrão.
fn index(fonts: &[&str], name: &str) -> usize {
    fonts.iter().position(|font| *font == name).unwrap_or(0)
}

/// A letra em uso.
pub fn family() -> &'static str {
    FONTS[FONT.load(Ordering::Relaxed)]
}

/// O nome para o WinUI. A letra do Windows tem um corte para cada faixa de tamanho.
pub fn face(font: &'static str, size: f64) -> &'static str {
    match font {
        WINDOWS if size >= SUBTITLE => "Segoe UI Variable Display",
        WINDOWS if size <= CAPTION => "Segoe UI Variable Small",
        WINDOWS => "Segoe UI Variable Text",
        other => other,
    }
}

/// A letra em uso nos trechos de código.
pub fn code_family() -> &'static str {
    CODE_FONTS[CODE_FONT.load(Ordering::Relaxed)]
}

/// Com as que a substituem quando não está instalada, também de largura fixa.
pub fn with_fallback(code_font: &str) -> String {
    format!("{code_font}, Cascadia Mono, Consolas")
}

/// A Cascadia tem traços mais grossos do que as outras: no peso normal, parece negrito.
pub fn is_heavy(code_font: &str) -> bool {
    code_font.starts_with("Cascadia")
}

pub fn code_weight(code_font: &str) -> FontWeight {
    if is_heavy(code_font) {
        FontWeight::SEMI_LIGHT
    } else {
        FontWeight::NORMAL
    }
}

/// Vale para o que for criado depois; o que já está na tela precisa ser refeito.
pub fn use_fonts(text: &str, code: &str) {
    FONT.store(index(&FONTS, text), Ordering::Relaxed);
    CODE_FONT.store(index(&CODE_FONTS, code), Ordering::Relaxed);
    match crate::font::set(face(family(), BODY), BODY, APPLIED.load(Ordering::Relaxed)) {
        Ok(()) => APPLIED.store(true, Ordering::Relaxed),
        Err(code) => crate::agent::log::log(format!("letra do Windows mantida nos controles: {code:#x}")),
    }
}

/// Distância do conteúdo até as bordas da página.
pub const MARGIN: f64 = 24.0;
/// Largura máxima da conversa, para as linhas não ficarem longas demais.
pub const READING: f64 = 768.0;

/// Largura máxima das páginas de lista e dos ajustes, a das Configurações do Windows.
pub const PAGE: f64 = 1000.0;

/// Arredondamento dos controles e o do que flutua sobre a página, como menus.
pub const CORNER: f64 = 4.0;
pub const OVERLAY_CORNER: f64 = 8.0;

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    /// Fundo da página, o mesmo da aba aberta: LayerFillColorDefault.
    pub layer: Color,
    /// Item escolhido: SubtleFillColorSecondary.
    pub raised: Color,
    /// Caixa de mensagem em repouso e com o foco: ControlFillColorDefault e InputActive
    /// já somadas ao fundo, porque ela precisa ser opaca.
    pub field: Color,
    pub field_focused: Color,
    /// Com o foco, o WinUI pinta o campo com uma cor translúcida; este fundo, visto
    /// através dela, resulta em `field_focused`.
    pub field_under_focus: Color,
    /// Fundo e contorno do que flutua sobre a página.
    pub flyout: Color,
    pub flyout_stroke: Color,
    /// DividerStrokeColorDefault.
    pub hairline: Color,
    /// TextFillColorPrimary e Secondary.
    pub primary: Color,
    pub secondary: Color,
    /// SystemFillColorSuccess e Critical, com os fundos delas.
    pub added: Color,
    pub added_fill: Color,
    pub removed: Color,
    pub removed_fill: Color,
    /// SystemFillColorCaution.
    pub caution: Color,
    /// O azul padrão do Windows, para barras.
    pub accent: Color,
}

impl Palette {
    pub fn is_dark(&self) -> bool {
        self.field == DARK.field
    }
}

const DARK: Palette = Palette {
    layer: Color::argb(0x4c, 0x3a, 0x3a, 0x3a),
    raised: Color::argb(0x0f, 0xff, 0xff, 0xff),
    field: Color::rgb(0x34, 0x34, 0x34),
    field_focused: Color::rgb(0x21, 0x21, 0x21),
    field_under_focus: Color::rgb(0x28, 0x28, 0x28),
    flyout: Color::rgb(0x2c, 0x2c, 0x2c),
    flyout_stroke: Color::argb(0x33, 0x00, 0x00, 0x00),
    hairline: Color::argb(0x15, 0xff, 0xff, 0xff),
    primary: Color::rgb(0xff, 0xff, 0xff),
    secondary: Color::argb(0xc5, 0xff, 0xff, 0xff),
    added: Color::rgb(0x6c, 0xcb, 0x5f),
    // O do Fluent, 393D1B, parece oliva numa área grande como a das alterações.
    added_fill: Color::rgb(0x1f, 0x3d, 0x26),
    removed: Color::rgb(0xff, 0x99, 0xa4),
    removed_fill: Color::rgb(0x44, 0x27, 0x26),
    caution: Color::rgb(0xfc, 0xe1, 0x00),
    accent: Color::rgb(0x60, 0xcd, 0xff),
};

const LIGHT: Palette = Palette {
    layer: Color::argb(0x80, 0xff, 0xff, 0xff),
    raised: Color::argb(0x09, 0x00, 0x00, 0x00),
    field: Color::rgb(0xfd, 0xfd, 0xfd),
    field_focused: Color::rgb(0xff, 0xff, 0xff),
    field_under_focus: Color::rgb(0xff, 0xff, 0xff),
    flyout: Color::rgb(0xfc, 0xfc, 0xfc),
    flyout_stroke: Color::argb(0x0f, 0x00, 0x00, 0x00),
    hairline: Color::argb(0x0f, 0x00, 0x00, 0x00),
    primary: Color::argb(0xe4, 0x00, 0x00, 0x00),
    secondary: Color::argb(0x9e, 0x00, 0x00, 0x00),
    added: Color::rgb(0x0f, 0x7b, 0x0f),
    added_fill: Color::rgb(0xdf, 0xf6, 0xdd),
    removed: Color::rgb(0xc4, 0x2b, 0x1c),
    removed_fill: Color::rgb(0xfd, 0xe7, 0xe9),
    caution: Color::rgb(0x9d, 0x5d, 0x00),
    accent: Color::rgb(0x00, 0x5f, 0xb8),
};

pub fn palette(scheme: ColorScheme) -> Palette {
    match scheme {
        ColorScheme::Light => LIGHT,
        _ => DARK,
    }
}

/// Glifos da Segoe Fluent Icons, a família de ícones do Windows 11.
pub mod glyph {
    pub const ADD: &str = "\u{E710}";
    pub const CLOSE: &str = "\u{E711}";
    pub const PICTURE: &str = "\u{E8B9}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const AGENT: &str = "\u{E99A}";
    pub const PLUGIN: &str = "\u{EA86}";
    pub const SERVER: &str = "\u{E968}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const CHAT: &str = "\u{E8BD}";
    pub const MORE: &str = "\u{E712}";
    pub const EXPANDED: &str = "\u{E70D}";
    pub const COLLAPSED: &str = "\u{E76C}";
    pub const COPY: &str = "\u{E8C8}";
    pub const DONE: &str = "\u{E73E}";
    pub const STOP: &str = "\u{E71A}";
    pub const LISTEN: &str = "\u{E767}";
    pub const REPORT: &str = "\u{E7C1}";
    pub const MICROPHONE: &str = "\u{E720}";
    pub const TALK: &str = "\u{E95B}";
    pub const READ: &str = "\u{E8A5}";
    pub const EDIT: &str = "\u{E70F}";
    pub const CREATE: &str = "\u{E7C3}";
    pub const RUN: &str = "\u{E756}";
    pub const SEARCH: &str = "\u{E721}";
    pub const WEB: &str = "\u{E774}";
    pub const OTHER: &str = "\u{E90F}";
    pub const BACK: &str = "\u{E72B}";
    /// Um painel que se recolhe para a direita.
    pub const TUCK: &str = "\u{EA49}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const PANE: &str = "\u{E700}";
    pub const KEY: &str = "\u{E8D7}";
    pub const BOLT: &str = "\u{E945}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const VIDEO: &str = "\u{E714}";
    pub const PDF: &str = "\u{EA90}";
    pub const PROGRAM: &str = "\u{E7B8}";
    pub const OUTSIDE: &str = "\u{E8A7}";
    pub const MAXIMIZE: &str = "\u{E740}";
    pub const RESTORE: &str = "\u{E73F}";
    /// "Aceitar", com a lista.
    pub const CHANGES: &str = "\u{E8A1}";
    pub const DONE_ALL: &str = "\u{E8FB}";
    pub const RADIO_OFF: &str = "\u{ECCA}";
    pub const RADIO_ON: &str = "\u{ECCB}";
    pub const BOX_OFF: &str = "\u{E739}";
    pub const BOX_ON: &str = "\u{E73A}";
    pub const PIN: &str = "\u{E718}";
    pub const UNPIN: &str = "\u{E77A}";
    pub const RENAME: &str = "\u{E8AC}";
    pub const DELETE: &str = "\u{E74D}";
    pub const ARCHIVE: &str = "\u{E7B8}";
    pub const UNREAD: &str = "\u{E715}";
    pub const SEEN: &str = "\u{E8C3}";
    pub const MOVE: &str = "\u{E8DE}";
    pub const TAG: &str = "\u{E8EC}";
    pub const OPEN_FOLDER: &str = "\u{E838}";
    pub const FORK: &str = "\u{F003}";
    pub const EXPORT: &str = "\u{EDE1}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const VIEW: &str = "\u{E890}";
    pub const UNDO: &str = "\u{E7A7}";
    pub const LIST: &str = "\u{EA37}";
    pub const GAUGE: &str = "\u{EC4A}";
    pub const FONT: &str = "\u{E8D2}";
    pub const CODE: &str = "\u{E943}";
    pub const THEME: &str = "\u{E790}";
    pub const SHIELD: &str = "\u{EA18}";
    pub const UPDATE: &str = "\u{E895}";
    pub const PERSON: &str = "\u{E77B}";
    pub const LIBRARY: &str = "\u{E8F1}";
    pub const STORE: &str = "\u{E719}";
    pub const INFO: &str = "\u{E946}";
    pub const ERASE: &str = "\u{E75C}";
    pub const SPEAKER: &str = "\u{E7F5}";
    pub const SEND: &str = "\u{E724}";
    pub const SHRINK: &str = RESTORE;
    pub const ERROR: &str = "\u{E783}";
    pub const WAIT: &str = "\u{E823}";
    pub const PEOPLE: &str = "\u{E716}";
    pub const NOTICE: &str = "\u{EA8F}";
}

/// Todo ícone tem 16px e ocupa uma coluna de 16, para os rótulos se alinharem.
pub fn icon(glyph: &str, color: Color) -> FontIcon {
    FontIcon::new()
        .glyph(glyph)
        .font_size(16.0)
        .width(16.0)
        .foreground(color)
}

pub fn text(content: impl AsRef<str>, size: f64, color: Color) -> TextBlock {
    TextBlock::new()
        .text(content)
        .font_family(face(family(), size))
        .font_size(size)
        .foreground(color)
        .vertical_alignment(VerticalAlignment::Center)
}

/// Texto de uma linha, cortado com reticências quando não cabe.
pub fn line(content: impl AsRef<str>, size: f64, color: Color) -> TextBlock {
    text(content, size, color)
        .text_trimming(TextTrimming::CharacterEllipsis)
        .max_lines(1)
}

pub fn mono(content: impl AsRef<str>, color: Color) -> TextBlock {
    text(content, BODY, color)
        .font_family(with_fallback(code_family()))
        .font_weight(code_weight(code_family()))
}

/// O mesmo em uma linha só, para nomes e caminhos.
pub fn code_line(content: impl AsRef<str>, color: Color) -> TextBlock {
    line(content, BODY, color)
        .font_family(with_fallback(code_family()))
        .font_weight(code_weight(code_family()))
}

/// Texto corrido, que pode ser selecionado.
pub fn prose(content: impl AsRef<str>, size: f64, color: Color) -> TextBlock {
    text(content, size, color)
        .text_wrapping(TextWrapping::Wrap)
        .is_text_selection_enabled(true)
}

/// Ícone e rótulo lado a lado, o conteúdo da maioria dos botões.
pub fn labeled(glyph: &str, name: impl AsRef<str>, color: Color) -> StackPanel {
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .children((icon(glyph, color), line(name, BODY, color)))
}

/// Botão com ícone e rótulo, que seguem a cor dele: a de destaque, a de desligado…
pub fn named_button(glyph: &str, name: impl AsRef<str>) -> Button {
    let name = name.as_ref();
    let icon = FontIcon::new().glyph(glyph).font_size(16.0).width(16.0);
    let label = TextBlock::new()
        .text(name)
        .font_family(face(family(), BODY))
        .font_size(BODY)
        .vertical_alignment(VerticalAlignment::Center);
    Button::new().automation_name(name).content(
        StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(8.0)
            .children((icon, label)),
    )
}

/// Botão discreto com texto.
pub fn quiet_button() -> Button {
    Button::new()
        .style(ButtonStyle::Subtle)
        .height(32.0)
        .padding(Thickness::xy(8.0, 0.0))
}

/// Botão só com ícone. `name` é o que leitores de tela anunciam.
pub fn icon_button(glyph: &str, name: &str, color: Color) -> Button {
    Button::new()
        .style(ButtonStyle::Subtle)
        .width(32.0)
        .height(32.0)
        .padding(0.0)
        .automation_name(name)
        .content(icon(glyph, color))
}

/// Botão da caixa de mensagem.
pub fn composer_button(glyph: &str, name: &str) -> Button {
    Button::new()
        .width(36.0)
        .height(36.0)
        .padding(0.0)
        .automation_name(name)
        .content(FontIcon::new().glyph(glyph).font_size(16.0))
}

/// Cartão padrão do Windows, o mesmo das Configurações dele.
pub fn card() -> Border {
    Border::new()
        .background(ThemeBrush::CardBackground)
        .border_brush(ThemeBrush::CardStroke)
        .border_thickness(1.0)
        .corner_radius(CORNER)
}

/// Título de um grupo dentro da página.
pub fn group(title: impl AsRef<str>, above: f64) -> TextBlock {
    TextBlock::new()
        .text(title)
        .font_family(face(family(), BODY))
        .font_size(BODY)
        .font_weight(FontWeight::SEMI_BOLD)
        .margin(Thickness::new(0.0, above, 0.0, 0.0))
        .automation_heading_level(AutomationHeadingLevel::Level2)
}

/// Chave de ligar, sem o espaço que o WinUI guarda à direita para um rótulo.
pub fn switch(name: &str, on: bool) -> ToggleSwitch {
    ToggleSwitch::new()
        .automation_name(name)
        .is_on(on)
        .on_content("")
        .off_content("")
        .min_width(0.0)
        .margin(Thickness::new(0.0, 0.0, -12.0, 0.0))
}

/// Altura de uma linha de lista: o nome e uma linha de descrição.
pub const ROW: f64 = 56.0;

/// Linha clicável de lista.
pub fn row(name: &str, on_click: Callback<()>, content: Grid) -> Button {
    Button::new()
        .style(ButtonStyle::Subtle)
        .height(ROW)
        // Com o contorno de 1 px do botão, o texto começa a 8 da borda.
        .padding(Thickness::xy(7.0, 0.0))
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .horizontal_content_alignment(HorizontalAlignment::Stretch)
        .automation_name(name)
        .on_click(on_click)
        .content(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_fonts_fall_back_to_the_default() {
        assert_eq!(FONTS[index(&FONTS, "Georgia")], "Georgia");
        assert_eq!(FONTS[index(&FONTS, "")], WINDOWS);
        assert_eq!(
            CODE_FONTS[index(&CODE_FONTS, "Letra que não existe")],
            "Cascadia Mono"
        );
        assert_eq!(face(WINDOWS, BODY), "Segoe UI Variable Text");
        assert_eq!(face(WINDOWS, TITLE), "Segoe UI Variable Display");
        assert_eq!(face(WINDOWS, CAPTION), "Segoe UI Variable Small");
        assert_eq!(face("Georgia", 28.0), "Georgia");
    }
}
