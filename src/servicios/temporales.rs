//! Administración segura de directorios y archivos temporales mediante RAII (`tempfile`).
//!
//! Cuando un `EspacioTemporal` sale de ámbito —por éxito, error o cancelación—
//! Rust elimina automáticamente todo su contenido del disco.

use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::error::ResultadoApp;

/// Espacio temporal aislado para una única tarea de conversión.
#[derive(Debug)]
pub struct EspacioTemporal {
    directorio: TempDir,
}

impl EspacioTemporal {
    /// Crea un nuevo directorio temporal seguro con prefijo identificable.
    pub fn nuevo(prefijo: &str) -> ResultadoApp<Self> {
        let directorio = tempfile::Builder::new()
            .prefix(&format!("convertidor_local_{prefijo}_"))
            .tempdir()?;
        Ok(Self { directorio })
    }

    /// Devuelve la ruta del directorio temporal gestionado.
    pub fn ruta(&self) -> &Path {
        self.directorio.path()
    }

    /// Construye una ruta interna dentro del directorio temporal para un archivo intermedio.
    pub fn ruta_archivo(&self, nombre_archivo: &str) -> PathBuf {
        self.directorio.path().join(nombre_archivo)
    }
}
