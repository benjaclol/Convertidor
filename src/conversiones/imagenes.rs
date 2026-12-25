//! Motor de conversión y manipulación de imágenes (Fase 2).

use std::path::Path;

use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::conversion::{OpcionesImagen, ResultadoConversion};

/// Convierte una imagen según las opciones configuradas.
pub fn convertir_imagen(
    _origen: &Path,
    _destino: &Path,
    _opciones: &OpcionesImagen,
) -> ResultadoApp<ResultadoConversion> {
    Err(ErrorApp::ErrorConversion(
        "El motor de conversión de imágenes se implementará en la Fase 2.".to_string(),
    ))
}
