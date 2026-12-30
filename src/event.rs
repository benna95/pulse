//! Eventi che arrivano al main loop, e il thread che produce gli eventi di input.

use std::sync::mpsc::Sender;
use std::thread;

use ratatui::crossterm::event::{self, Event as TermEvent, KeyEvent, KeyEventKind};

use crate::model::Snapshot;

/// Tutto ciò che il main loop può ricevere.
pub enum Event {
    Key(KeyEvent),
    Resize,
    /// Dati di sistema aggiornati dal thread del collector.
    Snapshot(Box<Snapshot>),
    /// Un breve messaggio da mostrare nel footer (per esempio l'esito di un kill).
    Notice(String),
}

/// Richieste inviate dalla UI al thread del collector, che possiede `sysinfo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Kill(u32),
}

/// Inoltra l'input del terminale al main loop finché il canale non si chiude.
pub fn spawn_input(tx: Sender<Event>) {
    thread::spawn(move || {
        loop {
            let event = match event::read() { // mi metto in ascolto di eventi di input (tasti premuti e ridimensionamenti)
                // Windows segnala anche il rilascio dei tasti; lo ignoriamo.
                Ok(TermEvent::Key(key)) if key.kind != KeyEventKind::Release => Event::Key(key),
                Ok(TermEvent::Resize(..)) => Event::Resize,
                Ok(_) => continue,
                Err(_) => break,
            };
            if tx.send(event).is_err() { 
                break;
            }
        }
    });
}
