//! O que o app pede ao git: as alterações de uma pasta e a cópia separada em que uma conversa
//! trabalha. Só em pastas em que o usuário confia: a configuração de um repositório pode rodar
//! programas.

use super::paths::is_remote;
use super::shell::{find_program, hidden};
use crate::diff::{Block, Kind};
use crate::protocol::{ChangeKind, FileChange, Piece};
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);
/// Copiar um projeto grande demora mais.
const COPY_TIMEOUT: Duration = Duration::from_secs(120);
/// Quanto mostrar de cada arquivo, em linhas, e quantos arquivos.
const MOST_LINES: usize = 1_000;
const MOST_FILES: usize = 300;
/// Um arquivo novo maior que isto aparece só pelo nome.
const MAX_FILE: u64 = 512 * 1024;
/// O que o git usa como "nada" quando ainda não há nenhum commit.
const EMPTY: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

async fn run(folder: &Path, args: &[&str], timeout: Duration) -> Result<Vec<u8>> {
    let mut git = hidden(find_program("git").context("o git não está instalado neste computador")?);
    // O `fsmonitor` e os hooks da pasta rodariam um programa.
    git.args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=off"])
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .current_dir(folder)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(timeout, git.output())
        .await
        .context("o git demorou demais")?
        .context("o git não abriu")?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        bail!("{}", reason.trim().lines().last().unwrap_or("o git falhou"));
    }
    Ok(output.stdout)
}

async fn line(folder: &Path, args: &[&str]) -> Result<String> {
    let text = run(folder, args, TIMEOUT).await?;
    Ok(String::from_utf8_lossy(&text).trim().to_owned())
}

/// Se a pasta está em um repositório, sem perguntar ao git.
pub fn has_repository(folder: &Path) -> bool {
    !is_remote(folder) && folder.ancestors().any(|folder| folder.join(".git").exists())
}

/// O que mudou na pasta desde o último commit, com os arquivos novos.
pub async fn changes(folder: &Path) -> Result<Vec<FileChange>> {
    ensure!(
        has_repository(folder),
        "esta pasta não está em um repositório git"
    );
    let head = line(folder, &["rev-parse", "--verify", "-q", "HEAD"]).await;
    let base = head.unwrap_or_else(|_| EMPTY.to_owned());
    let common = ["--no-renames", "--relative", "--no-ext-diff", "--no-textconv"];
    let with = |own: &[&'static str]| {
        let args = ["diff"].into_iter().chain(own.iter().copied()).chain(common);
        args.map(str::to_owned).chain([base.clone()]).collect::<Vec<_>>()
    };
    let (counts, patch) = (with(&["--numstat", "-z"]), with(&["--no-color", "-U3"]));
    let (counts, patch): (Vec<_>, Vec<_>) = (
        counts.iter().map(String::as_str).collect(),
        patch.iter().map(String::as_str).collect(),
    );
    let others = ["ls-files", "--others", "--exclude-standard", "-z"];
    let (counts, patch, others) = tokio::try_join!(
        run(folder, &counts, TIMEOUT),
        run(folder, &patch, TIMEOUT),
        run(folder, &others, TIMEOUT)
    )?;
    let mut files = read_patch(
        &String::from_utf8_lossy(&counts),
        &String::from_utf8_lossy(&patch),
    );
    let others = String::from_utf8_lossy(&others).into_owned();
    let folder = folder.to_owned();
    let fresh = tokio::task::spawn_blocking(move || {
        let others = others.split('\0').filter(|name| !name.is_empty());
        let fresh = others.take(MOST_FILES).map(|name| fresh(&folder, name));
        fresh.collect::<Vec<_>>()
    });
    files.extend(fresh.await?);
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.truncate(MOST_FILES);
    Ok(files)
}

/// Um arquivo que o git ainda não acompanha.
fn fresh(folder: &Path, name: &str) -> FileChange {
    let file = folder.join(name);
    let mut change = FileChange {
        path: name.to_owned(),
        kind: ChangeKind::New,
        ..FileChange::default()
    };
    let is_small =
        std::fs::symlink_metadata(&file).is_ok_and(|info| info.is_file() && info.len() <= MAX_FILE);
    let text = is_small.then(|| std::fs::read(&file).ok()).flatten();
    let text = text.and_then(|bytes| String::from_utf8(bytes).ok());
    match text.filter(|text| !text.contains('\0')) {
        Some(text) => {
            change.added = text.lines().count();
            change.cut = change.added > MOST_LINES;
            let lines: Vec<_> = text.lines().take(MOST_LINES).collect();
            if !lines.is_empty() {
                change.pieces.push(Piece {
                    line: Some(1),
                    blocks: vec![Block {
                        kind: Kind::Added,
                        text: lines.join("\n"),
                    }],
                });
            }
        }
        None => change.opaque = true,
    }
    change
}

/// Junta as contagens, que dão o nome certo de cada arquivo, com as linhas, que vêm na mesma ordem.
fn read_patch(counts: &str, patch: &str) -> Vec<FileChange> {
    let mut sections: Vec<Vec<&str>> = Vec::new();
    for line in patch.split('\n') {
        if line.starts_with("diff --git ") {
            sections.push(Vec::new());
        } else if let Some(section) = sections.last_mut() {
            section.push(line.strip_suffix('\r').unwrap_or(line));
        }
    }
    let counts = counts.split('\0').filter_map(|line| {
        let mut parts = line.splitn(3, '\t');
        Some((parts.next()?, parts.next()?, parts.next()?))
    });
    let files = counts.zip(sections.into_iter().map(Some).chain(std::iter::repeat(None)));
    let files = files.map(|((added, removed, path), section)| {
        let section = section.unwrap_or_default();
        let start = section.iter().position(|line| line.starts_with("@@ "));
        let (head, body) = section.split_at(start.unwrap_or(section.len()));
        let has = |mark: &str| head.iter().any(|line| line.starts_with(mark));
        let mut change = FileChange {
            path: path.to_owned(),
            kind: match () {
                () if has("new file mode") => ChangeKind::New,
                () if has("deleted file mode") => ChangeKind::Deleted,
                () => ChangeKind::Edited,
            },
            added: added.parse().unwrap_or(0),
            removed: removed.parse().unwrap_or(0),
            opaque: added == "-",
            ..FileChange::default()
        };
        (change.pieces, change.cut) = read_pieces(body);
        change
    });
    files.collect()
}

fn read_pieces(body: &[&str]) -> (Vec<Piece>, bool) {
    let mut pieces: Vec<Piece> = Vec::new();
    for (count, line) in body.iter().enumerate() {
        if count == MOST_LINES {
            return (pieces, true);
        }
        if line.starts_with("@@ ") {
            // "@@ -12,4 +12,5 @@": a primeira linha, como está no arquivo de agora.
            let start = line.split(" +").nth(1).unwrap_or_default();
            let start = start.split([',', ' ']).next().unwrap_or_default();
            pieces.push(Piece {
                line: start.parse().ok(),
                blocks: Vec::new(),
            });
            continue;
        }
        let kind = match line.chars().next() {
            Some(' ') => Kind::Same,
            Some('+') => Kind::Added,
            Some('-') => Kind::Removed,
            // "\ No newline at end of file" e a sobra do fim.
            _ => continue,
        };
        let Some(piece) = pieces.last_mut() else { continue };
        let text = &line[1..];
        match piece.blocks.last_mut() {
            Some(block) if block.kind == kind => {
                block.text.push('\n');
                block.text.push_str(text);
            }
            _ => piece.blocks.push(Block {
                kind,
                text: text.to_owned(),
            }),
        }
    }
    (pieces, false)
}

/// Cria em `copies` uma cópia do projeto só para uma conversa, com um ramo próprio, a partir do
/// último commit. Devolve a pasta equivalente a `folder` dentro dela.
pub async fn copy(folder: &Path, copies: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        has_repository(folder),
        "só dá para trabalhar em uma cópia separada em um projeto com git"
    );
    let head = line(folder, &["rev-parse", "--verify", "-q", "HEAD"]).await;
    ensure!(
        head.is_ok(),
        "este projeto ainda não tem nenhum commit; grave um antes de trabalhar em uma cópia separada"
    );
    let root = PathBuf::from(line(folder, &["rev-parse", "--show-toplevel"]).await?);
    let inside = line(folder, &["rev-parse", "--show-prefix"]).await?;
    let short: String = id.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
    let name = root.file_name().map(|name| name.to_string_lossy().into_owned());
    let copy = copies.join(format!("{}-{short}", name.unwrap_or_else(|| "projeto".into())));
    std::fs::create_dir_all(copies).context("não foi possível criar a pasta das cópias")?;
    let (branch, place) = (format!("sharkagent/{short}"), copy.to_string_lossy());
    let args = ["worktree", "add", "-q", "-b", &branch, &place, "HEAD"];
    run(folder, &args, COPY_TIMEOUT)
        .await
        .context("o git não criou a cópia separada")?;
    let mut work_dir = copy;
    work_dir.extend(inside.split('/').filter(|part| !part.is_empty()));
    Ok(work_dir)
}

/// Desfaz a cópia. O que não foi gravado em um commit a mantém, e o ramo dela só é apagado se já
/// estiver junto do resto. Devolve se a pasta saiu.
pub async fn discard(copy: &Path, project: &Path) -> Result<bool> {
    if !copy.is_dir() {
        return Ok(true);
    }
    let root = line(copy, &["rev-parse", "--show-toplevel"]).await?;
    let branch = line(copy, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    let removed = run(project, &["worktree", "remove", &root], COPY_TIMEOUT).await;
    if removed.is_ok() && branch.starts_with("sharkagent/") {
        // Recusado se há commits só nele; aí ele fica.
        _ = run(project, &["branch", "-q", "-d", &branch], TIMEOUT).await;
    }
    Ok(removed.is_ok())
}

#[cfg(test)]
mod tests {
    use super::super::events::uuid;
    use super::*;

    async fn git(folder: &Path, args: &[&str]) {
        let who = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "core.autocrlf=false",
        ];
        let args: Vec<_> = who.iter().chain(args).copied().collect();
        run(folder, &args, TIMEOUT).await.unwrap();
    }

    async fn repository() -> PathBuf {
        let root = std::env::temp_dir().join(format!("sharkagent-{}", uuid()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        git(&root, &["init", "-q"]).await;
        root
    }

    fn row(change: &FileChange) -> (&str, ChangeKind, usize, usize) {
        (&change.path, change.kind, change.added, change.removed)
    }

    #[tokio::test]
    async fn reads_what_changed_since_the_last_commit() {
        let root = repository().await;
        let write = |name: &str, text: &[u8]| std::fs::write(root.join(name), text).unwrap();
        write("ação nova.txt", "um\n-- dois\ntrês\n".as_bytes());
        let first = changes(&root).await.unwrap();
        assert_eq!(
            first.iter().map(row).collect::<Vec<_>>(),
            [("ação nova.txt", ChangeKind::New, 3, 0)]
        );
        write("b.bin", b"\0\x01");
        write("fora.txt", b"x\n");
        git(&root, &["add", "."]).await;
        // Antes do primeiro commit, tudo é novo.
        assert_eq!(changes(&root).await.unwrap().len(), 3);
        git(&root, &["commit", "-qm", "x"]).await;
        assert_eq!(changes(&root).await.unwrap(), []);
        // Uma linha removida que começa com "--" não é um cabeçalho.
        write("ação nova.txt", "um\ntrês\nquatro\n".as_bytes());
        write("b.bin", b"\0\x02");
        std::fs::remove_file(root.join("fora.txt")).unwrap();
        write("sub/c.txt", b"");
        let files = changes(&root).await.unwrap();
        let expected = [
            ("ação nova.txt", ChangeKind::Edited, 1, 1),
            ("b.bin", ChangeKind::Edited, 0, 0),
            ("fora.txt", ChangeKind::Deleted, 0, 1),
            ("sub/c.txt", ChangeKind::New, 0, 0),
        ];
        assert_eq!(files.iter().map(row).collect::<Vec<_>>(), expected);
        assert!(files[1].opaque);
        let [
            Piece {
                line: Some(1),
                blocks,
            },
        ] = &files[0].pieces[..]
        else {
            panic!("{:?}", files[0].pieces)
        };
        let blocks: Vec<_> = blocks.iter().map(|block| (block.kind, &*block.text)).collect();
        let expected = [
            (Kind::Same, "um"),
            (Kind::Removed, "-- dois"),
            (Kind::Same, "três"),
            (Kind::Added, "quatro"),
        ];
        assert_eq!(blocks, expected);
        let inside = changes(&root.join("sub")).await.unwrap();
        assert_eq!(inside[0].path, "c.txt", "só o que está na pasta");
        assert_eq!(inside.len(), 1);
        _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_copy_with_work_in_it_is_kept() {
        let root = repository().await;
        let copies = root.with_extension("copias");
        assert!(copy(&root, &copies, "1234").await.is_err(), "sem nenhum commit");
        std::fs::write(root.join("sub/a.txt"), "um\n").unwrap();
        git(&root, &["add", "."]).await;
        git(&root, &["commit", "-qm", "x"]).await;
        let made = copy(&root.join("sub"), &copies, "abcd-efgh-ijkl").await.unwrap();
        assert!(made.ends_with("sub") && made.starts_with(&copies));
        assert_eq!(std::fs::read_to_string(made.join("a.txt")).unwrap().trim(), "um");
        std::fs::write(made.join("a.txt"), "dois\n").unwrap();
        assert_eq!(changes(&root).await.unwrap(), [], "a pasta do usuário não muda");
        assert!(!discard(&made, &root).await.unwrap());
        assert!(made.join("a.txt").exists());
        git(&made, &["checkout", "-q", "."]).await;
        assert!(discard(&made, &root).await.unwrap());
        assert!(!made.exists());
        assert_eq!(
            line(&root, &["branch", "--list", "sharkagent/*"]).await.unwrap(),
            ""
        );
        _ = std::fs::remove_dir_all(root);
        _ = std::fs::remove_dir_all(copies);
    }
}
