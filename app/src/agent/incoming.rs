//! Instalação e atualização das skills que vêm de fora. Os arquivos vão primeiro para uma pasta de
//! espera, são mostrados ao usuário e só com o sim dele entram na pasta de skills do Claude Code: o
//! que se instala é exatamente o que foi mostrado.

use super::config::Paths;
use super::events::uuid;
use super::runs;
use super::skills::{self, Origin, Origins, SkillFile};
use super::source::{Place, Tree};
use crate::protocol::{Offer, ReviewFile, ReviewItem, SkillSource, SkillUse, Source};
use anyhow::{Context, Result, bail, ensure};
use reqwest::Client;
use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

const SKILL: &str = "SKILL.md";
/// Quem tem um destes é uma loja ou um plugin.
const PLUGIN: [&str; 2] = [".claude-plugin/marketplace.json", ".claude-plugin/plugin.json"];
/// Quantos arquivos baixar ao mesmo tempo.
const PARALLEL: usize = 12;
const MAX_FILES: usize = 3000;
const MAX_SIZE: u64 = 100_000_000;
/// Acima disto, o texto de um arquivo não vai para a tela; nem o que passar da soma.
const MAX_TEXT: u64 = 200_000;
const MAX_TEXTS: usize = 4_000_000;

/// Uma adição em andamento.
pub struct Adding {
    pub ticket: u64,
    pub tree: Option<Arc<Tree>>,
    pub staged: Option<Staged>,
}

/// O que está na pasta de espera.
pub struct Staged {
    folder: PathBuf,
    items: Vec<StagedItem>,
}

struct StagedItem {
    from: PathBuf,
    /// Nome da pasta no Claude Code.
    target: String,
    name: String,
    origin: Origin,
    update: bool,
}

/// Joga fora o que ficou de uma adição abandonada.
pub fn clean(paths: &Paths) {
    _ = std::fs::remove_dir_all(&paths.incoming);
}

/// As pastas que são uma skill.
fn roots(tree: &Tree) -> Vec<String> {
    let found = tree.files.iter().filter_map(|entry| {
        let folder = entry.path.strip_suffix(SKILL)?;
        (folder.is_empty() || folder.ends_with('/')).then(|| folder.trim_end_matches('/').to_owned())
    });
    found.collect()
}

/// As skills do usuário, pela pasta e pelo nome, em minúsculas.
fn installed(paths: &Paths) -> HashSet<String> {
    let all = skills::skills(paths, Path::new(""), &[]).into_iter();
    all.flat_map(|skill| [skill.id.to_lowercase(), skill.name.to_lowercase()])
        .collect()
}

/// O que há para instalar em um lugar.
pub async fn browse(paths: &Paths, client: &Client, source: Source) -> Result<(Arc<Tree>, Vec<Offer>)> {
    let place = match source {
        Source::GitHub(address) => Place::parse(&address)?,
        Source::Folder(folder) => Place::Folder(folder.into()),
    };
    let tree = Arc::new(Tree::open(place, client, &paths.github).await?);
    let mut skills = roots(&tree);
    // O que está dentro de outra skill vem com ela.
    let whole = skills.iter().filter(|folder| !folder.is_empty());
    let whole: Vec<_> = whole.map(|folder| format!("{folder}/")).collect();
    skills.retain(|folder| !whole.iter().any(|outer| folder.starts_with(outer)));
    // A mesma skill pode aparecer traduzida ou copiada para outros programas; vale a que
    // está mais perto da raiz.
    skills.sort_by_key(|folder| (folder.split('/').count(), folder.clone()));
    let mut seen = HashSet::new();
    skills.retain(|folder| seen.insert(tree.name(folder).to_lowercase()));
    let is_plugin = tree.files.iter().any(|file| PLUGIN.contains(&file.path.as_str()));
    ensure!(
        !skills.is_empty() || !is_plugin,
        "aqui há plugins, e não skills soltas; em Plugins, use Adicionar e depois Adicionar loja"
    );
    ensure!(
        !skills.is_empty(),
        "não há skills aqui; uma skill é uma pasta com um arquivo SKILL.md"
    );

    let (mut reading, gate) = (JoinSet::new(), Arc::new(Semaphore::new(PARALLEL)));
    for path in skills {
        let (tree, gate) = (Arc::clone(&tree), Arc::clone(&gate));
        reading.spawn(async move {
            let _turn = gate.acquire().await;
            offer(&tree, path).await
        });
    }
    let mut offers = reading.join_all().await;
    let own = installed(paths);
    for offer in &mut offers {
        let folder = tree.name(&offer.path).to_lowercase();
        offer.present = own.contains(&offer.name.to_lowercase()) || own.contains(&folder);
    }
    offers.sort_by_key(|offer| offer.name.to_lowercase());
    Ok((tree, offers))
}

async fn offer(tree: &Tree, path: String) -> Offer {
    let (mut files, mut size) = (0, 0);
    for (_, entry) in tree.inside(&path) {
        files += 1;
        size += entry.size;
    }
    let file = if path.is_empty() {
        SKILL.to_owned()
    } else {
        format!("{path}/{SKILL}")
    };
    let text = tree.read(&file).await.unwrap_or_default();
    let skill = SkillFile::parse(&String::from_utf8_lossy(&text));
    Offer {
        name: skill.name.unwrap_or_else(|| tree.name(&path)),
        description: skill.description,
        files,
        size,
        present: false,
        path,
    }
}

/// Baixa o que foi escolhido para a pasta de espera e descreve o que chegou.
pub async fn prepare(
    paths: &Paths,
    tree: &Arc<Tree>,
    picks: Vec<String>,
) -> Result<(Staged, Vec<ReviewItem>)> {
    let items = picks.into_iter().map(|path| (path, None)).collect();
    stage(paths, tree, items).await
}

/// Busca de novo na origem. Sem nada de diferente, a lista vem vazia.
pub async fn prepare_update(paths: &Paths, client: &Client, id: &str) -> Result<(Staged, Vec<ReviewItem>)> {
    let origin = Origins::read(paths)?.0.remove(id);
    let origin = origin.context("não se sabe de onde esta skill veio")?;
    let tree = Tree::open(origin.clone().into(), client, &paths.github).await?;
    ensure!(
        !tree.files.is_empty(),
        "não existe mais em {}",
        tree.place.label()
    );
    let wanted = vec![(String::new(), Some((id.to_owned(), origin)))];
    let (staged, mut review) = stage(paths, &Arc::new(tree), wanted).await?;
    review.retain(|item| !item.files.is_empty());
    Ok((staged, review))
}

/// A pasta na origem e, em uma atualização, a pasta no Claude Code e a origem.
type Wanted = (String, Option<(String, Origin)>);

async fn stage(paths: &Paths, tree: &Arc<Tree>, wanted: Vec<Wanted>) -> Result<(Staged, Vec<ReviewItem>)> {
    ensure!(!wanted.is_empty(), "nada foi escolhido");
    let (mut files, mut size) = (0, 0);
    for (path, _) in &wanted {
        for (_, entry) in tree.inside(path) {
            files += 1;
            size += entry.size;
        }
        let prefix = format!("{path}/");
        let mut bad = tree.invalid.iter();
        if let Some(bad) = bad.find(|bad| path.is_empty() || bad.starts_with(&prefix)) {
            bail!("o arquivo \"{bad}\" tem um nome que não pode ser gravado aqui");
        }
    }
    ensure!(
        files <= MAX_FILES && size <= MAX_SIZE,
        "grande demais: {files} arquivos, {} MB. Escolha só o que precisa",
        size / 1_000_000
    );
    clean(paths);
    let folder = paths.incoming.join(uuid());
    let staged = Staged {
        folder: folder.clone(),
        items: Vec::new(),
    };
    let result = fill(paths, tree, wanted, staged).await;
    if result.is_err() {
        _ = std::fs::remove_dir_all(&folder);
    }
    result
}

async fn fill(
    paths: &Paths,
    tree: &Arc<Tree>,
    wanted: Vec<Wanted>,
    mut staged: Staged,
) -> Result<(Staged, Vec<ReviewItem>)> {
    let (mut copying, gate) = (JoinSet::new(), Arc::new(Semaphore::new(PARALLEL)));
    for (index, (path, _)) in wanted.iter().enumerate() {
        let folder = staged.folder.join(index.to_string());
        std::fs::create_dir_all(&folder)?;
        for (inner, entry) in tree.inside(path) {
            let to = inner.split('/').fold(folder.clone(), |at, part| at.join(part));
            let (tree, gate, from) = (Arc::clone(tree), Arc::clone(&gate), entry.path.clone());
            copying.spawn(async move {
                let _turn = gate.acquire().await;
                let content = tree.read(&from).await?;
                std::fs::create_dir_all(to.parent().context("caminho inválido")?)?;
                std::fs::write(&to, content).with_context(|| format!("não foi possível gravar {from}"))
            });
        }
    }
    while let Some(copied) = copying.join_next().await {
        copied??; // o primeiro erro cancela os demais
    }

    let own = installed(paths);
    let (mut review, mut taken) = (Vec::new(), HashSet::new());
    for (index, (path, update)) in wanted.into_iter().enumerate() {
        let from = staged.folder.join(index.to_string());
        let name_in = |folder: &Path, otherwise: &str| {
            let skill = SkillFile::read(folder).context("a skill não tem um SKILL.md legível")?;
            anyhow::Ok(skill.name.unwrap_or_else(|| otherwise.to_owned()))
        };
        let (target, origin, name, old) = match update {
            // As regras de permissão valem pelo nome: outro poderia herdar as de outra skill.
            Some((target, origin)) => {
                let old = skills::folder(paths, &target);
                let (name, current) = (name_in(&from, &target)?, name_in(&old, &target)?);
                ensure!(
                    name == current,
                    "{current} passou a se chamar {name}; apague e instale de novo"
                );
                (target, origin, name, Some(old))
            }
            None => {
                let target = tree.name(&path);
                let name = name_in(&from, &target)?;
                let present = [&name, &target]
                    .iter()
                    .any(|name| own.contains(&name.to_lowercase()));
                ensure!(
                    !present && !skills::folder(paths, &target).exists(),
                    "você já tem a skill {name}"
                );
                (target, Origin::from(tree.place.join(&path)), name, None)
            }
        };
        skills::check_name(&target)?;
        // "plugin:nome" é como se chamam as skills de um plugin.
        ensure!(!name.contains(':'), "uma skill não pode se chamar \"{name}\"");
        ensure!(
            taken.insert(name.to_lowercase()) & taken.insert(format!("/{}", target.to_lowercase())),
            "há duas skills chamadas {name}; escolha só uma delas"
        );
        review.push(describe(&name, &from, old.as_deref())?);
        staged.items.push(StagedItem {
            from,
            target,
            name,
            origin,
            update: old.is_some(),
        });
    }
    Ok((staged, review))
}

/// O conteúdo do arquivo, se for texto e couber na tela.
fn text(file: &Path) -> Option<String> {
    let size = std::fs::metadata(file).ok()?.len();
    let bytes = (size <= MAX_TEXT).then(|| std::fs::read(file).ok()).flatten()?;
    String::from_utf8(bytes).ok().filter(|text| !text.contains('\0'))
}

/// Primeiro as instruções, depois os outros textos e o resto.
fn rank(path: &str) -> u8 {
    if path == SKILL {
        0
    } else if path.ends_with(".md") {
        1
    } else {
        2
    }
}

fn describe(name: &str, new: &Path, old: Option<&Path>) -> Result<ReviewItem> {
    let (mut after, mut before) = (BTreeMap::new(), BTreeMap::new());
    runs::list(new, "", &mut after)?;
    if let Some(old) = old {
        runs::list(old, "", &mut before)?;
    }
    let mut names: Vec<_> = after.keys().chain(before.keys()).cloned().collect();
    names.sort_by_key(|path| (rank(path), path.clone()));
    names.dedup();
    let (mut files, mut room) = (Vec::new(), MAX_TEXTS);
    let mut show = |file: Option<&PathBuf>| {
        let text = text(file?).filter(|text| text.len() <= room)?;
        room -= text.len();
        Some(text)
    };
    for path in names {
        let (old, new) = (before.get(&path), after.get(&path));
        if let (Some(old), Some(new)) = (old, new)
            && std::fs::read(old)? == std::fs::read(new)?
        {
            continue;
        }
        files.push(ReviewFile {
            size: new
                .and_then(|file| std::fs::metadata(file).ok())
                .map_or(0, |data| data.len()),
            added: old.is_none(),
            removed: new.is_none(),
            old: show(old),
            new: show(new),
            path,
        });
    }
    Ok(ReviewItem {
        name: name.to_owned(),
        description: SkillFile::read(new).map_or_else(String::new, |skill| skill.description),
        total: after.len(),
        runs: runs::runs(false, new, &after),
        files,
    })
}

/// Entrega ao Claude Code o que o usuário viu e aceitou. O que é novo chega desligado.
pub fn install(paths: &Paths, staged: &Staged) -> Result<()> {
    let mut origins = Origins::read(paths)?;
    let mut problem = None;
    for (index, item) in staged.items.iter().enumerate() {
        let to = skills::folder(paths, &item.target);
        let aside = staged.folder.join(format!("old-{index}"));
        // Desligada antes de existir: não há um instante em que ela valha sem o usuário querer.
        let set = |usage| match item.update {
            true => Ok(()),
            false => skills::set_use(paths, Path::new(""), &item.target, SkillSource::User, usage),
        };
        if let Err(error) = set(SkillUse::Off).and_then(|()| swap(item, &to, &aside)) {
            _ = set(SkillUse::On);
            problem = Some(error.context(format!("não foi possível instalar {}", item.name)));
            break;
        }
        origins.0.insert(item.target.clone(), item.origin.clone());
    }
    origins.save(paths)?;
    clean(paths);
    problem.map_or(Ok(()), Err)
}

fn swap(item: &StagedItem, to: &Path, aside: &Path) -> Result<()> {
    std::fs::create_dir_all(to.parent().context("pasta inválida")?)?;
    if !item.update {
        ensure!(!to.exists(), "já existe uma pasta com este nome");
        return place(&item.from, to).context("não foi possível gravar");
    }
    place(to, aside).context("a versão atual está em uso; feche as conversas que a usam")?;
    place(&item.from, to)
        .inspect_err(|_| _ = place(aside, to)) // a versão de antes volta
        .context("não foi possível gravar")
}

/// Muda uma pasta de lugar. Em outro disco, ela é copiada para o lado do destino e só então ganha o
/// nome: uma cópia pela metade nunca aparece.
fn place(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        // Só aí: uma pasta em uso seria apagada pela metade.
        Err(error) if error.kind() == ErrorKind::CrossesDevices => {}
        other => return other,
    }
    copy_whole(from, to)?;
    std::fs::remove_dir_all(from)
}

/// Copia para o lado do destino e só então dá o nome.
pub fn copy_whole(from: &Path, to: &Path) -> std::io::Result<()> {
    let beside = to.with_file_name(format!(".sharkagent-{}", uuid()));
    copy(from, &beside)
        .and_then(|()| std::fs::rename(&beside, to))
        .inspect_err(|_| _ = std::fs::remove_dir_all(&beside))
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    let mut files = BTreeMap::new();
    runs::list(from, "", &mut files)?;
    for (path, file) in files {
        let to = to.join(path);
        std::fs::create_dir_all(to.parent().unwrap_or(&to))?;
        std::fs::copy(file, to)?;
    }
    Ok(())
}
