//! Traz para a mensagem os arquivos e as imagens copiados em outro programa. Uma imagem copiada
//! não tem arquivo: vira um PNG na pasta `pasted`, ao lado do providers.json.

use crate::agent::attach::MAX_IMAGE;
use anyhow::{Context, Result, ensure};
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Gdi::{HBITMAP, HPALETTE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, IWICBitmapSource, IWICImagingFactory,
    WICBitmapCacheOnLoad, WICBitmapEncoderNoCache, WICBitmapIgnoreAlpha, WICBitmapInterpolationModeFant,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{HSTRING, Interface};

type Handle = *mut c_void;

const CF_BITMAP: u32 = 2;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
/// A conversa fica com o Claude Code, que já tem a imagem; o arquivo só serve para mostrá-la aqui.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[link(name = "user32")]
unsafe extern "system" {
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
    fn OpenClipboard(window: Handle) -> i32;
    fn GetClipboardData(format: u32) -> Handle;
    fn CloseClipboard() -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalLock(memory: Handle) -> Handle;
    fn GlobalUnlock(memory: Handle) -> i32;
    fn GlobalSize(memory: Handle) -> usize;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn DragQueryFileW(drop: Handle, index: u32, name: *mut u16, size: u32) -> u32;
}

/// O formato em que a maioria dos programas já entrega a imagem pronta.
fn png() -> u32 {
    let name: Vec<u16> = "PNG\0".encode_utf16().collect();
    // SAFETY: o nome termina em zero.
    unsafe { RegisterClipboardFormatW(name.as_ptr()) }
}

fn has(format: u32) -> bool {
    // SAFETY: só consulta.
    unsafe { IsClipboardFormatAvailable(format) != 0 }
}

/// Há algo copiado que vira um anexo. Se há também um texto, como em uma planilha, ele ganha.
pub fn has_files() -> bool {
    !has(CF_UNICODETEXT) && (has(CF_HDROP) || has(png()) || has(CF_BITMAP))
}

/// A área de transferência aberta, que os outros programas esperam até ser fechada.
struct Clipboard;

impl Clipboard {
    fn open() -> Result<Self> {
        // SAFETY: sem janela, vale para a thread; é fechada em `drop`.
        let opened = (0..5).any(|_| {
            let opened = unsafe { OpenClipboard(null_mut()) } != 0;
            if !opened {
                std::thread::sleep(Duration::from_millis(30));
            }
            opened
        });
        ensure!(opened, "outro programa está usando a área de transferência");
        Ok(Self)
    }

    fn files(&self) -> Vec<String> {
        // SAFETY: o objeto é da área de transferência, que fica aberta enquanto `self` existe, e
        // cada nome é lido no espaço que o Windows disse que ele ocupa.
        unsafe {
            let drop = GetClipboardData(CF_HDROP);
            if drop.is_null() {
                return Vec::new();
            }
            let count = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
            let name = |index| {
                let length = DragQueryFileW(drop, index, null_mut(), 0);
                let mut name = vec![0; length as usize + 1];
                DragQueryFileW(drop, index, name.as_mut_ptr(), length + 1);
                name.truncate(length as usize);
                OsString::from_wide(&name).to_string_lossy().into_owned()
            };
            (0..count).map(name).collect()
        }
    }

    fn png(&self) -> Option<Vec<u8>> {
        // SAFETY: como em `files`; a memória fica travada durante a cópia, do tamanho dela.
        unsafe {
            let memory = GetClipboardData(png());
            let start = GlobalLock(memory).cast::<u8>();
            if memory.is_null() || start.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(start, GlobalSize(memory)).to_vec();
            GlobalUnlock(memory);
            bytes.starts_with(&[0x89, b'P', b'N', b'G']).then_some(bytes)
        }
    }

    /// Grava a imagem em um PNG que o Claude aceite, menor que a original se for preciso.
    fn save_bitmap(&self, file: &Path) -> Result<()> {
        // SAFETY: o bitmap é da área de transferência e o WIC o copia antes de ela fechar.
        unsafe {
            let bitmap = GetClipboardData(CF_BITMAP);
            ensure!(!bitmap.is_null(), "não há uma imagem copiada");
            let factory = factory()?;
            let bitmap = factory.CreateBitmapFromHBITMAP(
                HBITMAP(bitmap),
                HPALETTE::default(),
                WICBitmapIgnoreAlpha,
            )?;
            save(&factory, bitmap.cast()?, file)
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: foi aberta por esta thread em `open`.
        unsafe { CloseClipboard() };
    }
}

fn factory() -> Result<IWICImagingFactory> {
    // SAFETY: não recebe nada. Um erro na primeira só diz que a thread já foi preparada, de outro
    // modo.
    unsafe {
        _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        Ok(CoCreateInstance(
            &CLSID_WICImagingFactory,
            None,
            CLSCTX_INPROC_SERVER,
        )?)
    }
}

/// Diminui a imagem até o arquivo caber no limite do Claude.
fn save(factory: &IWICImagingFactory, mut source: IWICBitmapSource, file: &Path) -> Result<()> {
    let (mut width, mut height) = (0, 0);
    // SAFETY: os objetos vêm da mesma `factory`, e os endereços valem durante cada chamada.
    unsafe {
        source.GetSize(&mut width, &mut height)?;
        loop {
            encode(factory, &source, file)?;
            if std::fs::metadata(file)?.len() <= MAX_IMAGE || width < 2 || height < 2 {
                return Ok(());
            }
            (width, height) = (width * 3 / 4, height * 3 / 4);
            let smaller = factory.CreateBitmapScaler()?;
            smaller.Initialize(&source, width, height, WICBitmapInterpolationModeFant)?;
            // Com os pontos calculados uma vez só, e não a cada redução.
            let smaller = factory.CreateBitmapFromSource(&smaller, WICBitmapCacheOnLoad)?;
            source = smaller.cast()?;
        }
    }
}

/// # Safety
/// `source` precisa vir de `factory`.
unsafe fn encode(factory: &IWICImagingFactory, source: &IWICBitmapSource, file: &Path) -> Result<()> {
    // SAFETY: todos os objetos vêm da mesma `factory` e vivem até o fim.
    unsafe {
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(file), GENERIC_WRITE.0)?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, null_mut())?;
        let frame = frame.context("o Windows não criou a imagem")?;
        frame.Initialize(None)?;
        frame.WriteSource(source, null())?;
        frame.Commit()?;
        encoder.Commit()?;
    }
    Ok(())
}

/// Os arquivos copiados, ou o da imagem copiada. Pode demorar: não é para a thread da janela.
pub fn files(folder: &Path) -> Result<Vec<String>> {
    let clipboard = Clipboard::open()?;
    let files = clipboard.files();
    if !files.is_empty() {
        return Ok(files);
    }
    std::fs::create_dir_all(folder)?;
    clean(folder);
    let file = new_file(folder);
    let png = clipboard.png().filter(|png| png.len() as u64 <= MAX_IMAGE);
    match png {
        Some(png) => std::fs::write(&file, png)?,
        None => clipboard
            .save_bitmap(&file)
            .context("não foi possível colar a imagem")?,
    }
    Ok(vec![file.display().to_string()])
}

fn new_file(folder: &Path) -> PathBuf {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |time| time.as_millis());
    folder.join(format!("Imagem {now}.png"))
}

/// Apaga as imagens coladas há mais de `KEPT`.
fn clean(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let age = entry.metadata().and_then(|data| data.modified());
        let old = age.is_ok_and(|time| time.elapsed().is_ok_and(|age| age > KEPT));
        if old && name.starts_with("Imagem ") && name.ends_with(".png") {
            _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Imaging::GUID_WICPixelFormat24bppBGR;

    #[test]
    fn a_big_picture_is_made_to_fit() {
        // Pontos ao acaso não se comprimem: 1400 x 1400 em 24 bits dão quase 6 MB.
        let (side, mut seed) = (1400u32, 1u32);
        let noise = (0..side * side * 3).map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        });
        let noise: Vec<u8> = noise.collect();
        let factory = factory().unwrap();
        // SAFETY: a memória tem o tamanho informado, e o WIC a copia.
        let bitmap = unsafe {
            factory.CreateBitmapFromMemory(side, side, &GUID_WICPixelFormat24bppBGR, side * 3, &noise)
        };
        let folder = std::env::temp_dir();
        let file = folder.join(format!("sharkagent-{}.png", std::process::id()));
        save(&factory, bitmap.unwrap().cast().unwrap(), &file).unwrap();
        let picture = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(picture.starts_with(b"\x89PNG"));
        assert!(
            (1_000_000..=MAX_IMAGE as usize).contains(&picture.len()),
            "{}",
            picture.len()
        );
    }
}
