//! Instalação e atualização do que vem de fora. Os arquivos vão primeiro para uma pasta de
//! espera, são mostrados ao usuário e só com o sim dele entram na biblioteca: o que se
//! instala é exatamente o que foi mostrado.

use super::adapter::uuid;
use super::collection::{self, Choices, Origin};
use super::config::Paths;
use super::library::{self, Package, SkillFile};
use super::source::{Place, Tree, is_safe};
use crate::protocol::{Offer, Pick, ReviewFile, ReviewItem, Source};
use anyhow::{Context, Result, bail, ensure};
use reqwest::Client;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

const MANIFEST: &str = ".claude-plugin/plugin.json";
const SKILL: &str = "SKILL.md";
/// Quantos arquivos baixar ao mesmo tempo.
const PARALLEL: usize = 12;
const MAX_FILES: usize = 3000;
const MAX_SIZE: u64 = 100_000_000;
/// Acima disto, o texto de um arquivo não vai para a tela; nem o que passar da soma.
const MAX_TEXT: u64 = 200_000;
const MAX_TEXTS: usize = 4_000_000;
/// Extensões do que pode ser executado.
const SCRIPTS: [&str; 16] = [
    "sh", "bash", "ps1", "psm1", "bat", "cmd", "exe", "dll", "com", "vbs", "py", "js", "mjs", "cjs", "ts",
    "rb",
];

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
    plugin: bool,
    from: PathBuf,
    /// Nome da pasta na biblioteca.
    target: String,
    name: String,
    origin: Origin,
    update: bool,
}

fn waiting_room(paths: &Paths) -> PathBuf {
    paths.library.join("staging")
}

/// Joga fora o que ficou de uma adição abandonada.
pub fn clean(paths: &Paths) {
    _ = std::fs::remove_dir_all(waiting_room(paths));
}

/// Pastas que terminam no arquivo dado.
fn roots(tree: &Tree, file: &str) -> Vec<String> {
    let found = tree.files.iter().filter_map(|entry| {
        let folder = entry.path.strip_suffix(file)?;
        (folder.is_empty() || folder.ends_with('/')).then(|| folder.trim_end_matches('/').to_owned())
    });
    found.collect()
}

/// O que há para instalar em um lugar.
pub async fn browse(paths: &Paths, client: &Client, source: Source) -> Result<(Arc<Tree>, Vec<Offer>)> {
    let place = match source {
        Source::GitHub(address) => Place::parse(&address)?,
        Source::Folder(folder) => Place::Folder(folder.into()),
    };
    let tree = Arc::new(Tree::open(place, client, &paths.github).await?);
    let mut plugins = roots(&tree, MANIFEST);
    plugins.extend(tree.market.keys().cloned());
    plugins.sort();
    plugins.dedup();
    let mut skills = roots(&tree, SKILL);
    // O que está dentro de um plugin ou de outra skill vem com ele. Quando o repositório
    // inteiro é um plugin, dá para pegar só algumas.
    let whole: Vec<_> = plugins
        .iter()
        .chain(&skills)
        .filter(|folder| !folder.is_empty())
        .map(|folder| format!("{folder}/"))
        .collect();
    skills.retain(|folder| !whole.iter().any(|outer| folder.starts_with(outer)));
    // A mesma skill pode aparecer traduzida ou copiada para outros programas; vale a que
    // está mais perto da raiz.
    skills.sort_by_key(|folder| (folder.split('/').count(), folder.clone()));
    let mut seen = HashSet::new();
    skills.retain(|folder| seen.insert(tree.name(folder).to_lowercase()));

    let picks = plugins.into_iter().map(|path| (true, path));
    let picks = picks.chain(skills.into_iter().map(|path| (false, path)));
    let (mut reading, gate) = (JoinSet::new(), Arc::new(Semaphore::new(PARALLEL)));
    for (order, (plugin, path)) in picks.enumerate() {
        let (tree, gate) = (Arc::clone(&tree), Arc::clone(&gate));
        reading.spawn(async move {
            let _turn = gate.acquire().await;
            (order, offer(&tree, plugin, path).await)
        });
    }
    let mut offers = reading.join_all().await;
    offers.sort_by_key(|(order, _)| *order);
    let choices = Choices::read(&paths.library).unwrap_or_default();
    let own: HashSet<_> = library::own_skills(&paths.library, &choices)
        .into_iter()
        .map(|found| found.skill.name.to_lowercase())
        .collect();
    let offers = offers.into_iter().map(|(_, mut offer)| {
        offer.present = if offer.plugin {
            collection::folder(paths, true, &offer.name).exists()
        } else {
            own.contains(&offer.name.to_lowercase())
        };
        offer
    });
    let mut offers: Vec<_> = offers.collect();
    offers.sort_by_key(|offer| (!offer.plugin, offer.name.to_lowercase()));
    ensure!(
        !offers.is_empty(),
        "não há skills nem plugins aqui; uma skill é uma pasta com um arquivo SKILL.md"
    );
    Ok((tree, offers))
}

async fn offer(tree: &Tree, plugin: bool, path: String) -> Offer {
    let (mut files, mut size) = (0, 0);
    for (_, entry) in tree.inside(&path) {
        files += 1;
        size += entry.size;
    }
    let inner = |name: &str| {
        if path.is_empty() {
            name.to_owned()
        } else {
            format!("{path}/{name}")
        }
    };
    let (mut name, mut description) = (None, None);
    if plugin {
        let manifest = tree.read(&inner(MANIFEST)).await.unwrap_or_default();
        let mut manifest: Value = serde_json::from_slice(&manifest).unwrap_or_default();
        if manifest["name"].as_str().is_none_or(str::is_empty) {
            manifest = tree.market.get(&path).cloned().unwrap_or_default();
        }
        name = manifest["name"].as_str().map(str::to_owned);
        description = manifest["description"].as_str().map(str::to_owned);
    } else if let Ok(text) = tree.read(&inner(SKILL)).await {
        let skill = SkillFile::parse(&String::from_utf8_lossy(&text));
        (name, description) = (skill.name, Some(skill.description));
    }
    Offer {
        name: name.unwrap_or_else(|| tree.name(&path)),
        description: description.unwrap_or_default(),
        plugin,
        files,
        size,
        present: false,
        path,
    }
}

/// Baixa o que foi escolhido para a pasta de espera e descreve o que chegou.
pub async fn prepare(paths: &Paths, tree: &Arc<Tree>, picks: Vec<Pick>) -> Result<(Staged, Vec<ReviewItem>)> {
    let items: Vec<_> = picks
        .into_iter()
        .map(|pick| (pick.plugin, pick.path, None))
        .collect();
    stage(paths, tree, items).await
}

/// Busca de novo na origem. Sem nada de diferente, a lista vem vazia.
pub async fn prepare_update(
    paths: &Paths,
    client: &Client,
    plugin: bool,
    id: &str,
) -> Result<(Staged, Vec<ReviewItem>)> {
    let choices = Choices::read(&paths.library)?;
    let (folder, origin) = collection::origin_of(paths, &choices, plugin, id)?;
    let tree = Tree::open(origin.place(paths, plugin)?, client, &paths.github).await?;
    ensure!(
        !tree.files.is_empty(),
        "não existe mais em {}",
        tree.place.label()
    );
    let (staged, mut review) = stage(
        paths,
        &Arc::new(tree),
        vec![(plugin, String::new(), Some((folder, origin)))],
    )
    .await?;
    review.retain(|item| !item.files.is_empty());
    Ok((staged, review))
}

/// Se é plugin, a pasta na origem e, em uma atualização, a pasta na biblioteca e a origem.
type Wanted = (bool, String, Option<(String, Origin)>);

async fn stage(paths: &Paths, tree: &Arc<Tree>, wanted: Vec<Wanted>) -> Result<(Staged, Vec<ReviewItem>)> {
    ensure!(!wanted.is_empty(), "nada foi escolhido");
    let (mut files, mut size) = (0, 0);
    for (_, path, _) in &wanted {
        for (_, entry) in tree.inside(path) {
            files += 1;
            size += entry.size;
        }
        let prefix = format!("{path}/");
        let bad = tree.invalid.iter();
        if let Some(bad) = bad
            .clone()
            .find(|bad| path.is_empty() || bad.starts_with(&prefix))
        {
            bail!("o arquivo \"{bad}\" tem um nome que não pode ser gravado aqui");
        }
    }
    ensure!(
        files <= MAX_FILES && size <= MAX_SIZE,
        "grande demais: {files} arquivos, {} MB. Escolha só o que precisa",
        size / 1_000_000
    );
    clean(paths);
    let folder = waiting_room(paths).join(uuid());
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
    for (index, (_, path, _)) in wanted.iter().enumerate() {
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

    let choices = Choices::read(&paths.library)?;
    let own = library::own_skills(&paths.library, &choices);
    let (mut review, mut taken) = (Vec::new(), HashSet::new());
    for (index, (plugin, path, update)) in wanted.into_iter().enumerate() {
        let from = staged.folder.join(index.to_string());
        let old = update
            .as_ref()
            .map(|(target, _)| collection::folder(paths, plugin, target));
        if plugin {
            add_manifest(&from, tree.market.get(&path), old.as_deref())?;
        }
        let name_in = |folder: &Path, otherwise: &str| {
            if plugin {
                return Ok(Package::read(folder, otherwise.to_owned()).name().to_owned());
            }
            let skill = SkillFile::read(folder).context("a skill não tem um SKILL.md legível")?;
            anyhow::Ok(skill.name.unwrap_or_else(|| otherwise.to_owned()))
        };
        let (target, origin, name) = match update {
            // As permissões valem pelo nome: outro nome poderia herdar as de outra skill.
            Some((target, origin)) => {
                let name = name_in(&from, &target)?;
                let current = name_in(&collection::folder(paths, plugin, &target), &target)?;
                ensure!(
                    name == current,
                    "{current} passou a se chamar {name}; remova e instale de novo"
                );
                (target, origin, name)
            }
            None => {
                let folder = tree.name(&path);
                let name = name_in(&from, &folder)?;
                let target = if plugin { name.clone() } else { folder };
                let same = |other: &str| other.eq_ignore_ascii_case(&name);
                ensure!(
                    plugin || !own.iter().any(|found| same(&found.skill.name)),
                    "a skill {name} já está na biblioteca"
                );
                (target, Origin::from(tree.place.join(&path)), name)
            }
        };
        collection::check_name(plugin, &target)?;
        // "plugin:nome" é como se chamam as skills de um plugin.
        ensure!(
            plugin || !name.contains(':'),
            "uma skill não pode se chamar \"{name}\""
        );
        ensure!(
            old.is_some() || !collection::folder(paths, plugin, &target).exists(),
            "{target} já está na biblioteca"
        );
        ensure!(
            taken.insert((plugin, name.to_lowercase())),
            "há dois itens chamados {name}; escolha só um deles"
        );
        review.push(describe(&name, plugin, &from, old.as_deref())?);
        staged.items.push(StagedItem {
            plugin,
            from,
            target,
            name,
            origin,
            update: old.is_some(),
        });
    }
    Ok((staged, review))
}

/// Um plugin pode ser descrito só no `marketplace.json`; aqui ele precisa do manifesto.
fn add_manifest(folder: &Path, market: Option<&Value>, old: Option<&Path>) -> Result<()> {
    let file = folder.join(".claude-plugin").join("plugin.json");
    if file.exists() {
        return Ok(());
    }
    let old = old.and_then(|old| std::fs::read(old.join(".claude-plugin").join("plugin.json")).ok());
    let text = match (market, old) {
        (Some(entry), _) => {
            let mut entry = entry.clone();
            if let Some(fields) = entry.as_object_mut() {
                for field in ["source", "strict", "category", "tags"] {
                    fields.remove(field);
                }
            }
            serde_json::to_vec_pretty(&entry)?
        }
        (None, Some(old)) => old,
        (None, None) => return Ok(()),
    };
    std::fs::create_dir_all(folder.join(".claude-plugin"))?;
    std::fs::write(file, text).context("não foi possível gravar o manifesto")
}

fn list(folder: &Path, prefix: &str, files: &mut BTreeMap<String, PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            list(&entry.path(), &format!("{path}/"), files)?;
        } else {
            files.insert(path, entry.path());
        }
    }
    Ok(())
}

/// O conteúdo do arquivo, se for texto e couber na tela.
fn text(file: &Path) -> Option<String> {
    let size = std::fs::metadata(file).ok()?.len();
    let bytes = (size <= MAX_TEXT).then(|| std::fs::read(file).ok()).flatten()?;
    String::from_utf8(bytes).ok().filter(|text| !text.contains('\0'))
}

/// Primeiro o que executa algo, depois o que instrui o agente, depois o resto.
fn rank(path: &str) -> u8 {
    let instructs = ["skills/", "agents/", "commands/"];
    if path == SKILL || path.ends_with(".json") && (path.starts_with('.') || path.starts_with("hooks/")) {
        0
    } else if path.ends_with(SKILL) || instructs.iter().any(|start| path.starts_with(start)) {
        1
    } else if path.ends_with(".md") {
        2
    } else {
        3
    }
}

fn describe(name: &str, plugin: bool, new: &Path, old: Option<&Path>) -> Result<ReviewItem> {
    let (mut after, mut before) = (BTreeMap::new(), BTreeMap::new());
    list(new, "", &mut after)?;
    if let Some(old) = old {
        list(old, "", &mut before)?;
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
    let description = if plugin {
        Package::read(new, name.to_owned()).describe().description
    } else {
        SkillFile::read(new).map_or_else(String::new, |skill| skill.description)
    };
    Ok(ReviewItem {
        name: name.to_owned(),
        plugin,
        description,
        total: after.len(),
        runs: runs(plugin, new, &after),
        files,
    })
}

fn read_json(file: &Path) -> Value {
    let text = std::fs::read(file).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

/// Onde um plugin declara o que executa: o campo do manifesto, o arquivo usado quando não
/// há campo e como chamar isso na tela.
const RUNNERS: [(&str, &str, &str); 4] = [
    ("mcpServers", ".mcp.json", "Servidor MCP"),
    ("hooks", "hooks/hooks.json", "Automação"),
    ("lspServers", ".lsp.json", "Suporte a linguagem"),
    ("monitors", "monitors/monitors.json", "Monitor"),
];

/// Tudo o que o item pode executar, em uma frase cada. Serve para decidir, não para
/// garantir: um texto também pode pedir que o agente rode algo.
fn runs(plugin: bool, folder: &Path, files: &BTreeMap<String, PathBuf>) -> Vec<String> {
    let mut found = Vec::new();
    if plugin {
        declared(folder, &mut found);
    }
    let mut scripts = Vec::new();
    for (path, file) in files {
        let end = Path::new(path).extension().unwrap_or_default();
        let end = end.to_string_lossy().to_lowercase();
        if SCRIPTS.contains(&end.as_str()) || path.starts_with("bin/") {
            scripts.push(path.as_str());
        }
        if end == "md" || end == "json" {
            let text = std::fs::read(file).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            if text.contains(is_hidden) {
                found.push(format!(
                    "{path} tem caracteres invisíveis, que podem esconder instruções"
                ));
            }
            if end == "md" {
                written(path, &text, &mut found);
            }
        }
    }
    found.sort();
    found.dedup();
    match scripts[..] {
        [] => {}
        [one] => found.push(format!("Programa que o agente pode rodar: {one}")),
        _ => found.push(format!(
            "{} programas que o agente pode rodar, como {}",
            scripts.len(),
            scripts[0]
        )),
    }
    found
}

/// O que o plugin declara no manifesto e nos arquivos de configuração.
fn declared(folder: &Path, found: &mut Vec<String>) {
    let manifest = read_json(&folder.join(".claude-plugin").join("plugin.json"));
    for (field, default, label) in RUNNERS {
        let mut sources = vec![Value::from(default)];
        for value in [&manifest[field], &manifest["experimental"][field]] {
            match value {
                Value::Null => {}
                Value::Array(many) => sources.extend(many.iter().cloned()),
                one => sources.push(one.clone()),
            }
        }
        for source in sources {
            let config = match source.as_str().map(|path| path.trim_start_matches("./")) {
                Some(path) if !is_safe(path) => {
                    found.push(format!("{label} definido fora do pacote: {path}"));
                    continue;
                }
                Some(path) => read_json(&folder.join(path)),
                None => source,
            };
            match config.get(field).unwrap_or(&config) {
                Value::Object(entries) => {
                    for (name, entry) in entries {
                        commands_in(entry, &format!("{label} {name}"), found);
                    }
                }
                other => commands_in(other, label, found),
            }
        }
    }
    commands_in(&read_json(&folder.join("settings.json")), "Configuração", found);
}

/// Comandos, endereços e pedidos a um modelo dentro de uma configuração.
fn commands_in(value: &Value, label: &str, found: &mut Vec<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| commands_in(item, label, found)),
        Value::Object(fields) => {
            let field = |name: &str| fields.get(name)?.as_str();
            if let Some(command) = field("command") {
                let args = fields.get("args").and_then(Value::as_array);
                let args = args.into_iter().flatten().filter_map(Value::as_str);
                let words: Vec<_> = [command].into_iter().chain(args).collect();
                found.push(format!("{label}: {}", words.join(" ")));
            } else if let Some(target) = field("url").or_else(|| field("prompt")) {
                found.push(format!("{label}: {target}"));
            }
            for inner in fields.values() {
                commands_in(inner, label, found);
            }
        }
        _ => {}
    }
}

/// O que o texto de uma skill, comando ou agente faz o Claude Code rodar ou liberar.
fn written(path: &str, text: &str, found: &mut Vec<String>) {
    let header = library::header(text);
    if header.contains_key("hooks") {
        found.push(format!("Automações declaradas em {path}"));
    }
    if let Some(tools) = header.get("allowed-tools").filter(|tools| !tools.is_empty()) {
        found.push(format!(
            "{path} libera ferramentas no Claude sem perguntar: {tools}"
        ));
    }
    // Ao carregar a skill, ele roda o que está entre !` e ` e os blocos ```!.
    let inline = text
        .split("!`")
        .skip(1)
        .filter_map(|rest| Some(rest.split_once('`')?.0));
    let blocks = text
        .split("```!")
        .skip(1)
        .filter_map(|rest| Some(rest.split_once("```")?.0));
    for command in inline.filter(|command| !command.contains('\n')).chain(blocks) {
        let command = command.trim().replace('\n', "; ");
        if !command.is_empty() {
            found.push(format!("Ao usar {path}, o Claude roda: {command}"));
        }
    }
}

/// Caracteres que não aparecem na tela mas chegam ao modelo, ou que trocam a ordem do texto.
fn is_hidden(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{E0000}'..='\u{E007F}')
}

/// Põe na biblioteca o que o usuário viu e aceitou. O que é novo chega desligado.
pub fn install(paths: &Paths, staged: &Staged) -> Result<()> {
    let mut choices = Choices::read(&paths.library)?;
    let mut problem = None;
    for (index, item) in staged.items.iter().enumerate() {
        let to = collection::folder(paths, item.plugin, &item.target);
        let aside = staged.folder.join(format!("old-{index}"));
        if let Err(error) = swap(item, &to, &aside) {
            problem = Some(error.context(format!("não foi possível instalar {}", item.name)));
            break;
        }
        choices.installed(
            item.plugin,
            &item.target,
            &item.name,
            item.origin.clone(),
            item.update,
        );
    }
    choices.save(&paths.library)?;
    clean(paths);
    problem.map_or(Ok(()), Err)
}

fn swap(item: &StagedItem, to: &Path, aside: &Path) -> Result<()> {
    std::fs::create_dir_all(to.parent().context("pasta inválida")?)?;
    if !item.update {
        ensure!(!to.exists(), "já está na biblioteca");
        return std::fs::rename(&item.from, to).context("não foi possível gravar");
    }
    std::fs::rename(to, aside).context("a versão atual está em uso; feche as conversas que a usam")?;
    std::fs::rename(&item.from, to)
        .inspect_err(|_| _ = std::fs::rename(aside, to)) // a versão de antes volta
        .context("não foi possível gravar")
}
