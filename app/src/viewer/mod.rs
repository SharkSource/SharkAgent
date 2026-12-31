//! O Visor: mostra dentro do app o que a conversa cita. Aqui ficam as páginas dele e as respostas
//! aos pedidos delas; `web` tem o controle do Windows que as desenha.
//!
//! O conteúdo do computador nunca alcança a rede: as páginas têm uma política que a proíbe, e o
//! processo que as desenha sai por um proxy que não existe (`OFFLINE`).

pub mod web;

use crate::content::{self, Found, Kind};
use crate::highlight::{self, Token};
use crate::links::{decode, encode};
use std::fmt::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Os três endereços internos. `.example` é reservado e nunca existe na internet.
const APP: &str = "https://visor.example/";
/// A pasta do arquivo aberto, servida pelo próprio controle, que sabe avançar um vídeo.
const FILES: &str = "https://arquivo.example/";
/// Uma página HTML do usuário e o que ela usa, servidos pelo app.
const PAGE: &str = "https://pagina.example/";

/// Um texto maior aparece só até aqui.
const MAX_TEXT: u64 = 1_000_000;
/// Um arquivo usado por uma página HTML vai inteiro para a memória.
const MAX_ASSET: u64 = 64_000_000;

const MERMAID: &[u8] = include_bytes!("../../assets/viewer/mermaid.min.js");
const KATEX: &[u8] = include_bytes!("../../assets/viewer/katex.min.js");
const SCRIPT: &str = include_str!("../../assets/viewer/viewer.js");
const STYLE: &str = include_str!("../../assets/viewer/viewer.css");

/// Só para o conteúdo do computador. Sem a última, uma página enviaria pacotes por uma chamada de
/// vídeo, que não passa pelo proxy.
const OFFLINE: &str = "--proxy-server=127.0.0.1:9 --proxy-bypass-list=<-loopback> \
    --host-resolver-rules=\"MAP * ~NOTFOUND\" --webrtc-ip-handling-policy=disable_non_proxied_udp";
/// Para os sites: nenhum recebe sozinho a senha cifrada do Windows.
const ONLINE: &str = "--auth-server-allowlist=\"_\" --webrtc-ip-handling-policy=disable_non_proxied_udp";

/// O que nossas páginas podem: só o script e o estilo do app e o arquivo aberto.
const OWN_RULES: &str = "default-src 'none'; script-src https://visor.example/viewer.js \
    https://visor.example/mermaid.js https://visor.example/katex.js; style-src 'unsafe-inline'; \
    img-src https://arquivo.example data:; media-src https://arquivo.example; base-uri 'none'; \
    form-action 'none'; frame-ancestors 'none'";
/// Uma página do usuário roda os scripts dela, mas não lê outros arquivos nem fala com ninguém.
const PAGE_RULES: &str = "default-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob:; \
    connect-src data: blob:; frame-src data: blob:; object-src 'none'; form-action 'none'";

#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    File {
        found: Found,
        line: Option<u32>,
    },
    Code {
        language: String,
        text: String,
    },
    /// Um diagrama ou uma fórmula.
    Drawing {
        language: String,
        text: String,
    },
    Site(String),
    /// A página que o Claude usa, aberta por esta conversa.
    Browser {
        session_id: String,
        address: String,
    },
    /// O que mudou nos arquivos: a tela a desenha, sem uma página.
    Changes,
}

/// Linguagens que o Visor desenha.
pub fn is_drawing(language: &str) -> bool {
    ["mermaid", "math", "latex", "tex", "katex"].contains(&&*language.to_lowercase())
}

impl Shown {
    pub fn title(&self) -> String {
        match self {
            Self::File { found, .. } => found.name(),
            Self::Code { language, .. } if language.is_empty() => "Código".to_owned(),
            Self::Code { language, .. } => language.clone(),
            Self::Drawing { language, .. } if language.eq_ignore_ascii_case("mermaid") => {
                "Diagrama".to_owned()
            }
            Self::Drawing { .. } => "Fórmula".to_owned(),
            Self::Changes => "Alterações".to_owned(),
            Self::Site(address) | Self::Browser { address, .. } => address.clone(),
        }
    }

    pub fn is_site(&self) -> bool {
        matches!(self, Self::Site(_) | Self::Browser { .. })
    }

    pub fn is_browser(&self) -> bool {
        matches!(self, Self::Browser { .. })
    }

    /// Onde a navegação começa.
    fn start(&self) -> String {
        match self {
            Self::Site(address) | Self::Browser { address, .. } => address.clone(),
            Self::File { found, .. } if found.kind == Kind::Page => {
                format!("{PAGE}{}", encode(&found.name()))
            }
            // O leitor de PDF é do próprio controle.
            Self::File { found, .. } if found.kind == Kind::Pdf => file_address(found),
            Self::File { line: Some(line), .. } => format!("{APP}#L{line}"),
            _ => APP.to_owned(),
        }
    }

    /// A pasta que `FILES` mostra.
    fn folder(&self) -> Option<PathBuf> {
        match self {
            Self::File { found, .. } if !matches!(found.kind, Kind::Text | Kind::Page) => {
                Path::new(&found.path).parent().map(Path::to_owned)
            }
            _ => None,
        }
    }

    /// Se uma navegação para `address` continua dentro do que foi aberto.
    fn allows(&self, address: &str) -> bool {
        let page = address.split('#').next().unwrap_or_default();
        match self {
            Self::Site(_) | Self::Browser { .. } => {
                crate::markdown::is_site(address) || address == "about:blank"
            }
            Self::File { found, .. } if found.kind == Kind::Page => page.starts_with(PAGE),
            _ => page == self.start().split('#').next().unwrap_or_default(),
        }
    }
}

fn file_address(found: &Found) -> String {
    format!("{FILES}{}", encode(&found.name()))
}

/// Como desenhar: o tema e a letra do código.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub dark: bool,
    pub code_font: &'static str,
    pub code_weight: u16,
}

struct Reply {
    kind: &'static str,
    rules: &'static str,
    body: Vec<u8>,
}

/// A resposta a um pedido das páginas; nada, se ele não faz parte do que foi aberto.
fn reply(shown: &Shown, look: Look, address: &str) -> Option<Reply> {
    let address = address.split(['?', '#']).next()?;
    let own = |kind, body: Vec<u8>| {
        Some(Reply {
            kind,
            rules: OWN_RULES,
            body,
        })
    };
    if let Some(path) = address.strip_prefix(PAGE) {
        return page_file(shown, &decode(path));
    }
    match address.strip_prefix(APP)? {
        "" => own("text/html; charset=utf-8", page(shown, look).into_bytes()),
        "viewer.js" => own("text/javascript; charset=utf-8", SCRIPT.into()),
        "mermaid.js" => own("text/javascript; charset=utf-8", MERMAID.into()),
        "katex.js" => own("text/javascript; charset=utf-8", KATEX.into()),
        _ => None,
    }
}

/// Um arquivo da pasta da página HTML aberta, se for dos que uma página usa.
fn page_file(shown: &Shown, path: &str) -> Option<Reply> {
    let Shown::File { found, .. } = shown else {
        return None;
    };
    let folder = Path::new(&found.path).parent()?;
    let path = content::inside(folder, path)?;
    let extension = path.extension()?.to_string_lossy().to_lowercase();
    let kind = match &*extension {
        "html" | "htm" => "text/html",
        "xhtml" => "application/xhtml+xml",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        _ => return None,
    };
    let about = std::fs::metadata(&path).ok()?;
    (about.is_file() && about.len() <= MAX_ASSET).then_some(())?;
    Some(Reply {
        kind,
        rules: PAGE_RULES,
        body: std::fs::read(path).ok()?,
    })
}

fn page(shown: &Shown, look: Look) -> String {
    let theme = if look.dark { "" } else { "claro" };
    let (body, scripts) = match shown {
        Shown::File { found, .. } => (file(found), ""),
        Shown::Code { language, text } => (code(text, language), ""),
        Shown::Drawing { language, text } => drawing(language, text),
        Shown::Site(_) | Shown::Browser { .. } | Shown::Changes => (String::new(), ""),
    };
    format!(
        "<!DOCTYPE html><html lang=\"pt-BR\"><meta charset=\"utf-8\"><title>{}</title>\
         <style>:root{{--letra:\"{}\";--peso:{}}}\n{STYLE}</style><body class=\"{theme}\">{body}{scripts}\
         <script src=\"/viewer.js\"></script></body></html>",
        escape(&shown.title()),
        look.code_font,
        look.code_weight,
    )
}

fn file(found: &Found) -> String {
    let (name, address) = (escape(&found.name()), file_address(found));
    match found.kind {
        Kind::Image => format!("<div class=\"centro\"><img src=\"{address}\" alt=\"{name}\"></div>"),
        Kind::Video => {
            format!("<div class=\"centro\"><video src=\"{address}\" controls autoplay></video></div>")
        }
        Kind::Audio => {
            format!("<div class=\"centro\"><audio src=\"{address}\" controls autoplay></audio></div>")
        }
        _ => match content::read_text(Path::new(&found.path), MAX_TEXT) {
            Ok((text, more)) => {
                let extension = Path::new(&found.path).extension();
                let language =
                    extension.map_or(name.to_string(), |language| language.to_string_lossy().into());
                let note = if more {
                    format!(
                        "<p class=\"nota\">O arquivo tem {}. Só o começo dele aparece aqui</p>",
                        content::size(found.size)
                    )
                } else {
                    String::new()
                };
                note + &code(&text, &language)
            }
            Err(error) => format!(
                "<p class=\"nota\">Não foi possível ler {name}: {}</p>",
                escape(&error.to_string())
            ),
        },
    }
}

/// Uma linha por elemento, com o número feito pelo estilo: assim ele não vai junto ao copiar.
fn code(text: &str, language: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let tokens = highlight::tokens(&text, language);
    let mut tokens = tokens.iter().peekable();
    let lines = text.strip_suffix('\n').unwrap_or(&text).split('\n');
    let digits = lines.clone().count().to_string().len();
    let mut html = format!("<div class=\"codigo\" style=\"--casas:{digits}\">");
    let mut start = 0;
    for (index, line) in lines.enumerate() {
        _ = write!(html, "<div id=\"L{}\">", index + 1);
        let end = start + line.len();
        let mut at = start;
        // Um trecho pode começar antes desta linha e acabar depois dela.
        while let Some((range, token)) = tokens.peek() {
            if range.start >= end {
                break;
            }
            let part: Range<usize> = range.start.max(at)..range.end.min(end);
            html.push_str(&escape(&text[at..part.start]));
            let class = match token {
                Token::Word => 'p',
                Token::Text => 't',
                Token::Number => 'n',
                Token::Comment => 'c',
            };
            _ = write!(
                html,
                "<span class=\"{class}\">{}</span>",
                escape(&text[part.clone()])
            );
            at = part.end;
            if range.end > end {
                break;
            }
            tokens.next();
        }
        html.push_str(&escape(&text[at..end]));
        html.push_str("</div>");
        start = end + 1;
    }
    html + "</div>"
}

fn drawing(language: &str, text: &str) -> (String, &'static str) {
    let is_diagram = language.eq_ignore_ascii_case("mermaid");
    let body = format!(
        "<div class=\"centro\"><div id=\"desenho\" data-language=\"{}\">{}</div>\
         <div id=\"falha\" hidden>Não foi possível desenhar. O código tem um erro:<pre id=\"motivo\" \
         style=\"white-space:pre-wrap\"></pre></div></div>",
        if is_diagram { "mermaid" } else { "math" },
        escape(text),
    );
    let script = if is_diagram {
        "<script src=\"/mermaid.js\"></script>"
    } else {
        "<script src=\"/katex.js\"></script>"
    };
    (body, script)
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    const LOOK: Look = Look {
        dark: true,
        code_font: "Consolas",
        code_weight: 400,
    };

    fn file(path: &Path) -> Shown {
        Shown::File {
            found: Found {
                path: path.to_string_lossy().into_owned(),
                kind: match content::kind_of(path) {
                    Kind::Unknown => Kind::Text,
                    kind => kind,
                },
                size: 1,
                plays: false,
            },
            line: None,
        }
    }

    /// Os do npm, sem mudança: Mermaid 13.0.0 e KaTeX 0.19.6.
    #[test]
    fn the_drawing_scripts_are_the_published_ones() {
        let sum = |bytes| format!("{:x}", Sha256::digest(bytes));
        assert_eq!(
            sum(MERMAID),
            "bf855332d909c8a5ec994c173e012110dea009ff1fc5d562cd736a76d4971bc5"
        );
        assert_eq!(
            sum(KATEX),
            "44911655bc66ff7c0e5c0b9b60b6cc9a8f53aafee64c7e3398da672d306c5cf8"
        );
    }

    #[test]
    fn code_keeps_the_text_and_the_lines() {
        let html = code("a = 1 # <b>\nd = '''x\ny'''\n", "py");
        assert!(html.contains(
            "<div id=\"L1\">a = <span class=\"n\">1</span> <span class=\"c\"># &lt;b&gt;</span></div>"
        ));
        assert!(html.contains("<div id=\"L2\">d = <span class=\"t\">'''x</span></div>"));
        assert!(html.contains("<div id=\"L3\"><span class=\"t\">y'''</span></div>"));
        assert!(!html.contains("L4"));
        assert!(code("", "").contains("<div id=\"L1\"></div>"));
    }

    /// O texto de um arquivo ou do agente nunca vira parte da página.
    #[test]
    fn nothing_shown_becomes_part_of_the_page() {
        let attack = "</div></pre><script>alert(1)</script><img src=x onerror=alert(1)>\"'&";
        for shown in [
            Shown::Code {
                language: attack.into(),
                text: attack.into(),
            },
            Shown::Drawing {
                language: "mermaid".into(),
                text: attack.into(),
            },
            file(Path::new(r"C:\nada\<img src=x>.txt")),
        ] {
            let html = page(&shown, LOOK);
            assert!(!html.contains("<script>") && !html.contains("<img"), "{html}");
        }
    }

    #[test]
    fn a_page_only_gets_its_own_folder() {
        let folder = std::env::temp_dir().join(format!("sharkagent-viewer-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("site/css")).unwrap();
        for (name, text) in [
            ("site/a.html", "<b>oi</b>"),
            ("site/css/a.css", "b{}"),
            ("site/dados.json", "{}"),
            ("fora.js", "1"),
        ] {
            std::fs::write(folder.join(name), text).unwrap();
        }
        let shown = file(&folder.join("site/a.html"));
        assert_eq!(shown.start(), "https://pagina.example/a.html");
        let ask = |path: &str| reply(&shown, LOOK, &format!("{PAGE}{path}"));
        let page = ask("a.html?x=1").unwrap();
        assert_eq!((page.kind, page.body), ("text/html", b"<b>oi</b>".to_vec()));
        assert!(page.rules.contains("connect-src data: blob:"));
        assert_eq!(ask("css/a.css").unwrap().kind, "text/css");
        for path in [
            "dados.json",
            "../fora.js",
            "..%2Ffora.js",
            "%5C%5C192.0.2.1%5Cx%5Ca.js",
            "nada.js",
        ] {
            assert!(ask(path).is_none(), "{path}");
        }
        // Outro conteúdo não serve arquivo nenhum.
        let code = Shown::Code {
            language: String::new(),
            text: "x".into(),
        };
        assert!(reply(&code, LOOK, &format!("{PAGE}a.html")).is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn navigation_stays_in_what_was_opened() {
        let image = file(Path::new(r"C:\x\a b.png"));
        assert!(image.allows("https://visor.example/#L1"));
        assert!(!image.allows("https://arquivo.example/a%20b.png"));
        let pdf = file(Path::new(r"C:\x\a b.pdf"));
        assert_eq!(pdf.start(), "https://arquivo.example/a%20b.pdf");
        assert!(pdf.allows(&(pdf.start() + "#page=2")));
        assert!(!pdf.allows("https://arquivo.example/outro.pdf"));
        assert!(!pdf.allows("https://x.dev"));
        let site = Shown::Site("https://x.dev".into());
        assert!(site.allows("http://localhost:3000/") && site.allows("https://y.io/"));
        for address in [
            "file:///C:/a.txt",
            "ms-settings:",
            "javascript:1",
            "data:text/html,x",
        ] {
            assert!(!site.allows(address), "{address}");
        }
        assert_eq!(image.folder(), Some(PathBuf::from(r"C:\x")));
        assert_eq!(file(Path::new(r"C:\x\a.txt")).folder(), None);
    }
}
