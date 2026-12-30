//! Os arquivos de uma pasta de trabalho, para o usuário citar com "@".

use super::paths::is_remote;
use super::shell::{find_program, hidden};
use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

/// Mais que isto deixaria a busca lenta a cada letra.
const MOST: usize = 20_000;
const TIMEOUT: Duration = Duration::from_secs(5);
/// O que se gera ou se baixa, e ninguém cita.
const SKIPPED: [&str; 5] = [".git", "node_modules", "target", ".venv", "__pycache__"];

/// Caminhos dentro de `folder`, com "/". Em um repositório, sem o que o git ignora.
pub async fn list(folder: &Path) -> Vec<String> {
    if is_remote(folder) || !folder.is_dir() {
        return Vec::new();
    }
    if let Some(files) = tracked(folder).await {
        return files;
    }
    let folder = folder.to_owned();
    let walk = tokio::task::spawn_blocking(move || walk(&folder));
    walk.await.unwrap_or_default()
}

async fn tracked(folder: &Path) -> Option<Vec<String>> {
    let mut git = hidden(find_program("git")?);
    // Sem o `fsmonitor`: a configuração de uma pasta de fora poderia rodar um programa por ele.
    git.args(["-c", "core.fsmonitor=false", "ls-files", "-z"])
        .args(["--cached", "--others", "--exclude-standard"])
        .current_dir(folder)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(TIMEOUT, git.output()).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let files = text.split('\0').filter(|file| !file.is_empty());
    output
        .status
        .success()
        .then(|| files.take(MOST).map(str::to_owned).collect())
}

/// Do mais raso para o mais fundo: se passar do limite, falta o que está mais longe.
fn walk(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = VecDeque::from([(root.to_owned(), String::new())]);
    while let Some((folder, prefix)) = folders.pop_front() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            // Um atalho pode levar para fora da pasta ou dar voltas.
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() && !SKIPPED.contains(&name.as_str()) {
                folders.push_back((entry.path(), format!("{prefix}{name}/")));
            } else if kind.is_file() {
                files.push(format!("{prefix}{name}"));
            }
            if files.len() == MOST {
                return files;
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lists_what_can_be_cited() {
        let root = std::env::temp_dir().join(format!("sharkagent-{}", crate::agent::events::uuid()));
        for file in ["a b.txt", "src/ação.rs", "node_modules/x.js", "gerado/y.txt"] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        let sorted = |mut files: Vec<String>| {
            files.sort();
            files
        };
        assert_eq!(sorted(walk(&root)), ["a b.txt", "gerado/y.txt", "src/ação.rs"]);
        std::fs::write(root.join(".gitignore"), "gerado/\nnode_modules/").unwrap();
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&root)
            .status();
        assert!(git.unwrap().success());
        assert_eq!(
            sorted(list(&root).await),
            [".gitignore", "a b.txt", "src/ação.rs"]
        );
        std::fs::remove_dir_all(root).unwrap();
        assert!(list(Path::new(r"\\servidor\pasta")).await.is_empty());
    }
}
