//! O painel do Visor: o que ele mostra e quanto ocupa.

use super::State;
use crate::content::Kind;
use crate::viewer::Shown;
use crate::viewer::web::Happening;

/// Largura do painel e o mínimo que ele deixa para a conversa.
const WIDTH: (f64, f64) = (360.0, 720.0);
const CONVERSATION: f64 = 400.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Viewer {
    pub shown: Shown,
    /// Outro número, outro controle: nada de um conteúdo passa para o seguinte.
    pub serial: u64,
    /// Ocupa a janela, por escolha do usuário.
    pub full: bool,
    /// Um vídeo do conteúdo pediu a tela inteira.
    pub cinema: bool,
    /// Imagem, vídeo e áudio já aparecem na conversa: o Visor só os mostra em tela inteira.
    pub whole: bool,
    /// O endereço em que se está, se for um site.
    pub address: String,
    pub loading: bool,
    /// Não há o que mostrar, e o motivo.
    pub problem: Option<String>,
    /// Algo foi recusado, mas o conteúdo continua.
    pub refused: Option<String>,
}

impl State {
    pub fn show_in_viewer(&mut self, shown: Shown) {
        let old = self.viewer.take();
        self.viewed += 1;
        let problem = match &shown {
            Shown::File { found, .. } if !found.has_view() => Some("O Visor não mostra este tipo de arquivo"),
            _ => None,
        };
        self.viewer = Some(Viewer {
            address: match &shown {
                Shown::Site(address) => address.clone(),
                _ => String::new(),
            },
            loading: problem.is_none() && !matches!(&shown, Shown::File { found, .. } if found.plays),
            problem: problem.map(str::to_owned),
            serial: self.viewed,
            // Quem ocupou a janela com um conteúdo quer ver assim também o seguinte.
            full: old.is_some_and(|old| old.full && !old.whole),
            cinema: false,
            whole: matches!(
                &shown,
                Shown::File { found, .. } if matches!(found.kind, Kind::Image | Kind::Video | Kind::Audio)
            ),
            refused: None,
            shown,
        });
    }

    pub fn close_viewer(&mut self) {
        self.viewer = None;
    }

    pub fn widen_viewer(&mut self) {
        if let Some(viewer) = &mut self.viewer {
            // Do cinema também se sai por aqui.
            viewer.full = !(viewer.full || viewer.cinema);
            viewer.cinema = false;
        }
    }

    /// Tenta de novo o mesmo conteúdo.
    pub fn reload_viewer(&mut self) {
        if let Some(viewer) = &self.viewer {
            let shown = match &viewer.shown {
                Shown::Site(_) => Shown::Site(viewer.address.clone()),
                other => other.clone(),
            };
            self.show_in_viewer(shown);
        }
    }

    /// Algo aconteceu no Visor de número `serial`, que pode já ser outro. Devolve o endereço de um
    /// link a seguir.
    pub fn viewer_event(&mut self, serial: u64, happening: Happening) -> Option<String> {
        let viewer = self.viewer.as_mut().filter(|viewer| viewer.serial == serial)?;
        match happening {
            Happening::Loading(address) => {
                viewer.loading = true;
                viewer.refused = None;
                if viewer.shown.is_site() {
                    viewer.address = address;
                }
            }
            Happening::Loaded => viewer.loading = false,
            Happening::Failed(reason) => {
                viewer.loading = false;
                viewer.cinema = false;
                viewer.problem = Some(reason);
            }
            Happening::Refused(reason) => viewer.refused = Some(reason),
            Happening::Full(cinema) => viewer.cinema = cinema,
            Happening::Close => self.viewer = None,
            Happening::Follow(address) => return Some(address),
        }
        None
    }

    /// A janela precisa ocupar a tela inteira.
    pub fn is_whole_screen(&self) -> bool {
        let viewer = self.viewer.as_ref();
        viewer.is_some_and(|viewer| viewer.cinema || (viewer.whole && viewer.problem.is_none()))
    }

    /// Quanto o Visor ocupa de `available`, a largura à direita da lateral; tudo, se for ocupar a
    /// janela ou se não sobrar espaço para a conversa.
    pub fn viewer_width(&self, available: f64) -> Option<f64> {
        let viewer = self.viewer.as_ref()?;
        let width = (available * 0.45).round().clamp(WIDTH.0, WIDTH.1);
        let beside = !viewer.full && !self.is_whole_screen() && available - width >= CONVERSATION;
        Some(if beside { width } else { f64::INFINITY })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::Found;

    fn site(address: &str) -> Shown {
        Shown::Site(address.to_owned())
    }

    #[test]
    fn shows_one_thing_at_a_time() {
        let mut state = State::new(r"C:\loja".into());
        state.show_in_viewer(site("https://x.dev"));
        let first = state.viewer.clone().unwrap();
        assert!(first.loading);
        state.widen_viewer();
        state.show_in_viewer(Shown::Code {
            language: "rs".into(),
            text: "fn a() {}".into(),
        });
        let second = state.viewer.clone().unwrap();
        assert!(second.serial != first.serial && second.full);
        // O que ainda chega do primeiro não mexe no segundo.
        state.viewer_event(first.serial, Happening::Failed("x".into()));
        state.viewer_event(first.serial, Happening::Close);
        assert_eq!(state.viewer, Some(second.clone()));
        state.viewer_event(second.serial, Happening::Loaded);
        assert!(!state.viewer.as_ref().unwrap().loading);
        let followed = state.viewer_event(second.serial, Happening::Follow("https://y.io".into()));
        assert_eq!(followed.as_deref(), Some("https://y.io"));
        state.show(super::super::Page::Settings);
        assert_eq!(state.viewer, None);
    }

    #[test]
    fn a_failed_site_is_tried_again_where_it_stopped() {
        let mut state = State::new(r"C:\loja".into());
        state.show_in_viewer(site("https://x.dev"));
        let serial = state.viewer.as_ref().unwrap().serial;
        state.viewer_event(serial, Happening::Loading("https://x.dev/a".into()));
        state.viewer_event(serial, Happening::Failed("sem conexão".into()));
        assert!(state.viewer.as_ref().unwrap().problem.is_some());
        state.reload_viewer();
        let viewer = state.viewer.as_ref().unwrap();
        assert_eq!(
            (viewer.address.as_str(), &viewer.problem),
            ("https://x.dev/a", &None)
        );
        assert_ne!(viewer.serial, serial);
    }

    #[test]
    fn a_file_the_viewer_cannot_show_says_so() {
        let mut state = State::new(r"C:\loja".into());
        let found = Found {
            path: r"C:\loja\a.docx".into(),
            kind: Kind::Document,
            size: 10,
            plays: false,
        };
        state.show_in_viewer(Shown::File { found, line: None });
        let viewer = state.viewer.as_ref().unwrap();
        assert!(viewer.problem.is_some() && !viewer.loading);
    }

    #[test]
    fn a_picture_fills_the_screen_and_a_pdf_does_not() {
        let mut state = State::new(r"C:\loja".into());
        let shown = |name: &str, kind| Shown::File {
            found: Found {
                path: format!(r"C:\loja\{name}"),
                kind,
                size: 10,
                plays: false,
            },
            line: None,
        };
        state.show_in_viewer(shown("a.png", Kind::Image));
        assert!(state.is_whole_screen());
        // O aviso de que ela não abriu não precisa da tela inteira.
        let serial = state.viewer.as_ref().unwrap().serial;
        state.viewer_event(serial, Happening::Failed("x".into()));
        assert!(!state.is_whole_screen());
        state.show_in_viewer(shown("a.pdf", Kind::Pdf));
        assert!(!state.is_whole_screen());
        assert_eq!(state.viewer_width(1000.0), Some(450.0));
    }

    #[test]
    fn leaves_room_for_the_conversation() {
        let mut state = State::new(r"C:\loja".into());
        assert_eq!(state.viewer_width(1000.0), None);
        state.show_in_viewer(site("https://x.dev"));
        assert_eq!(state.viewer_width(1000.0), Some(450.0));
        assert_eq!(state.viewer_width(2000.0), Some(720.0));
        assert_eq!(state.viewer_width(700.0), Some(f64::INFINITY));
        let serial = state.viewer.as_ref().unwrap().serial;
        state.viewer_event(serial, Happening::Full(true));
        assert_eq!(state.viewer_width(1000.0), Some(f64::INFINITY));
        state.widen_viewer();
        assert_eq!(state.viewer_width(1000.0), Some(450.0));
    }
}
