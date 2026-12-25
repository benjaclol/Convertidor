//! Representación de archivos de entrada y detección de categorías compatibles.

use std::path::{Path, PathBuf};

/// Categorías principales de conversión admitidas por la aplicación.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CategoriaArchivo {
    Imagen,
    Pdf,
    Audio,
    Video,
}

impl CategoriaArchivo {
    /// Nombre legible en español para la interfaz.
    pub fn nombre_mostrar(self) -> &'static str {
        match self {
            Self::Imagen => "Imágenes",
            Self::Pdf => "Documentos PDF",
            Self::Audio => "Audio",
            Self::Video => "Video",
        }
    }

    /// Identificador numérico alineado con las pestañas de la interfaz Slint.
    pub fn a_indice(self) -> i32 {
        match self {
            Self::Imagen => 0,
            Self::Pdf => 1,
            Self::Audio => 2,
            Self::Video => 3,
        }
    }

    /// Convierte un índice de pestaña de Slint en categoría.
    pub fn desde_indice(indice: i32) -> Self {
        match indice {
            0 => Self::Imagen,
            1 => Self::Pdf,
            2 => Self::Audio,
            3 => Self::Video,
            _ => Self::Imagen,
        }
    }

    /// Detecta la categoría a partir de una extensión (sin punto, insensible a mayúsculas).
    pub fn desde_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tiff" | "tif" | "gif" | "ico" => {
                Some(Self::Imagen)
            }
            "pdf" => Some(Self::Pdf),
            "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" => Some(Self::Audio),
            "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "mpeg" | "mpg" => Some(Self::Video),
            _ => None,
        }
    }

    /// Lista de formatos de salida estrictamente compatibles para esta categoría.
    pub fn formatos_salida(self) -> &'static [&'static str] {
        match self {
            Self::Imagen => &["PNG", "JPG", "WEBP", "BMP", "TIFF", "GIF", "ICO", "PDF"],
            Self::Pdf => &["PNG", "JPG", "PDF"],
            Self::Audio => &["MP3", "WAV", "FLAC", "AAC", "OGG", "M4A", "WMA"],
            Self::Video => &[
                "MP4", "MKV", "AVI", "MOV", "WEBM", "WMV", "MPEG", "GIF", "MP3", "WAV", "AAC",
                "FLAC", "OGG", "M4A",
            ],
        }
    }

    /// Formato de salida predeterminado sugerido según la extensión de origen.
    pub fn formato_predeterminado(self, extension_origen: &str) -> String {
        let ext = extension_origen.to_ascii_uppercase();
        match self {
            Self::Imagen => {
                if ext == "PNG" {
                    "JPG".to_string()
                } else {
                    "PNG".to_string()
                }
            }
            Self::Pdf => "PNG".to_string(),
            Self::Audio => {
                if ext == "MP3" {
                    "WAV".to_string()
                } else {
                    "MP3".to_string()
                }
            }
            Self::Video => {
                if ext == "MP4" {
                    "MKV".to_string()
                } else {
                    "MP4".to_string()
                }
            }
        }
    }
}

/// Metadatos básicos de un archivo cargado en la aplicación.
#[derive(Debug, Clone)]
pub struct InfoArchivo {
    pub ruta: PathBuf,
    pub nombre: String,
    pub extension: String,
    pub tamano_bytes: u64,
    pub categoria: CategoriaArchivo,
}

impl InfoArchivo {
    /// Inspecciona un archivo existente en disco y valida que sea compatible.
    pub fn desde_ruta(ruta: &Path) -> Result<Self, String> {
        if !ruta.exists() {
            return Err(format!("El archivo no existe: {}", ruta.display()));
        }
        if !ruta.is_file() {
            return Err(format!("La ruta no corresponde a un archivo: {}", ruta.display()));
        }

        let metadatos = std::fs::metadata(ruta)
            .map_err(|err| format!("No se pudo leer el archivo {}: {err}", ruta.display()))?;

        let extension = ruta
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();

        let categoria = CategoriaArchivo::desde_extension(&extension).ok_or_else(|| {
            format!(
                "Extensión no compatible (.{}): {}",
                if extension.is_empty() { "sin extensión" } else { &extension },
                ruta.display()
            )
        })?;

        let nombre = ruta
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archivo")
            .to_string();

        Ok(Self {
            ruta: ruta.to_path_buf(),
            nombre,
            extension: extension.to_ascii_uppercase(),
            tamano_bytes: metadatos.len(),
            categoria,
        })
    }

    /// Devuelve el tamaño formateado de forma legible (`KB`, `MB`, `GB`).
    pub fn tamano_legible(&self) -> String {
        formatear_tamano(self.tamano_bytes)
    }

    /// Devuelve la lista estricta de formatos de salida válidos para este archivo.
    pub fn formatos_destino_compatibles(&self) -> &'static [&'static str] {
        formatos_destino_validos(&self.extension)
    }
}

/// Diccionario estricto de conversiones válidas según la extensión de origen.
///
/// - Imágenes → solo imágenes compatibles o PDF.
/// - PDF → solo PNG, JPG o manipulación PDF.
/// - Audio → solo formatos de audio.
/// - Video → formatos de video, extracción de audio o GIF animado.
pub fn formatos_destino_validos(extension_origen: &str) -> &'static [&'static str] {
    match CategoriaArchivo::desde_extension(extension_origen) {
        Some(cat) => cat.formatos_salida(),
        None => &[],
    }
}

/// Comprueba si la conversión `extension_origen → formato_destino` es válida.
pub fn es_conversion_valida(extension_origen: &str, formato_destino: &str) -> bool {
    formatos_destino_validos(extension_origen)
        .iter()
        .any(|f| f.eq_ignore_ascii_case(formato_destino.trim()))
}

/// Indica si un formato de salida corresponde a audio.
pub fn es_formato_audio(formato: &str) -> bool {
    matches!(
        formato.trim().to_ascii_uppercase().as_str(),
        "MP3" | "WAV" | "FLAC" | "AAC" | "OGG" | "M4A" | "WMA"
    )
}

/// Indica si un formato de salida corresponde a video.
pub fn es_formato_video(formato: &str) -> bool {
    matches!(
        formato.trim().to_ascii_uppercase().as_str(),
        "MP4" | "MKV" | "AVI" | "MOV" | "WEBM" | "WMV" | "MPEG" | "MPG"
    )
}

/// Formatea un tamaño en bytes a una cadena legible en español.
pub fn formatear_tamano(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
