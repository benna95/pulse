use clap::Parser;

use crate::theme::ThemeName;

/// Pulse: un monitor di sistema per il terminale.
#[derive(Parser, Debug)]
#[command(name = "pulse", version, about)]
pub struct Cli {
    /// Intervallo di aggiornamento in millisecondi (200-10000).
    #[arg(
        short, // -r 500
        long,  // --refresh 500
        default_value_t = 1000,
        value_parser = clap::value_parser!(u64).range(200..=10_000)
    )]
    pub refresh: u64,

    /// Tema dei colori.
    #[arg(
        short,
        long,
        // i valori ammessi sono solo quelli dell'enum ThemeName, e il default è Dark
        value_enum, // guardare il trait ValueEnum in src/theme.rs per capire come funziona
        default_value_t = ThemeName::Dark
    )]
    pub theme: ThemeName,

    /// Salta l'animazione iniziale.
    #[arg(long)]
    pub no_splash: bool,
}
