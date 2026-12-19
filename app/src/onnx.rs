//! Modelos locais em ONNX, usados pela voz e pelo ditado.

use anyhow::Result;
use ort::environment::Environment;
use ort::ep::DirectML;
use ort::session::Session;
use ort::value::DynValue;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Sem uso por este tempo, um modelo sai da memória.
const KEEP: Duration = Duration::from_secs(30 * 60);

/// O ONNX Runtime só aceita um ambiente por processo, mesmo depois de fechado o primeiro.
static ENVIRONMENT: Mutex<Option<Environment>> = Mutex::new(None);

fn environment() -> ort::Result<Environment> {
    let mut slot = ENVIRONMENT.lock().unwrap_or_else(PoisonError::into_inner);
    let environment = match slot.take() {
        Some(environment) => environment,
        None => ort::init().build()?,
    };
    Ok(slot.insert(environment).clone())
}

/// Pasta de onde os modelos são abertos.
pub struct Files {
    environment: Environment,
    pub folder: PathBuf,
}

impl Files {
    pub fn new(folder: &Path) -> Result<Self> {
        Ok(Self {
            environment: environment()?,
            folder: folder.to_owned(),
        })
    }

    /// Abre no processador, com tantas threads.
    pub fn on_cpu(&self, name: &str, threads: usize) -> ort::Result<Session> {
        Session::builder(&self.environment)?
            .with_intra_threads(threads)?
            // Sem isto, processadores sem VNNI (como os Ryzen até o Zen 3) estouram as contas
            // de 8 bits, e o ditado não reconhece nada.
            .with_precise_qmm()?
            .commit_from_file(self.path(name))
    }

    /// Abre na placa de vídeo, de qualquer marca, pelo DirectML; sem placa, o processador
    /// assume. Tamanhos fixados em `sizes` deixam a placa executar o grafo como um bloco só.
    pub fn on_gpu(&self, name: &str, sizes: &[(&str, usize)]) -> ort::Result<Session> {
        // O DirectML exige as duas primeiras opções.
        let mut builder = Session::builder(&self.environment)?
            .with_intra_threads(3)?
            .with_memory_pattern(false)?
            .with_parallel_execution(false)?
            .with_execution_providers([DirectML::default().build()])?;
        for (dimension, size) in sizes {
            builder = builder.with_dimension_override(*dimension, *size as i64)?;
        }
        builder.commit_from_file(self.path(name))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.join(format!("{name}.onnx"))
    }
}

/// Threads para o trabalho pesado: um núcleo fica para o resto do computador, e além de
/// cinco não há ganho.
pub fn threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, |count| count.get());
    cores.saturating_sub(1).clamp(1, 5)
}

pub fn floats(value: &DynValue) -> Result<Vec<f32>> {
    Ok(value.try_extract_tensor::<f32>()?.1.to_vec())
}

/// Um modelo que fica aberto entre um uso e outro.
pub struct Kept<T> {
    slot: Mutex<Option<T>>,
    uses: AtomicU64,
}

impl<T: Send + 'static> Kept<T> {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            slot: Mutex::new(None),
            uses: AtomicU64::new(0),
        })
    }

    /// Espera quem estiver usando.
    pub fn lock(&self) -> MutexGuard<'_, Option<T>> {
        let slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        self.uses.fetch_add(1, Ordering::Relaxed);
        slot
    }

    /// Fecha o modelo mais tarde, se ninguém voltar a usá-lo. Chame ao fim de cada uso.
    pub fn release_later(self: &Arc<Self>) {
        let kept = Arc::clone(self);
        let uses = kept.uses.load(Ordering::Relaxed);
        std::thread::spawn(move || {
            std::thread::sleep(KEEP);
            if kept.uses.load(Ordering::Relaxed) == uses {
                kept.lock().take();
            }
        });
    }
}
