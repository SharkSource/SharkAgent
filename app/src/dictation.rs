//! Ditado e conversa por voz: ouve o microfone e transcreve neste computador. O áudio não
//! é salvo nem enviado.

use crate::agent::log::log;
use crate::hearing::{self, Change, Ears};
use crate::onnx::{self, Files, Kept, floats};
use crate::voice::Narrator;
use anyhow::{Context, Result, anyhow, bail, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Taxa que o modelo espera.
const RATE: usize = 16_000;
/// Depois disto a gravação termina sozinha e é transcrita.
const LONGEST: Duration = Duration::from_secs(5 * 60);
const POLL: Duration = Duration::from_millis(20);
/// Abaixo deste pico, o microfone está mudo ou desligado.
const SILENCE: f32 = 0.002;

/// Trecho em que a conversa analisa o som, na taxa do modelo.
const FRAME: usize = RATE * 30 / 1000;
/// Som guardado de antes de a fala ser percebida, para não perder a primeira palavra.
const BEFORE: usize = RATE * 6 / 10;
/// Sem ninguém falar por este tempo, a conversa fecha o microfone.
const FORGOTTEN: usize = hearing::FRAMES * 60 * 10;

const FILES: [&str; 4] = [
    "vocab.txt",
    "nemo128.onnx",
    "encoder-model.int8.onnx",
    "decoder_joint-model.int8.onnx",
];

const LISTENING: u8 = 0;
const FINISHED: u8 = 1;
const CANCELED: u8 = 2;

/// Encerra uma gravação em andamento.
#[derive(Clone, Default)]
pub struct Control(Arc<AtomicU8>);

impl Control {
    /// Para de gravar e transcreve.
    pub fn finish(&self) {
        self.0.store(FINISHED, Ordering::Relaxed);
    }

    /// Para de gravar e descarta.
    pub fn cancel(&self) {
        self.0.store(CANCELED, Ordering::Relaxed);
    }

    fn is(&self, state: u8) -> bool {
        self.0.load(Ordering::Relaxed) == state
    }
}

/// O que acontece em uma conversa por voz.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// Ninguém falando. Também é o primeiro aviso, quando o microfone abre.
    Quiet,
    /// Alguém começou a falar.
    Speaking,
    /// Terminou; o texto vem em seguida.
    Finished,
    Said(String),
}

#[derive(Clone)]
pub struct Listener {
    folder: PathBuf,
    model: Arc<Kept<Transcriber>>,
}

impl Listener {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            model: Kept::new(),
        }
    }

    pub fn is_installed(&self) -> bool {
        FILES.iter().all(|file| self.folder.join(file).is_file())
    }

    /// Grava até `control` mandar parar e devolve o que foi dito, ou nada se foi
    /// cancelado. Bloqueia: use em uma thread de fundo.
    pub fn listen(&self, control: &Control) -> Result<Option<String>> {
        std::thread::scope(|scope| {
            // Abre enquanto a pessoa fala, para a transcrição sair logo.
            scope.spawn(|| _ = self.open(&mut self.model.lock()));
            // Uma thread só do microfone: as de fundo do Windows podem já ter o COM iniciado em
            // um modo que a captura não aceita.
            let recording = scope.spawn(|| record(control)).join();
            let audio = recording.map_err(|_| anyhow!("a gravação falhou"))??;
            if control.is(CANCELED) {
                return Ok(None);
            }
            let text = self.understand(&audio)?;
            self.model.release_later();
            ensure!(!text.is_empty(), "nenhuma palavra reconhecida");
            Ok(Some(text))
        })
    }

    /// Ouve até `control` mandar parar, e conta o que percebe. A voz do app se cala enquanto
    /// alguém fala e volta se não era nada. Bloqueia: use em uma thread de fundo.
    pub fn converse(
        &self,
        control: &Control,
        narrator: &Narrator,
        tell: impl Fn(Heard) + Send,
    ) -> Result<()> {
        let result = std::thread::scope(|scope| {
            // Aberto desde já, para a primeira resposta não esperar.
            scope.spawn(|| _ = self.open(&mut self.model.lock()));
            let talk = scope.spawn(|| {
                #[cfg(debug_assertions)]
                if let Some(mut audio) = recorded()? {
                    let begin = Instant::now();
                    let mut given = 0;
                    return self.follow(control, narrator, tell, || {
                        std::thread::sleep(POLL);
                        let now = (begin.elapsed().as_secs_f32() * RATE as f32) as usize / FRAME * FRAME;
                        let new = now - std::mem::replace(&mut given, now);
                        audio.resize(audio.len().max(new), 0.0);
                        Ok(audio.drain(..new).collect())
                    });
                }
                let microphone = Microphone::open()?;
                let frame = microphone.rate * 30 / 1000;
                let mut pending = Vec::new();
                self.follow(control, narrator, tell, || {
                    std::thread::sleep(POLL);
                    pending.extend(microphone.take()?);
                    let whole = pending.len() / frame * frame;
                    let ready: Vec<f32> = pending.drain(..whole).collect();
                    Ok(resample(&ready, microphone.rate, RATE))
                })
            });
            talk.join().map_err(|_| anyhow!("a conversa falhou"))?
        });
        narrator.pause(false);
        self.model.release_later();
        result
    }

    /// O laço da conversa; `hear` espera e devolve o som novo.
    fn follow(
        &self,
        control: &Control,
        narrator: &Narrator,
        tell: impl Fn(Heard),
        mut hear: impl FnMut() -> Result<Vec<f32>>,
    ) -> Result<()> {
        let mut ears = Ears::default();
        let mut audio: Vec<f32> = Vec::new();
        // Se alguém está falando e se começou por cima da voz do app.
        let mut speaking = None;
        let mut idle = 0;
        let mut loudest = 0.0_f32;
        tell(Heard::Quiet);
        while control.is(LISTENING) && idle < FORGOTTEN {
            let new = hear()?;
            let playing = narrator.loudest();
            for frame in new.as_chunks::<FRAME>().0 {
                idle = if speaking.is_some() || playing > 0.0 {
                    0
                } else {
                    idle + 1
                };
                audio.extend(frame);
                if speaking.is_none() && audio.len() > BEFORE {
                    audio.drain(..audio.len() - BEFORE);
                }
                let level = hearing::level(frame);
                loudest = loudest.max(level);
                match ears.hear(level, playing) {
                    None => {}
                    Some(Change::Began { over }) => {
                        narrator.pause(true);
                        log(if over {
                            "conversa: fala por cima da voz"
                        } else {
                            "conversa: fala"
                        });
                        speaking = Some(over);
                        tell(Heard::Speaking);
                    }
                    Some(Change::Ended) => {
                        tell(Heard::Finished);
                        let over = speaking.take().unwrap_or(false);
                        let text = self.understand(&std::mem::take(&mut audio))?;
                        if !control.is(LISTENING) {
                            return Ok(());
                        }
                        let echo = over && hearing::is_echo(&narrator.said(), &text);
                        if echo || hearing::is_noise(&text) {
                            log(format!(
                                "conversa: ignorada, {}",
                                if echo { "eco" } else { "sem palavras" }
                            ));
                            if over {
                                ears.forget_echo();
                            }
                            narrator.pause(false);
                            tell(Heard::Quiet);
                        } else {
                            // Quem recebe o texto decide o que fazer com a voz calada.
                            tell(Heard::Said(text));
                        }
                    }
                }
            }
        }
        log(format!(
            "conversa: encerrada; volume mais alto do microfone: {loudest:.4}"
        ));
        Ok(())
    }

    fn understand(&self, audio: &[f32]) -> Result<String> {
        let mut slot = self.model.lock();
        let begin = Instant::now();
        let text = self.open(&mut slot)?.transcribe(audio)?;
        log(format!(
            "ditado: {:.1}s de fala transcritos em {:.1?}",
            audio.len() as f32 / RATE as f32,
            begin.elapsed()
        ));
        Ok(text)
    }

    fn open<'a>(&self, slot: &'a mut Option<Transcriber>) -> Result<&'a mut Transcriber> {
        let model = match slot.take() {
            Some(model) => model,
            None => Transcriber::open(&self.folder)?,
        };
        Ok(slot.insert(model))
    }
}

/// Grava em um canal só, na taxa do modelo.
fn record(control: &Control) -> Result<Vec<f32>> {
    let microphone = Microphone::open()?;
    let begin = Instant::now();
    let mut heard = Vec::new();
    while control.is(LISTENING) && begin.elapsed() < LONGEST {
        std::thread::sleep(POLL);
        heard.extend(microphone.take()?);
    }
    let peak = heard.iter().fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    if !control.is(CANCELED) && peak < SILENCE {
        bail!("o microfone não captou som; confira se ele está ligado e escolhido no Windows");
    }
    Ok(resample(&heard, microphone.rate, RATE))
}

/// Para testar a janela sem falar: um arquivo no papel do microfone da conversa, com
/// amostras de 16 bits em 16 kHz, sem cabeçalho. Não existe na versão final.
#[cfg(debug_assertions)]
fn recorded() -> Result<Option<Vec<f32>>> {
    let Some(path) = std::env::var_os("SHARKAGENT_MICROPHONE") else {
        return Ok(None);
    };
    let bytes = std::fs::read(path).context("SHARKAGENT_MICROPHONE")?;
    let samples = bytes.as_chunks::<2>().0.iter();
    Ok(Some(
        samples
            .map(|sample| f32::from(i16::from_le_bytes(*sample)) / 32_768.0)
            .collect(),
    ))
}

/// Microfone padrão do Windows, aberto até ser descartado.
struct Microphone {
    _stream: cpal::Stream,
    heard: Arc<Mutex<Vec<f32>>>,
    lost: Arc<AtomicBool>,
    rate: usize,
}

impl Microphone {
    fn open() -> Result<Self> {
        let device = cpal::default_host()
            .default_input_device()
            .context("nenhum microfone neste computador")?;
        let config = device
            .default_input_config()
            .context("o microfone não respondeu")?;
        ensure!(
            config.sample_format() == cpal::SampleFormat::F32,
            "formato de microfone não suportado: {}",
            config.sample_format()
        );
        let config = config.config();
        let (channels, rate) = (usize::from(config.channels), config.sample_rate as usize);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let lost = Arc::new(AtomicBool::new(false));
        let (sink, broken) = (Arc::clone(&heard), Arc::clone(&lost));
        let stream = device
            .build_input_stream(
                config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let mono = data
                        .chunks_exact(channels)
                        .map(|frame| frame.iter().sum::<f32>() / channels as f32);
                    sink.lock().unwrap_or_else(PoisonError::into_inner).extend(mono);
                },
                move |error| {
                    log(format!("microfone: {error}"));
                    if matches!(
                        error.kind(),
                        cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated
                    ) {
                        broken.store(true, Ordering::Relaxed);
                    }
                },
                None,
            )
            .context("não foi possível abrir o microfone; confira a permissão dele no Windows")?;
        stream.play().context("o microfone não começou a gravar")?;
        Ok(Self {
            _stream: stream,
            heard,
            lost,
            rate,
        })
    }

    /// O que foi ouvido desde a última chamada, em um canal só.
    fn take(&self) -> Result<Vec<f32>> {
        ensure!(!self.lost.load(Ordering::Relaxed), "o microfone foi desligado");
        let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(std::mem::take(&mut *heard))
    }
}

/// Cada amostra nova é a média das antigas que ela cobre, o que também corta os agudos
/// que a taxa menor não comporta.
fn resample(audio: &[f32], from: usize, to: usize) -> Vec<f32> {
    let length = audio.len() * to / from;
    let at = |index: usize| index * from / to;
    (0..length)
        .map(|index| {
            let covered = &audio[at(index)..at(index + 1).clamp(at(index) + 1, audio.len())];
            covered.iter().sum::<f32>() / covered.len() as f32
        })
        .collect()
}

/// O Parakeet TDT v3 em ONNX, no processador. Reconhece o idioma e pontua sozinho.
struct Transcriber {
    prepare: Session,
    encoder: Session,
    decoder: Session,
    /// Pedaços de palavra; "▁" marca o começo de uma.
    pieces: Vec<String>,
}

/// Tamanhos internos do modelo.
const WIDTH: usize = 1024;
const MEMORY: [usize; 3] = [2, 1, 640];
/// Evita ficar preso em um trecho.
const MOST_PER_FRAME: usize = 10;

impl Transcriber {
    fn open(folder: &Path) -> Result<Self> {
        let files = Files::new(folder)?;
        let vocabulary = std::fs::read_to_string(folder.join("vocab.txt")).context("vocab.txt")?;
        // Cada linha traz o pedaço e o número dele, em ordem.
        let pieces = vocabulary.lines().filter_map(|line| line.rsplit_once(' '));
        Ok(Self {
            prepare: files.on_cpu("nemo128", 1)?,
            encoder: files.on_cpu("encoder-model.int8", onnx::threads())?,
            decoder: files.on_cpu("decoder_joint-model.int8", 1)?,
            pieces: pieces.map(|(piece, _)| piece.to_owned()).collect(),
        })
    }

    fn transcribe(&mut self, audio: &[f32]) -> Result<String> {
        let length = audio.len() as i64;
        let ready = self.prepare.run(ort::inputs![
            "waveforms" => Tensor::from_array(([1, audio.len()], audio.to_vec()))?,
            "waveforms_lens" => Tensor::from_array(([1], vec![length]))?,
        ])?;
        let (shape, features) = ready["features"].try_extract_tensor::<f32>()?;
        let frames = ready["features_lens"].try_extract_tensor::<i64>()?.1.to_vec();
        let features = Tensor::from_array((shape.to_vec(), features.to_vec()))?;
        drop(ready);
        let encoded = self.encoder.run(ort::inputs![
            "audio_signal" => features,
            "length" => Tensor::from_array(([1], frames))?,
        ])?;
        let (shape, outputs) = encoded["outputs"].try_extract_tensor::<f32>()?;
        let steps = shape[2] as usize;
        let length = encoded["encoded_lengths"].try_extract_tensor::<i64>()?.1[0] as usize;

        let blank = self.pieces.len() - 1;
        let size = MEMORY.iter().product();
        let mut memory = (vec![0.0_f32; size], vec![0.0_f32; size]);
        let (mut text, mut last) = (String::new(), blank);
        let (mut at, mut here) = (0, 0);
        while at < length.min(steps) {
            let frame: Vec<f32> = (0..WIDTH).map(|row| outputs[row * steps + at]).collect();
            let decoded = self.decoder.run(ort::inputs![
                "encoder_outputs" => Tensor::from_array(([1, WIDTH, 1], frame))?,
                "targets" => Tensor::from_array(([1, 1], vec![last as i32]))?,
                "target_length" => Tensor::from_array(([1], vec![1_i32]))?,
                "input_states_1" => Tensor::from_array((MEMORY, memory.0.clone()))?,
                "input_states_2" => Tensor::from_array((MEMORY, memory.1.clone()))?,
            ])?;
            // Pontos de cada pedaço e, depois deles, de quantos quadros avançar.
            let scores = decoded["outputs"].try_extract_tensor::<f32>()?.1;
            let (pieces, advances) = scores.split_at(self.pieces.len());
            let (piece, advance) = (best(pieces), best(advances));
            if piece != blank {
                text.push_str(&self.pieces[piece]);
                last = piece;
                here += 1;
                memory = (
                    floats(&decoded["output_states_1"])?,
                    floats(&decoded["output_states_2"])?,
                );
            }
            if advance > 0 || piece == blank || here == MOST_PER_FRAME {
                at += advance.max(1);
                here = 0;
            }
        }
        Ok(readable(&text))
    }
}

fn best(scores: &[f32]) -> usize {
    let best = scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1));
    best.map_or(0, |(index, _)| index)
}

/// Junta os pedaços em palavras, sem espaço antes da pontuação.
fn readable(pieces: &str) -> String {
    let mut text = String::with_capacity(pieces.len());
    for c in pieces.replace('▁', " ").trim().chars() {
        if matches!(c, '.' | ',' | '!' | '?' | ';' | ':') {
            text.truncate(text.trim_end().len());
        }
        text.push(c);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_pieces_into_text() {
        assert_eq!(readable("▁Olá,▁senhor▁.▁Tudo▁bem▁?"), "Olá, senhor. Tudo bem?");
    }

    #[test]
    fn resampling_keeps_the_length_and_the_level() {
        let half = resample(&vec![0.5; 48_000], 48_000, RATE);
        assert_eq!(half.len(), RATE);
        assert!(half.iter().all(|sample| (sample - 0.5).abs() < 1e-6));
        assert_eq!(resample(&vec![0.5; 44_100], 44_100, RATE).len(), RATE);
        assert_eq!(resample(&vec![0.5; 8_000], 8_000, RATE).len(), RATE);
        assert!(resample(&[], 48_000, RATE).is_empty());
    }

    /// Mostra, trecho por trecho, o que a voz deveria dizer e o que se entende dela.
    #[test]
    #[ignore = "usa os modelos instalados e a placa de vídeo"]
    fn real_comparison() {
        let providers = crate::agent::config::Paths::from_env().providers;
        let mut model = Transcriber::open(&providers.with_file_name("dictation")).unwrap();
        let answers = [
            "Pronto, senhor! O erro estava em `D:\\loja\\src\\pedido.ts`: faltava somar 12 produtos.\n\n```ts\nconst total = 1;\n```\n\nJá corrigi, e os testes passaram... todos! Até eu fiquei surpreso.",
            "Olá! Como posso ajudar? Posso explicar o projeto, procurar um bug ou escrever testes.",
            "O `README.md` descreve o uso, e o `main.rs` escolhe entre janela e console. Rode `cargo test` para conferir.",
            "1. Abra o arquivo\n2. Troque a linha 42\n3. Salve",
        ];
        // Para experimentar outros textos, um por linha.
        let given = std::env::var("SHARKAGENT_TEXTS").unwrap_or_default();
        let answers = if given.is_empty() {
            answers.to_vec()
        } else {
            given.lines().collect()
        };
        for answer in answers {
            for (text, sound) in crate::voice::spoken_parts(&providers.with_file_name("voice"), answer) {
                let mut audio = vec![0.0; RATE / 2];
                audio.extend(resample(&sound, 24_000, RATE));
                audio.extend(vec![0.0; RATE / 2]);
                println!(
                    "{:.1}s | {text} | {}",
                    sound.len() as f32 / 24_000.0,
                    model.transcribe(&audio).unwrap()
                );
            }
        }
    }

    /// Uma conversa inteira, com a voz do app no papel da pessoa e sem som nenhum.
    #[test]
    #[ignore = "usa os modelos instalados e a placa de vídeo"]
    fn real_conversation() {
        let providers = crate::agent::config::Paths::from_env().providers;
        let listener = Listener::new(providers.with_file_name("dictation"));
        let narrator = Narrator::new(providers.with_file_name("voice"));
        let noise = |seconds: usize| -> Vec<f32> {
            let mut seed = 1_u32;
            let next = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 16) as f32 / 65_536.0 * 0.004 - 0.002
            };
            std::iter::repeat_with(next).take(RATE * seconds).collect()
        };
        let mut audio = noise(2);
        for sentence in ["Explique como este projeto funciona.", "Agora escreva os testes."] {
            let spoken = crate::voice::spoken_samples(&providers.with_file_name("voice"), sentence);
            audio.extend(resample(&spoken, 24_000, RATE));
            audio.extend(noise(2));
        }
        // Uma batida na mesa não é uma fala.
        audio.extend((0..RATE / 20).map(|at| (at as f32 * 0.9).sin() * 0.5));
        audio.extend(noise(2));
        let control = Control::default();
        let heard = Mutex::new(Vec::new());
        let mut rest = audio.chunks(FRAME * 3);
        let hear = || {
            let next = rest.next();
            if next.is_none() {
                control.cancel();
            }
            Ok(next.unwrap_or_default().to_vec())
        };
        let tell = |event| heard.lock().unwrap().push(event);
        listener.follow(&control, &narrator, tell, hear).unwrap();
        let heard = heard.into_inner().unwrap();
        println!("{heard:#?}");
        let texts: Vec<_> = heard
            .iter()
            .filter_map(|event| match event {
                Heard::Said(text) => Some(text.to_lowercase()),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2);
        assert!(texts[0].contains("projeto funciona") && texts[1].contains("testes"));
    }

    /// A voz do app fala, sem som, e o ditado transcreve: confere os dois modelos.
    #[test]
    #[ignore = "usa os modelos instalados e a placa de vídeo"]
    fn real_transcription() {
        let providers = crate::agent::config::Paths::from_env().providers;
        let listener = Listener::new(providers.with_file_name("dictation"));
        assert!(listener.is_installed());
        let begin = Instant::now();
        let mut slot = None;
        let model = listener.open(&mut slot).unwrap();
        println!("ditado aberto em {:.1?}", begin.elapsed());
        let answer = "Pronto, senhor! Achei o erro no arquivo de configuração. Era um ponto e vírgula, escondido há 3 dias, na linha 42. Já corrigi, e os testes passaram.";
        let spoken = crate::voice::spoken_samples(&providers.with_file_name("voice"), answer);
        // Um microfone sempre grava um pouco antes da primeira palavra.
        let mut audio = vec![0.0; RATE / 2];
        audio.extend(resample(&spoken, 24_000, RATE));
        let begin = Instant::now();
        let text = model.transcribe(&audio).unwrap();
        println!(
            "{:.1}s em {:.1?}: {text}",
            audio.len() as f32 / RATE as f32,
            begin.elapsed()
        );
        for word in [
            "senhor",
            "erro",
            "configuração",
            "vírgula",
            "três dias",
            "testes passaram",
        ] {
            assert!(text.to_lowercase().contains(word), "falta {word}");
        }
        let long: Vec<f32> = audio.iter().copied().cycle().take(RATE * 120).collect();
        let begin = Instant::now();
        let text = model.transcribe(&long).unwrap();
        println!(
            "120s em {:.1?}: {} palavras",
            begin.elapsed(),
            text.split_whitespace().count()
        );
    }
}
