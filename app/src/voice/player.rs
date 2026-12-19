//! Toca o som conforme ele fica pronto.

use super::model::RATE;
use anyhow::{Context, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Espera entre uma consulta e outra ao que falta tocar.
const POLL: Duration = Duration::from_millis(20);
/// O que o Windows ainda tem para tocar depois que a fila esvazia.
const LATENCY: Duration = Duration::from_millis(200);

/// O que a conversa por voz precisa saber e controlar do som que sai.
#[derive(Default)]
pub struct Output {
    /// Cala sem perder o lugar.
    pub paused: AtomicBool,
    /// Maior volume tocado desde a última consulta, em bits de `f32`. Entre números
    /// positivos, a ordem dos bits é a mesma dos valores.
    loudest: AtomicU32,
}

impl Output {
    pub fn take_loudest(&self) -> f32 {
        f32::from_bits(self.loudest.swap(0, Ordering::Relaxed))
    }
}

pub struct Player {
    stream: cpal::Stream,
    queue: Arc<Mutex<VecDeque<f32>>>,
    /// A saída de som deixou de existir, ex.: o fone foi desligado.
    lost: Arc<AtomicBool>,
    /// Amostras de silêncio tocadas por falta de som pronto.
    gaps: Arc<AtomicUsize>,
}

impl Player {
    /// `wanted` falso silencia na hora, sem esperar a fila.
    pub fn open(output: Arc<Output>, wanted: impl Fn() -> bool + Send + 'static) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("nenhuma saída de som neste computador")?;
        let mut config = device
            .default_output_config()
            .context("a saída de som não respondeu")?
            .config();
        config.sample_rate = RATE as u32; // O Windows converte para a taxa da placa.
        let channels = usize::from(config.channels);
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let lost = Arc::new(AtomicBool::new(false));
        let gaps = Arc::new(AtomicUsize::new(0));
        let (source, broken, missing) = (Arc::clone(&queue), Arc::clone(&lost), Arc::clone(&gaps));
        let stream = device
            .build_output_stream(
                config,
                move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    let mut queue = source.lock().unwrap_or_else(PoisonError::into_inner);
                    if !wanted() {
                        queue.clear();
                    }
                    if output.paused.load(Ordering::Relaxed) {
                        out.fill(0.0);
                        return;
                    }
                    let frames = out.len() / channels;
                    let energy: f32 = queue.iter().take(frames).map(|sample| sample * sample).sum();
                    let volume = (energy / frames.max(1) as f32).sqrt();
                    output.loudest.fetch_max(volume.to_bits(), Ordering::Relaxed);
                    missing.fetch_add(frames.saturating_sub(queue.len()), Ordering::Relaxed);
                    for frame in out.chunks_mut(channels) {
                        frame.fill(queue.pop_front().unwrap_or(0.0));
                    }
                },
                move |error| {
                    crate::agent::log::log(format!("saída de som: {error}"));
                    // Um atraso passageiro não é motivo para desistir.
                    if matches!(
                        error.kind(),
                        cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated
                    ) {
                        broken.store(true, Ordering::Relaxed);
                    }
                },
                None,
            )
            .context("não foi possível abrir a saída de som")?;
        Ok(Self {
            stream,
            queue,
            lost,
            gaps,
        })
    }

    pub fn push(&self, audio: &[f32]) {
        self.queue().extend(audio);
    }

    /// Segundos à espera de tocar.
    pub fn waiting(&self) -> f32 {
        self.queue().len() as f32 / RATE as f32
    }

    /// Segundos de silêncio por falta de som pronto, até agora.
    pub fn gaps(&self) -> f32 {
        self.gaps.load(Ordering::Relaxed) as f32 / RATE as f32
    }

    pub fn play(&self) -> Result<()> {
        self.stream.play().context("a saída de som não começou")
    }

    /// Espera tudo tocar, enquanto `wanted` continuar verdadeiro.
    pub fn finish(&self, wanted: impl Fn() -> bool) -> Result<()> {
        while wanted() && !self.queue().is_empty() {
            if self.lost.load(Ordering::Relaxed) {
                bail!("a saída de som foi desligada durante a leitura");
            }
            std::thread::sleep(POLL);
        }
        if wanted() {
            std::thread::sleep(LATENCY);
        }
        Ok(())
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, VecDeque<f32>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Metade de uma janela: 15 ms, uns dois períodos de uma voz grave.
const HOP: usize = RATE * 15 / 1000;
/// Onde procurar a melhor emenda: mais que um período inteiro.
const SEARCH: usize = RATE / 100;

/// Fala mais depressa sem afinar a voz: pula trechos e emenda onde a onda combina.
pub fn faster(audio: &[f32], speed: f32) -> Vec<f32> {
    if speed <= 1.0 || audio.len() < HOP {
        return audio.to_vec();
    }
    let mut out = audio[..HOP].to_vec();
    // Onde o som continuaria, se nada fosse pulado.
    let mut next = HOP;
    let mut target = HOP as f32 * speed;
    loop {
        let from = (target as usize).saturating_sub(SEARCH / 2);
        if next.max(from + SEARCH) + HOP > audio.len() {
            break;
        }
        let expected = &audio[next..next + HOP];
        let likeness = |at: usize| {
            let candidate = &audio[at..at + HOP];
            let product: f32 = expected.iter().zip(candidate).map(|(a, b)| a * b).sum();
            let energy: f32 = candidate.iter().map(|v| v * v).sum();
            product / (energy + 1e-6).sqrt()
        };
        let best = (from..from + SEARCH)
            .map(|at| (likeness(at), at))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(from, |(_, at)| at);
        out.extend((0..HOP).map(|i| {
            let weight = i as f32 / HOP as f32;
            audio[next + i] * (1.0 - weight) + audio[best + i] * weight
        }));
        next = best + HOP;
        target += HOP as f32 * speed;
    }
    out.extend(&audio[next..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_up_without_raising_the_pitch() {
        let tone: Vec<f32> = (0..RATE * 2)
            .map(|i| (i as f32 * 130.0 * std::f32::consts::TAU / RATE as f32).sin())
            .collect();
        let cycles = |audio: &[f32]| audio.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32;
        let fast = faster(&tone, 1.25);
        let length = fast.len() as f32 / RATE as f32;
        assert!((length - 1.6).abs() < 0.05, "{length}");
        assert!((cycles(&fast) / length - 130.0).abs() < 3.0);
        assert_eq!(faster(&tone, 1.0), tone);
        assert_eq!(faster(&tone[..10], 1.3).len(), 10);
    }
}
