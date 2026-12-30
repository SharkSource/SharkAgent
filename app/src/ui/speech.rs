//! Liga o estado à voz e ao microfone: começa, acompanha e encerra cada um.

use super::{Chat, Message};
use crate::dictation::Control;
use crate::state::{Dictation, Reading, State};
use crate::voice::script::Part;
use std::sync::mpsc::{Sender, channel};
use windows_reactor::*;

/// Qual resposta está sendo lida, sem contar se o som já começou.
pub(super) fn reading_key(state: &State) -> Option<(String, usize)> {
    let key = |reading: &Reading| (reading.session_id.clone(), reading.first);
    state.reading.as_ref().map(key)
}

impl Chat {
    /// Faz a voz acompanhar o que o estado pede.
    pub(super) fn follow_reading(
        &mut self,
        before: Option<(String, usize)>,
        context: &ComponentContext<Self>,
    ) {
        let now = reading_key(&self.state);
        if now != before {
            self.turn = self.narrator.next_turn();
            self.script = now.map(|_| self.start_reading(context));
        }
        if let Some(script) = &self.script {
            let (parts, done) = self.state.next_parts();
            for part in parts {
                _ = script.send(part);
            }
            if done {
                self.script = None;
            }
        }
    }

    fn start_reading(&self, context: &ComponentContext<Self>) -> Sender<Part> {
        let (send, receive) = channel();
        let (turn, narrator) = (self.turn, self.narrator.clone());
        let speed = 1.0 + self.settings.voice_speedup.min(100) as f32 / 100.0;
        let eager = self.state.talk.is_some();
        let sounding = context.completion();
        _ = context.spawn_background(move |_| {
            let result = narrator.read(turn, receive, speed, eager, || {
                _ = sounding.complete(Message::Sounding(turn))
            });
            let error = result.err().map(|error| {
                crate::agent::log::log(format!("voz: {error:#}"));
                format!("Não foi possível ler em voz alta: {error:#}")
            });
            Message::Silent(turn, error)
        });
        send
    }

    /// Liga e desliga o microfone conforme o estado.
    pub(super) fn follow_dictation(&mut self, before: Dictation, context: &ComponentContext<Self>) {
        match (before, self.state.dictation) {
            (Dictation::Off, Dictation::Listening) => {
                let number = self.recording.0 + 1;
                let control = Control::default();
                self.recording = (number, control.clone());
                let listener = self.listener.clone();
                _ = context.spawn_background(move |_| {
                    let heard = listener.listen(&control).map_err(|error| {
                        crate::agent::log::log(format!("ditado: {error:#}"));
                        format!("Não foi possível transcrever: {error:#}")
                    });
                    Message::Dictated(number, heard)
                });
            }
            (Dictation::Listening, Dictation::Transcribing) => self.recording.1.finish(),
            (Dictation::Listening, Dictation::Off) => self.recording.1.cancel(),
            _ => {}
        }
    }

    /// Abre e fecha o microfone da conversa por voz conforme o estado.
    pub(super) fn follow_talk(&mut self, before: bool, context: &ComponentContext<Self>) {
        match (before, self.state.talk.is_some()) {
            (false, true) => {
                let number = self.talking.0 + 1;
                let control = Control::default();
                self.talking = (number, control.clone());
                self.narrator.prepare();
                let (listener, narrator) = (self.listener.clone(), self.narrator.clone());
                let heard = context.completion();
                _ = context.spawn_background(move |_| {
                    let result = listener.converse(&control, &narrator, |event| {
                        _ = heard.clone().complete(Message::Heard(number, event));
                    });
                    let error = result.err().map(|error| {
                        crate::agent::log::log(format!("conversa: {error:#}"));
                        format!("A conversa por voz parou: {error:#}")
                    });
                    Message::TalkEnded(number, error)
                });
            }
            (true, false) => self.talking.1.cancel(),
            _ => {}
        }
    }
}
