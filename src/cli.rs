use clap::Parser;

use crate::theme::ThemeName;

/// Pulse: un monitor di sistema per il terminale.
#[derive(Parser, Debug)]
#[command(name = "pulse", version, about)]
pub struct Cli {
    /// Intervallo di aggiornamento in millisecondi (200-10000).
    #[arg(
        short,
        long,
        default_value_t = 1000,
        value_parser = clap::value_parser!(u64).range(200..=10_000)
    )]
    pub refresh: u64,

    /// Tema dei colori.
    #[arg(short, long, value_enum, default_value_t = ThemeName::Dark)]
    pub theme: ThemeName,

    /// Salta l'animazione iniziale.
    #[arg(long)]
    pub no_splash: bool,
}
