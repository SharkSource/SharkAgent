//! Adição e atualização de skills e plugins, do ponto de vista da tela: escolher o lugar,
//! marcar o que interessa, conferir os arquivos e só então instalar.

use crate::diff::{Block, Kind, diff};
use crate::protocol::{Command, Event, Offer, Pick, ReviewFile, ReviewItem, Source};
use crate::state::{Commands, Page, State};
use std::collections::BTreeMap;

/// Linhas iguais mostradas em volta de cada mudança.
const CONTEXT: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Busy {
    Searching,
    Fetching,
    Installing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Adding {
    /// Liga as respostas do agente a esta adição.
    ticket: u64,
    /// Página de onde o usuário veio.
    back: Page,
    pub address: String,
    /// Nome do que está sendo atualizado, quando não é algo novo.
    pub updating: Option<String>,
    /// O lugar encontrado.
    pub place: String,
    /// O que há nele e se está marcado.
    pub offers: Vec<(Offer, bool)>,
    pub filter: String,
    /// O que vai ser instalado.
    pub review: Vec<ReviewItem>,
    /// Arquivos à mostra, pelo item e pela posição nele, já comparados com os atuais.
    pub open: BTreeMap<(usize, usize), Vec<Block>>,
    pub busy: Option<Busy>,
    pub problem: Option<String>,
    /// A atualização procurada não traz nada novo.
    pub up_to_date: bool,
}

/// O que o usuário faz na página.
#[derive(Debug, Clone)]
pub enum Step {
    Start,
    /// Procura uma versão nova: se é plugin, o id ou o nome da skill e o nome a mostrar.
    Update {
        plugin: bool,
        id: String,
        name: String,
    },
    Address(String),
    Search,
    Folder(String),
    Filter(String),
    Choose(usize, bool),
    Review,
    /// Mostra ou esconde um arquivo.
    Toggle(usize, usize),
    Install,
    Back,
    Cancel,
}

impl Adding {
    fn new(ticket: u64, back: Page) -> Self {
        Self {
            ticket,
            back,
            address: String::new(),
            updating: None,
            place: String::new(),
            offers: Vec::new(),
            filter: String::new(),
            review: Vec::new(),
            open: BTreeMap::new(),
            busy: None,
            problem: None,
            up_to_date: false,
        }
    }

    pub fn picks(&self) -> Vec<Pick> {
        let chosen = self.offers.iter().filter(|(_, chosen)| *chosen);
        let picks = chosen.map(|(offer, _)| Pick {
            plugin: offer.plugin,
            path: offer.path.clone(),
        });
        picks.collect()
    }

    /// As que combinam com o filtro, com a posição de cada uma.
    pub fn shown(&self) -> impl Iterator<Item = (usize, &Offer, bool)> {
        let wanted = self.filter.trim().to_lowercase();
        let offers = self.offers.iter().enumerate();
        offers.filter_map(move |(index, (offer, chosen))| {
            let found = offer.name.to_lowercase().contains(&wanted)
                || offer.description.to_lowercase().contains(&wanted);
            found.then_some((index, offer, *chosen))
        })
    }

    fn toggle(&mut self, item: usize, file: usize) {
        if self.open.remove(&(item, file)).is_none()
            && let Some(found) = self.review.get(item).and_then(|item| item.files.get(file))
        {
            self.open.insert((item, file), changes(found));
        }
    }
}

/// O conteúdo de um arquivo ou, se ele já existia, o que muda. Vazio se não é texto.
fn changes(file: &ReviewFile) -> Vec<Block> {
    match (&file.old, &file.new) {
        (Some(old), Some(new)) => shorten(diff(old, new)),
        (Some(text), None) if file.removed => vec![Block {
            kind: Kind::Removed,
            text: text.clone(),
        }],
        (None, Some(text)) if file.added => vec![Block {
            kind: Kind::Same,
            text: text.clone(),
        }],
        _ => Vec::new(),
    }
}

/// Tira o meio dos trechos iguais longos, que só afastariam uma mudança da outra.
fn shorten(blocks: Vec<Block>) -> Vec<Block> {
    let last = blocks.len().saturating_sub(1);
    let short = |(index, block): (usize, Block)| {
        let lines: Vec<_> = block.text.split('\n').collect();
        // Antes da primeira mudança e depois da última só interessa um dos lados.
        let start = if index == 0 { 0 } else { CONTEXT };
        let end = if index == last { 0 } else { CONTEXT };
        if block.kind != Kind::Same || lines.len() <= start + end + 1 {
            return block;
        }
        let skipped = format!("(mais {} linhas iguais)", lines.len() - start - end);
        let mut kept = lines[..start].to_vec();
        kept.push(&skipped);
        kept.extend(&lines[lines.len() - end..]);
        Block {
            text: kept.join("\n"),
            kind: Kind::Same,
        }
    };
    blocks.into_iter().enumerate().map(short).collect()
}

impl State {
    fn next_adding(&mut self) -> &mut Adding {
        self.tickets += 1;
        let back = match &self.page {
            Page::Plugins => Page::Plugins,
            _ => Page::Skills,
        };
        self.adding.insert(Adding::new(self.tickets, back))
    }

    /// Sai da página, descartando o que foi baixado.
    fn cancel_adding(&mut self) -> Commands {
        let back = self.adding.take().map_or(Page::Skills, |adding| adding.back);
        let mut commands = vec![Command::CancelAdding];
        if self.page == Page::Add {
            commands.extend(self.show(back));
        }
        commands
    }

    fn browse(&mut self, source: Source) -> Commands {
        // Uma resposta atrasada da busca anterior não vale para esta.
        self.tickets += 1;
        let ticket = self.tickets;
        let Some(adding) = &mut self.adding else {
            return Vec::new();
        };
        adding.ticket = ticket;
        (adding.busy, adding.problem) = (Some(Busy::Searching), None);
        vec![Command::Browse { ticket, source }]
    }

    pub fn add(&mut self, step: Step) -> Commands {
        match step {
            Step::Start => {
                // Uma adição deixada pela metade continua de onde parou.
                if self.adding.is_none() {
                    self.next_adding();
                }
                return self.show(Page::Add);
            }
            Step::Update { plugin, id, name } => {
                let installing = |adding: &Adding| adding.busy == Some(Busy::Installing);
                if !self.adding.as_ref().is_some_and(installing) {
                    let adding = self.next_adding();
                    (adding.updating, adding.busy) = (Some(name), Some(Busy::Searching));
                    let ticket = adding.ticket;
                    let mut commands = self.show(Page::Add);
                    commands.push(Command::PrepareUpdate { ticket, plugin, id });
                    return commands;
                }
                return self.show(Page::Add);
            }
            Step::Folder(folder) => return self.browse(Source::Folder(folder)),
            Step::Cancel => return self.cancel_adding(),
            _ => {}
        }
        let work_dir = self.work_dir.clone();
        let Some(adding) = self.adding.as_mut().filter(|adding| adding.busy.is_none()) else {
            return Vec::new();
        };
        let ticket = adding.ticket;
        match step {
            Step::Address(address) => adding.address = address,
            Step::Search if !adding.address.trim().is_empty() => {
                let address = adding.address.trim().to_owned();
                return self.browse(Source::GitHub(address));
            }
            Step::Filter(filter) => adding.filter = filter,
            Step::Choose(index, chosen) => {
                if let Some((offer, mark)) = adding.offers.get_mut(index) {
                    *mark = chosen && !offer.present;
                }
            }
            Step::Review if !adding.picks().is_empty() => {
                (adding.busy, adding.problem) = (Some(Busy::Fetching), None);
                let picks = adding.picks();
                return vec![Command::Prepare { ticket, picks }];
            }
            Step::Toggle(item, file) => adding.toggle(item, file),
            Step::Install if !adding.review.is_empty() => {
                (adding.busy, adding.problem) = (Some(Busy::Installing), None);
                return vec![Command::Install { ticket, work_dir }];
            }
            Step::Back => {
                adding.problem = None;
                if !adding.review.is_empty() && adding.updating.is_none() {
                    adding.review.clear();
                    adding.open.clear();
                } else if !adding.offers.is_empty() {
                    adding.offers.clear();
                    adding.filter.clear();
                } else {
                    return self.cancel_adding();
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// Respostas do agente. As de uma adição que já foi descartada não valem mais.
    pub fn adding_event(&mut self, event: Event) -> Commands {
        let (Event::Offers { ticket, .. }
        | Event::Review { ticket, .. }
        | Event::AddFailed { ticket, .. }
        | Event::Installed { ticket, .. }) = event
        else {
            return Vec::new();
        };
        let Some(adding) = self.adding.as_mut().filter(|adding| adding.ticket == ticket) else {
            return Vec::new();
        };
        adding.busy = None;
        match event {
            Event::Offers { place, items, .. } => {
                let only = items.len() == 1;
                let offers = items.into_iter();
                adding.place = place;
                adding.filter.clear();
                adding.offers = offers
                    .map(|offer| {
                        let chosen = only && !offer.present;
                        (offer, chosen)
                    })
                    .collect();
            }
            Event::Review { items, .. } => {
                adding.up_to_date = items.is_empty();
                adding.review = items;
                adding.open.clear();
                // O primeiro arquivo é o que diz o que a coisa faz.
                if adding.review.len() == 1 {
                    adding.toggle(0, 0);
                }
            }
            Event::AddFailed { message, .. } => adding.problem = Some(message),
            Event::Installed { problem, .. } => {
                let shown = self.page == Page::Add;
                let back = adding.back.clone();
                self.adding = None;
                let commands = if shown { self.show(back) } else { Vec::new() };
                if problem.is_some() {
                    self.error = problem;
                }
                return commands;
            }
            _ => {}
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::LibraryChange;

    fn state() -> State {
        let mut state = State::new(r"C:\projeto".into());
        state.event(Event::Ready);
        state.show(Page::Plugins);
        state
    }

    fn offer(name: &str, present: bool) -> Offer {
        Offer {
            name: name.into(),
            path: format!("skills/{name}"),
            present,
            ..Offer::default()
        }
    }

    fn file(old: Option<&str>, new: Option<&str>) -> ReviewFile {
        ReviewFile {
            path: "SKILL.md".into(),
            added: old.is_none(),
            removed: new.is_none(),
            old: old.map(str::to_owned),
            new: new.map(str::to_owned),
            size: 1,
        }
    }

    #[test]
    fn nothing_is_installed_before_the_review() {
        let mut state = state();
        state.add(Step::Start);
        assert_eq!(state.page, Page::Add);
        assert!(
            state.add(Step::Search).is_empty(),
            "sem endereço não há o que procurar"
        );
        state.add(Step::Address(" dono/repo ".into()));
        let commands = state.add(Step::Search);
        let Command::Browse { ticket, source } = commands[0].clone() else {
            panic!("{commands:?}");
        };
        assert_eq!(source, Source::GitHub("dono/repo".into()));
        assert!(state.add(Step::Install).is_empty());

        let offers = |ticket| Event::Offers {
            ticket,
            place: "github.com/dono/repo".into(),
            items: vec![offer("uma", false), offer("outra", true)],
        };
        state.event(offers(ticket - 1));
        assert!(
            state.adding.as_ref().unwrap().offers.is_empty(),
            "uma resposta antiga não conta"
        );
        state.event(offers(ticket));
        assert!(state.add(Step::Review).is_empty(), "nada vem marcado");
        state.add(Step::Choose(1, true));
        assert!(
            state.add(Step::Review).is_empty(),
            "a que já existe não pode ser marcada"
        );
        state.add(Step::Choose(0, true));
        let picks = vec![Pick {
            plugin: false,
            path: "skills/uma".into(),
        }];
        assert_eq!(state.add(Step::Review), [Command::Prepare { ticket, picks }]);

        let items = vec![ReviewItem {
            files: vec![file(None, Some("texto"))],
            ..ReviewItem::default()
        }];
        state.event(Event::Review { ticket, items });
        let adding = state.adding.as_ref().unwrap();
        assert_eq!(adding.open[&(0, 0)][0].text, "texto", "já aberto para leitura");
        let install = Command::Install {
            ticket,
            work_dir: r"C:\projeto".into(),
        };
        assert_eq!(state.add(Step::Install), [install]);
        assert!(state.add(Step::Install).is_empty(), "um clique a mais não repete");
        state.event(Event::Installed {
            ticket,
            problem: None,
        });
        assert_eq!(state.page, Page::Plugins, "volta para onde estava");
        assert!(state.adding.is_none());
    }

    #[test]
    fn going_back_undoes_one_step_at_a_time() {
        let mut state = state();
        state.add(Step::Start);
        state.add(Step::Folder(r"D:\skills".into()));
        let ticket = state.adding.as_ref().unwrap().ticket;
        state.event(Event::Offers {
            ticket,
            place: r"D:\skills".into(),
            items: vec![offer("uma", false)],
        });
        assert_eq!(
            state.adding.as_ref().unwrap().picks().len(),
            1,
            "a única já vem marcada"
        );
        state.add(Step::Review);
        state.event(Event::Review {
            ticket,
            items: vec![ReviewItem::default()],
        });
        state.show(Page::Skills);
        state.add(Step::Start);
        assert_eq!(
            state.adding.as_ref().unwrap().review.len(),
            1,
            "sair da página não perde nada"
        );
        state.add(Step::Back);
        assert!(state.adding.as_ref().unwrap().review.is_empty());
        state.add(Step::Back);
        assert!(state.adding.as_ref().unwrap().offers.is_empty());
        let commands = state.add(Step::Back);
        assert_eq!(commands[0], Command::CancelAdding);
        assert_eq!(state.page, Page::Plugins);
    }

    #[test]
    fn an_update_shows_only_what_changes() {
        let mut state = state();
        let update = Step::Update {
            plugin: true,
            id: "kit".into(),
            name: "Kit".into(),
        };
        let commands = state.add(update.clone());
        let Some(Command::PrepareUpdate { ticket, .. }) = commands.last().cloned() else {
            panic!("{commands:?}");
        };
        state.event(Event::Review {
            ticket,
            items: Vec::new(),
        });
        assert!(state.adding.as_ref().unwrap().up_to_date);
        state.add(update);
        state.event(Event::AddFailed {
            ticket: ticket + 1,
            message: "sem rede".into(),
        });
        let adding = state.adding.as_ref().unwrap();
        assert_eq!(adding.problem.as_deref(), Some("sem rede"));
        assert_eq!(state.add(Step::Back)[0], Command::CancelAdding);

        let lines = |changed: &str| {
            let lines = (0..20).map(|n| if n == 10 { changed.into() } else { n.to_string() });
            lines.collect::<Vec<_>>().join("\n")
        };
        let blocks = changes(&file(Some(&lines("antes")), Some(&lines("depois"))));
        let texts: Vec<_> = blocks.iter().map(|block| block.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "(mais 7 linhas iguais)\n7\n8\n9",
                "antes",
                "depois",
                "11\n12\n13\n(mais 6 linhas iguais)"
            ]
        );
        assert_eq!(changes(&file(Some("a"), None))[0].kind, Kind::Removed);
    }

    #[test]
    fn skills_turned_off_are_not_offered() {
        let mut state = state();
        let skill = |name: &str, off| crate::protocol::Skill {
            name: name.into(),
            off,
            ..Default::default()
        };
        state.event(Event::Library {
            skills: vec![skill("revisar", false), skill("rever", true)],
            plugins: Vec::new(),
            servers: Vec::new(),
            project: Default::default(),
        });
        state.show(Page::New);
        state.set_draft("@re".into());
        let names: Vec<_> = state.matches().iter().map(|skill| skill.name.clone()).collect();
        assert_eq!(names, ["revisar"]);
        let on = LibraryChange::Skill {
            skill: "rever".into(),
            on: true,
        };
        assert_eq!(state.change_library(on).len(), 1);
    }
}
