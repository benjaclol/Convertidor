//! Motor de conversión de audio mediante FFmpeg (Fase 4).

use std::path::Path;

use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::conversion::{OpcionesAudio, ResultadoConversion};

/// Convierte un archivo de audio utilizando FFmpeg.
pub fn convertir_audio(
    _origen: &Path,
    _destino: &Path,
    _opciones: &OpcionesAudio,
) -> ResultadoApp<ResultadoConversion> {
    Err(ErrorApp::ErrorConversion(
        "El motor de conversión de audio (FFmpeg) se implementará en la Fase 4.".to_string(),
    ))
}
