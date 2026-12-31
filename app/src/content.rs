//! O que é cada arquivo citado em uma conversa e quem o mostra: o Visor, o Windows ou ninguém.

use crate::agent::paths::{self, Protected};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Video,
    Audio,
    Pdf,
    /// Página HTML.
    Page,
    Text,
    /// Word, Excel, compactado e outros que só o programa do Windows mostra.
    Document,
    /// Pode mexer no computador ao ser aberto; o app só mostra onde está.
    Program,
    Unknown,
}

const KINDS: [(Kind, &[&str]); 7] = [
    (
        Kind::Image,
        &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "avif"],
    ),
    (Kind::Video, &["mp4", "m4v", "webm", "mov", "ogv"]),
    (
        Kind::Audio,
        &["mp3", "wav", "ogg", "oga", "m4a", "aac", "flac", "opus"],
    ),
    (Kind::Pdf, &["pdf"]),
    (Kind::Page, &["html", "htm", "xhtml"]),
    (
        Kind::Document,
        &[
            "doc", "docx", "odt", "rtf", "xls", "xlsx", "ods", "ppt", "pptx", "odp", "epub", "zip", "rar",
            "7z", "gz", "tar", "tgz", "xz", "avi", "mkv", "wmv", "wma", "tif", "tiff", "heic", "psd",
        ],
    ),
    // Os do Office terminados em "m" levam macros.
    (
        Kind::Program,
        &[
            "exe",
            "msi",
            "msix",
            "appx",
            "msixbundle",
            "appxbundle",
            "appinstaller",
            "com",
            "scr",
            "pif",
            "cpl",
            "dll",
            "sys",
            "lnk",
            "url",
            "jar",
            "docm",
            "dotm",
            "xlsm",
            "xltm",
            "xlam",
            "xlsb",
            "pptm",
            "ppsm",
            "potm",
            "chm",
            "msc",
            "iso",
            "vhd",
            "vhdx",
        ],
    ),
];

/// Textos que o Windows abre em um editor. Os demais podem ser scripts, que ele executaria.
const HARMLESS: [&str; 5] = ["txt", "md", "csv", "log", "json"];

/// Quanto se lê de um arquivo de tipo desconhecido para saber se é texto.
const SAMPLE: u64 = 8192;

fn extension(path: &Path) -> String {
    let extension = path.extension().map(|extension| extension.to_string_lossy());
    extension.unwrap_or_default().to_lowercase()
}

/// Pelo nome; `Unknown` quando ele não basta.
pub fn kind_of(path: &Path) -> Kind {
    let extension = extension(path);
    let known = KINDS.iter().find(|(_, names)| names.contains(&&*extension));
    known.map_or(Kind::Unknown, |(kind, _)| *kind)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// O caminho real, completo.
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    /// O tocador do Windows pode abri-lo: é mesmo um vídeo ou um áudio, e não uma lista de
    /// endereços da internet com o nome de um.
    pub plays: bool,
}

impl Found {
    /// O nome do arquivo.
    pub fn name(&self) -> String {
        let name = Path::new(&self.path).file_name();
        name.map_or_else(|| self.path.clone(), |name| name.to_string_lossy().into_owned())
    }

    /// Ex.: "Vídeo, 18 MB".
    pub fn about(&self) -> String {
        let extension = extension(Path::new(&self.path));
        let kind = match self.kind {
            Kind::Image => "Imagem",
            Kind::Video => "Vídeo",
            Kind::Audio => "Áudio",
            Kind::Pdf => "PDF",
            Kind::Page => "Página",
            Kind::Text => "Texto",
            Kind::Program => "Programa",
            Kind::Document | Kind::Unknown => match &*extension {
                "doc" | "docx" | "odt" | "rtf" => "Word",
                "xls" | "xlsx" | "ods" => "Excel",
                "ppt" | "pptx" | "odp" => "PowerPoint",
                "zip" | "rar" | "7z" | "gz" | "tar" | "tgz" | "xz" => "Compactado",
                "" => "Arquivo",
                other => return format!("Arquivo {}, {}", other.to_uppercase(), size(self.size)),
            },
        };
        format!("{kind}, {}", size(self.size))
    }

    /// O Visor sabe mostrar.
    pub fn has_view(&self) -> bool {
        !matches!(self.kind, Kind::Document | Kind::Program | Kind::Unknown)
    }

    /// Abrir no Windows só mostra o arquivo, sem executar nada.
    pub fn can_launch(&self) -> bool {
        match self.kind {
            Kind::Program | Kind::Unknown => false,
            Kind::Text => HARMLESS.contains(&&*extension(Path::new(&self.path))),
            _ => true,
        }
    }
}

pub fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{} KB", bytes / 1000),
        1_000_000..10_000_000 => format!("{},{} MB", bytes / 1_000_000, bytes % 1_000_000 / 100_000),
        10_000_000..1_000_000_000 => format!("{} MB", bytes / 1_000_000),
        _ => format!(
            "{},{} GB",
            bytes / 1_000_000_000,
            bytes % 1_000_000_000 / 100_000_000
        ),
    }
}

/// Se `text` parece o caminho de um arquivo, o caminho e a linha citada. Aceita `a.rs:42`,
/// `a.rs:42:7`, `a.rs#L42` e `file:///C:/a.rs`.
pub fn mention(text: &str) -> Option<(String, Option<u32>)> {
    let text = text.trim();
    let text = text.strip_prefix("file:///").unwrap_or(text);
    let (text, line) = split_line(text);
    let odd = |c: char| c.is_control() || "*?<>|\"`".contains(c);
    if text.is_empty() || text.len() > 400 || text.contains(odd) || text.contains("://") {
        return None;
    }
    let name = text.rsplit(['/', '\\']).next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    // ".env" e "Cargo.toml" sim; "3.14", "e.g. x" e "obj.metodo()" não.
    let named = (1..=12).contains(&extension.len())
        && extension.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && extension.chars().any(|c| c.is_ascii_alphabetic());
    (named && !stem.ends_with(' ')).then(|| (text.to_owned(), line))
}

fn split_line(text: &str) -> (&str, Option<u32>) {
    let number = |text: &str| {
        let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        text[..digits].parse().ok()
    };
    if let Some((path, rest)) = text.rsplit_once("#L") {
        return (path, number(rest));
    }
    // O primeiro ":" pode ser o de "C:".
    let start = if text.as_bytes().get(1) == Some(&b':') {
        2
    } else {
        0
    };
    match text[start.min(text.len())..].split_once(':') {
        Some((path, rest)) if rest.starts_with(|c: char| c.is_ascii_digit()) => {
            (&text[..start + path.len()], number(rest))
        }
        _ => (text, None),
    }
}

/// Procura no disco um arquivo citado. Nada, se não existe, se é uma pasta, se fica na rede, onde
/// só perguntar já entregaria a senha cifrada do usuário, ou se contém chaves.
pub fn find(work_dir: &Path, file: &str, providers: &Path) -> Option<Found> {
    let path = paths::local(work_dir, file)?;
    let about = std::fs::metadata(&path).ok().filter(|about| about.is_file())?;
    if Protected::new(providers).ok()?.has(&path) {
        return None;
    }
    let kind = match kind_of(&path) {
        Kind::Unknown if is_text(&path) => Kind::Text,
        kind => kind,
    };
    Some(Found {
        plays: matches!(kind, Kind::Video | Kind::Audio) && is_media(&start_of(&path)),
        path: path.to_string_lossy().into_owned(),
        kind,
        size: about.len(),
    })
}

fn start_of(path: &Path) -> Vec<u8> {
    let mut start = Vec::new();
    // O que não abre fica vazio, que não é de nenhum tipo.
    _ = std::fs::File::open(path).and_then(|file| file.take(SAMPLE).read_to_end(&mut start));
    start
}

fn is_media(start: &[u8]) -> bool {
    match start {
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => true,
        [_, _, _, _, b'm', b'o', b'o', b'v', ..] | [_, _, _, _, b'w', b'i', b'd', b'e', ..] => true,
        // WebM e, em seguida, MP3 e AAC sem cabeçalho.
        [0x1a, 0x45, 0xdf, 0xa3, ..] => true,
        [0xff, second, ..] => *second != 0xfe && second & 0xe0 == 0xe0,
        _ => [&b"OggS"[..], b"RIFF", b"ID3", b"fLaC"]
            .iter()
            .any(|mark| start.starts_with(mark)),
    }
}

fn is_text(path: &Path) -> bool {
    let mut start = Vec::new();
    let read = std::fs::File::open(path).and_then(|file| file.take(SAMPLE).read_to_end(&mut start));
    read.is_ok() && (start.starts_with(&[0xff, 0xfe]) || !start.contains(&0))
}

/// O começo de um arquivo de texto, com até `most` bytes, e se sobrou algo.
pub fn read_text(path: &Path, most: u64) -> std::io::Result<(String, bool)> {
    let file = std::fs::File::open(path)?;
    let more = file.metadata()?.len() > most;
    let mut bytes = Vec::new();
    file.take(most).read_to_end(&mut bytes)?;
    Ok((decode(&bytes), more))
}

/// UTF-8, UTF-16 do Windows ou, no que não for um deles, a tabela antiga do português.
fn decode(bytes: &[u8]) -> String {
    if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<u16> = wide
            .as_chunks()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // O corte em `most` pode ter caído no meio de uma letra.
        Err(error) if error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(_) => bytes.iter().map(|byte| char::from(*byte)).collect(),
    }
}

/// O caminho de `file` dentro de `root`, se estiver mesmo dentro dela.
pub fn inside(root: &Path, file: &str) -> Option<PathBuf> {
    let path = paths::local(root, file)?;
    let root = paths::local(root, ".")?;
    paths::key(&path)
        .strip_prefix(&paths::key(&root))
        .is_some_and(|rest| rest.starts_with('\\'))
        .then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_a_cited_file() {
        for (text, path, line) in [
            ("src/main.rs", "src/main.rs", None),
            ("src/main.rs:42", "src/main.rs", Some(42)),
            ("src/main.rs:42:7", "src/main.rs", Some(42)),
            (r"C:\loja\a.ts:9", r"C:\loja\a.ts", Some(9)),
            ("a.ts#L42-L50", "a.ts", Some(42)),
            ("file:///C:/loja/a.ts", "C:/loja/a.ts", None),
            ("Meu relatório.pdf", "Meu relatório.pdf", None),
            (".env", ".env", None),
        ] {
            assert_eq!(mention(text), Some((path.to_owned(), line)), "{text}");
        }
        for text in [
            "",
            "npm test",
            "3.14",
            "obj.metodo()",
            "*.rs",
            "https://x.dev/a.js",
            "fim. x",
            "src/",
            "a\nb.rs",
        ] {
            assert_eq!(mention(text), None, "{text}");
        }
    }

    #[test]
    fn a_script_is_text_and_a_macro_is_a_program() {
        let kind = |name: &str| kind_of(Path::new(name));
        assert_eq!(kind("a.PNG"), Kind::Image);
        assert_eq!(kind("planilha.xlsm"), Kind::Program);
        assert_eq!(kind("planilha.xlsx"), Kind::Document);
        assert_eq!(kind("instala.ps1"), Kind::Unknown);
        let found = |name: &str, kind| Found {
            path: format!(r"C:\x\{name}"),
            kind,
            size: 18_400_000,
            plays: false,
        };
        // O Windows executaria o script em vez de mostrá-lo.
        assert!(!found("instala.bat", Kind::Text).can_launch());
        assert!(!found("instala.js", Kind::Text).can_launch());
        assert!(found("notas.txt", Kind::Text).can_launch());
        assert!(!found("instala.exe", Kind::Program).can_launch());
        assert_eq!(found("tela.mp4", Kind::Video).about(), "Vídeo, 18 MB");
        assert_eq!(found("tela.heic", Kind::Document).about(), "Arquivo HEIC, 18 MB");
        assert_eq!(found("a.docx", Kind::Document).about(), "Word, 18 MB");
    }

    #[test]
    fn a_list_of_addresses_is_not_a_video() {
        assert!(is_media(b"\0\0\0\x20ftypisom"));
        assert!(is_media(b"ID3\x04") && is_media(&[0xff, 0xfb, 0x90]));
        assert!(!is_media(b"#EXTM3U\nhttps://x.dev/a.ts"));
        assert!(!is_media(b"[playlist]\nFile1=https://x.dev") && !is_media(b""));
        // UTF-16 começa como o MP3 sem cabeçalho.
        assert!(!is_media(&[0xff, 0xfe, b'#', 0]));
    }

    #[test]
    fn sizes_are_short() {
        for (bytes, shown) in [
            (512, "512 B"),
            (38_400, "38 KB"),
            (1_250_000, "1,2 MB"),
            (18_400_000, "18 MB"),
            (2_340_000_000, "2,3 GB"),
        ] {
            assert_eq!(size(bytes), shown);
        }
    }

    #[test]
    fn finds_only_what_can_be_shown() {
        let folder = std::env::temp_dir().join(format!("sharkagent-content-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("a.rs"), "fn a() {}").unwrap();
        std::fs::write(folder.join("b.bin"), [1, 0, 2]).unwrap();
        std::fs::write(folder.join("providers.json"), "{}").unwrap();
        let providers = folder.join("providers.json");
        let find = |file: &str| find(&folder, file, &providers);
        assert_eq!(find("a.rs").unwrap().kind, Kind::Text);
        assert_eq!(find("b.bin").unwrap().kind, Kind::Unknown);
        assert_eq!(find("sub/../a.rs").unwrap().size, 9);
        for file in [
            "sub",
            "nada.rs",
            "providers.json",
            r"\\192.0.2.1\pasta\a.rs",
            "a.rs::$DATA",
        ] {
            assert_eq!(find(file), None, "{file}");
        }
        assert!(inside(&folder, "a.rs").is_some());
        assert!(inside(&folder.join("sub"), "../a.rs").is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reads_the_encodings_of_windows() {
        assert_eq!(decode("ação".as_bytes()), "ação");
        assert_eq!(decode(&[0xef, 0xbb, 0xbf, b'a']), "a");
        assert_eq!(decode(&[0xff, 0xfe, 0xe7, 0]), "ç");
        assert_eq!(decode(&[b'a', 0xe7, 0xe3, b'o']), "ação");
        assert_eq!(decode(&"aç".as_bytes()[..2]), "a");
    }
}
