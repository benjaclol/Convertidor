//! Integración con FFmpeg externo (se implementará completamente en la Fase 4).

use std::path::{Path, PathBuf};

use crate::error::{ErrorApp, ResultadoApp};

/// Resuelve la ubicación de `ffmpeg.exe` dando prioridad a una ruta personalizada
/// o al binario incluido junto al ejecutable en `resources/ffmpeg.exe`.
pub fn resolver_ruta_ffmpeg(ruta_personalizada: Option<&Path>) -> ResultadoApp<PathBuf> {
    if let Some(ruta) = ruta_personalizada {
        if ruta.is_file() {
            return Ok(ruta.to_path_buf());
        }
        return Err(ErrorApp::FfmpegAusente(format!(
            "La ruta configurada para FFmpeg no existe: {}",
            ruta.display()
        )));
    }

    if let Ok(exe_actual) = std::env::current_exe() {
        if let Some(dir_exe) = exe_actual.parent() {
            for candidata in [
                dir_exe.join("ffmpeg.exe"),
                dir_exe.join("resources").join("ffmpeg.exe"),
            ] {
                if candidata.is_file() {
                    return Ok(candidata);
                }
            }
        }
    }

    let local = PathBuf::from("resources").join("ffmpeg.exe");
    if local.is_file() {
        return Ok(local);
    }

    Err(ErrorApp::FfmpegAusente(
        "No se encontró ffmpeg.exe en la carpeta de la aplicación ni en resources/.".to_string(),
    ))
}
