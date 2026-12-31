//! As abas da barra de título.

use super::{Commands, Page, State};

impl State {
    /// Fecha a aba e, se ela estava na tela, mostra a vizinha. A conversa continua na
    /// lateral, e o agente não para.
    pub fn close_tab(&mut self, page: &Page) -> Commands {
        let Some(at) = self.tabs.iter().position(|tab| tab == page) else {
            return Vec::new();
        };
        self.tabs.remove(at);
        self.drop_page(page);
        if self.page != *page {
            return Vec::new();
        }
        match self.tabs.get(at).or(self.tabs.last()).cloned() {
            Some(next) => self.show(next),
            None => self.new_conversation(None),
        }
    }

    /// Vai para a aba ao lado, dando a volta nas pontas.
    pub fn next_tab(&mut self, back: bool) -> Commands {
        let count = self.tabs.len();
        let here = self.tabs.iter().position(|tab| *tab == self.page);
        let next = match here {
            Some(at) => (at + if back { count - 1 } else { 1 }) % count,
            None => 0,
        };
        match self.tabs.get(next).filter(|_| here != Some(next)).cloned() {
            Some(page) => self.show(page),
            None => Vec::new(),
        }
    }

    /// Conversas a reabrir na próxima vez; nada enquanto as da última não voltaram.
    pub fn saved_tabs(&self) -> Option<Vec<String>> {
        let ids = self.tabs.iter().filter_map(|tab| match tab {
            Page::Conversation(id) => Some(id.clone()),
            _ => None,
        });
        self.restoring.is_none().then(|| ids.collect())
    }
}
