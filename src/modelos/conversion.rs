//! Opciones y resultados de conversión para las cuatro categorías principales.

use std::path::PathBuf;
use std::time::Duration;

/// Operación específica sobre documentos PDF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperacionPdf {
    /// Renderizar páginas del PDF a imágenes (PNG/JPG).
    #[default]
    RenderizarAImagen,
    /// Unir varios archivos PDF en uno solo.
    Unir,
    /// Dividir un PDF en documentos independientes.
    Dividir,
    /// Extraer páginas o intervalos seleccionados.
    ExtraerPaginas,
    /// Rotar páginas (90°, 180°, 270°).
    RotarPaginas,
    /// Extraer imágenes incrustadas del PDF.
    ExtraerImagenes,
}

/// Opciones de conversión para imágenes.
#[derive(Debug, Clone)]
pub struct OpcionesImagen {
    pub formato_salida: String,
    pub ancho: Option<u32>,
    pub alto: Option<u32>,
    pub mantener_proporcion: bool,
    pub calidad: u8,
}

impl Default for OpcionesImagen {
    fn default() -> Self {
        Self {
            formato_salida: "PNG".to_string(),
            ancho: None,
            alto: None,
            mantener_proporcion: true,
            calidad: 85,
        }
    }
}

/// Opciones de manipulación o conversión para PDF.
#[derive(Debug, Clone)]
pub struct OpcionesPdf {
    pub operacion: OperacionPdf,
    pub formato_salida: String,
    pub rango_paginas: String,
    pub rotacion_grados: u16,
    pub dpi: u16,
}

impl Default for OpcionesPdf {
    fn default() -> Self {
        Self {
            operacion: OperacionPdf::RenderizarAImagen,
            formato_salida: "PNG".to_string(),
            rango_paginas: String::new(),
            rotacion_grados: 90,
            dpi: 150,
        }
    }
}

/// Opciones de conversión para audio.
#[derive(Debug, Clone)]
pub struct OpcionesAudio {
    pub formato_salida: String,
    pub bitrate_kbps: Option<u32>,
    pub frecuencia_hz: Option<u32>,
    pub canales: Option<u8>,
}

impl Default for OpcionesAudio {
    fn default() -> Self {
        Self {
            formato_salida: "MP3".to_string(),
            bitrate_kbps: Some(192),
            frecuencia_hz: Some(44100),
            canales: None,
        }
    }
}

/// Opciones de conversión para video.
#[derive(Debug, Clone)]
pub struct OpcionesVideo {
    pub formato_salida: String,
    pub resolucion: Option<String>,
    pub fps: Option<u32>,
    pub crf: u8,
    pub conservar_audio: bool,
    pub conservar_subtitulos: bool,
    pub bitrate_audio_kbps: Option<u32>,
    pub frecuencia_audio_hz: Option<u32>,
}

impl Default for OpcionesVideo {
    fn default() -> Self {
        Self {
            formato_salida: "MP4".to_string(),
            resolucion: None,
            fps: None,
            crf: 23,
            conservar_audio: true,
            conservar_subtitulos: true,
            bitrate_audio_kbps: Some(192),
            frecuencia_audio_hz: Some(44100),
        }
    }
}

/// Conjunto unificado de opciones de conversión según la categoría.
#[derive(Debug, Clone)]
pub enum OpcionesConversion {
    Imagen(OpcionesImagen),
    Pdf(OpcionesPdf),
    Audio(OpcionesAudio),
    Video(OpcionesVideo),
}

impl OpcionesConversion {
    /// Devuelve el formato de salida configurado.
    pub fn formato_salida(&self) -> &str {
        match self {
            Self::Imagen(o) => &o.formato_salida,
            Self::Pdf(o) => &o.formato_salida,
            Self::Audio(o) => &o.formato_salida,
            Self::Video(o) => &o.formato_salida,
        }
    }
}

/// Resultado generado al completar satisfactoriamente una conversión.
#[derive(Debug, Clone)]
pub struct ResultadoConversion {
    pub ruta_salida: PathBuf,
    pub tamano_final_bytes: u64,
    pub duracion: Duration,
}
