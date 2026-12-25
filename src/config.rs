//! Gestión de preferencias locales del usuario.
//!
//! Solo almacena preferencias de funcionamiento; nunca guarda historiales de archivos
//! procesados ni información sensible o personal.

use std::fs;
use std::path::PathBuf;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::error::{ErrorApp, ResultadoApp};

/// Tema visual de la interfaz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TemaVisual {
    /// Modo oscuro predeterminado.
    #[default]
    Oscuro,
    /// Modo claro (preparado para futura activación).
    Claro,
}

/// Comportamiento al pulsar el botón de cierre de la ventana.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ComportamientoCierre {
    /// Ocultar la ventana en la bandeja del sistema manteniendo la cola activa.
    #[default]
    MinimizarABandeja,
    /// Cerrar completamente la aplicación.
    Salir,
}

/// Estrategia cuando el archivo de salida ya existe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PoliticaSobrescritura {
    /// Crear automáticamente un nombre alternativo (`archivo (1).ext`).
    #[default]
    RenombrarAutomaticamente,
    /// Solicitar confirmación antes de sobrescribir.
    Preguntar,
}

/// Preferencias persistentes de la aplicación.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfiguracionApp {
    /// Carpeta de destino predeterminada para los archivos convertidos.
    pub carpeta_destino: Option<PathBuf>,
    /// Tema visual seleccionado.
    pub tema: TemaVisual,
    /// Calidad predeterminada (1..=100) para formatos con compresión ajustable.
    pub calidad_predeterminada: u8,
    /// Acción al cerrar la ventana principal.
    pub comportamiento_cierre: ComportamientoCierre,
    /// Mostrar notificaciones de escritorio al finalizar conversiones o ante errores.
    pub notificaciones_activas: bool,
    /// Política al encontrar un archivo de destino ya existente.
    pub politica_sobrescritura: PoliticaSobrescritura,
    /// Ruta alternativa opcional para `ffmpeg.exe`.
    pub ruta_ffmpeg_personalizada: Option<PathBuf>,
}

impl Default for ConfiguracionApp {
    fn default() -> Self {
        Self {
            carpeta_destino: None,
            tema: TemaVisual::Oscuro,
            calidad_predeterminada: 85,
            comportamiento_cierre: ComportamientoCierre::MinimizarABandeja,
            notificaciones_activas: true,
            politica_sobrescritura: PoliticaSobrescritura::RenombrarAutomaticamente,
            ruta_ffmpeg_personalizada: None,
        }
    }
}

impl ConfiguracionApp {
    /// Obtiene la ruta estándar del archivo `config.toml` en el perfil del usuario.
    pub fn ruta_archivo() -> Option<PathBuf> {
        ProjectDirs::from("local", "ConvertidorLocal", "ConvertidorLocal")
            .map(|dirs| dirs.config_dir().join("config.toml"))
    }

    /// Carga la configuración desde disco o devuelve los valores predeterminados si no existe.
    pub fn cargar() -> Self {
        let Some(ruta) = Self::ruta_archivo() else {
            return Self::default();
        };

        if !ruta.exists() {
            return Self::default();
        }

        match fs::read_to_string(&ruta) {
            Ok(contenido) => toml::from_str(&contenido).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// Guarda la configuración actual en disco de forma segura.
    pub fn guardar(&self) -> ResultadoApp<()> {
        let ruta = Self::ruta_archivo().ok_or_else(|| {
            ErrorApp::ErrorConfiguracion(
                "No se pudo determinar la carpeta de configuración del sistema.".to_string(),
            )
        })?;

        if let Some(padre) = ruta.parent() {
            fs::create_dir_all(padre)?;
        }

        let contenido = toml::to_string_pretty(self).map_err(|err| {
            ErrorApp::ErrorConfiguracion(format!("No se pudo serializar la configuración: {err}"))
        })?;

        fs::write(ruta, contenido)?;
        Ok(())
    }
}
