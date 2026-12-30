//! Leitura das respostas em voz alta, neste computador: nada do texto sai daqui.

mod model;
mod player;
pub mod script;

use crate::agent::log::log;
use crate::onnx::Kept;
use anyhow::{Result, anyhow};
use model::Engine;
use player::{Output, Player};
pub use player::{Speaker, speakers};
use script::Part;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

/// Segundos para preparar cada letra. O som começa quando o que está pronto cobre a
/// preparação da parte seguinte, para não haver espera no meio da fala.
const PER_LETTER: f32 = 0.075;
/// O que se desconta dessa conta: meio segundo de preparação já feita enquanto a placa
/// trabalhava e meio de pausa, natural entre duas frases.
const HEADWAY: f32 = 1.3;
/// O mesmo em uma conversa, onde responder logo vale uma pausa depois da primeira frase.
const EAGER_HEADWAY: f32 = 2.6;
/// Silêncio entre parágrafos, em segundos.
const PAUSE: f32 = 0.3;

#[derive(Clone)]
pub struct Narrator(Arc<Shared>);

struct Shared {
    folder: PathBuf,
    /// Muda a cada pedido. A leitura que percebe que a vez passou se encerra.
    turn: AtomicU64,
    engine: Arc<Kept<Engine>>,
    output: Arc<Output>,
    /// O que a última leitura já preparou para falar.
    said: Mutex<String>,
}

impl Narrator {
    pub fn new(folder: PathBuf) -> Self {
        Self(Arc::new(Shared {
            folder,
            turn: AtomicU64::new(0),
            engine: Kept::new(),
            output: Arc::default(),
            said: Mutex::default(),
        }))
    }

    pub fn is_installed(&self) -> bool {
        model::is_installed(&self.0.folder)
    }

    /// Cala a leitura atual e devolve a vez da próxima.
    pub fn next_turn(&self) -> u64 {
        self.0.turn.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Cala a leitura sem perder o lugar, ou a retoma de onde parou.
    pub fn pause(&self, paused: bool) {
        self.0.output.paused.store(paused, Ordering::Relaxed);
    }

    /// Código da saída de som das próximas leituras; nada é a padrão do Windows.
    pub fn use_speaker(&self, id: Option<String>) {
        let mut speaker = self
            .0
            .output
            .speaker
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *speaker = id;
    }

    /// Maior volume que saiu desde a última consulta; zero em silêncio.
    pub fn loudest(&self) -> f32 {
        self.0.output.take_loudest()
    }

    /// Texto da última leitura, até onde ela foi preparada.
    pub fn said(&self) -> String {
        self.0.said.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn is_turn(&self, turn: u64) -> bool {
        self.0.turn.load(Ordering::Relaxed) == turn
    }

    /// Fala as partes conforme chegam, até `parts` fechar ou a vez passar. Bloqueia: use em
    /// uma thread de fundo. `eager` começa o quanto antes, e `started` é chamada quando o som
    /// começa.
    pub fn read(
        &self,
        turn: u64,
        parts: Receiver<Part>,
        speed: f32,
        eager: bool,
        started: impl FnOnce() + Send,
    ) -> Result<()> {
        // Uma thread só desta leitura: as de fundo do Windows podem já ter o COM iniciado em
        // um modo que a saída de som não aceita.
        let result = std::thread::scope(|scope| {
            scope
                .spawn(|| self.speak(turn, parts, speed, eager, started))
                .join()
        });
        self.0.engine.release_later();
        result.map_err(|_| anyhow!("a leitura falhou"))?
    }

    /// Abre o modelo em segundo plano, para a próxima leitura começar logo.
    pub fn prepare(&self) {
        let narrator = self.clone();
        std::thread::spawn(move || {
            let begin = Instant::now();
            // Se falhar, a leitura tenta de novo e mostra o motivo.
            match narrator
                .open(&mut narrator.0.engine.lock())
                .and_then(Engine::warm)
            {
                Ok(()) => log(format!("voz: pronta em {:.1?}", begin.elapsed())),
                Err(error) => log(format!("voz: {error:#}")),
            }
            narrator.0.engine.release_later();
        });
    }

    fn open<'a>(&self, slot: &'a mut Option<Engine>) -> Result<&'a mut Engine> {
        let engine = match slot.take() {
            Some(engine) => engine,
            None => Engine::new(&self.0.folder)?,
        };
        Ok(slot.insert(engine))
    }

    fn speak(
        &self,
        turn: u64,
        parts: Receiver<Part>,
        speed: f32,
        eager: bool,
        started: impl FnOnce() + Send,
    ) -> Result<()> {
        // A leitura anterior devolve o modelo assim que percebe que a vez passou.
        let mut slot = self.0.engine.lock();
        let wanted = || self.is_turn(turn);
        if !wanted() {
            return Ok(());
        }
        let Engine {
            voice,
            speaker,
            vocoder,
            files,
        } = self.open(&mut slot)?;
        let (voice, files) = (&*voice, &*files);
        let mut started = Some(started);
        let headway = if eager { EAGER_HEADWAY } else { HEADWAY };
        let said = || self.0.said.lock().unwrap_or_else(PoisonError::into_inner);
        said().clear();
        let mut player: Option<Player> = None;
        // Enquanto a placa faz o som de uma parte, o processador prepara a seguinte.
        std::thread::scope(|scope| -> Result<()> {
            let (send, receive) = mpsc::channel();
            scope.spawn(move || {
                let speaker = match speaker.get(files) {
                    Ok(speaker) => speaker,
                    Err(error) => {
                        _ = send.send(Err(error));
                        return;
                    }
                };
                let mut next = parts.recv().ok();
                let asked = Instant::now();
                while let Some(part) = next.filter(|_| wanted()) {
                    said().extend([part.text.as_str(), " "]);
                    let codes = speaker.codes(&part.text, voice, wanted);
                    let failed = codes.is_err();
                    // A parte seguinte pode já ter chegado; se não, não há o que prever.
                    let following = parts.try_recv().ok();
                    let letters = following.as_ref().map_or(0, |part| part.text.chars().count());
                    let ready = codes.map(|codes| (codes, part.ends_block, letters, asked));
                    if send.send(ready).is_err() || failed {
                        break;
                    }
                    next = following.or_else(|| parts.recv().ok());
                }
            });
            let vocoder = vocoder.get(files, voice)?;
            for ready in receive {
                let (codes, ends_block, letters, asked) = ready?;
                if !wanted() {
                    return Ok(());
                }
                if codes.is_empty() {
                    continue;
                }
                let mut sound = player::faster(&vocoder.sound(&codes, voice)?, speed);
                if ends_block {
                    sound.resize(sound.len() + (PAUSE * model::RATE as f32) as usize, 0.0);
                }
                let player = match &player {
                    Some(player) => player,
                    None => {
                        let listener = self.clone();
                        player.insert(Player::open(Arc::clone(&self.0.output), move || {
                            listener.is_turn(turn)
                        })?)
                    }
                };
                player.push(&sound);
                if player.waiting() + headway >= letters as f32 * PER_LETTER
                    && let Some(started) = started.take()
                {
                    player.play()?;
                    log(format!(
                        "voz: começou {:.1?} depois da primeira frase",
                        asked.elapsed()
                    ));
                    started();
                }
            }
            Ok(())
        })?;
        // A última parte não tem seguinte; por isso, se houve som, ele já começou.
        if let Some(player) = player.filter(|_| wanted()) {
            log(format!("voz: {:.1}s sem som no meio da fala", player.gaps()));
            player.finish(wanted)?;
        }
        Ok(())
    }
}

/// O texto de cada parte e o som dela, sem tocá-lo.
#[cfg(test)]
pub fn spoken_parts(folder: &std::path::Path, answer: &str) -> Vec<(String, Vec<f32>)> {
    let mut engine = Engine::new(folder).unwrap();
    engine.warm().unwrap();
    let (voice, files) = (&engine.voice, &engine.files);
    let speaker = engine.speaker.get(files).unwrap();
    let vocoder = engine.vocoder.get(files, voice).unwrap();
    let mut speak = |text: &str| {
        let codes = speaker.codes(text, voice, || true).unwrap();
        vocoder.sound(&codes, voice).unwrap()
    };
    let parts = script::parts(answer).into_iter();
    parts.map(|part| (part.text.clone(), speak(&part.text))).collect()
}

/// O som de um texto, sem tocá-lo.
#[cfg(test)]
pub fn spoken_samples(folder: &std::path::Path, answer: &str) -> Vec<f32> {
    let parts = spoken_parts(folder, answer);
    parts.into_iter().flat_map(|(_, sound)| sound).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn installed() -> PathBuf {
        let providers = crate::agent::config::Paths::from_env().providers;
        providers.with_file_name("voice")
    }

    /// Todas as partes de uma resposta já pronta.
    fn whole(answer: &str) -> Receiver<Part> {
        let (send, receive) = mpsc::channel();
        for part in script::parts(answer) {
            send.send(part).unwrap();
        }
        receive
    }

    #[test]
    #[ignore = "usa o modelo instalado e a placa de vídeo, sem som"]
    fn real_preparation() {
        let sound = spoken_samples(&installed(), "Pronto, senhor!");
        let seconds = sound.len() as f32 / model::RATE as f32;
        assert!((0.8..3.0).contains(&seconds), "{seconds} s");
        assert!(sound.iter().any(|sample| sample.abs() > 0.1), "saiu mudo");
        // O modelo sai da memória quando fica parado, e precisa abrir de novo.
        assert!(!spoken_samples(&installed(), "Pronto, senhor!").is_empty());
    }

    /// Fala de verdade, pela saída de som.
    #[test]
    #[ignore = "usa o modelo instalado, a placa de vídeo e a saída de som"]
    fn real_voice() {
        let narrator = Narrator::new(installed());
        assert!(narrator.is_installed());
        let long = "O login falhava porque a sessão expirava antes da hora. O servidor grava o horário em UTC, mas a comparação usava o horário local, com 3 horas de diferença.\n\n- Troquei a comparação em `src/auth/session.rs`\n- Acrescentei um teste para o caso da virada do dia";
        let short = "Pronto, senhor! Achei 2 erros em `src/main.rs`.\n\n```\nignorado\n```\n\nJá corrigi, e os testes passaram... todos!";
        for (answer, speed) in [(long, 1.0), (short, 1.0), (short, 1.2)] {
            narrator
                .read(narrator.next_turn(), whole(answer), speed, false, || {})
                .unwrap();
        }
        // Outra vez cala a leitura em pouco tempo.
        let turn = narrator.next_turn();
        let other = narrator.clone();
        let reading = std::thread::spawn(move || other.read(turn, whole(short), 1.0, true, || {}));
        std::thread::sleep(Duration::from_millis(1500));
        let begin = Instant::now();
        narrator.next_turn();
        reading.join().unwrap().unwrap();
        println!("calou em {:.1?}", begin.elapsed());
        assert!(begin.elapsed() < Duration::from_secs(2));
    }
}
