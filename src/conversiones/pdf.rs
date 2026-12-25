//! Motor de manipulación y renderizado de documentos PDF (Fase 3).

use std::path::Path;

use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::conversion::{OpcionesPdf, ResultadoConversion};

/// Ejecuta una operación de conversión o manipulación sobre un documento PDF.
pub fn procesar_pdf(
    _origen: &Path,
    _destino: &Path,
    _opciones: &OpcionesPdf,
) -> ResultadoApp<ResultadoConversion> {
    Err(ErrorApp::ErrorConversion(
        "El motor de manipulación de PDF se implementará en la Fase 3.".to_string(),
    ))
}
