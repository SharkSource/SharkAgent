//! Ajustes: aparência e provedores.

use super::theme::{
    BODY, CAPTION, CODE_FONTS, CORNER, FONTS, MARGIN, PAGE, Palette, card, code_family, face, family, glyph,
    group, icon, icon_button, line, switch, text, with_fallback,
};
use super::{Chat, Message};
use crate::protocol::Provider;
use crate::settings::{Settings, Theme};
use crate::state::{Dialog, ProviderForm, State};
use std::rc::Rc;
use windows_reactor::*;

/// Nome, "type" e endereço dos provedores oferecidos em "Adicionar".
const TEMPLATES: [(&str, &str, &str); 10] = [
    ("Claude", "claude-code", ""),
    ("OpenAI", "openai", ""),
    ("Gemini", "google", ""),
    ("OpenRouter", "openai-compatible", "https://openrouter.ai/api/v1"),
    ("Groq", "openai-compatible", "https://api.groq.com/openai/v1"),
    ("DeepSeek", "openai-compatible", "https://api.deepseek.com/v1"),
    ("Mistral", "openai-compatible", "https://api.mistral.ai/v1"),
    ("Ollama", "openai-compatible", "http://localhost:11434/v1"),
    ("LM Studio", "openai-compatible", "http://localhost:1234/v1"),
    ("Outro compatível com a OpenAI", "openai-compatible", ""),
];

pub fn new_provider(template: usize) -> Option<ProviderForm> {
    let (name, kind, base_url) = TEMPLATES.get(template)?;
    let other = template + 1 == TEMPLATES.len();
    Some(ProviderForm {
        id: None,
        kind: (*kind).to_owned(),
        name: if other { String::new() } else { (*name).to_owned() },
        base_url: (*base_url).to_owned(),
        key: String::new(),
        has_key: false,
    })
}

pub fn edit_provider(provider: &Provider) -> ProviderForm {
    ProviderForm {
        id: Some(provider.id.clone()),
        kind: provider.kind.clone(),
        name: provider.name.clone(),
        base_url: provider.base_url.clone(),
        key: String::new(),
        has_key: provider.has_key,
    }
}

/// Ações do grupo: verificar os provedores e adicionar um.
fn actions(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    let templates = TEMPLATES
        .iter()
        .enumerate()
        .map(|(index, (name, ..))| MenuItem::item(index.to_string(), *name));
    let add = Button::new()
        .automation_name("Adicionar provedor")
        .content("Adicionar")
        .menu(Menu::new(
            templates,
            context.callback(|key: Key| {
                Message::AddProvider(key.as_str().and_then(|key| key.parse().ok()).unwrap_or_default())
            }),
        ));
    vec![
        keyed(
            "ring",
            ProgressRing::new()
                .width(16.0)
                .height(16.0)
                .is_active(state.loading_providers),
        ),
        keyed(
            "refresh",
            icon_button(glyph::REFRESH, "Verificar de novo", palette.primary)
                .is_enabled(!state.loading_providers)
                .on_click(context.message(Message::Refresh))
                .tooltip("Verificar de novo"),
        ),
        keyed("add", add),
    ]
}

/// Quanto a voz pode falar mais rápido, em porcentagem.
pub const SPEEDUPS: [u32; 4] = [0, 10, 20, 30];

/// `open_fonts` diz se os modelos de letra e os de letra do código estão à mostra.
pub fn view(
    state: &State,
    settings: &Settings,
    open_fonts: [bool; 2],
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> Grid {
    let expander = |index: usize| {
        Expander::new()
            .is_expanded(open_fonts[index])
            .on_is_expanded_changed(context.callback(move |open: bool| Message::ShowFonts(index, open)))
    };
    let theme_index = [Theme::System, Theme::Light, Theme::Dark]
        .iter()
        .position(|option| *option == settings.theme);
    let choose_theme = ComboBox::new()
        .width(208.0)
        .automation_name("Tema")
        .items_source(["Usar o do Windows", "Claro", "Escuro"])
        .selected_index(theme_index)
        .on_selection_changed(context.callback(Message::Theme));
    let mut rows = vec![keyed("appearance", group("Aparência", 0.0))];
    rows.push(keyed(
        "theme",
        setting(
            palette,
            "Tema",
            "Claro, escuro ou o mesmo do Windows",
            choose_theme,
        ),
    ));
    rows.push(keyed(
        "font",
        fonts(
            expander(0),
            palette,
            "Letra",
            "Vale para o aplicativo inteiro, menos os trechos de código",
            "Corrigi o cálculo: 12 de 108 (Il1 O0)",
            FONTS.map(|font| (font, face(font, BODY).to_owned(), font == family())),
            |index| context.message(Message::Font(index)),
        ),
    ));
    rows.push(keyed(
        "code-font",
        fonts(
            expander(1),
            palette,
            "Letra do código",
            "Trechos de código, comandos e alterações de arquivos",
            "if total != 108 { return Il1O0; }",
            CODE_FONTS.map(|font| (font, with_fallback(font), font == code_family())),
            |index| context.message(Message::CodeFont(index)),
        ),
    ));
    rows.push(keyed(
        "providers",
        Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(16.0)
            .margin(Thickness::new(0.0, 24.0, 0.0, 4.0))
            .children((
                StackPanel::new().children((
                    group("Provedores", 0.0),
                    text(
                        "As chaves ficam só neste computador e nunca aparecem em conversas ou logs",
                        CAPTION,
                        palette.secondary,
                    )
                    .text_wrapping(TextWrapping::Wrap),
                )),
                StackPanel::new()
                    .grid_column(1)
                    .orientation(Orientation::Horizontal)
                    .vertical_alignment(VerticalAlignment::Center)
                    .spacing(8.0)
                    .keyed_children(actions(state, palette, context)),
            )),
    ));
    let providers = state.providers.iter();
    rows.extend(providers.map(|provider| {
        keyed(
            format!("provider:{}", provider.id),
            provider_card(provider, palette, context),
        )
    }));
    rows.push(keyed("voice", group("Voz", 24.0)));
    let read_aloud = switch("Ler respostas em voz alta", state.read_aloud)
        .is_enabled(state.has_voice)
        .on_toggled(context.callback(Message::ReadAloud));
    let about = if state.has_voice {
        "Lê cada resposta enquanto ela é escrita, menos os trechos de código. O texto não sai deste computador"
    } else {
        "O modelo de voz não está na pasta voice, ao lado do providers.json"
    };
    rows.push(keyed(
        "read-aloud",
        setting(palette, "Ler respostas em voz alta", about, read_aloud),
    ));
    let speedup = ComboBox::new()
        .width(208.0)
        .automation_name("Velocidade da voz")
        .is_enabled(state.has_voice)
        .items_source(["Normal", "10% mais rápida", "20% mais rápida", "30% mais rápida"])
        .selected_index(
            SPEEDUPS
                .iter()
                .position(|speedup| *speedup == settings.voice_speedup),
        )
        .on_selection_changed(context.callback(Message::VoiceSpeedup));
    rows.push(keyed(
        "voice-speed",
        setting(
            palette,
            "Velocidade da voz",
            "Vale a partir da próxima leitura",
            speedup,
        ),
    ));
    Grid::new().children((ScrollView::new().content(
        StackPanel::new()
            .spacing(4.0)
            .max_width(PAGE)
            .margin(Thickness::new(MARGIN, 0.0, MARGIN, 24.0))
            .keyed_children(rows),
    ),))
}

/// Cartão com a letra em uso, que abre os modelos, cada um mostrado nele mesmo.
/// Cada letra vem com o nome, a família a usar e se é a escolhida.
fn fonts<const COUNT: usize>(
    expander: Expander,
    palette: &Palette,
    title: &str,
    description: &str,
    sample: &str,
    fonts: [(&'static str, String, bool); COUNT],
    choose: impl Fn(usize) -> Callback<()>,
) -> Expander {
    const COLUMNS: usize = 2;
    let current = fonts.iter().find(|(.., selected)| *selected);
    let current =
        current.map(|(name, font, _)| keyed(*name, line(*name, BODY, palette.secondary).font_family(font)));
    let models = fonts
        .into_iter()
        .enumerate()
        .map(|(index, (name, font, selected))| {
            let mark = if selected { ", selecionada" } else { "" };
            let check = selected.then(|| keyed("check", icon(glyph::DONE, palette.primary)));
            let model = Button::new()
                .style(ButtonStyle::Subtle)
                .padding(Thickness::xy(12.0, 8.0))
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .horizontal_content_alignment(HorizontalAlignment::Stretch)
                .automation_name(format!("{title} {name}{mark}"))
                .on_click(choose(index))
                .content(
                    Grid::new()
                        .columns([GridLength::STAR, GridLength::Auto])
                        .column_spacing(8.0)
                        .children((
                            StackPanel::new().spacing(2.0).children((
                                line(name, BODY, palette.primary)
                                    .font_family(&font)
                                    .font_weight(FontWeight::SEMI_BOLD),
                                line(sample, BODY, palette.primary).font_family(&font),
                            )),
                            Grid::new().grid_column(1).keyed_children(check),
                        )),
                );
            let model = Border::new()
                .grid_row((index / COLUMNS) as i32)
                .grid_column((index % COLUMNS) as i32)
                .background(if selected {
                    palette.raised
                } else {
                    Color::transparent()
                })
                .corner_radius(CORNER)
                .content(model);
            keyed(name, model)
        });
    let models = Grid::new()
        .columns([GridLength::STAR; COLUMNS])
        .rows(vec![GridLength::Auto; COUNT.div_ceil(COLUMNS)])
        .column_spacing(4.0)
        .row_spacing(4.0)
        // O texto dos modelos alinha com o título do cartão.
        .margin(Thickness::new(-12.0, 0.0, -12.0, 0.0))
        .keyed_children(models);
    let current = Grid::new().keyed_children(current);
    expander
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .horizontal_content_alignment(HorizontalAlignment::Stretch)
        .automation_name(title)
        .header(described(palette, title, description, current).min_height(66.0))
        .content(models)
}

/// Cartão com título e descrição à esquerda e os controles à direita.
fn setting(palette: &Palette, title: &str, description: &str, control: impl Into<View>) -> Border {
    card()
        .min_height(68.0)
        .padding(Thickness::xy(16.0, 12.0))
        .content(
            described(palette, title, description, control).vertical_alignment(VerticalAlignment::Center),
        )
}

fn described(palette: &Palette, title: &str, description: &str, control: impl Into<View>) -> Grid {
    Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(16.0)
        .children((
            StackPanel::new()
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    text(title, BODY, palette.primary),
                    text(description, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap),
                )),
            Border::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .content(control),
        ))
}

fn provider_card(provider: &Provider, palette: &Palette, context: &ViewContext<Chat>) -> Border {
    let (status, color) = match (&provider.problem, provider.models.len()) {
        (Some(_), _) => ("Indisponível".to_owned(), palette.removed),
        (None, 1) => ("1 modelo".to_owned(), palette.secondary),
        (None, count) => (format!("{count} modelos"), palette.secondary),
    };
    let source = match provider.kind.as_str() {
        "claude-code" => "Pelo Claude Code instalado neste computador",
        "openai" => "API da OpenAI",
        "google" => "API do Google",
        _ => &provider.base_url,
    };
    // O motivo toma o lugar da descrição: é o que o usuário precisa resolver.
    let description = match &provider.problem {
        Some(reason) => capitalize(reason),
        None => source.to_owned(),
    };
    let (edit, id, name) = (provider.id.clone(), provider.id.clone(), provider.name.clone());
    let menu = Menu::new(
        [MenuItem::item("remove", "Remover")],
        context.callback(move |_: Key| Message::AskRemoveProvider(id.clone(), name.clone())),
    );
    let controls = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .children((
            text(status, CAPTION, color).margin(Thickness::new(0.0, 0.0, 8.0, 0.0)),
            Button::new()
                .content("Configurar")
                .automation_name(format!("Configurar {}", provider.name))
                .on_click(context.message(Message::EditProvider(edit))),
            icon_button(
                glyph::MORE,
                &format!("Opções de {}", provider.name),
                palette.primary,
            )
            .menu(menu),
        ));
    setting(palette, &provider.name, &description, controls)
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// O diálogo da janela. Existe sempre, fechado quando não há o que perguntar.
pub fn dialog(dialog: Option<&Dialog>, palette: &Palette, context: &ViewContext<Chat>) -> ContentDialog {
    let base = ContentDialog::new()
        .is_open(dialog.is_some())
        .close_button_text("Cancelar")
        .default_button(ContentDialogButton::Primary)
        .on_closed(context.callback(Message::DialogClosed));
    let explain = |content: String| {
        text(content, BODY, palette.primary)
            .text_wrapping(TextWrapping::Wrap)
            .max_width(440.0)
    };
    match dialog {
        None => base.content(""),
        Some(Dialog::Delete { title, .. }) => base
            .title("Excluir conversa?")
            .primary_button_text("Excluir")
            .is_primary_button_enabled(true)
            .content(explain(format!(
                "\"{title}\" será apagada deste computador. Não dá para desfazer."
            ))),
        Some(Dialog::RemoveProvider { name, .. }) => base
            .title("Remover provedor?")
            .primary_button_text("Remover")
            .is_primary_button_enabled(true)
            .content(explain(format!(
                "{name} e a chave salva serão removidos. As conversas feitas com ele continuam legíveis, mas não poderão ser continuadas."
            ))),
        Some(Dialog::Import(form)) => base
            .title("Importar do Claude Code")
            .primary_button_text("Importar")
            .is_primary_button_enabled(form.has_choice())
            .content(super::library::import_form(form, palette, context)),
        Some(Dialog::RemoveSkill(name)) => base
            .title("Remover skill?")
            .primary_button_text("Remover")
            .is_primary_button_enabled(true)
            .content(explain(format!(
                "A cópia de \"{name}\" na biblioteca do SharkAgent será apagada. O original no Claude Code não muda."
            ))),
        Some(Dialog::RemovePlugin { name, .. }) => base
            .title("Remover plugin?")
            .primary_button_text("Remover")
            .is_primary_button_enabled(true)
            .content(explain(format!(
                "A cópia de \"{name}\" na biblioteca do SharkAgent será apagada, com as skills, os agentes e os servidores dele. O original no Claude Code não muda."
            ))),
        Some(Dialog::Rename { title, .. }) => base
            .title("Renomear conversa")
            .primary_button_text("Salvar")
            .is_primary_button_enabled(!title.trim().is_empty())
            .content(
                TextBox::new()
                    .automation_name("Nome da conversa")
                    .text(title)
                    .width(400.0)
                    .on_text_changed(context.callback(|text: Rc<str>| Message::FormName(text.to_string()))),
            ),
        Some(Dialog::Provider(form)) => {
            let title = match &form.id {
                Some(_) => format!("Configurar {}", form.name),
                None => "Adicionar provedor".to_owned(),
            };
            base.title(title)
                .primary_button_text("Salvar")
                .is_primary_button_enabled(form.is_valid())
                .content(provider_form(form, palette, context))
        }
    }
}

fn provider_form(form: &ProviderForm, palette: &Palette, context: &ViewContext<Chat>) -> StackPanel {
    let mut fields = vec![keyed(
        "name",
        TextBox::new()
            .automation_name("Nome do provedor")
            .header("Nome")
            .text(&form.name)
            .on_text_changed(context.callback(|text: Rc<str>| Message::FormName(text.to_string()))),
    )];
    if form.has_url() {
        fields.push(keyed(
            "url",
            TextBox::new()
                .automation_name("Endereço da API")
                .header("Endereço da API")
                .placeholder_text("https://servidor/v1")
                .text(&form.base_url)
                .on_text_changed(context.callback(|text: Rc<str>| Message::FormUrl(text.to_string()))),
        ));
    }
    let placeholder = if form.has_key {
        "Chave salva; digite outra para trocar"
    } else {
        "Cole a chave aqui"
    };
    fields.push(keyed(
        "key",
        PasswordBox::new()
            .automation_name("Chave de API")
            .header("Chave de API")
            .placeholder_text(placeholder)
            .password(&form.key)
            .on_password_changed(context.callback(|text: Rc<str>| Message::FormKey(text.to_string()))),
    ));
    let hint = match form.kind.as_str() {
        "claude-code" => "Opcional: sem chave, vale o login já feito no Claude Code.",
        "openai" => "Crie uma em platform.openai.com, em API keys.",
        "google" => "Crie uma em aistudio.google.com, em Get API key.",
        _ => "Servidores locais, como Ollama e LM Studio, não precisam de chave.",
    };
    fields.push(keyed(
        "hint",
        text(hint, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap),
    ));
    StackPanel::new()
        .spacing(16.0)
        .width(440.0)
        .keyed_children(fields)
}
