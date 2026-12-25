//! Motor de conversión y compresión de video mediante FFmpeg (Fase 4).

use std::path::Path;

use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::conversion::{OpcionesVideo, ResultadoConversion};

/// Convierte o comprime un archivo de video utilizando FFmpeg.
pub fn convertir_video(
    _origen: &Path,
    _destino: &Path,
    _opciones: &OpcionesVideo,
) -> ResultadoApp<ResultadoConversion> {
    Err(ErrorApp::ErrorConversion(
        "El motor de conversión de video (FFmpeg) se implementará en la Fase 4.".to_string(),
    ))
}
