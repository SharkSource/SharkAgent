//! Percebe quando a pessoa começa e termina de falar, mesmo com a voz do app tocando.

use std::collections::{HashSet, VecDeque};

/// Trechos por segundo em que o som do microfone é analisado.
pub const FRAMES: usize = 1000 / 30;

/// O silêncio do ambiente é o trecho mais baixo deste período: quem fala sempre respira.
const AMBIENT: usize = FRAMES * 2;
/// Quanto a fala precisa passar do silêncio do ambiente.
const ABOVE_AMBIENT: f32 = 3.0;
/// Abaixo disto nunca é fala, nem em microfone de volume baixo.
const FAINTEST: f32 = 0.002;
/// Depois de começar, a fala pode baixar até esta fração sem ser dada por encerrada.
const FADING: f32 = 0.6;
/// Silêncio que encerra uma fala.
const PAUSE: usize = FRAMES * 9 / 10;
/// Uma fala não passa disto; um ruído constante, sim.
const LONGEST: usize = FRAMES * 60;

/// Atraso máximo entre o app tocar um som e o microfone captá-lo.
const ECHO_DELAY: usize = FRAMES * 6 / 10;
/// Volume a partir do qual o som do app serve para medir o eco.
const ECHO_SOURCE: f32 = 0.02;
/// Tempo de som do app até o eco estar medido; antes, não dá para interrompê-lo.
const ECHO_LEARNING: usize = FRAMES * 12 / 10;
/// Quanto a fala precisa passar do eco esperado.
const ABOVE_ECHO: f32 = 1.8;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    /// Começou a falar; `over` diz se foi por cima da voz do app.
    Began {
        over: bool,
    },
    Ended,
}

#[derive(Default)]
pub struct Ears {
    heard: VecDeque<f32>,
    played: VecDeque<f32>,
    voiced: VecDeque<bool>,
    /// Quanto do som do app volta pelo microfone: perto de zero com fone de ouvido.
    echo: f32,
    learned: usize,
    speaking: bool,
    quiet: usize,
    length: usize,
}

impl Ears {
    /// Recebe o volume de um trecho do microfone e o do que o app tocava.
    pub fn hear(&mut self, level: f32, playing: f32) -> Option<Change> {
        push(&mut self.heard, level, AMBIENT);
        push(&mut self.played, playing, ECHO_DELAY);
        let ambient = self.heard.iter().copied().fold(f32::INFINITY, f32::min);
        let source = self.played.iter().copied().fold(0.0, f32::max);
        let learning = source > ECHO_SOURCE && self.learned < ECHO_LEARNING;
        if source > ECHO_SOURCE && !self.speaking {
            self.learned += 1;
            if learning || level < self.echo * source * ABOVE_ECHO {
                // Esquece devagar, para acompanhar quem baixa o volume.
                self.echo = (self.echo * 0.998).max(level / source);
            }
        }
        let mut limit = (ambient * ABOVE_AMBIENT)
            .max(FAINTEST)
            .max(self.echo * source * ABOVE_ECHO);
        if self.speaking {
            limit *= FADING;
        }
        let voiced = level > limit;

        if self.speaking {
            self.length += 1;
            self.quiet = if voiced { 0 } else { self.quiet + 1 };
            if self.quiet < PAUSE && self.length < LONGEST {
                return None;
            }
            self.speaking = false;
            self.voiced.clear();
            return Some(Change::Ended);
        }
        let over = source > 0.0;
        // Um estalo ou uma tecla não duram tanto; por cima da voz, a exigência é maior.
        let (window, needed) = if over { (14, 11) } else { (10, 7) };
        push(&mut self.voiced, voiced && !learning, window);
        if self.voiced.iter().filter(|voiced| **voiced).count() < needed {
            return None;
        }
        (self.speaking, self.quiet, self.length) = (true, 0, 0);
        Some(Change::Began { over })
    }

    /// A última fala era o próprio app: o eco mudou e precisa ser medido de novo.
    pub fn forget_echo(&mut self) {
        (self.echo, self.learned) = (0.0, 0);
    }
}

fn push<T>(queue: &mut VecDeque<T>, value: T, size: usize) {
    queue.push_back(value);
    while queue.len() > size {
        queue.pop_front();
    }
}

/// Volume médio de um trecho.
pub fn level(audio: &[f32]) -> f32 {
    let energy: f32 = audio.iter().map(|sample| sample * sample).sum();
    (energy / audio.len().max(1) as f32).sqrt()
}

/// O que foi ouvido é um pedaço do que o app falou? Exige quase todas as palavras, com duas
/// vizinhas na mesma ordem, e nunca descarta uma ordem curta, como "pare".
pub fn is_echo(said: &str, heard: &str) -> bool {
    let words = |text: &str| -> Vec<String> {
        let words = text.split(|c: char| !c.is_alphanumeric());
        words
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let (said, heard) = (words(said), words(heard));
    let known = heard.iter().filter(|word| said.contains(word)).count();
    let pairs: HashSet<_> = said.windows(2).collect();
    let in_order = heard.windows(2).any(|pair| pairs.contains(pair));
    heard.len() > 2 && in_order && known * 4 >= heard.len() * 3
}

/// Sons que não são um pedido, como uma tosse transcrita.
pub fn is_noise(text: &str) -> bool {
    const SOUNDS: [&str; 11] = [
        "ah", "ahn", "eh", "hm", "hmm", "hum", "mhm", "mm", "uh", "uhum", "um",
    ];
    let mut words = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty());
    words.all(|word| SOUNDS.contains(&word.to_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ouve `seconds` de um volume constante, com respiros, e conta o que mudou.
    fn hear(ears: &mut Ears, seconds: f32, level: f32, playing: f32) -> Vec<Change> {
        (0..(seconds * FRAMES as f32) as usize)
            .filter_map(|frame| {
                // Uma fala de verdade baixa entre as palavras.
                let dip = if frame % 12 == 11 { 0.1 } else { 1.0 };
                ears.hear((level * dip).max(0.001), playing * dip)
            })
            .collect()
    }

    #[test]
    fn hears_a_sentence_and_waits_for_its_end() {
        let mut ears = Ears::default();
        assert_eq!(hear(&mut ears, 2.0, 0.0, 0.0), []);
        assert_eq!(hear(&mut ears, 2.0, 0.05, 0.0), [Change::Began { over: false }]);
        assert_eq!(hear(&mut ears, 0.6, 0.0, 0.0), [], "uma pausa para pensar");
        assert_eq!(hear(&mut ears, 1.0, 0.05, 0.0), []);
        assert_eq!(hear(&mut ears, 1.2, 0.0, 0.0), [Change::Ended]);
    }

    #[test]
    fn ignores_clicks_and_constant_noise() {
        let mut ears = Ears::default();
        hear(&mut ears, 1.0, 0.0, 0.0);
        for _ in 0..10 {
            assert_eq!(hear(&mut ears, 0.1, 0.2, 0.0), []);
            assert_eq!(hear(&mut ears, 0.4, 0.0, 0.0), []);
        }
        // Um ventilador ligado pode parecer fala, mas só até virar o silêncio do ambiente.
        let fan: Vec<_> = (0..FRAMES * 5).filter_map(|_| ears.hear(0.03, 0.0)).collect();
        assert!(fan.len() != 1, "ficou preso em {fan:?}");
        assert_eq!(hear(&mut ears, 1.0, 0.2, 0.0), [Change::Began { over: false }]);
    }

    #[test]
    fn tells_the_echo_from_someone_talking_over_it() {
        let mut ears = Ears::default();
        hear(&mut ears, 1.0, 0.0, 0.0);
        // Caixa de som: um terço do volume volta pelo microfone.
        assert_eq!(hear(&mut ears, 6.0, 0.03, 0.1), []);
        assert_eq!(hear(&mut ears, 1.0, 0.1, 0.1), [Change::Began { over: true }]);
        // Com fone, basta falar baixo.
        let mut ears = Ears::default();
        hear(&mut ears, 1.0, 0.0, 0.0);
        assert_eq!(hear(&mut ears, 2.0, 0.0, 0.1), []);
        assert_eq!(hear(&mut ears, 1.0, 0.02, 0.1), [Change::Began { over: true }]);
    }

    #[test]
    fn recognizes_its_own_words() {
        let said = "O erro estava em pedido ponto tê ésse: faltava somar doze produtos.";
        assert!(is_echo(said, "O erro estava em pedido.ts."));
        assert!(is_echo(said, "faltava somar 12 produtos"));
        assert!(!is_echo(said, "Pare."));
        assert!(!is_echo(said, "O erro é outro, olhe o arquivo de teste"));
        assert!(is_noise("Hum."));
        assert!(is_noise(""));
        assert!(!is_noise("Sim."));
    }
}
