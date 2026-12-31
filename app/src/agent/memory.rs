//! Os textos que o Claude lê quando uma conversa começa: os `CLAUDE.md`, as regras em
//! `.claude/rules` e as anotações que ele mesmo faz de cada projeto. A janela lê e grava por aqui,
//! sem passar o texto pelos canais de mensagens: neles, `redact` trocaria uma parte dele.

use super::config::Paths;
use super::fields::{Fields, files};
use super::skills::{header, texts};
use super::{disk, paths as path, trust};
use crate::protocol::{Memory, MemoryFile, MemoryKind, Notes, Scope};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const NAME: &str = "CLAUDE.md";
const LOCAL: &str = "CLAUDE.local.md";
/// O índice das anotações, que é o que o Claude lê sempre.
const INDEX: &str = "MEMORY.md";
const NOTES_ON: &str = "autoMemoryEnabled";
/// Daqui para cima o arquivo só é editado fora do app.
const MAX_FILE: u64 = 1024 * 1024;
/// Até onde o Claude Code usa o caminho inteiro como nome da pasta de um projeto.
const LONGEST_NAME: usize = 200;

/// Tudo o que vale em uma pasta, na ordem em que o Claude Code lê. O que é do projeto só aparece se o
/// usuário confia nele.
pub fn read(paths: &Paths, work_dir: &Path, company: &Value) -> Memory {
    let mut found = Vec::new();
    if let Some(programs) = std::env::var_os("ProgramFiles") {
        let file = Path::new(&programs).join("ClaudeCode").join(NAME);
        found.extend(describe(MemoryKind::Company, NAME.to_owned(), &file));
    }
    let own = paths.claude.join(NAME);
    found.push(offer(MemoryKind::User, NAME, &own));
    rules(&paths.claude, MemoryKind::User, "", &mut found);

    let trusted = trust::is_trusted(paths, work_dir);
    if trusted {
        project(paths, work_dir, &mut found);
    }
    let folder = notes_folder(paths, work_dir, company);
    if let Some(folder) = &folder {
        let mut notes = texts(folder);
        notes.sort_by_key(|file| file.file_name().is_none_or(|name| name != INDEX));
        let named = |file: &PathBuf| describe(MemoryKind::Note, below(folder, file), file);
        found.extend(notes.iter().filter_map(named));
    }
    let (on, decided) = notes_on(paths, work_dir, company);
    Memory {
        files: found,
        notes: Notes {
            on,
            decided,
            folder: folder.unwrap_or_default().display().to_string(),
        },
    }
}

/// Os do projeto e os das pastas acima dele, começando pela mais alta.
fn project(paths: &Paths, work_dir: &Path, found: &mut Vec<MemoryFile>) {
    let mut above: Vec<&Path> = work_dir.ancestors().collect();
    // O Claude Code não olha a raiz do disco.
    above.pop();
    above.reverse();
    for folder in above {
        let here = folder == work_dir;
        let inner = folder.join(".claude");
        let prefix = if here {
            String::new()
        } else {
            format!("{}\\", folder.display())
        };
        let named = |name: &str| format!("{prefix}{name}");
        let before = found.len();
        let main = folder.join(NAME);
        found.extend(describe(MemoryKind::Project, named(NAME), &main));
        // A do próprio usuário já está na lista.
        if path::key(&inner) != path::key(&paths.claude) {
            let file = inner.join(NAME);
            found.extend(describe(MemoryKind::Project, named(r".claude\CLAUDE.md"), &file));
            if here && found.len() == before {
                found.push(offer(MemoryKind::Project, NAME, &main));
            }
            rules(&inner, MemoryKind::Project, &prefix, found);
        }
        let local = folder.join(LOCAL);
        if here {
            found.push(offer(MemoryKind::Local, LOCAL, &local));
        } else {
            found.extend(describe(MemoryKind::Local, named(LOCAL), &local));
        }
    }
}

fn below(folder: &Path, file: &Path) -> String {
    file.strip_prefix(folder).unwrap_or(file).display().to_string()
}

fn rules(home: &Path, kind: MemoryKind, prefix: &str, found: &mut Vec<MemoryFile>) {
    for file in texts(&home.join("rules")) {
        let name = format!("{prefix}{}", below(home, &file));
        found.extend(describe(kind, name, &file));
    }
}

/// Um arquivo que existe.
fn describe(kind: MemoryKind, name: String, file: &Path) -> Option<MemoryFile> {
    let size = std::fs::metadata(file).ok().filter(|data| data.is_file())?.len();
    let text = if size > MAX_FILE {
        Vec::new()
    } else {
        std::fs::read(file).unwrap_or_default()
    };
    let text = String::from_utf8_lossy(&text);
    let mut fields = header(&text);
    Some(MemoryFile {
        kind,
        name,
        file: file.display().to_string(),
        exists: true,
        lines: text.lines().count(),
        only: only(&text),
        description: fields.remove("description").unwrap_or_default(),
    })
}

/// Um que já existe ou que o usuário pode criar.
fn offer(kind: MemoryKind, name: &str, file: &Path) -> MemoryFile {
    describe(kind, name.to_owned(), file).unwrap_or_else(|| MemoryFile {
        kind,
        name: name.to_owned(),
        file: file.display().to_string(),
        ..MemoryFile::default()
    })
}

/// O campo `paths` do cabeçalho, em uma linha ou em uma lista.
fn only(text: &str) -> String {
    let text = text.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    let Some((header, _)) = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---"))
    else {
        return String::new();
    };
    let mut lines = header.lines();
    let Some(first) = lines.find_map(|line| line.strip_prefix("paths:")) else {
        return String::new();
    };
    let first = first
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',');
    let listed = lines.map_while(|line| line.trim_start().strip_prefix('-'));
    let clean = |item: &str| item.trim().trim_matches(['"', '\'']).to_owned();
    let items = first.chain(listed).map(clean).filter(|item| !item.is_empty());
    items.collect::<Vec<_>>().join(", ")
}

// Anotações do Claude

/// O valor de um campo e quem o definiu, do que perde ao que ganha.
fn setting(paths: &Paths, work_dir: &Path, company: &Value, name: &str) -> Vec<(Scope, Value)> {
    let read = |(scope, file): (Scope, PathBuf)| {
        let fields = Fields::read(&file).ok()?;
        Some((scope, fields.get::<Value>(name)?))
    };
    let mut found: Vec<_> = files(paths, work_dir).into_iter().filter_map(read).collect();
    let managed = company["sources"].as_array().into_iter().flatten();
    let managed = managed.filter(|source| source["source"] == "managed");
    let managed = managed.map(|source| (Scope::Other, source["settings"][name].clone()));
    found.extend(managed.filter(|(_, value)| !value.is_null()));
    found
}

fn notes_on(paths: &Paths, work_dir: &Path, company: &Value) -> (bool, Option<String>) {
    if std::env::var("CLAUDE_CODE_DISABLE_AUTO_MEMORY").is_ok_and(|value| value == "1" || value == "true") {
        let who = "Desligadas pela variável de ambiente CLAUDE_CODE_DISABLE_AUTO_MEMORY";
        return (false, Some(who.to_owned()));
    }
    let found = setting(paths, work_dir, company, NOTES_ON);
    let last = found
        .iter()
        .rev()
        .find_map(|(scope, value)| Some((*scope, value.as_bool()?)));
    let (scope, on) = last.unwrap_or((Scope::User, true));
    let who = match scope {
        Scope::User => None,
        Scope::Project => Some("O projeto definiu isto no settings.json dele"),
        Scope::Local => Some("Você definiu isto só nesta pasta, no settings.local.json"),
        Scope::Other => Some("Sua empresa definiu isto"),
    };
    (on, who.map(str::to_owned))
}

/// Liga e desliga as anotações em todas as pastas, como o `/memory` do Claude Code.
pub fn set_notes(paths: &Paths, on: bool) -> Result<()> {
    let file = paths.claude.join("settings.json");
    let mut fields = Fields::read(&file)?;
    let off = Value::Bool(false);
    // Ligadas é como elas já vêm.
    fields.set(NOTES_ON, (!on).then_some(&off), 0)?;
    fields.write(&file)
}

/// Onde o Claude guarda o que anotou de um projeto.
fn notes_folder(paths: &Paths, work_dir: &Path, company: &Value) -> Option<PathBuf> {
    if work_dir.as_os_str().is_empty() || path::is_remote(work_dir) {
        return None;
    }
    let chosen = setting(paths, work_dir, company, "autoMemoryDirectory");
    // O que vem com o projeto não pode levar para outro lugar.
    let mut chosen = chosen.iter().rev().filter(|(scope, _)| *scope != Scope::Project);
    if let Some(folder) = chosen.find_map(|(_, value)| value.as_str()) {
        let folder = match folder.strip_prefix("~/") {
            Some(rest) => super::config::home().join(rest),
            None => PathBuf::from(folder),
        };
        return (folder.is_absolute() && !path::is_remote(&folder)).then_some(folder);
    }
    let projects = paths.claude.join("projects");
    let name = folder_name(&repository(work_dir));
    if name.len() <= LONGEST_NAME {
        return Some(projects.join(name).join("memory"));
    }
    // Um nome longo é cortado e ganha uma soma no fim.
    let start = format!("{}-", &name[..LONGEST_NAME]);
    let mut folders = std::fs::read_dir(projects).into_iter().flatten().flatten();
    let folder = folders.find(|entry| entry.file_name().to_string_lossy().starts_with(&start));
    folder.map(|folder| folder.path().join("memory"))
}

/// O caminho como o Claude Code o transforma em um nome: o que não é letra ou número vira hífen.
fn folder_name(folder: &Path) -> String {
    let text = folder.display().to_string();
    let safe = |unit: u16| match u8::try_from(unit) {
        Ok(byte) if byte.is_ascii_alphanumeric() => char::from(byte),
        _ => '-',
    };
    text.encode_utf16().map(safe).collect()
}

/// A raiz do repositório, que é a mesma para todas as cópias separadas dele; sem um, a própria pasta.
fn repository(work_dir: &Path) -> PathBuf {
    for folder in work_dir.ancestors() {
        let git = folder.join(".git");
        if git.is_dir() {
            return folder.to_owned();
        }
        // Em uma cópia separada, é um texto que leva a `.git/worktrees/nome` da original.
        if let Ok(text) = std::fs::read_to_string(&git) {
            let place = text.trim().strip_prefix("gitdir:").map(str::trim);
            let place = place.map(|place| folder.join(place.replace('/', "\\")));
            let original = place.as_deref().and_then(|place| {
                let copies = place.parent().filter(|copies| copies.ends_with("worktrees"))?;
                copies.parent()?.parent()
            });
            return original.unwrap_or(folder).to_owned();
        }
    }
    work_dir.to_owned()
}

// Ler e gravar

/// Um texto como está no disco.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Text {
    /// Com as linhas separadas por `\n`.
    pub content: String,
    windows_lines: bool,
    mark: bool,
}

/// Nada, se o arquivo não existe.
pub fn load(file: &Path) -> Result<Option<Text>> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    match std::fs::metadata(file) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(data) if data.len() > MAX_FILE => bail!("{name} é grande demais para editar aqui"),
        _ => {}
    }
    let bytes = std::fs::read(file).with_context(|| format!("não foi possível ler {name}"))?;
    let text = String::from_utf8(bytes).ok();
    // Regravado, um texto em outra codificação perderia letras.
    let text = text.with_context(|| format!("{name} não está em UTF-8: abra em outro editor"))?;
    let plain = text.strip_prefix('\u{FEFF}');
    let content = plain.unwrap_or(&text);
    let windows = content.matches("\r\n").count();
    Ok(Some(Text {
        windows_lines: windows * 2 > content.matches('\n').count(),
        mark: plain.is_some(),
        content: content.replace("\r\n", "\n"),
    }))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Saved {
    Done(Text),
    /// O arquivo já não era o que o usuário abriu. Nada foi gravado; vem o que há nele agora.
    Changed(Option<Text>),
}

/// Grava o que o usuário escreveu, se o arquivo ainda é o que ele abriu (`before`).
pub fn save(file: &Path, before: Option<&Text>, content: &str) -> Result<Saved> {
    let is_text = file.extension().is_some_and(|end| end.eq_ignore_ascii_case("md"));
    ensure!(file.is_absolute() && is_text, "este arquivo não é editado aqui");
    let now = load(file)?;
    if now.as_ref() != before {
        return Ok(Saved::Changed(now));
    }
    let text = Text {
        content: content.to_owned(),
        ..now.unwrap_or_default()
    };
    let mut written = text.content.clone();
    if text.windows_lines {
        written = written.replace('\n', "\r\n");
    }
    if text.mark {
        written.insert(0, '\u{FEFF}');
    }
    // Um atalho continua sendo um: quem muda é o arquivo a que ele leva.
    let real = file.canonicalize().unwrap_or_else(|_| file.to_owned());
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    disk::replace(&real, written).with_context(|| format!("não foi possível salvar {name}"))?;
    Ok(Saved::Done(text))
}

/// Apaga um dos textos que a tela mostrou. O de uma anotação também sai do índice delas.
pub fn remove(paths: &Paths, work_dir: &Path, company: &Value, file: &str) -> Result<()> {
    let all = read(paths, work_dir, company).files;
    let item = all.iter().find(|item| item.file == file && item.exists);
    let item = item.context("este arquivo não existe mais")?;
    ensure!(item.kind != MemoryKind::Company, "este arquivo é da sua empresa");
    let file = Path::new(file);
    std::fs::remove_file(file).context("não foi possível apagar o arquivo")?;
    let index = all
        .iter()
        .find(|other| other.kind == MemoryKind::Note && other.name == INDEX);
    if let Some(index) = index.filter(|_| item.kind == MemoryKind::Note && item.name != INDEX) {
        let index = Path::new(&index.file);
        if let Some(text) = load(index)? {
            let link = format!("]({})", item.name.replace('\\', "/"));
            let kept = text.content.split_inclusive('\n');
            let kept: String = kept.filter(|line| !line.contains(&link)).collect();
            if kept != text.content {
                save(index, Some(&text), &kept)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("sharkagent-{name}-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_text_is_saved_only_over_what_was_read() {
        let folder = folder("memoria");
        let file = folder.join("CLAUDE.md");
        assert_eq!(load(&file).unwrap(), None);
        std::fs::write(&file, "\u{FEFF}um\r\ndois\r\n").unwrap();
        let opened = load(&file).unwrap().unwrap();
        assert_eq!(opened.content, "um\ndois\n");
        let Saved::Done(saved) = save(&file, Some(&opened), "um\ntrês\n").unwrap() else {
            panic!("não gravou");
        };
        let bytes = std::fs::read_to_string(&file).unwrap();
        assert_eq!(bytes, "\u{FEFF}um\r\ntrês\r\n", "as linhas continuam como eram");

        std::fs::write(&file, "de outro programa\n").unwrap();
        let clash = save(&file, Some(&saved), "meu\n").unwrap();
        let Saved::Changed(Some(now)) = clash else {
            panic!("gravou por cima");
        };
        assert_eq!(now.content, "de outro programa\n");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "de outro programa\n",
            "nada foi perdido"
        );
        save(&file, Some(&now), "meu\n").unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(save(&file, Some(&now), "meu\n").unwrap(), Saved::Changed(None));
        assert!(matches!(save(&file, None, "novo").unwrap(), Saved::Done(_)));

        std::fs::write(&file, b"caf\xe9").unwrap();
        assert!(load(&file).unwrap_err().to_string().contains("UTF-8"));
        assert!(save(&folder.join("x.exe"), None, "a").is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn copies_of_a_project_share_its_notes() {
        let folder = folder("copias");
        let project = folder.join("projeto");
        std::fs::create_dir_all(project.join(".git/worktrees/copia")).unwrap();
        std::fs::create_dir_all(project.join("dentro")).unwrap();
        let copy = folder.join("copia");
        std::fs::create_dir_all(&copy).unwrap();
        let place = project.join(".git/worktrees/copia").display().to_string();
        std::fs::write(
            copy.join(".git"),
            format!("gitdir: {}\n", place.replace('\\', "/")),
        )
        .unwrap();
        for work_dir in [&project, &project.join("dentro"), &copy] {
            assert_eq!(path::key(&repository(work_dir)), path::key(&project));
        }
        assert_eq!(repository(&folder.join("solta")), folder.join("solta"));
        assert_eq!(folder_name(Path::new(r"D:\Não é_isso.x")), "D--N-o---isso-x");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_files_a_rule_is_for_are_shown() {
        for (text, expected) in [
            (
                "---\npaths:\n  - \"src/**\"\n  - docs/*\nx: 1\n---\nA",
                "src/**, docs/*",
            ),
            ("---\r\npaths: \"src/**\"\r\n---\r\nA", "src/**"),
            ("---\npaths: [a, 'b']\n---\n", "a, b"),
            ("paths: nada", ""),
            ("---\nname: x\n---\n", ""),
        ] {
            assert_eq!(only(text), expected);
        }
    }
}
