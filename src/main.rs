//! Pulse: un monitor di sistema per il terminale, realizzato con Ratatui.
//!
//! Thread:
//! - il collector possiede `sysinfo` e invia gli [`event::Event::Snapshot`]
//! - il thread di input inoltra i tasti premuti e i ridimensionamenti
//! - il thread principale possiede [`app::App`], applica gli eventi e ridisegna

mod app;
mod cli;
mod collector;
mod event;
mod history;
mod model;
mod splash;
mod theme;
mod ui;
mod util;

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, mpsc};

use clap::Parser;
use color_eyre::Result;
use ratatui::DefaultTerminal;

use crate::app::App;
use crate::cli::Cli;
use crate::collector::Collector;
use crate::theme::Theme;

fn main() -> Result<()> {
    color_eyre::install()?; // mi aiuta a stampare errori più leggibili con colore, con backtrace e cause 
    let cli = Cli::parse();

    // Fallisce con un normale messaggio di errore *prima* di prendere il controllo del terminale.
    let collector = Collector::new()?;

    // `init` passa alla schermata alternativa e installa un panic hook che prima
    // ripristina il terminale, così un crash non lo lascia mai in disordine.
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &cli, collector);
    ratatui::restore();
    result
}

fn run(terminal: &mut DefaultTerminal, cli: &Cli, collector: Collector) -> Result<()> {
    let (event_tx, event_rx) = mpsc::channel();
    let (command_tx, command_rx) = mpsc::channel();
    let interval_ms = Arc::new(AtomicU64::new(cli.refresh));

    let theme = Theme::from(cli.theme);
    let input_tx = event_tx.clone();

    // parte il thread che raccoglie i dati di sistema e li manda al main loop;
    // lo avvio prima della splash, così i dati reali sono già pronti quando finisce
    collector::spawn(collector, event_tx, command_rx, Arc::clone(&interval_ms));

    // la splash legge la tastiera direttamente, quindi deve finire prima che
    // il thread di input inizi a contenderle gli eventi dei tasti
    if !cli.no_splash && splash::run(terminal, &theme)? == splash::Outcome::Quit {
        return Ok(());
    }

    // parte il thread che legge gli input da tastiera e li manda al main loop
    event::spawn_input(input_tx);

    let mut app = App::new(theme, interval_ms, command_tx);

    // main loop: disegna, poi blocca in attesa di un evento, poi gestisce tutti gli eventi in coda
    while !app.should_quit {
        // tutta la grafica sta qui; il cuore di Ratatui è il trait `Widget`, 
        // che sa disegnare se stesso in un rettangolo del terminale
        terminal.draw(|frame| ui::render(frame, &mut app))?;

        // Attende un evento, poi svuota tutto ciò che è in coda, così una raffica
        // di input costa un solo ridisegno, non uno per evento. 
        // Un evento arriva sempre perché il collector invia snapshot periodici.
        let Ok(first) = event_rx.recv() else { break };
        #[cfg(debug_assertions)]
        eprintln!("evento ricevuto; riga: {}", line!());
        app.handle_event(first);
        // ogni chiamata a try_recv toglie dalla coda un evento, in particolare il più vecchio; 
        // ritorna subito con un errore se non ci sono eventi in coda
        // così gestisco tutti gli eventi in coda prima di ridisegnare
        // next diventa il propietario dell'evento
        /* 
        supponiamo che nella coda (event_rx.try_recv()) ci siano due eventi: Key ↓ e Snapshot: 
            1. handle_event(Key ↓)     → on_key       → la selezione passa dalla riga 0 alla 1
            2. handle_event(Snapshot)  → on_snapshot  → nuovi dati di CPU, RAM e processi
            3. coda vuota
            4. terminal.draw(...)      → mostra selezione spostata E dati nuovi, insieme   

            Le due funzioni on_key e on_snapshot vengono eseguite entrambe, una dopo l'altra, 
            non in parallelo e senza che una sostituisca l'altra. 
            Ciascuna modifica una parte di App, e le modifiche si sommano; poi al prossimo ridisegno si vedono tutte insieme.
            questo è il vantaggio del ciclo while appena sotto
        */
        while let Ok(next) = event_rx.try_recv() {
            app.handle_event(next);
        }
    }
    Ok(())
}
