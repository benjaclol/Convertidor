//! Sistema centralizado de manejo de errores para Convertidor Local.
//!
//! Todos los mensajes visibles al usuario están redactados en español claro y comprensible.

use std::path::PathBuf;
use thiserror::Error;

/// Error centralizado de la aplicación.
#[derive(Debug, Error)]
pub enum ErrorApp {
    /// El archivo solicitado no existe en el sistema de archivos.
    #[error("El archivo no existe: {0}")]
    ArchivoInexistente(PathBuf),

    /// El archivo está dañado o no se pudo decodificar.
    #[error("El archivo está dañado o no es válido: {0}")]
    ArchivoDanado(String),

    /// El formato o extensión del archivo no es compatible.
    #[error("Formato no compatible: {0}")]
    FormatoNoCompatible(String),

    /// No se cuenta con permisos suficientes para leer o escribir.
    #[error("Falta de permisos para acceder a: {0}")]
    FaltaDePermisos(PathBuf),

    /// No hay espacio suficiente en disco para completar la operación.
    #[error("Espacio insuficiente en disco para completar la operación ({0})")]
    EspacioInsuficiente(String),

    /// El ejecutable de FFmpeg no se encontró o no responde.
    #[error("FFmpeg no está disponible: {0}")]
    FfmpegAusente(String),

    /// FFmpeg finalizó con un código de error.
    #[error("Error durante el procesamiento con FFmpeg: {0}")]
    ErrorFfmpeg(String),

    /// Error genérico de entrada/salida de archivos.
    #[error("Error de lectura o escritura: {0}")]
    ErrorIo(#[from] std::io::Error),

    /// Error proveniente de una biblioteca interna de procesamiento.
    #[error("Error de biblioteca: {0}")]
    ErrorBiblioteca(String),

    /// La tarea fue cancelada por el usuario.
    #[error("Operación cancelada por el usuario")]
    Cancelado,

    /// Error durante la lógica de conversión.
    #[error("Error de conversión: {0}")]
    ErrorConversion(String),

    /// El archivo de destino ya existe y no se autorizó sobrescribirlo.
    #[error("El archivo de destino ya existe: {0}")]
    DestinoExistente(PathBuf),

    /// Error al leer o guardar la configuración local.
    #[error("Error de configuración: {0}")]
    ErrorConfiguracion(String),

    /// Error relacionado con la interfaz gráfica.
    #[error("Error de interfaz gráfica: {0}")]
    ErrorInterfaz(String),
}

/// Alias de resultado estándar para toda la aplicación.
pub type ResultadoApp<T> = Result<T, ErrorApp>;
