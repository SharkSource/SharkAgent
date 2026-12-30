//! De onde vêm skills e plugins novos: uma pasta do computador ou um repositório público
//! do GitHub. Do GitHub vem primeiro só a lista de arquivos, e depois os escolhidos.

use super::collection::SKIPPED;
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, StatusCode, Url};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(60);
/// Para não percorrer um disco inteiro quando a pasta escolhida é a errada.
const MAX_LISTED: usize = 20_000;
const MAX_FILE: u64 = 30_000_000;
const MARKETPLACE: &str = ".claude-plugin/marketplace.json";
/// O GitHub recusa pedidos sem identificação; esta não diz nada sobre o usuário.
const AGENT: &str = "desktop-client";

/// Endereços do GitHub; os testes usam um servidor próprio.
#[derive(Debug, Clone)]
pub struct GitHub {
    pub api: String,
    pub raw: String,
}

impl Default for GitHub {
    fn default() -> Self {
        Self {
            api: "https://api.github.com".into(),
            raw: "https://raw.githubusercontent.com".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    GitHub {
        owner: String,
        repo: String,
        /// Ramo, etiqueta ou commit; "HEAD" é o ramo principal.
        reference: String,
        /// Pasta dentro do repositório; vazia, ele inteiro.
        path: String,
    },
    Folder(PathBuf),
}

impl Place {
    /// Aceita "dono/repositório" e os endereços que o navegador mostra.
    pub fn parse(address: &str) -> Result<Self> {
        let address = address.trim();
        let end = address.find(['?', '#']).unwrap_or(address.len());
        let address = &address[..end];
        let bare = ["https://", "http://", "git@"]
            .iter()
            .find_map(|start| address.strip_prefix(start))
            .unwrap_or(address);
        let bare = bare.strip_prefix("www.").unwrap_or(bare);
        let hosted = ["github.com/", "github.com:"]
            .iter()
            .find_map(|host| bare.strip_prefix(host));
        ensure!(
            hosted.is_some() || bare == address,
            "só dá para instalar de github.com ou de uma pasta"
        );
        let parts: Vec<_> = hosted
            .unwrap_or(bare)
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let valid = |name: &str| {
            let letters = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
            !name.is_empty() && !name.starts_with('.') && name.chars().all(letters)
        };
        let [owner, repo, rest @ ..] = &parts[..] else {
            bail!("escreva o endereço como dono/repositório");
        };
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        ensure!(
            valid(owner) && valid(repo),
            "escreva o endereço como dono/repositório"
        );
        let (reference, path) = match rest {
            ["tree", reference, path @ ..] => (*reference, path),
            // Endereço de um arquivo: vale a pasta dele.
            ["blob", reference, path @ .., _] => (*reference, path),
            _ => ("HEAD", &[][..]),
        };
        let path = path.join("/");
        ensure!(valid(reference), "o ramo deste endereço tem um nome inválido");
        ensure!(
            path.is_empty() || is_safe(&path),
            "o endereço tem um caminho inválido"
        );
        Ok(Self::GitHub {
            owner: (*owner).to_owned(),
            repo: repo.to_owned(),
            reference: reference.to_owned(),
            path,
        })
    }

    /// Uma pasta dentro desta.
    pub fn join(&self, inner: &str) -> Self {
        let mut place = self.clone();
        match &mut place {
            _ if inner.is_empty() => {}
            Self::GitHub { path, .. } if path.is_empty() => inner.clone_into(path),
            Self::GitHub { path, .. } => *path = format!("{path}/{inner}"),
            Self::Folder(folder) => folder.extend(inner.split('/')),
        }
        place
    }

    /// Como mostrar ao usuário.
    pub fn label(&self) -> String {
        match self {
            Self::GitHub {
                owner, repo, path, ..
            } => {
                let path = if path.is_empty() {
                    String::new()
                } else {
                    format!("/{path}")
                };
                format!("github.com/{owner}/{repo}{path}")
            }
            Self::Folder(folder) => folder.display().to_string(),
        }
    }

    /// Último pedaço do caminho: dá nome ao que está na raiz.
    fn name(&self) -> String {
        match self {
            Self::GitHub { repo, path, .. } => last(path).unwrap_or(repo).to_owned(),
            Self::Folder(folder) => {
                let name = folder.file_name();
                name.map_or_else(String::new, |name| name.to_string_lossy().into_owned())
            }
        }
    }
}

fn last(path: &str) -> Option<&str> {
    path.rsplit('/').next().filter(|name| !name.is_empty())
}

/// Um caminho que continua dentro da pasta de destino e que o Windows aceita. O nome vem
/// de fora: sem isto, "../x", "C:x" ou "a:b" gravariam em outro lugar.
pub fn is_safe(path: &str) -> bool {
    path.split('/').all(|part| {
        let odd = |c: char| c.is_control() || "\\:*?\"<>|".contains(c);
        !part.is_empty() && !part.ends_with(['.', ' ']) && !part.contains(odd)
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Relativo à raiz, com "/".
    pub path: String,
    pub size: u64,
}

enum Root {
    Folder(PathBuf),
    GitHub { client: Client, base: Url },
}

/// Os arquivos de um lugar, ainda não baixados.
pub struct Tree {
    pub place: Place,
    pub files: Vec<Entry>,
    /// Arquivos cujo nome não pode ser gravado aqui.
    pub invalid: Vec<String>,
    /// Plugins que o `marketplace.json` descreve, pela pasta.
    pub market: BTreeMap<String, Value>,
    root: Root,
}

impl Tree {
    pub async fn open(place: Place, client: &Client, github: &GitHub) -> Result<Self> {
        let (found, root) = match &place {
            Place::Folder(folder) => {
                let folder = folder.clone();
                let start = folder.clone();
                let listed = tokio::task::spawn_blocking(move || {
                    let mut files = Vec::new();
                    walk(&start, "", &mut files).map(|()| files)
                });
                (listed.await??, Root::Folder(folder))
            }
            Place::GitHub {
                owner,
                repo,
                reference,
                path,
            } => {
                let base = format!("{}/repos/{owner}/{repo}", github.api);
                let commit = ask(client, &format!("{base}/commits/{reference}")).await?;
                let sha = commit["sha"]
                    .as_str()
                    .context("o GitHub respondeu algo inesperado")?;
                let tree = ask(client, &format!("{base}/git/trees/{sha}?recursive=1")).await?;
                ensure!(
                    tree["truncated"] != true,
                    "o repositório é grande demais para ser listado"
                );
                let items = tree["tree"].as_array().into_iter().flatten();
                // Atalhos ficam de fora: apontariam para qualquer lugar.
                let files = items.filter(|item| item["type"] == "blob" && item["mode"] != "120000");
                let prefix = if path.is_empty() {
                    String::new()
                } else {
                    format!("{path}/")
                };
                let files = files.filter_map(|item| {
                    Some(Entry {
                        path: item["path"].as_str()?.strip_prefix(&prefix)?.to_owned(),
                        size: item["size"].as_u64().unwrap_or_default(),
                    })
                });
                let mut base = Url::parse(&github.raw)?;
                let inside = path.split('/').filter(|part| !part.is_empty());
                base.path_segments_mut()
                    .map_err(|()| anyhow::anyhow!("endereço inválido"))?
                    .pop_if_empty()
                    .extend([owner, repo, sha])
                    .extend(inside);
                let root = Root::GitHub {
                    client: client.clone(),
                    base,
                };
                (files.collect(), root)
            }
        };
        let (files, invalid): (Vec<_>, Vec<_>) = found.into_iter().partition(|file| is_safe(&file.path));
        let mut tree = Self {
            place,
            files,
            invalid: invalid.into_iter().map(|file| file.path).collect(),
            market: BTreeMap::new(),
            root,
        };
        tree.market = tree.read_market().await;
        Ok(tree)
    }

    async fn read_market(&self) -> BTreeMap<String, Value> {
        if !self.files.iter().any(|file| file.path == MARKETPLACE) {
            return BTreeMap::new();
        }
        let text = self.read(MARKETPLACE).await.unwrap_or_default();
        let market: Value = serde_json::from_slice(&text).unwrap_or_default();
        let plugins = market["plugins"].as_array().into_iter().flatten();
        // Só os que estão neste repositório. Uma entrada que aponta para a raiz costuma
        // ser um grupo de skills, e elas já aparecem uma a uma.
        let here = plugins.filter_map(|plugin| {
            let folder = plugin["source"].as_str()?;
            let folder = folder.trim_start_matches("./").trim_matches('/');
            (!folder.is_empty() && is_safe(folder)).then(|| (folder.to_owned(), plugin.clone()))
        });
        here.filter(|(folder, _)| self.inside(folder).next().is_some())
            .collect()
    }

    /// Arquivos de uma pasta, com o caminho a partir dela. Vazia é a raiz.
    pub fn inside<'a>(&'a self, folder: &str) -> impl Iterator<Item = (&'a str, &'a Entry)> + use<'a> {
        let prefix = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        self.files.iter().filter_map(move |file| {
            let rest = file.path.strip_prefix(&prefix)?;
            Some((rest, file))
        })
    }

    /// Nome de uma pasta daqui.
    pub fn name(&self, folder: &str) -> String {
        last(folder).map_or_else(|| self.place.name(), str::to_owned)
    }

    pub async fn read(&self, path: &str) -> Result<Vec<u8>> {
        match &self.root {
            Root::Folder(folder) => {
                let file = path.split('/').fold(folder.clone(), |at, part| at.join(part));
                let size = std::fs::metadata(&file).map_or(0, |data| data.len());
                ensure!(size <= MAX_FILE, "{path} é grande demais");
                std::fs::read(&file).with_context(|| format!("não foi possível ler {path}"))
            }
            Root::GitHub { client, base } => {
                let mut url = base.clone();
                url.path_segments_mut()
                    .map_err(|()| anyhow::anyhow!("endereço inválido"))?
                    .extend(path.split('/'));
                let mut response = fetch(client, url.as_str()).await?;
                let mut body = Vec::new();
                // Conta o que chega: o tamanho que o servidor anuncia é opcional.
                while let Some(part) = response
                    .chunk()
                    .await
                    .with_context(|| format!("não foi possível baixar {path}"))?
                {
                    body.extend_from_slice(&part);
                    ensure!(body.len() as u64 <= MAX_FILE, "{path} é grande demais");
                }
                Ok(body)
            }
        }
    }
}

async fn fetch(client: &Client, url: &str) -> Result<reqwest::Response> {
    let request = client.get(url).header("user-agent", AGENT).timeout(TIMEOUT);
    let response = request
        .send()
        .await
        .context("não foi possível falar com o GitHub")?;
    match response.status() {
        status if status.is_success() => Ok(response),
        StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY => {
            bail!("não encontrado no GitHub; se o repositório for privado, baixe-o e escolha a pasta")
        }
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            bail!("o GitHub limitou as consultas deste computador; tente de novo em uma hora")
        }
        status => bail!("o GitHub respondeu com o erro {}", status.as_u16()),
    }
}

async fn ask(client: &Client, url: &str) -> Result<Value> {
    let response = fetch(client, url).await?;
    response
        .json()
        .await
        .context("o GitHub respondeu algo inesperado")
}

fn walk(folder: &Path, prefix: &str, files: &mut Vec<Entry>) -> Result<()> {
    let entries = std::fs::read_dir(folder);
    for entry in entries.with_context(|| format!("não foi possível ler {}", folder.display()))? {
        let entry = entry?;
        let (kind, name) = (
            entry.file_type()?,
            entry.file_name().to_string_lossy().into_owned(),
        );
        let path = format!("{prefix}{name}");
        if kind.is_dir() && !SKIPPED.contains(&name.as_str()) {
            walk(&entry.path(), &format!("{path}/"), files)?;
        } else if kind.is_file() {
            let size = entry.metadata()?.len();
            files.push(Entry { path, size });
            ensure!(
                files.len() <= MAX_LISTED,
                "a pasta tem arquivos demais; escolha uma mais específica"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_the_addresses_people_paste() {
        let parsed = |address: &str| match Place::parse(address) {
            Ok(Place::GitHub {
                owner,
                repo,
                reference,
                path,
            }) => format!("{owner} {repo} {reference} {path}"),
            other => panic!("{address}: {other:?}"),
        };
        for address in [
            "a/b",
            "github.com/a/b",
            " https://github.com/a/b/ ",
            "https://www.github.com/a/b.git",
            "git@github.com:a/b.git",
            "https://github.com/a/b?tab=readme-ov-file#uso",
            "https://github.com/a/b/issues",
        ] {
            assert_eq!(parsed(address), "a b HEAD ", "{address}");
        }
        assert_eq!(parsed("https://github.com/a/b/tree/v1.2"), "a b v1.2 ");
        assert_eq!(
            parsed("https://github.com/a/b/tree/main/skills/x"),
            "a b main skills/x"
        );
        assert_eq!(
            parsed("https://github.com/a/b/blob/main/skills/x/SKILL.md"),
            "a b main skills/x"
        );
        for address in [
            "",
            "a",
            "https://gitlab.com/a/b",
            "https://github.com/a",
            "../b",
            "a/..",
            "a b/c",
            "https://github.com/a/b/tree/main/../../x",
            "https://github.com/a/b/tree/..",
        ] {
            assert!(Place::parse(address).is_err(), "{address}");
        }
    }

    #[test]
    fn unsafe_names_are_refused() {
        for path in ["a/b.md", ".mcp.json", "ação/é.md"] {
            assert!(is_safe(path), "{path}");
        }
        for path in [
            "../a", "a/../b", "/a", "a//b", "C:x", "a\\b", "a:b", "a.", "a /b", ".",
        ] {
            assert!(!is_safe(path), "{path}");
        }
    }
}
