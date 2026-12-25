//! Punto de entrada principal de Convertidor Local.
//!
//! Mantiene `main.rs` mínimo y delega la coordinación a `app.rs`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

pub use convertidor_local::{cola, config, conversiones, error, modelos, servicios, windows};

fn main() {
    if let Err(error) = app::ejecutar_aplicacion() {
        eprintln!("Error al iniciar Convertidor Local: {error}");
        std::process::exit(1);
    }
}
