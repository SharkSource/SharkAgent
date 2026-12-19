//! O Chatterbox multilíngue v3 em ONNX. O processador transforma texto em códigos de
//! fala, 25 por segundo; a placa de vídeo, por DirectML, transforma códigos em som.

use crate::onnx::{self, Files, floats};
use anyhow::{Context, Result, anyhow, bail};
use ort::memory::Allocator;
use ort::session::{Session, SessionInputValue};
use ort::value::{DynValue, Tensor};
use std::borrow::Cow;
use std::path::Path;
use tokenizers::EncodeOptions;

pub const RATE: usize = 24_000;
/// Amostras de som por código.
const SAMPLES_PER_CODE: usize = RATE / 25;
const START_SPEECH: i64 = 6561;
const STOP_SPEECH: i64 = 6562;
const LAYERS: usize = 30;
const WIDTH: usize = 1024;

const REPETITION_PENALTY: f32 = 1.2;
const TEMPERATURE: f32 = 0.8;
/// Descarta os códigos com menos desta fração da chance do melhor.
const MIN_P: f32 = 0.05;
const EMOTION: f32 = 0.7;
/// Sempre a mesma: um texto é falado sempre do mesmo jeito.
const SEED: u64 = 1;

/// Etapas de refino do som; com dez, não se ouve diferença.
const STEPS: usize = 6;
/// Peso da voz de referência em relação à geração livre.
const GUIDANCE: f32 = 0.7;
/// Faixas de frequência de cada quadro.
const BANDS: usize = 80;
/// Quadros por parte, fixos: assim a placa executa o refino como um bloco só.
const FRAMES: usize = 600;
/// Códigos de referência em `assets/voice.bin`; ocupam parte dos quadros.
const REFERENCE: usize = 75;
/// Cada código vira dois quadros. São nove segundos de fala.
const MAX_CODES: usize = FRAMES / 2 - REFERENCE;

const FILES: [&str; 11] = [
    "tokenizer.json",
    "embed_tokens.onnx",
    "embed_tokens.onnx_data",
    "language_model_q4.onnx",
    "language_model_q4.onnx_data",
    "flow_prepare_slim.onnx",
    "flow_prepare_slim.onnx.data",
    "flow_step_fp16.onnx",
    "flow_step_fp16.onnx.data",
    "vocoder_prefix_sum.onnx",
    "vocoder_prefix_sum.onnx.data",
];

pub fn is_installed(folder: &Path) -> bool {
    FILES.iter().all(|file| folder.join(file).is_file())
}

/// A voz masculina oficial em português, já lida pelo modelo.
pub struct Voice {
    condition: Vec<f32>,
    codes: Vec<i64>,
    speaker: Vec<f32>,
    features: Vec<f32>,
}

impl Voice {
    /// Quatro blocos de números de 32 bits, cada um precedido pelo tamanho.
    fn load() -> Self {
        let mut numbers = include_bytes!("../../assets/voice.bin")
            .chunks_exact(4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
        let mut block = || -> Vec<u32> {
            let length = numbers.next().unwrap_or_default() as usize;
            numbers.by_ref().take(length).collect()
        };
        let floats = |block: Vec<u32>| block.into_iter().map(f32::from_bits).collect();
        Self {
            condition: floats(block()),
            codes: block().into_iter().map(i64::from).collect(),
            speaker: floats(block()),
            features: floats(block()),
        }
    }
}

/// As duas metades abrem separadas: o texto já avança enquanto a placa se prepara.
pub struct Engine {
    pub voice: Voice,
    pub speaker: Half<Speaker>,
    pub vocoder: Half<Vocoder>,
    pub files: Files,
}

impl Engine {
    pub fn new(folder: &Path) -> Result<Self> {
        Ok(Self {
            voice: Voice::load(),
            speaker: Half(None),
            vocoder: Half(None),
            files: Files::new(folder)?,
        })
    }

    /// Deixa tudo aberto; leva alguns segundos.
    pub fn warm(&mut self) -> Result<()> {
        let (files, voice) = (&self.files, &self.voice);
        let (speaker, vocoder) = (&mut self.speaker, &mut self.vocoder);
        std::thread::scope(|scope| {
            let speaker = scope.spawn(|| speaker.get(files).map(|_| ()));
            let vocoder = vocoder.get(files, voice).map(|_| ());
            let speaker = speaker.join().map_err(|_| anyhow!("o modelo de voz não abriu"))?;
            speaker.and(vocoder)
        })
    }
}

/// Parte do modelo, aberta no primeiro uso.
pub struct Half<T>(Option<T>);

impl Half<Speaker> {
    pub fn get(&mut self, files: &Files) -> Result<&mut Speaker> {
        let speaker = match self.0.take() {
            Some(speaker) => speaker,
            None => Speaker::open(files)?,
        };
        Ok(self.0.insert(speaker))
    }
}

impl Half<Vocoder> {
    pub fn get(&mut self, files: &Files, voice: &Voice) -> Result<&mut Vocoder> {
        let vocoder = match self.0.take() {
            Some(vocoder) => vocoder,
            None => {
                let mut vocoder = Vocoder::open(files)?;
                // A primeira execução prepara a placa e demora mais: que não seja a da fala.
                vocoder.sound(&voice.codes, voice)?;
                vocoder
            }
        };
        Ok(self.0.insert(vocoder))
    }
}

/// Texto em códigos de fala, no processador.
pub struct Speaker {
    embed: Session,
    language: Session,
    tokenizer: tokenizers::Tokenizer,
}

impl Speaker {
    fn open(files: &Files) -> Result<Self> {
        Ok(Self {
            embed: files.on_cpu("embed_tokens", 1)?,
            language: files.on_cpu("language_model_q4", onnx::threads())?,
            tokenizer: tokenizers::from_file(files.folder.join("tokenizer.json"))
                .map_err(|error| anyhow!("tokenizer.json: {error}"))?,
        })
    }

    fn embed(&mut self, ids: Vec<i64>, positions: Vec<i64>) -> Result<Vec<f32>> {
        let shape = [1, ids.len()];
        let outputs = self.embed.run(ort::inputs![
            "input_ids" => Tensor::from_array((shape, ids))?,
            "position_ids" => Tensor::from_array((shape, positions))?,
            "exaggeration" => Tensor::from_array(([1], vec![EMOTION]))?,
        ])?;
        floats(&outputs["inputs_embeds"])
    }

    /// Para no meio quando `wanted` fica falso.
    pub fn codes(&mut self, text: &str, voice: &Voice, wanted: impl Fn() -> bool) -> Result<Vec<i64>> {
        let encoding = self
            .tokenizer
            .encode(format!("[pt]{text}"), &EncodeOptions::default())
            .wait()
            .map_err(|error| anyhow!("texto não aceito pela voz: {error}"))?;
        let ids = encoding.first().context("texto não aceito pela voz")?.ids();
        let ids: Vec<i64> = ids.iter().map(|&id| i64::from(id)).collect();
        let positions = (-1..)
            .zip(&ids)
            .map(|(at, &id)| if id >= START_SPEECH { 0 } else { at });
        let positions = positions.collect();

        let mut random = Random(SEED);
        let mut embeds = voice.condition.clone();
        embeds.extend(self.embed(ids, positions)?);
        let mut past: Vec<DynValue> = Vec::with_capacity(LAYERS * 2);
        for _ in 0..LAYERS * 2 {
            past.push(Tensor::<f32>::new(&Allocator::default(), [1_usize, 16, 0, 64])?.into_dyn());
        }
        // Ninguém gasta mais de seis códigos por letra: passar disso é ter perdido o fio.
        let limit = MAX_CODES.min(50 + text.chars().count() * 6);
        let (mut total, mut spoken) = (0, Vec::new());
        while wanted() {
            let length = embeds.len() / WIDTH;
            total += length;
            let embedded = Tensor::from_array(([1, length, WIDTH], embeds))?;
            let mask = Tensor::from_array(([1, total], vec![1_i64; total]))?;
            let mut inputs: Vec<(Cow<str>, SessionInputValue)> = vec![
                ("inputs_embeds".into(), embedded.into()),
                ("attention_mask".into(), mask.into()),
            ];
            for (index, value) in past.drain(..).enumerate() {
                let part = if index % 2 == 0 { "key" } else { "value" };
                inputs.push((
                    format!("past_key_values.{}.{part}", index / 2).into(),
                    value.into(),
                ));
            }
            let mut outputs = self.language.run(inputs)?;
            let next = {
                let (shape, scores) = outputs["logits"].try_extract_tensor::<f32>()?;
                choose(&scores[scores.len() - shape[2] as usize..], &spoken, &mut random)
            };
            if next == STOP_SPEECH || spoken.len() == limit {
                break;
            }
            for layer in 0..LAYERS {
                for part in ["key", "value"] {
                    let memory = outputs.remove(format!("present.{layer}.{part}"));
                    past.push(memory.context("o modelo de voz não devolveu a memória")?);
                }
            }
            drop(outputs);
            spoken.push(next);
            embeds = self.embed(vec![next], vec![spoken.len() as i64])?;
        }
        Ok(spoken)
    }
}

struct Random(u64);

impl Random {
    /// SplitMix64, de zero a um.
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1_u64 << 24) as f32
    }
}

/// Sorteia entre os códigos prováveis, desfavorecendo os já usados. Escolher sempre o
/// mais provável faz a voz emudecer no meio do texto.
fn choose(scores: &[f32], spoken: &[i64], random: &mut Random) -> i64 {
    let mut scores = scores.to_vec();
    let mut seen = spoken.to_vec();
    seen.push(START_SPEECH);
    seen.sort_unstable();
    seen.dedup();
    for id in seen {
        if let Some(score) = scores.get_mut(id as usize) {
            *score = if *score < 0.0 {
                *score * REPETITION_PENALTY
            } else {
                *score / REPETITION_PENALTY
            };
        }
    }
    let top = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let likely: Vec<_> = scores
        .iter()
        .map(|score| ((score - top) / TEMPERATURE).exp())
        .enumerate()
        .filter(|(_, chance)| *chance >= MIN_P)
        .collect();
    let mut at = random.next() * likely.iter().map(|(_, chance)| chance).sum::<f32>();
    for (id, chance) in &likely {
        at -= chance;
        if at <= 0.0 {
            return *id as i64;
        }
    }
    likely.last().map_or(STOP_SPEECH, |(id, _)| *id as i64)
}

/// Muda o número de quadros, o último eixo: completa com zeros ou descarta a sobra.
fn resize<T: Copy + Default>(data: &[T], from: usize, to: usize) -> Vec<T> {
    let mut out = Vec::with_capacity(data.len() / from * to);
    for row in data.chunks_exact(from) {
        out.extend(&row[..from.min(to)]);
        out.resize(out.len() + to.saturating_sub(from), T::default());
    }
    out
}

/// Códigos de fala em som, na placa de vídeo.
pub struct Vocoder {
    prepare: Session,
    step: Session,
    wave: Session,
}

impl Vocoder {
    fn open(files: &Files) -> Result<Self> {
        Ok(Self {
            prepare: files.on_cpu("flow_prepare_slim", 2)?,
            step: files.on_gpu("flow_step_fp16", &[("batch", 1), ("flow_frames", FRAMES)])?,
            wave: files.on_gpu("vocoder_prefix_sum", &[])?,
        })
    }

    pub fn sound(&mut self, codes: &[i64], voice: &Voice) -> Result<Vec<f32>> {
        let all: Vec<i64> = voice.codes.iter().chain(codes).copied().collect();
        let frames = voice.features.len() / BANDS;
        let ready = self.prepare.run(ort::inputs![
            "speech_tokens" => Tensor::from_array(([1, all.len()], all))?,
            "speaker_embeddings" => Tensor::from_array(([1, voice.speaker.len()], voice.speaker.clone()))?,
            "speaker_features" => Tensor::from_array(([1, frames, BANDS], voice.features.clone()))?,
        ])?;
        let prefix = ready["prefix"].try_extract_tensor::<i64>()?.1.to_vec();
        let noise = floats(&ready["x"])?;
        let real = noise.len() / BANDS;
        if real == 0 || real > FRAMES {
            bail!("trecho de fala com {real} quadros; o limite é {FRAMES}");
        }
        let fixed = |name: &str| -> Result<_> {
            let data = resize(&floats(&ready[name])?, real, FRAMES);
            Ok(Tensor::from_array(([1, BANDS, FRAMES], data))?)
        };
        // A máscara faz o modelo ignorar os quadros que sobram.
        let mask = resize(ready["mask"].try_extract_tensor::<bool>()?.1, real, FRAMES);
        let mask = Tensor::from_array(([1, 1, FRAMES], mask))?;
        let (mu, cond) = (fixed("mu")?, fixed("cond")?);
        let (shape, data) = ready["speakers"].try_extract_tensor::<f32>()?;
        let speakers = Tensor::from_array((shape.to_vec(), data.to_vec()))?;
        drop(ready);

        let mut x = resize(&noise, real, FRAMES);
        let moment = |at: usize| 1.0 - (at as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2).cos();
        for at in 0..STEPS {
            let outputs = self.step.run(ort::inputs![
                "x" => Tensor::from_array(([1, BANDS, FRAMES], x))?,
                "mask" => &mask,
                "mu" => &mu,
                "speakers" => &speakers,
                "cond" => &cond,
                "time" => Tensor::from_array(([1], vec![moment(at)]))?,
                "delta" => Tensor::from_array(([1], vec![moment(at + 1) - moment(at)]))?,
                "guidance" => Tensor::from_array(([1], vec![GUIDANCE]))?,
            ])?;
            x = floats(&outputs["next_x"])?;
        }
        let x = resize(&x, FRAMES, real);
        let outputs = self.wave.run(ort::inputs![
            "x" => Tensor::from_array(([1, BANDS, real], x))?,
            "prefix" => Tensor::from_array(([prefix.len()], prefix))?,
        ])?;
        let mut audio = floats(&outputs["waveform"])?;
        // O som do último código é ruído.
        audio.truncate(codes.len().saturating_sub(1) * SAMPLES_PER_CODE);
        Ok(audio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_voice_is_complete() {
        let voice = Voice::load();
        assert_eq!(voice.codes.len(), REFERENCE);
        assert_eq!(voice.features.len(), REFERENCE * 2 * BANDS);
        assert_eq!(voice.speaker.len(), 192);
        assert_eq!(voice.condition.len() % WIDTH, 0);
    }

    #[test]
    fn padding_is_added_and_removed_per_row() {
        let wide = resize(&[1, 2, 3, 4], 2, 3);
        assert_eq!(wide, [1, 2, 0, 3, 4, 0]);
        assert_eq!(resize(&wide, 3, 2), [1, 2, 3, 4]);
    }

    #[test]
    fn choice_avoids_unlikely_codes() {
        let mut random = Random(SEED);
        let choices: Vec<_> = (0..50)
            .map(|_| choose(&[0.0, 9.0, 8.5], &[], &mut random))
            .collect();
        assert!(choices.contains(&1) && choices.contains(&2) && !choices.contains(&0));
    }
}
