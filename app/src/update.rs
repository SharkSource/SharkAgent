//! Atualização pelo GitHub. Dá para desligar.
//!
//! Uma vez por dia, o app abre outro processo dele mesmo, sem janela, que procura a versão nova, baixa o instalador e
//! confere a soma. Esse ajudante espera o app fechar e só então instala: nada é interrompido. Nos ajustes dá
//! para fazer o mesmo na hora.
//!
//! É o mesmo desenho dos outros SharkApps (lá, `atualizacao.rs`); o que muda está em "Deste app".
//!
//! SAFETY: as chamadas ao Windows deste arquivo usam alças que `Handle` e `Connection` mantêm abertas durante a chamada e
//! ponteiros para variáveis locais, com o tamanho certo ao lado.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{env, fs, thread};
use windows::Win32::Foundation::{
    APPMODEL_ERROR_NO_PACKAGE, CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, w};

/* ---------- Deste app ---------- */

/// Fixos: nenhum endereço que venha na resposta é aberto.
const PAGE: &str = "https://github.com/SharkSource/SharkAgent/releases/latest";
const REPOSITORY: &str = "SharkSource/SharkAgent";
const APP: &str = "SharkAgent";
/// O começo do nome do instalador publicado.
const FILE: &str = "sharkagent";

/// Se o usuário deixou o app se atualizar sozinho.
fn is_on() -> bool {
    !crate::settings::load().updates_off
}

/// A pasta que o instalador também conhece.
fn folder() -> PathBuf {
    crate::agent::config::Paths::from_env()
        .providers
        .with_file_name("update")
}

/// Se dá para instalar com tantos processos do app ainda abertos.
fn good_moment(open: usize) -> bool {
    open == 0
}

/// Em milissegundos, até olhar de novo se nada fechar. Aqui, dorme até fechar.
const WAIT: u32 = u32::MAX;

/* ---------- Igual em todos ---------- */

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const PRIVACY: &str = "https://www.sharkapps.workers.dev/privacidade";
const ARGUMENT: &str = "--atualizar";
const MAX_SIZE: u64 = 500 * 1024 * 1024;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// De quanto em quanto tempo um app aberto confere se já passou um dia.
const ROUND: Duration = Duration::from_secs(6 * 60 * 60);
/// Quanto tempo o app fica fechado antes de o instalador entrar: quem fecha uma janela costuma abrir outra logo.
const QUIET: Duration = Duration::from_secs(20);
/// Um instalador que falha não é tentado para sempre.
const ATTEMPTS: u8 = 3;

/// A primeira coisa do `main`. `true` quando este processo não deve abrir janela: ou é o ajudante da atualização, ou o
/// app está sendo trocado neste instante e o instalador vai abri-lo em seguida.
pub fn start() -> bool {
    if is_from_store() {
        return false;
    }
    if env::args_os().nth(1).is_some_and(|a| a == ARGUMENT) {
        if let Err(e) = update_alone() {
            eprintln!("a atualização não foi feita: {e}");
        }
        return true;
    }
    if is_installing() {
        _ = ask_to_reopen();
        return true;
    }
    false
}

/// Enquanto o app estiver aberto, chama o ajudante uma vez por dia.
pub fn watch() {
    if !is_installed() {
        return;
    }
    thread::spawn(|| {
        loop {
            if is_on() && is_time() {
                _ = env::current_exe().and_then(|e| run(&e, &[ARGUMENT]));
            }
            thread::sleep(ROUND);
        }
    });
}

/// Não herda a pasta atual, que ficaria presa enquanto o outro processo vivesse.
fn run(program: &Path, arguments: &[&str]) -> io::Result<()> {
    Command::new(program)
        .args(arguments)
        .current_dir(env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

/// Abre um endereço no navegador.
pub fn open(address: &str) {
    _ = run(Path::new("explorer.exe"), &[address]);
}

/// Se é a cópia da Microsoft Store. Quem a atualiza é a própria loja.
pub fn is_from_store() -> bool {
    // SAFETY: sem lugar para o nome, a função só responde se o processo é de um pacote.
    unsafe { GetCurrentPackageFullName(&mut 0, None) != APPMODEL_ERROR_NO_PACKAGE }
}

/// Só a cópia posta pelo instalador se atualiza; a do zip e a de desenvolvimento, não.
pub fn is_installed() -> bool {
    env::current_exe().is_ok_and(|e| e.with_file_name("unins000.exe").is_file())
}

/* ---------- O ajudante ---------- */

fn update_alone() -> io::Result<()> {
    let Some(stop) = Stop::new() else {
        return Ok(()); // já há um ajudante trabalhando
    };
    let new = check()?;
    let Some(n) = new.filter(Release::installable) else {
        // Em dia: o instalador da última atualização já foi usado.
        clean_up();
        return mark_checked();
    };
    mark_checked()?;
    if attempts(&n.version) >= ATTEMPTS {
        return Ok(());
    }
    n.download(|_| {
        if stop.asked(Duration::ZERO) {
            std::process::exit(0);
        }
    })?;
    // O usuário pode ter desligado, ou atualizado pelos ajustes, enquanto o app estava aberto.
    if let Some(open) = wait_for_the_moment(&stop)
        && is_on()
    {
        // Podem ter passado dias: confere o arquivo de novo antes de rodá-lo.
        let installer = n.download(|_| ())?;
        hand_over(&n, &installer, open > 0)?;
    }
    Ok(())
}

/// Passa a vez ao instalador, sem mostrar nada. Quem estava só na bandeja volta para lá.
fn hand_over(n: &Release, installer: &Path, tray: bool) -> io::Result<()> {
    let turn = attempts(&n.version) + 1;
    fs::write(folder().join("tentativas"), format!("{} {turn}", n.version))?;
    let after = if tray { "/ABRIR=bandeja" } else { "/ABRIR=0" };
    run(
        installer,
        &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", after],
    )
}

/// Quantos processos do app continuam abertos, ou `None` se alguém pediu para o ajudante parar.
fn wait_for_the_moment(stop: &Stop) -> Option<usize> {
    loop {
        if stop.asked(QUIET) {
            return None;
        }
        let open = others_open();
        if good_moment(open.len()) {
            return Some(open.len());
        }
        // Dorme até um deles fechar, sem ficar conferindo.
        let handles: Vec<_> = [&stop.0].into_iter().chain(open.first()).map(|a| a.0).collect();
        if unsafe { WaitForMultipleObjects(&handles, false, WAIT) } == WAIT_OBJECT_0 {
            return None;
        }
    }
}

/// Os processos deste app, fora este. Vale o nome do executável, que é por onde o instalador os fecha.
fn others_open() -> Vec<Handle> {
    let Some(name) = env::current_exe()
        .ok()
        .and_then(|e| Some(e.file_name()?.to_string_lossy().to_lowercase()))
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map(Handle) else {
            return found;
        };
        let mut p = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(list.0, &mut p).is_ok();
        while more {
            let end = p
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(p.szExeFile.len());
            let same = String::from_utf16_lossy(&p.szExeFile[..end]).to_lowercase() == name;
            if same
                && p.th32ProcessID != std::process::id()
                && let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, p.th32ProcessID)
            {
                found.push(Handle(h));
            }
            more = Process32NextW(list.0, &mut p).is_ok();
        }
    }
    found
}

/// Existe enquanto o ajudante trabalha: garante que haja um só e recebe o pedido para ele sair.
struct Stop(Handle);

impl Stop {
    fn name() -> HSTRING {
        format!(r"Local\{APP}.Atualizacao").into()
    }

    fn new() -> Option<Self> {
        let name = Self::name();
        unsafe {
            let h = Handle(CreateEventW(None, true, false, &name).ok()?);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(Self(h))
        }
    }

    /// Espera até `limit` por um pedido para parar.
    fn asked(&self, limit: Duration) -> bool {
        unsafe { WaitForSingleObject(self.0.0, limit.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    fn get() {
        unsafe {
            if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, &Self::name()).map(Handle) {
                _ = SetEvent(h.0);
            }
        }
    }
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        _ = unsafe { CloseHandle(self.0) };
    }
}

/// O instalador põe este aviso enquanto troca os arquivos. Um aviso velho é de um instalador que caiu.
fn is_installing() -> bool {
    fs::metadata(folder().join("instalando"))
        .and_then(|m| m.modified())
        .is_ok_and(|m| m.elapsed().is_ok_and(|t| t < Duration::from_secs(120)))
}

/// Deixa para o instalador o que era para abrir.
fn ask_to_reopen() -> io::Result<()> {
    let whole = |argument: String| {
        // O instalador abre o app em outra pasta.
        let is_folder = !argument.starts_with('-') && Path::new(&argument).is_dir();
        let path = is_folder.then(|| std::path::absolute(&argument).ok()).flatten();
        path.map_or(argument, |path| path.to_string_lossy().into_owned())
    };
    let arguments: Vec<_> = env::args().skip(1).map(|a| quoted(&whole(a))).collect();
    fs::create_dir_all(folder())?;
    fs::write(folder().join("reabrir"), arguments.join(" "))
}

fn quoted(a: &str) -> String {
    if a.contains([' ', '\t']) {
        // Uma barra no fim anularia as aspas.
        let slashes = a.len() - a.trim_end_matches('\\').len();
        format!("\"{a}{}\"", "\\".repeat(slashes))
    } else {
        a.into()
    }
}

fn clean_up() {
    _ = fs::remove_dir_all(folder());
}

fn mark_checked() -> io::Result<()> {
    fs::create_dir_all(folder())?;
    fs::write(folder().join("consulta"), CURRENT)
}

/// Passou um dia desde a última consulta, ou ficou um instalador por usar.
fn is_time() -> bool {
    let recent = fs::metadata(folder().join("consulta"))
        .and_then(|m| m.modified())
        .is_ok_and(|m| m.elapsed().is_ok_and(|t| t < DAY));
    !recent || downloaded().is_some()
}

/// A versão que já foi baixada e espera o app fechar.
pub fn downloaded() -> Option<String> {
    let (before, after) = (format!("{FILE}-"), "-instalador.exe");
    fs::read_dir(folder()).ok()?.flatten().find_map(|a| {
        let name = a.file_name().into_string().ok()?;
        Some(name.strip_prefix(&before)?.strip_suffix(after)?.to_string())
    })
}

/// Quantas vezes esta versão já foi mandada instalar.
fn attempts(version: &str) -> u8 {
    fs::read_to_string(folder().join("tentativas"))
        .ok()
        .and_then(|t| {
            let (v, n) = t.split_once(' ')?;
            (v == version).then(|| n.trim().parse().unwrap_or(ATTEMPTS))
        })
        .unwrap_or(0)
}

/* ---------- A versão publicada ---------- */

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// `None` quando a publicação não traz um instalador que dê para conferir.
    installer: Option<Installer>,
}

#[derive(Clone, Debug, PartialEq)]
struct Installer {
    size: u64,
    /// SHA-256 em hexadecimal, calculado pelo GitHub quando o arquivo foi enviado.
    sum: String,
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}

/// A versão publicada, se for mais nova que esta. Espera a rede: chame fora da thread da janela.
pub fn check() -> io::Result<Option<Release>> {
    let mut t = Vec::new();
    get("api.github.com", &format!("/repos/{REPOSITORY}/releases/latest"))?
        .take(1 << 20)
        .read_to_end(&mut t)?;
    compare(CURRENT, &t).ok_or_else(|| io::Error::other("o GitHub deu uma resposta inesperada"))
}

/// `None` quando a resposta não é a de uma versão publicada.
fn compare(current: &str, reply: &[u8]) -> Option<Option<Release>> {
    let p: Published = serde_json::from_slice(reply).ok()?;
    let n = numbers(&p.tag_name)?;
    if n <= numbers(current)? {
        return Some(None);
    }
    let version = format!("{}.{}.{}", n[0], n[1], n[2]);
    let name = installer_name(&version);
    let installer = p.assets.into_iter().find(|a| a.name == name).and_then(|a| {
        let sum = a.digest?.strip_prefix("sha256:")?.to_ascii_lowercase();
        let valid =
            sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) && (1..=MAX_SIZE).contains(&a.size);
        valid.then_some(Installer { size: a.size, sum })
    });
    Some(Some(Release { version, installer }))
}

fn numbers(t: &str) -> Option<[u32; 3]> {
    let mut n = t
        .strip_prefix('v')
        .unwrap_or(t)
        .split('.')
        .map(|p| p.parse().ok());
    let v = [n.next()??, n.next()??, n.next()??];
    n.next().is_none().then_some(v)
}

fn installer_name(version: &str) -> String {
    format!("{FILE}-{version}-instalador.exe")
}

impl Release {
    /// Se dá para instalar daqui mesmo; senão, o caminho é a página de download.
    pub fn installable(&self) -> bool {
        self.installer.is_some() && is_installed()
    }

    /// Baixa e confere o instalador, se ele ainda não estiver aqui. `progress` recebe a porcentagem a cada mudança.
    pub fn download(&self, progress: impl FnMut(u8)) -> io::Result<PathBuf> {
        let i = self
            .installer
            .as_ref()
            .ok_or_else(|| io::Error::other("esta versão não tem instalador"))?;
        let name = installer_name(&self.version);
        let target = folder().join(&name);
        if i.matches(&target) {
            return Ok(target);
        }
        fs::create_dir_all(folder())?;
        // Com nome próprio: o ajudante e a janela podem baixar ao mesmo tempo.
        let part = folder().join(format!("{name}.{}", std::process::id()));
        let path = format!("/{REPOSITORY}/releases/download/v{}/{name}", self.version);
        let r = get("github.com", &path)
            .and_then(|de| save(de.take(i.size + 1), i, &part, progress))
            .and_then(|()| fs::rename(&part, &target));
        if r.is_err() {
            _ = fs::remove_file(&part);
        }
        r.map(|()| target)
    }
}

impl Installer {
    fn matches(&self, file: &Path) -> bool {
        let mut sum = Sha256::new();
        fs::File::open(file).is_ok_and(|mut f| io::copy(&mut f, &mut sum).is_ok_and(|n| n == self.size))
            && hex(sum) == self.sum
    }
}

fn hex(sum: Sha256) -> String {
    sum.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn save(mut de: impl Read, i: &Installer, target: &Path, mut progress: impl FnMut(u8)) -> io::Result<()> {
    let mut file = fs::File::create(target)?;
    let mut sum = Sha256::new();
    let mut block = vec![0; 64 * 1024];
    let (mut read, mut before) = (0, 0);
    loop {
        let n = de.read(&mut block)?;
        if n == 0 {
            break;
        }
        sum.update(&block[..n]);
        file.write_all(&block[..n])?;
        read += n as u64;
        let now = (read * 100 / i.size).min(100) as u8;
        if now != before {
            before = now;
            progress(now);
        }
    }
    file.sync_all()?;
    if read != i.size || hex(sum) != i.sum {
        return Err(io::Error::other("o arquivo baixado não confere com o publicado"));
    }
    Ok(())
}

/// Abre o instalador, que fecha o app, troca os arquivos e o abre de novo.
pub fn install(installer: &Path) -> io::Result<()> {
    Stop::get();
    run(
        installer,
        &["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/ABRIR=1"],
    )
}

/* ---------- O asked feito nas configurações ---------- */

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Release(Release),
    Downloading(Release, u8),
    Installing,
    Failed(String),
}

/// O que a chave dos ajustes faz.
pub fn explanation() -> &'static str {
    if is_installed() {
        "Procura no GitHub uma vez por dia e instala quando o app está fechado"
    } else {
        "Só funciona na cópia posta pelo instalador, e esta não é"
    }
}

impl State {
    /// `None` quando não há nada a dizer.
    pub fn text(&self) -> Option<String> {
        Some(match self {
            Self::Idle => {
                return downloaded()
                    .map(|v| format!("A versão {v} foi baixada e entra quando o app for fechado"));
            }
            Self::Checking => "Procurando…".into(),
            Self::UpToDate => "Você está na versão mais recente".into(),
            Self::Release(n) if n.installable() => {
                format!("Saiu a versão {}. O app fecha e abre de novo", n.version)
            }
            Self::Release(n) => format!("Saiu a versão {}, na página de download", n.version),
            Self::Downloading(n, p) => format!("Baixando a versão {}: {p}%", n.version),
            Self::Installing => "Instalando. O app já vai fechar e abrir de novo".into(),
            Self::Failed(e) => format!("Não deu certo: {e}"),
        })
    }

    pub fn button(&self) -> &'static str {
        match self {
            _ if is_from_store() => "Privacidade",
            Self::Release(n) if n.installable() => "Atualizar agora",
            Self::Release(_) => "Abrir a página",
            _ => "Procurar atualização",
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading(..) | Self::Installing)
    }

    /// O clique no botão. Devolve o novo estado; os seguintes chegam por `notify`, de outra thread.
    pub fn act(&self, notify: impl Fn(Self) + Send + 'static) -> Self {
        match self.clone() {
            e if is_from_store() => {
                open(PRIVACY);
                e
            }
            e if e.is_busy() => e,
            Self::Release(n) if n.installable() => {
                let new = n.clone();
                thread::spawn(move || {
                    let r = new
                        .download(|p| notify(Self::Downloading(new.clone(), p)))
                        .and_then(|i| install(&i));
                    notify(r.map_or_else(|e| Self::Failed(e.to_string()), |()| Self::Installing));
                });
                Self::Downloading(n, 0)
            }
            Self::Release(n) => {
                open(PAGE);
                Self::Release(n)
            }
            _ => {
                thread::spawn(move || {
                    notify(match check() {
                        Ok(Some(n)) => Self::Release(n),
                        Ok(None) => Self::UpToDate,
                        Err(e) => Self::Failed(e.to_string()),
                    });
                });
                Self::Checking
            }
        }
    }
}

/* ---------- Rede ---------- */

struct Connection(*mut std::ffi::c_void);

impl Connection {
    fn new(p: *mut std::ffi::c_void) -> windows::core::Result<Self> {
        if p.is_null() {
            Err(windows::core::Error::from_thread())
        } else {
            Ok(Self(p))
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// O corpo de uma resposta. Os campos se fecham nesta ordem.
struct Response {
    asked: Connection,
    _host: Connection,
    _session: Connection,
}

impl Read for Response {
    fn read(&mut self, block: &mut [u8]) -> io::Result<usize> {
        let mut read = 0;
        let room = block.len().min(1 << 20) as u32;
        unsafe { WinHttpReadData(self.asked.0, block.as_mut_ptr().cast(), room, &mut read) }
            .map_err(offline)?;
        Ok(read as usize)
    }
}

fn offline(e: windows::core::Error) -> io::Error {
    io::Error::other(format!("sem conexão com o GitHub ({:#010x})", e.code().0))
}

/// Um GET por HTTPS, com o proxy do Windows. Segue os desvios, mas nunca para fora do HTTPS.
fn get(host: &str, path: &str) -> io::Result<Response> {
    let open_it = || -> windows::core::Result<(Response, u32)> {
        unsafe {
            let session = Connection::new(WinHttpOpen(
                &HSTRING::from(APP),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ))?;
            WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 15_000)?;
            let connection = Connection::new(WinHttpConnect(session.0, &HSTRING::from(host), 443, 0))?;
            let asked = Connection::new(WinHttpOpenRequest(
                connection.0,
                w!("GET"),
                &HSTRING::from(path),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            WinHttpSendRequest(asked.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(asked.0, std::ptr::null_mut())?;
            let (mut status, mut size) = (0u32, size_of::<u32>() as u32);
            WinHttpQueryHeaders(
                asked.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&raw mut status).cast()),
                &mut size,
                std::ptr::null_mut(),
            )?;
            let r = Response {
                asked,
                _host: connection,
                _session: session,
            };
            Ok((r, status))
        }
    };
    match open_it().map_err(offline)? {
        (r, 200) => Ok(r),
        (_, status) => Err(io::Error::other(format!("o GitHub respondeu {status}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUM: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"; // de "abc"

    fn reply(tag: &str, name: &str, digest: &str) -> Vec<u8> {
        format!(r#"{{"tag_name":"{tag}","html_url":"x","assets":[{{"name":"{name}","size":3,"digest":{digest}}}]}}"#)
            .into_bytes()
    }

    #[test]
    fn versions_compare_as_numbers() {
        let r = |current, tag: &str| compare(current, &reply(tag, "x", "null")).map(|n| n.map(|n| n.version));
        assert_eq!(r("0.9.0", "v0.10.0"), Some(Some("0.10.0".into())));
        assert_eq!(r("0.2.0", "v0.2.0"), Some(None));
        assert_eq!(r("0.2.1", "v0.2.0"), Some(None));
        for t in ["v1", "v1.2", "v1.2.3.4", "v1.2.3-beta", "../9.9.9", ""] {
            assert_eq!(r("0.1.0", t), None, "{t}");
        }
        assert_eq!(compare("0.1.0", b"<html>"), None);
        assert!(numbers(CURRENT).is_some());
    }

    #[test]
    fn only_takes_an_installer_with_a_sum() {
        let has = |name: &str, digest: &str| {
            let n = compare("0.1.0", &reply("v0.2.0", name, digest)).unwrap().unwrap();
            n.installer.is_some()
        };
        let right = installer_name("0.2.0");
        assert!(has(&right, &format!("\"sha256:{SUM}\"")));
        assert!(!has(&installer_name("0.3.0"), &format!("\"sha256:{SUM}\"")));
        assert!(!has(&right, "null"));
        assert!(!has(&right, "\"sha256:abc\""));
        assert!(!has(&right, &format!("\"sha512:{SUM}\"")));
    }

    #[test]
    fn refuses_a_file_that_differs_from_the_published() {
        let target = env::temp_dir().join(format!("{FILE}-atualizacao-{}", std::process::id()));
        let i = Installer {
            size: 3,
            sum: SUM.into(),
        };
        assert!(!i.matches(&target));
        let mut parts = Vec::new();
        assert!(save(&b"abc"[..], &i, &target, |p| parts.push(p)).is_ok());
        assert_eq!(parts, [100]);
        assert!(i.matches(&target));
        for wrong in [&b"abd"[..], b"ab", b"abcd", b""] {
            assert!(save(wrong, &i, &target, |_| ()).is_err());
            assert!(!i.matches(&target));
        }
        fs::remove_file(target).unwrap();
    }

    #[test]
    fn keeps_what_was_to_be_opened() {
        assert_eq!(quoted(r"C:\a.jpg"), r"C:\a.jpg");
        assert_eq!(quoted(r"C:\Minhas fotos\a.jpg"), r#""C:\Minhas fotos\a.jpg""#);
        assert_eq!(quoted(r"C:\Minhas fotos\"), r#""C:\Minhas fotos\\""#);
    }

    #[test]
    fn one_helper_at_a_time_and_it_can_stop() {
        let one = Stop::new().unwrap();
        assert!(Stop::new().is_none());
        assert!(!one.asked(Duration::ZERO));
        Stop::get();
        assert!(one.asked(Duration::ZERO));
    }

    /// Usa a rede: `cargo test -- --ignored publicada`.
    #[test]
    #[ignore = "usa a rede"]
    fn real_release_has_an_installer() {
        let mut t = Vec::new();
        get("api.github.com", &format!("/repos/{REPOSITORY}/releases/latest"))
            .unwrap()
            .read_to_end(&mut t)
            .unwrap();
        let n = compare("0.0.1", &t).unwrap().unwrap();
        let i = n.installer.clone().unwrap();
        let target = env::temp_dir().join(format!("{FILE}-publicado-{}", std::process::id()));
        let name = installer_name(&n.version);
        let de = get(
            "github.com",
            &format!("/{REPOSITORY}/releases/download/v{}/{name}", n.version),
        );
        save(de.unwrap(), &i, &target, |_| ()).unwrap();
        assert!(i.matches(&target));
        fs::remove_file(target).unwrap();
    }
}
