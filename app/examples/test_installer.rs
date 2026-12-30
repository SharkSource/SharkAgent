//! Instala, abre, atualiza e desinstala o SharkAgent de verdade, conferindo cada etapa:
//! `test_installer PASTA_DOS_PACOTES [--voice]`.
//!
//! Feito para uma máquina descartável: no fim, o programa fica desinstalado. Com `--voice`,
//! baixa também os modelos e espera a voz ficar pronta.

use anyhow::{Context, Result, bail, ensure};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use std::{env, fs};

const SILENT: [&str; 3] = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"];
const OURS: [&str; 5] = [
    "Microsoft.ui.xaml.dll",
    "DirectML.dll",
    "msvcp140.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
];
/// Onde o Windows guarda os pacotes do usuário. O `Get-AppxPackage` não funciona em todos.
const PACKAGES: &str = r"HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

struct Places {
    app: PathBuf,
    data: PathBuf,
    program: PathBuf,
    shortcut: PathBuf,
    /// Onde o atalho ficava até a 0.1.1.
    old_shortcut: PathBuf,
    installer: PathBuf,
    temporary: PathBuf,
}

fn main() -> Result<()> {
    ensure!(
        env::var_os("CI").is_some(),
        "este teste desinstala o SharkAgent; para rodá-lo mesmo assim, defina CI=true"
    );
    let mut arguments = env::args_os().skip(1);
    let packages = PathBuf::from(arguments.next().context("informe a pasta dos pacotes")?);
    let voice = arguments.any(|argument| argument == "--voice");

    let folder = |name: &str| env::var_os(name).map(PathBuf::from).context(name.to_owned());
    let (local, roaming) = (folder("LOCALAPPDATA")?, folder("APPDATA")?);
    let app = local.join(r"Programs\SharkAgent");
    let places = Places {
        program: app.join("SharkAgent.exe"),
        shortcut: roaming.join(r"Microsoft\Windows\Start Menu\Programs\SharkApps\SharkAgent.lnk"),
        old_shortcut: roaming.join(r"Microsoft\Windows\Start Menu\Programs\SharkAgent.lnk"),
        data: roaming.join("SharkAgent"),
        installer: package(&packages, "-instalador.exe")?,
        temporary: env::temp_dir().join(format!("sharkagent-teste-{}", std::process::id())),
        app,
    };
    ensure!(
        !places.app.exists() && !places.data.exists(),
        "o SharkAgent já foi usado nesta máquina"
    );
    fs::create_dir_all(&places.temporary)?;
    let tar = folder("SystemRoot")?.join(r"System32\tar.exe");
    let opened = Command::new(tar)
        .arg("-xf")
        .arg(package(&packages, "-x64.zip")?)
        .arg("-C")
        .arg(&places.temporary)
        .status()?;
    confirm("o zip abre", opened.success())?;
    println!("Windows App Runtime nesta máquina: {}", installed_runtime());

    if voice {
        fs::create_dir_all(&places.data)?;
        fs::write(places.data.join("settings.json"), r#"{"read_aloud": true}"#)?;
    }
    fs::write(&places.old_shortcut, "")?;
    let tasks = if voice { "voz" } else { "" };
    install(&places, tasks)?;
    let ours = fs::read(places.temporary.join("SharkAgent.exe"))?;
    confirm("o executável é o do pacote", fs::read(&places.program)? == ours)?;
    let licenses = places.app.join("LICENCAS-DE-TERCEIROS.txt");
    confirm("licenças instaladas", licenses.exists())?;
    confirm(
        "atalho no Menu Iniciar, na pasta SharkApps",
        places.shortcut.exists(),
    )?;
    confirm("o atalho antigo saiu", !places.old_shortcut.exists())?;

    let mut window = open(&places, "janela.bmp")?;
    check_modules(&places, &window)?;
    let created = until(20, || places.data.join("providers.json").exists());
    confirm("as configurações foram criadas", created)?;
    if voice {
        let log = || fs::read_to_string(places.data.join("sharkagent.log")).unwrap_or_default();
        let answered = until(600, || log().contains("voz: "));
        println!("{}", log());
        confirm("a voz respondeu", answered)?;
        confirm("a voz ficou pronta", log().contains("voz: pronta"))?;
        let dictation = places.data.join(r"dictation\encoder-model.int8.onnx");
        confirm("o ditado foi baixado", dictation.exists())?;
    }

    // Por cima do app aberto, como em uma atualização. Os modelos não são baixados de novo.
    let start = Instant::now();
    install(&places, tasks)?;
    let took = start.elapsed().as_secs();
    let closed = until(5, || has_left(&mut window));
    confirm(&format!("a atualização fechou a janela e levou {took} s"), closed)?;
    let mut window = open(&places, "janela-atualizada.bmp")?;

    // Continua aberta de propósito: o desinstalador precisa fechá-la.
    // O que a atualização baixou não conta: sai junto com o programa.
    let update = places.data.join("update");
    let before = count_files(&places.data) - count_files(&update);
    let status = Command::new(places.app.join("unins000.exe"))
        .args(SILENT)
        .status()?;
    confirm(&format!("desinstalação terminou: {status}"), status.success())?;
    let removed = until(30, || has_left(&mut window) && !places.app.exists());
    confirm("o programa foi fechado e removido", removed)?;
    let folder = places.shortcut.parent().context("pasta do atalho")?;
    confirm("atalho e pasta removidos", until(10, || !folder.exists()))?;
    confirm("os dados do usuário ficaram", count_files(&places.data) >= before)?;
    confirm("o instalador baixado saiu", !update.exists())?;
    fs::remove_dir_all(&places.temporary)?;
    println!("instalador aprovado");
    Ok(())
}

fn package(folder: &Path, end: &str) -> Result<PathBuf> {
    let files = fs::read_dir(folder)?.flatten().map(|entry| entry.path());
    let is_ours = |path: &PathBuf| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("sharkagent-") && name.ends_with(end)
    };
    let mut found = files.filter(is_ours);
    found
        .next()
        .with_context(|| format!("não há sharkagent-*{end} em {}", folder.display()))
}

fn confirm(what: &str, result: bool) -> Result<()> {
    if !result {
        bail!("FALHOU: {what}");
    }
    println!("ok: {what}");
    Ok(())
}

fn until(seconds: u64, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(seconds) {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

fn has_left(child: &mut Child) -> bool {
    matches!(child.try_wait(), Ok(Some(_)))
}

fn count_files(folder: &Path) -> usize {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let count = |path: PathBuf| if path.is_dir() { count_files(&path) } else { 1 };
    entries.map(|entry| count(entry.path())).sum()
}

fn installed_runtime() -> String {
    let report = Command::new("reg").args(["query", PACKAGES]).output();
    let report = report.map(|output| output.stdout).unwrap_or_default();
    let report = String::from_utf8_lossy(&report);
    let names = report.lines().filter_map(|line| line.rsplit('\\').next());
    let names: Vec<_> = names
        .filter(|name| name.starts_with("Microsoft.WindowsAppRuntime.2_"))
        .map(str::trim)
        .collect();
    if names.is_empty() {
        "ausente".into()
    } else {
        names.join(", ")
    }
}

fn install(places: &Places, tasks: &str) -> Result<()> {
    let log = places.temporary.join("instalacao.log");
    let status = Command::new(&places.installer)
        .args(SILENT)
        .raw_arg(format!(r#"/TASKS="{tasks}" /LOG="{}""#, log.display()))
        .status()?;
    if !status.success() {
        let text = fs::read(&log).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<_> = text.lines().collect();
        println!("{}", lines[lines.len().saturating_sub(40)..].join("\n"));
    }
    confirm(&format!("instalação terminou: {status}"), status.success())
}

fn open(places: &Places, picture: &str) -> Result<Child> {
    let mut child = Command::new(&places.program).spawn()?;
    let opened = until(90, || has_left(&mut child) || windows::has_window(child.id()));
    if has_left(&mut child) {
        let log = fs::read_to_string(places.data.join("sharkagent.log"));
        println!("{}", log.unwrap_or_default());
    }
    if opened {
        std::thread::sleep(Duration::from_secs(5));
    }
    if let Err(error) = windows::picture(Path::new(picture)) {
        println!("sem captura: {error:#}");
    }
    // Depois da captura, que mostra o aviso do Windows quando ele se recusa a abrir o programa.
    confirm("a janela abriu", opened && !has_left(&mut child))?;
    Ok(child)
}

/// O que não é do Windows tem de vir da pasta do app, e não de algo que só esta máquina tenha.
fn check_modules(places: &Places, window: &Child) -> Result<()> {
    let modules = windows::modules(window)?;
    let windows = env::var("SystemRoot").context("SystemRoot")?.to_lowercase();
    let app = places.app.display().to_string().to_lowercase();
    let inside = |module: &str, folder: &str| {
        let rest = module.strip_prefix(folder);
        rest.is_some_and(|rest| rest.starts_with('\\'))
    };
    let foreign: Vec<_> = modules
        .iter()
        .filter(|module| !inside(module, &app) && !inside(module, &windows))
        .cloned()
        .collect();
    confirm(
        &format!(
            "nada carregado de fora do app e do Windows: {}",
            foreign.join(", ")
        ),
        !modules.is_empty() && foreign.is_empty(),
    )?;
    for name in OURS {
        let path = format!("{app}\\{}", name.to_lowercase());
        confirm(&format!("{name} veio com o app"), modules.contains(&path))?;
    }
    Ok(())
}

/// O mínimo da API do Windows para olhar a janela e o que ela carregou.
mod windows {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::ptr::null_mut;

    type Handle = *mut c_void;
    const OWNER: u32 = 4;
    const SCREEN: [i32; 2] = [0, 1];
    const COPY: u32 = 0x00CC_0020;
    const ALL_MODULES: u32 = 3;

    /// `BITMAPINFOHEADER`.
    #[repr(C)]
    struct Header {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bits: u16,
        rest: [u32; 6],
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(each: unsafe extern "system" fn(Handle, isize) -> i32, data: isize) -> i32;
        fn GetWindowThreadProcessId(window: Handle, process: *mut u32) -> u32;
        fn IsWindowVisible(window: Handle) -> i32;
        fn GetWindow(window: Handle, which: u32) -> Handle;
        fn GetDC(window: Handle) -> Handle;
        fn ReleaseDC(window: Handle, context: Handle) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(context: Handle) -> Handle;
        fn CreateCompatibleBitmap(context: Handle, width: i32, height: i32) -> Handle;
        fn SelectObject(context: Handle, object: Handle) -> Handle;
        fn BitBlt(
            to: Handle,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            from: Handle,
            from_x: i32,
            from_y: i32,
            operation: u32,
        ) -> i32;
        fn GetDIBits(
            context: Handle,
            bitmap: Handle,
            start: u32,
            lines: u32,
            pixels: *mut u8,
            header: *mut Header,
            colors: u32,
        ) -> i32;
        fn DeleteObject(object: Handle) -> i32;
        fn DeleteDC(context: Handle) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32EnumProcessModulesEx(
            process: Handle,
            modules: *mut Handle,
            size: u32,
            needed: *mut u32,
            which: u32,
        ) -> i32;
        fn K32GetModuleFileNameExW(process: Handle, module: Handle, name: *mut u16, size: u32) -> u32;
    }

    struct Search {
        process: u32,
        found: bool,
    }

    unsafe extern "system" fn each(window: Handle, search: isize) -> i32 {
        // SAFETY: `search` é o endereço que `has_window` passou, válido até ela terminar.
        unsafe {
            let search = &mut *(search as *mut Search);
            let mut process = 0;
            GetWindowThreadProcessId(window, &mut process);
            let main = IsWindowVisible(window) != 0 && GetWindow(window, OWNER).is_null();
            search.found |= process == search.process && main;
            i32::from(!search.found)
        }
    }

    pub fn has_window(process: u32) -> bool {
        let mut search = Search {
            process,
            found: false,
        };
        // SAFETY: `search` vive mais que a chamada, que não guarda o endereço.
        unsafe { EnumWindows(each, std::ptr::from_mut(&mut search) as isize) };
        search.found
    }

    /// Caminhos em minúsculas.
    pub fn modules(child: &Child) -> Result<Vec<String>> {
        let process = child.as_raw_handle();
        let mut modules = vec![null_mut(); 2048];
        let mut needed = 0;
        // SAFETY: o tamanho informado é o de `modules`, e o processo está aberto em `child`.
        let found = unsafe {
            let size = size_of_val(modules.as_slice()) as u32;
            K32EnumProcessModulesEx(process, modules.as_mut_ptr(), size, &mut needed, ALL_MODULES)
        };
        ensure!(found != 0, "o Windows não informou os módulos");
        modules.truncate(needed as usize / size_of::<Handle>());
        let name = |module: &Handle| {
            let mut name = [0u16; 1024];
            // SAFETY: o tamanho informado é o de `name`.
            let length =
                unsafe { K32GetModuleFileNameExW(process, *module, name.as_mut_ptr(), name.len() as u32) };
            String::from_utf16_lossy(&name[..length as usize]).to_lowercase()
        };
        Ok(modules.iter().map(name).filter(|name| !name.is_empty()).collect())
    }

    /// Grava a tela em um arquivo BMP.
    pub fn picture(file: &Path) -> Result<()> {
        // SAFETY: cada objeto criado é liberado no fim, e `pixels` tem o tamanho que o
        // cabeçalho descreve.
        let (width, height, pixels, lines) = unsafe {
            let [width, height] = SCREEN.map(|index| GetSystemMetrics(index));
            ensure!(width > 0 && height > 0, "não há tela");
            let screen = GetDC(null_mut());
            let memory = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let before = SelectObject(memory, bitmap);
            BitBlt(memory, 0, 0, width, height, screen, 0, 0, COPY);
            SelectObject(memory, before);
            let mut header = header(width, height);
            let mut pixels = vec![0u8; width as usize * height as usize * 4];
            let lines = GetDIBits(
                screen,
                bitmap,
                0,
                height as u32,
                pixels.as_mut_ptr(),
                &mut header,
                0,
            );
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(null_mut(), screen);
            (width, height, pixels, lines)
        };
        ensure!(lines == height, "o Windows não copiou a tela");
        let mut content = b"BM".to_vec();
        content.extend((54 + pixels.len() as u32).to_le_bytes());
        content.extend([0, 54, 40].map(u32::to_le_bytes).concat());
        content.extend([width, height].map(i32::to_le_bytes).concat());
        content.extend([1u16, 32].map(u16::to_le_bytes).concat());
        content.extend([0; 24]);
        content.extend(pixels);
        fs::write(file, content).context("não foi possível gravar a captura")
    }

    fn header(width: i32, height: i32) -> Header {
        Header {
            size: size_of::<Header>() as u32,
            width,
            height,
            planes: 1,
            bits: 32,
            rest: [0; 6],
        }
    }
}
