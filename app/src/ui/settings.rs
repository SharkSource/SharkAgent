//! Ajustes: a barra de seções, as seções geral e da conta e os diálogos da janela.

use super::theme::{
    BODY, CAPTION, CODE_FONTS, CORNER, FONTS, MARGIN, PAGE, Palette, card, code_family, code_weight, face,
    family, glyph, group, icon, icon_button, line, named_button, switch, text, with_fallback,
};
use super::{Chat, Message};
use crate::agent::servers::ServerForm;
use crate::protocol::{Extension, Scope};
use crate::settings::{Settings, Theme};
use crate::state::{Dialog, Page, State, folder_name};
use crate::update;
use crate::voice::Speaker;
use std::rc::Rc;
use windows_reactor::*;

/// Ação da seção: perguntar de novo ao Claude Code.
pub fn account_actions(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Vec<KeyedView> {
    vec![
        keyed(
            "ring",
            ProgressRing::new()
                .width(16.0)
                .height(16.0)
                .is_active(state.checking),
        ),
        keyed(
            "refresh",
            icon_button(glyph::REFRESH, "Verificar de novo", palette.primary)
                .is_enabled(!state.checking)
                .on_click(context.message(Message::Refresh))
                .tooltip("Verificar de novo"),
        ),
    ]
}

/// O que as seções ocupam com os ícones, e só com os nomes.
const SECTIONS_WIDTH: f64 = 740.0;
const NAMES_WIDTH: f64 = 548.0;

/// Leva às seções dos ajustes; as que mudam o Claude Code estão em `extensions` e em `rules`.
/// Sem espaço, como com o Visor aberto, ficam só os nomes, ou uma lista deles.
pub fn sections(page: &Page, room: f64, context: &ViewContext<Chat>) -> KeyedView {
    if room < NAMES_WIDTH {
        let choose = |index: Option<usize>| {
            let name = index.and_then(|index| Page::SECTIONS.get(index));
            Message::Section(name.map(|(_, name)| (*name).to_owned()))
        };
        let list = ComboBox::new()
            .automation_name("Seções dos ajustes")
            .margin(Thickness::new(MARGIN, 0.0, MARGIN, 12.0))
            .items_source(Page::SECTIONS.map(|(_, name)| name))
            .selected_index(Page::SECTIONS.iter().position(|(section, _)| section == page))
            .on_selection_changed(context.callback(choose));
        return keyed("listed-sections", list);
    }
    let icons = room >= SECTIONS_WIDTH;
    let items = Page::SECTIONS.iter().map(|(section, name)| {
        let item = SelectorBarItem::new().text(name).is_selected(section == page);
        let glyph = match section {
            Page::Account => glyph::PERSON,
            Page::Skills => glyph::LIBRARY,
            Page::Plugins => glyph::PLUGIN,
            Page::Agents => glyph::AGENT,
            Page::Servers => glyph::SERVER,
            Page::Rules => glyph::SHIELD,
            Page::Memory => glyph::READ,
            _ => glyph::SETTINGS,
        };
        keyed(*name, if icons { item.icon(Icon::font(glyph)) } else { item })
    });
    let choose = |name: Option<Rc<str>>| Message::Section(name.map(|name| name.to_string()));
    let bar = SelectorBar::new()
        .automation_name("Seções dos ajustes")
        .horizontal_alignment(HorizontalAlignment::Left)
        // O texto da primeira alinha com o título da página.
        .margin(Thickness::new(-12.0, 0.0, 0.0, 0.0))
        .keyed_items(items)
        .on_selected_text_changed(context.callback(choose));
    let bar = Border::new()
        .max_width(PAGE)
        .margin(Thickness::new(MARGIN, 0.0, MARGIN, 12.0))
        .content(bar);
    keyed(if icons { "sections" } else { "short-sections" }, bar)
}

/// Quanto a voz pode falar mais rápido, em porcentagem.
pub const SPEEDUPS: [u32; 4] = [0, 10, 20, 30];

/// O que a lista de saídas de som mostra, e a escolhida nela. A escolhida continua na lista
/// desconectada.
fn speaker_options(
    speakers: &[Speaker],
    chosen: Option<&Speaker>,
) -> (Vec<(String, Option<Speaker>)>, usize) {
    let mut options = vec![("Usar a do Windows".to_owned(), None)];
    options.extend(
        speakers
            .iter()
            .map(|speaker| (speaker.name.clone(), Some(speaker.clone()))),
    );
    let Some(chosen) = chosen else { return (options, 0) };
    let index = match speakers.iter().position(|speaker| speaker.id == chosen.id) {
        Some(index) => index + 1,
        None => {
            options.push((format!("{} (desconectada)", chosen.name), Some(chosen.clone())));
            options.len() - 1
        }
    };
    (options, index)
}

/// `open_fonts` diz se os modelos de letra e os de letra do código estão à mostra.
pub fn view(
    state: &State,
    settings: &Settings,
    open_fonts: [bool; 2],
    speakers: &[Speaker],
    news: &update::State,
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
            glyph::THEME,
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
            (glyph::FONT, "Letra"),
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
            (glyph::CODE, "Letra do código"),
            "Trechos de código, comandos e alterações de arquivos",
            "if total != 108 { return Il1O0; }",
            CODE_FONTS.map(|font| (font, with_fallback(font), font == code_family())),
            |index| context.message(Message::CodeFont(index)),
        ),
    ));
    rows.push(keyed("voice", group("Voz", 24.0)));
    let read_aloud = switch("Ler respostas em voz alta", state.read_aloud)
        .is_enabled(state.has_voice)
        .on_toggled(context.callback(Message::ReadAloud));
    let about = if state.has_voice {
        "Lê cada resposta enquanto ela é escrita, menos os trechos de código. O texto não sai deste computador"
    } else {
        "O modelo não está neste computador. Para baixá-lo, abra o instalador de novo e marque \"Voz e ditado\""
    };
    rows.push(keyed(
        "read-aloud",
        setting(
            palette,
            glyph::LISTEN,
            "Ler respostas em voz alta",
            about,
            read_aloud,
        ),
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
            glyph::GAUGE,
            "Velocidade da voz",
            "Vale a partir da próxima leitura",
            speedup,
        ),
    ));
    let (options, current) = speaker_options(speakers, settings.speaker.as_ref());
    let names: Vec<String> = options.iter().map(|(name, _)| name.clone()).collect();
    // Outra lista é outro controle: o do Windows perde a opção marcada quando as opções mudam.
    let key = format!("speaker:{}", names.join("|"));
    let choose = move |index: Option<usize>| match index {
        // Também avisa quando é o app que muda a opção.
        Some(index) if index != current && index < options.len() => {
            Message::Speaker(options[index].1.clone())
        }
        _ => Message::Nothing,
    };
    let speaker = ComboBox::new()
        .width(280.0)
        .automation_name("Saída de som")
        .is_enabled(state.has_voice)
        .items_source(names)
        .selected_index(current)
        .on_selection_changed(context.callback(choose));
    rows.push(keyed(
        key,
        setting(
            palette,
            glyph::SPEAKER,
            "Saída de som",
            "Vale a partir da próxima leitura. Com ela desconectada, a voz sai pela do Windows",
            speaker,
        ),
    ));
    rows.push(keyed("notices", group("Avisos", 24.0)));
    let notices =
        switch("Avisos do Windows", !settings.notices_off).on_toggled(context.callback(Message::Notices));
    let about = if state.notices_blocked {
        "O Windows não os mostra. Ligue as notificações nas Configurações dele, em Sistema › Notificações"
    } else {
        "Com a janela fora de foco, avisa quando uma resposta termina ou espera a sua decisão. O aviso só tem o nome da conversa"
    };
    rows.push(keyed(
        "windows-notices",
        setting(palette, glyph::NOTICE, "Avisos do Windows", about, notices),
    ));
    rows.push(keyed("permissions", group("Permissões", 24.0)));
    let unasked = switch("Mostrar o modo Sem perguntas", settings.bypass_allowed)
        .on_toggled(context.callback(Message::AllowUnasked));
    rows.push(keyed(
        "unasked",
        setting(
            palette,
            glyph::SHIELD, "Mostrar o modo \"Sem perguntas\"",
            "Nele o Claude altera arquivos e roda qualquer comando sem avisar. Use só em uma pasta que você possa perder",
            unasked,
        ),
    ));
    rows.push(keyed("viewer", group("Visor", 24.0)));
    let clear = named_button(glyph::ERASE, "Limpar")
        .automation_name("Limpar dados do Visor")
        .on_click(context.message(Message::ClearViewer));
    rows.push(keyed(
        "clear-viewer",
        setting(
            palette,
            glyph::ERASE, "Limpar dados do Visor",
            "Apaga o que os sites abertos nele guardaram, como cookies e cópias de páginas. O navegador não muda",
            clear,
        ),
    ));
    if !state.extensions.old.is_empty() {
        rows.push(keyed("old-title", group("Versão anterior", 24.0)));
        rows.push(keyed("old", super::old::row(palette, context)));
    }
    rows.push(keyed("version", group("Versão", 24.0)));
    let alone = switch(
        "Atualizar sozinho",
        !settings.updates_off && update::is_installed(),
    )
    .is_enabled(update::is_installed())
    .on_toggled(context.callback(Message::AutoUpdate));
    if !update::is_from_store() {
        rows.push(keyed(
            "auto-update",
            setting(
                palette,
                glyph::UPDATE,
                "Atualizar sozinho",
                update::explanation(),
                alone,
            ),
        ));
    }
    let check = named_button(glyph::UPDATE, news.button())
        .is_enabled(!news.is_busy())
        .on_click(context.message(Message::Update));
    let about = news
        .text()
        .unwrap_or_else(|| "Instalada neste computador".to_owned());
    rows.push(keyed(
        "update",
        setting(
            palette,
            glyph::INFO,
            &format!("SharkAgent {}", update::CURRENT),
            &about,
            check,
        ),
    ));
    cards(rows)
}

/// A seção da conta: quem entrou, o Claude Code e a chave de API, que é opcional.
pub fn account(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> Grid {
    let account = &state.account;
    let mut rows = Vec::new();
    // O que falta já está em cada linha; aqui, só o que nenhuma delas diz.
    let unexplained = state.setup.is_some() && state.lacking().is_none();
    if let Some(problem) = account.problem.as_ref().filter(|_| unexplained) {
        let bar = InfoBar::new()
            .severity(InfoBarSeverity::Error)
            .is_open(true)
            .is_closable(false)
            .margin(Thickness::new(0.0, 0.0, 0.0, 8.0))
            .message(capitalize(problem));
        rows.push(keyed("problem", bar));
    }
    rows.extend(super::setup::rows(state, palette, context));
    let (about, change) = if account.has_key {
        (
            "Salva só neste computador. O uso é cobrado por ela, e não pelo plano",
            "Trocar",
        )
    } else {
        ("Opcional. Sem ela, vale a conta do Claude Code", "Adicionar")
    };
    let change = named_button(if account.has_key { glyph::EDIT } else { glyph::ADD }, change)
        .automation_name(format!("{change} chave de API"))
        .on_click(context.message(Message::EditKey));
    let remove = account.has_key.then(|| {
        let remove = named_button(glyph::DELETE, "Remover")
            .automation_name("Remover chave de API")
            .on_click(context.message(Message::AskRemoveKey));
        keyed("remove", remove)
    });
    let controls = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .spacing(8.0)
        .keyed_children([keyed("change", change)].into_iter().chain(remove));
    rows.push(keyed(
        "key",
        setting(palette, glyph::KEY, "Chave de API", about, controls),
    ));
    cards(rows)
}

pub(super) fn cards(rows: Vec<KeyedView>) -> Grid {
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
    (glyph, title): (&str, &str),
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
                                line(sample, BODY, palette.primary)
                                    .font_family(&font)
                                    .font_weight(code_weight(&font)),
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
        .header(described(palette, glyph, title, description, current).min_height(66.0))
        .content(models)
}

/// Cartão com título e descrição à esquerda e os controles à direita.
pub(super) fn setting(
    palette: &Palette,
    glyph: &str,
    title: &str,
    description: &str,
    control: impl Into<View>,
) -> Border {
    card()
        .min_height(68.0)
        .padding(Thickness::xy(16.0, 12.0))
        .content(
            described(palette, glyph, title, description, control)
                .vertical_alignment(VerticalAlignment::Center),
        )
}

fn described(
    palette: &Palette,
    glyph: &str,
    title: &str,
    description: &str,
    control: impl Into<View>,
) -> Grid {
    Grid::new()
        .columns([GridLength::Pixel(16.0), GridLength::STAR, GridLength::Auto])
        .column_spacing(16.0)
        .children((
            icon(glyph, palette.primary).vertical_alignment(VerticalAlignment::Center),
            StackPanel::new()
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    text(title, BODY, palette.primary),
                    text(description, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap),
                )),
            Border::new()
                .grid_column(2)
                .vertical_alignment(VerticalAlignment::Center)
                .content(control),
        ))
}

pub fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// O diálogo da janela. Existe sempre, fechado quando não há o que perguntar.
pub fn dialog(state: &State, palette: &Palette, context: &ViewContext<Chat>) -> ContentDialog {
    let dialog = state.dialog.as_ref();
    let base = ContentDialog::new()
        .is_open(dialog.is_some())
        .close_button_text("Cancelar")
        // Enter não pode apagar nada por engano.
        .default_button(if dialog.is_some_and(Dialog::is_final) {
            ContentDialogButton::Close
        } else {
            ContentDialogButton::Primary
        })
        .on_closed(context.callback(Message::DialogClosed));
    let explain = |content: String| {
        text(content, BODY, palette.primary)
            .text_wrapping(TextWrapping::Wrap)
            .max_width(440.0)
    };
    match dialog {
        None => base.content(""),
        Some(Dialog::Delete { title, copy, .. }) => base
            .title("Apagar conversa?")
            .primary_button_text("Apagar")
            .is_primary_button_enabled(true)
            .content(explain(format!(
                "\"{title}\" será apagada deste computador, também do Claude Code. Não dá para desfazer.{}",
                if *copy {
                    " A cópia separada do projeto também é apagada, a não ser que haja nela alterações fora de um commit."
                } else {
                    ""
                }
            ))),
        Some(Dialog::DeleteProject {
            name, conversations, ..
        }) => base
            .title("Apagar projeto?")
            .primary_button_text("Apagar")
            .is_primary_button_enabled(true)
            .content(explain(match conversations {
                0 => format!("\"{name}\" sai da lista. Os arquivos da pasta não mudam."),
                1 => format!(
                    "A conversa de \"{name}\" será apagada deste computador, também do Claude Code. Não dá para desfazer. Os arquivos da pasta não mudam."
                ),
                count => format!(
                    "As {count} conversas de \"{name}\" serão apagadas deste computador, também do Claude Code. Não dá para desfazer. Os arquivos da pasta não mudam."
                ),
            })),
        Some(Dialog::Back(back)) => base
            .title("Voltar até aqui")
            .primary_button_text("Voltar")
            .is_primary_button_enabled(back.can_go())
            .content(super::changes::back_form(back, palette, context)),
        Some(Dialog::Context) => base
            .title("Uso")
            .primary_button_text("Compactar agora")
            .is_primary_button_enabled(state.current().is_some_and(|current| !current.entries.is_empty()))
            .close_button_text("Fechar")
            .default_button(ContentDialogButton::Close)
            .content(super::chat::usage_panel(state, true, palette, context)),
        Some(Dialog::RemoveKey) => base
            .title("Remover chave de API?")
            .primary_button_text("Remover")
            .is_primary_button_enabled(true)
            .content(explain(
                "A chave salva será apagada deste computador. Passa a valer a conta do Claude Code.".to_owned(),
            )),
        Some(Dialog::Install) => base
            .title("Instalar o Claude Code?")
            .primary_button_text("Instalar")
            .is_primary_button_enabled(true)
            .content(super::setup::install_form(palette)),
        Some(Dialog::Remove { change, name }) => {
            let (title, act, what) = removal(change, name);
            base.title(title)
                .primary_button_text(act)
                .is_primary_button_enabled(true)
                .content(explain(what))
        }
        Some(Dialog::Plugin { plugin, arrived }) => {
            let title = if *arrived {
                format!("{} foi instalado", plugin.name)
            } else {
                plugin.name.clone()
            };
            let base = if plugin.on || plugin.scope == Scope::Other {
                base.default_button(ContentDialogButton::Close)
            } else {
                base.primary_button_text("Ligar").is_primary_button_enabled(true)
            };
            base.title(title)
                .close_button_text(if *arrived { "Deixar desligado" } else { "Fechar" })
                .default_button(ContentDialogButton::Close)
                .content(super::extensions::plugin_details(plugin, *arrived, palette))
        }
        Some(Dialog::Store(source)) => base
            .title("Adicionar loja de plugins")
            .primary_button_text("Adicionar")
            .is_primary_button_enabled(!source.trim().is_empty())
            .content(
                StackPanel::new().spacing(16.0).width(440.0).children((
                    TextBox::new()
                        .automation_name("Endereço da loja")
                        .header("Repositório, endereço ou pasta")
                        .placeholder_text("dono/repositório")
                        .text(source)
                        .on_text_changed(
                            context.callback(|text: Rc<str>| Message::FormName(text.to_string())),
                        ),
                    text(
                        "O Claude Code baixa a lista da loja. Nenhum plugin dela é instalado sem você pedir",
                        CAPTION,
                        palette.secondary,
                    )
                    .text_wrapping(TextWrapping::Wrap),
                )),
            ),
        Some(Dialog::Server(form)) => {
            let title = match &form.old {
                Some(name) => format!("Editar {name}"),
                None => "Adicionar servidor MCP".to_owned(),
            };
            let folder = if state.trusts_work_dir() { &state.work_dir } else { "" };
            base.title(title)
                .primary_button_text("Salvar")
                .is_primary_button_enabled(form.problem().is_none())
                .content(server_form(form, folder, palette, context))
        }
        Some(Dialog::Rule(form)) => base
            .title(if form.old.is_some() { "Editar regra" } else { "Adicionar regra" })
            .primary_button_text("Salvar")
            .is_primary_button_enabled(state.rule_problem(form).is_none())
            .content(super::rules::rule_form(form, state, palette, context)),
        Some(Dialog::Folder(extra)) => base
            .title("Adicionar pasta extra")
            .primary_button_text("Adicionar")
            .is_primary_button_enabled(true)
            .content(super::rules::folder_form(extra, state, palette, context)),
        Some(Dialog::Discard { name, .. }) => {
            let open = state.writing.as_ref().map_or("", |writing| &writing.name);
            base.title("Descartar as mudanças?")
                .primary_button_text("Descartar")
                .is_primary_button_enabled(true)
                .content(explain(format!(
                    "O que você escreveu em {open} não foi salvo. Para abrir {name}, isso se perde."
                )))
        }
        Some(Dialog::Rename { title, .. }) => base
            .title("Mudar o nome")
            .primary_button_text("Salvar")
            .is_primary_button_enabled(!title.trim().is_empty())
            .content(
                TextBox::new()
                    .automation_name("Nome")
                    .text(title)
                    .width(400.0)
                    .on_text_changed(context.callback(|text: Rc<str>| Message::FormName(text.to_string()))),
            ),
        Some(Dialog::Section { name, .. }) => base
            .title("Nova seção")
            .primary_button_text("Criar")
            .is_primary_button_enabled(!name.trim().is_empty())
            .content(
                TextBox::new()
                    .automation_name("Nome da seção")
                    .text(name)
                    .width(400.0)
                    .on_text_changed(context.callback(|text: Rc<str>| Message::FormName(text.to_string()))),
            ),
        Some(Dialog::Key(key)) => base
            .title("Chave de API")
            .primary_button_text("Salvar")
            .is_primary_button_enabled(!key.trim().is_empty())
            .content(key_form(key, palette, context)),
    }
}

/// O título, o botão e a explicação de uma remoção.
fn removal(change: &Extension, name: &str) -> (&'static str, &'static str, String) {
    match change {
        Extension::RemoveSkill(_) => (
            "Apagar skill?",
            "Apagar",
            format!("A pasta de \"{name}\" será apagada das skills do Claude Code. Não dá para desfazer."),
        ),
        Extension::RemoveAgent(_) => (
            "Apagar agente?",
            "Apagar",
            format!("O arquivo de \"{name}\" será apagado deste computador. Não dá para desfazer."),
        ),
        Extension::RemoveRule(rule) => (
            "Apagar regra?",
            "Apagar",
            match rule.scope {
                Scope::Project => format!(
                    "\"{name}\" sai do settings.json do projeto. Vale também para quem mais o usa, quando receber a mudança."
                ),
                _ => format!("\"{name}\" deixa de valer, também no terminal"),
            },
        ),
        Extension::EraseOldKeys => (
            "Apagar as chaves antigas?",
            "Apagar",
            format!(
                "As chaves de {name} saem dos arquivos da versão 1.x e da cópia de segurança. A do Claude fica. Um servidor sem a chave não pode mais ser copiado. Não dá para desfazer."
            ),
        ),
        Extension::SignOut => (
            "Sair da conta?",
            "Sair",
            format!(
                "O Claude Code deixa de usar a conta {name}, também no terminal. As conversas deste computador ficam."
            ),
        ),
        Extension::RemoveFolder(_) => (
            "Remover pasta extra?",
            "Remover",
            format!("O Claude deixa de trabalhar em \"{name}\". Os arquivos da pasta não mudam."),
        ),
        Extension::RemoveMemory(_) => (
            "Apagar arquivo?",
            "Apagar",
            format!("\"{name}\" será apagado deste computador. Não dá para desfazer."),
        ),
        Extension::RemoveStore(_) => (
            "Remover loja?",
            "Remover",
            format!("\"{name}\" e os plugins instalados dela serão removidos do Claude Code"),
        ),
        Extension::RemoveServer {
            scope: Scope::Project,
            ..
        } => (
            "Remover servidor do projeto?",
            "Remover",
            format!(
                "\"{name}\" sai do arquivo .mcp.json da pasta. Quem mais usa o projeto também deixa de ter o servidor quando receber a mudança."
            ),
        ),
        Extension::RemoveServer { .. } => (
            "Remover servidor?",
            "Remover",
            format!(
                "\"{name}\" e as chaves salvas com ele serão removidos do Claude Code, também no terminal"
            ),
        ),
        Extension::RemovePlugin {
            scope: Scope::Project,
            ..
        } => (
            "Remover plugin do projeto?",
            "Remover",
            format!(
                "\"{name}\" sai das configurações da pasta. Quem mais usa o projeto também deixa de ter o plugin quando receber a mudança."
            ),
        ),
        _ => (
            "Remover plugin?",
            "Remover",
            format!(
                "\"{name}\" será removido do Claude Code, também no terminal, com as skills, os agentes e os servidores que trouxe"
            ),
        ),
    }
}

/// `folder` é a pasta em que um servidor pode valer só ali; vazia, se não há uma confiável.
fn server_form(
    form: &ServerForm,
    folder: &str,
    palette: &Palette,
    context: &ViewContext<Chat>,
) -> StackPanel {
    let mut rows = Vec::new();
    // Trocar o tipo de um que já existe seria criar outro.
    if form.old.is_none() {
        let kind = ComboBox::new()
            .automation_name("Tipo de servidor")
            .header("Tipo")
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .items_source(["Programa neste computador", "Endereço na internet"])
            .selected_index(Some(usize::from(form.remote)))
            .on_selection_changed(context.callback(Message::ServerKind));
        rows.push(keyed("kind", kind));
        let folder = folder_name(folder);
        if !folder.is_empty() {
            let place = ComboBox::new()
                .automation_name("Onde vale")
                .header("Onde vale")
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .items_source(["Em todas as pastas".to_owned(), format!("Só em {folder}")])
                .selected_index(Some(usize::from(form.scope == Scope::Local)))
                .on_selection_changed(context.callback(Message::ServerScope));
            rows.push(keyed("place", place));
        }
    }
    rows.push(keyed(
        "name",
        TextBox::new()
            .automation_name("Nome do servidor")
            .header("Nome")
            .placeholder_text("github")
            .text(&form.name)
            .on_text_changed(context.callback(|text: Rc<str>| Message::FormName(text.to_string()))),
    ));
    let (target, example, fields, each, field, about) = if form.remote {
        (
            "Endereço do servidor",
            "https://servidor/mcp",
            "Cabeçalhos",
            "um",
            "Authorization: Bearer sua-chave",
            "O servidor recebe o que o Claude enviar a ele",
        )
    } else {
        (
            "Comando",
            "npx -y @modelcontextprotocol/server-memory",
            "Variáveis de ambiente",
            "uma",
            "API_KEY=sua-chave",
            "O programa roda com os seus privilégios",
        )
    };
    // O tipo entra na chave: cada um tem os seus campos.
    rows.push(keyed(
        target,
        TextBox::new()
            .automation_name(target)
            .header(target)
            .placeholder_text(example)
            .text(&form.target)
            .on_text_changed(context.callback(|text: Rc<str>| Message::FormUrl(text.to_string()))),
    ));
    rows.push(keyed(
        fields,
        TextBox::new()
            .automation_name(fields)
            .header(format!("{fields} ({each} por linha, opcional)"))
            .placeholder_text(field)
            .accepts_return(true)
            .min_height(88.0)
            .max_height(160.0)
            .text(&form.fields)
            .on_text_changed(context.callback(|text: Rc<str>| Message::FormKey(text.to_string()))),
    ));
    let saved = if form.old.is_some() {
        " Os valores já salvos não aparecem; deixe o nome sozinho para manter o valor."
    } else {
        ""
    };
    let hint = format!(
        "{about}: use só um em que confia. Ele vale também no terminal, e as chaves ficam só neste computador.{saved}"
    );
    rows.push(keyed(
        "hint",
        text(hint, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap),
    ));
    // Com os campos ainda vazios, apontar o que falta seria cedo demais.
    let started = !form.name.trim().is_empty() && !form.target.trim().is_empty();
    if let Some(problem) = form.problem().filter(|_| started) {
        let problem = text(problem, CAPTION, palette.removed).text_wrapping(TextWrapping::Wrap);
        rows.push(keyed("problem", problem));
    }
    StackPanel::new().spacing(16.0).width(440.0).keyed_children(rows)
}

fn key_form(key: &str, palette: &Palette, context: &ViewContext<Chat>) -> StackPanel {
    let hint = "Crie uma em platform.claude.com, em API keys. O uso das conversas passa a ser cobrado nela.";
    StackPanel::new().spacing(16.0).width(440.0).children((
        PasswordBox::new()
            .automation_name("Chave de API")
            .placeholder_text("Cole a chave aqui")
            .password(key)
            .on_password_changed(context.callback(|text: Rc<str>| Message::FormKey(text.to_string()))),
        text(hint, CAPTION, palette.secondary).text_wrapping(TextWrapping::Wrap),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_speaker_stays_in_the_list() {
        let speaker = |id: &str| Speaker {
            id: id.to_owned(),
            name: format!("Fone {id}"),
        };
        let found = [speaker("a"), speaker("b")];
        let (options, index) = speaker_options(&found, None);
        assert_eq!((options.len(), index, &options[0].1), (3, 0, &None));
        let (options, index) = speaker_options(&found, Some(&speaker("b")));
        assert_eq!((options.len(), &options[index].1), (3, &Some(speaker("b"))));
        let (options, index) = speaker_options(&found, Some(&speaker("c")));
        assert_eq!(options.len(), 4);
        assert_eq!(
            options[index],
            ("Fone c (desconectada)".to_owned(), Some(speaker("c")))
        );
    }
}
