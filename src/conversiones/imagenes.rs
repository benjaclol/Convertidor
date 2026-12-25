//! Motor real de conversión, redimensionamiento y compresión de imágenes usando `image`.
//!
//! Formatos compatibles: PNG, JPG/JPEG, WEBP, BMP, TIFF, GIF e ICO.
//! Nunca modifica los archivos originales y preserva la transparencia cuando el formato
//! de destino la admite.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;
use std::time::Instant;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageEncoder, ImageFormat, ImageReader, Rgb, RgbImage};

use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::conversion::{OpcionesImagen, ResultadoConversion};
use crate::servicios::temporales::EspacioTemporal;

/// Información básica de una imagen leída sin necesidad de procesarla por completo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoImagen {
    pub ancho: u32,
    pub alto: u32,
    pub formato_detectado: String,
    pub tamano_bytes: u64,
}

/// Obtiene las dimensiones, formato y tamaño de una imagen de forma eficiente.
pub fn obtener_info_imagen(ruta: &Path) -> ResultadoApp<InfoImagen> {
    if !ruta.exists() {
        return Err(ErrorApp::ArchivoInexistente(ruta.to_path_buf()));
    }

    let tamano_bytes = fs::metadata(ruta)?.len();
    let lector = ImageReader::open(ruta)?
        .with_guessed_format()
        .map_err(|err| ErrorApp::ArchivoDanado(format!("No se pudo leer la imagen: {err}")))?;

    let formato_detectado = lector
        .format()
        .map(|f| format!("{f:?}").to_ascii_uppercase())
        .unwrap_or_else(|| "DESCONOCIDO".to_string());

    let (ancho, alto) = lector.into_dimensions().map_err(|err| {
        ErrorApp::ArchivoDanado(format!("No se pudieron leer las dimensiones: {err}"))
    })?;

    Ok(InfoImagen {
        ancho,
        alto,
        formato_detectado,
        tamano_bytes,
    })
}

/// Convierte, redimensiona y/o comprime una imagen hacia el formato de salida configurado.
pub fn convertir_imagen(
    origen: &Path,
    destino: &Path,
    opciones: &OpcionesImagen,
) -> ResultadoApp<ResultadoConversion> {
    let inicio = Instant::now();

    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }
    if origen == destino {
        return Err(ErrorApp::ErrorConversion(
            "La ruta de salida no puede coincidir con el archivo original.".to_string(),
        ));
    }

    let formato_destino = opciones.formato_salida.trim().to_ascii_uppercase();
    if formato_destino == "PDF" {
        return Err(ErrorApp::ErrorConversion(
            "La conversión de imágenes a PDF se habilitará en la Fase 3 (Documentos PDF)."
                .to_string(),
        ));
    }

    let image_format = parsear_formato_destino(&formato_destino)?;

    // Validar límites explícitos de ICO (máximo 256x256 px).
    if image_format == ImageFormat::Ico {
        if let Some(w) = opciones.ancho {
            if w == 0 || w > 256 {
                return Err(ErrorApp::ErrorConversion(
                    "El formato ICO admite un ancho entre 1 y 256 píxeles.".to_string(),
                ));
            }
        }
        if let Some(h) = opciones.alto {
            if h == 0 || h > 256 {
                return Err(ErrorApp::ErrorConversion(
                    "El formato ICO admite un alto entre 1 y 256 píxeles.".to_string(),
                ));
            }
        }
    }

    // Decodificar la imagen detectando su formato real a partir del contenido.
    let mut imagen = ImageReader::open(origen)?
        .with_guessed_format()
        .map_err(|err| ErrorApp::ArchivoDanado(format!("No se pudo leer la imagen: {err}")))?
        .decode()
        .map_err(|err| {
            ErrorApp::ArchivoDanado(format!("La imagen está dañada o no es compatible: {err}"))
        })?;

    // Aplicar redimensionamiento si el usuario indicó ancho y/o alto.
    imagen = aplicar_redimensionamiento(imagen, opciones)?;

    // Si el formato es ICO y la imagen sigue superando 256x256, escalar proporcionalmente.
    if image_format == ImageFormat::Ico {
        let (w, h) = imagen.dimensions();
        if w > 256 || h > 256 {
            imagen = imagen.resize(256, 256, FilterType::Lanczos3);
        }
    }

    // Escribir primero en un archivo temporal seguro (limpieza automática por RAII).
    let espacio_tmp = EspacioTemporal::nuevo("img")?;
    let ext_tmp = formato_destino.to_ascii_lowercase();
    let ruta_tmp = espacio_tmp.ruta_archivo(&format!("salida.{ext_tmp}"));

    codificar_imagen(&imagen, &ruta_tmp, image_format, opciones.calidad)?;

    if let Some(padre) = destino.parent() {
        fs::create_dir_all(padre)?;
    }

    // Mover o copiar el resultado válido a la ubicación elegida por el usuario.
    fs::copy(&ruta_tmp, destino)?;
    let tamano_final_bytes = fs::metadata(destino)?.len();

    Ok(ResultadoConversion {
        ruta_salida: destino.to_path_buf(),
        tamano_final_bytes,
        duracion: inicio.elapsed(),
    })
}

fn parsear_formato_destino(formato: &str) -> ResultadoApp<ImageFormat> {
    match formato {
        "PNG" => Ok(ImageFormat::Png),
        "JPG" | "JPEG" => Ok(ImageFormat::Jpeg),
        "WEBP" => Ok(ImageFormat::WebP),
        "BMP" => Ok(ImageFormat::Bmp),
        "TIFF" | "TIF" => Ok(ImageFormat::Tiff),
        "GIF" => Ok(ImageFormat::Gif),
        "ICO" => Ok(ImageFormat::Ico),
        otro => Err(ErrorApp::FormatoNoCompatible(format!(
            "Formato de imagen de salida no compatible: {otro}"
        ))),
    }
}

fn aplicar_redimensionamiento(
    imagen: DynamicImage,
    opciones: &OpcionesImagen,
) -> ResultadoApp<DynamicImage> {
    let (orig_w, orig_h) = imagen.dimensions();
    if orig_w == 0 || orig_h == 0 {
        return Err(ErrorApp::ArchivoDanado(
            "La imagen tiene dimensiones inválidas (0 px).".to_string(),
        ));
    }

    match (opciones.ancho, opciones.alto) {
        (None, None) => Ok(imagen),
        (Some(0), _) | (_, Some(0)) => Err(ErrorApp::ErrorConversion(
            "Las dimensiones personalizadas deben ser mayores a 0 píxeles.".to_string(),
        )),
        (Some(w), Some(h)) => {
            if opciones.mantener_proporcion {
                Ok(imagen.resize(w, h, FilterType::Lanczos3))
            } else {
                Ok(imagen.resize_exact(w, h, FilterType::Lanczos3))
            }
        }
        (Some(w), None) => {
            let h = ((orig_h as f64) * (w as f64 / orig_w as f64))
                .round()
                .max(1.0) as u32;
            Ok(imagen.resize_exact(w, h, FilterType::Lanczos3))
        }
        (None, Some(h)) => {
            let w = ((orig_w as f64) * (h as f64 / orig_h as f64))
                .round()
                .max(1.0) as u32;
            Ok(imagen.resize_exact(w, h, FilterType::Lanczos3))
        }
    }
}

/// Aplana imágenes con canal alfa sobre un fondo blanco para formatos sin transparencia (JPG/BMP).
fn aplanar_sobre_blanco(imagen: &DynamicImage) -> RgbImage {
    if !imagen.color().has_alpha() {
        return imagen.to_rgb8();
    }

    let rgba = imagen.to_rgba8();
    let (ancho, alto) = rgba.dimensions();
    let mut salida = RgbImage::new(ancho, alto);

    for (x, y, pixel) in rgba.enumerate_pixels() {
        let [r, g, b, a] = pixel.0;
        let alfa = a as f32 / 255.0;
        let inv = 1.0 - alfa;
        let rf = (r as f32 * alfa + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
        let gf = (g as f32 * alfa + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
        let bf = (b as f32 * alfa + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
        salida.put_pixel(x, y, Rgb([rf, gf, bf]));
    }

    salida
}

fn codificar_imagen(
    imagen: &DynamicImage,
    ruta: &Path,
    formato: ImageFormat,
    calidad: u8,
) -> ResultadoApp<()> {
    let archivo = File::create(ruta)?;
    let mut escritor = BufWriter::new(archivo);
    let calidad_valida = calidad.clamp(1, 100);

    match formato {
        ImageFormat::Jpeg => {
            let rgb = aplanar_sobre_blanco(imagen);
            let mut encoder = JpegEncoder::new_with_quality(&mut escritor, calidad_valida);
            encoder.encode_image(&rgb).map_err(|err| {
                ErrorApp::ErrorBiblioteca(format!("Error al codificar JPEG: {err}"))
            })?;
        }
        ImageFormat::Png => {
            let compresion = if calidad_valida <= 50 {
                CompressionType::Best
            } else if calidad_valida <= 85 {
                CompressionType::Default
            } else {
                CompressionType::Fast
            };
            let encoder =
                PngEncoder::new_with_quality(&mut escritor, compresion, PngFilterType::Adaptive);
            if imagen.color().has_alpha() {
                let rgba = imagen.to_rgba8();
                encoder
                    .write_image(
                        rgba.as_raw(),
                        rgba.width(),
                        rgba.height(),
                        image::ExtendedColorType::Rgba8,
                    )
                    .map_err(|err| {
                        ErrorApp::ErrorBiblioteca(format!("Error al codificar PNG: {err}"))
                    })?;
            } else {
                let rgb = imagen.to_rgb8();
                encoder
                    .write_image(
                        rgb.as_raw(),
                        rgb.width(),
                        rgb.height(),
                        image::ExtendedColorType::Rgb8,
                    )
                    .map_err(|err| {
                        ErrorApp::ErrorBiblioteca(format!("Error al codificar PNG: {err}"))
                    })?;
            }
        }
        ImageFormat::Bmp => {
            let rgb = aplanar_sobre_blanco(imagen);
            DynamicImage::ImageRgb8(rgb)
                .write_to(&mut escritor, ImageFormat::Bmp)
                .map_err(|err| {
                    ErrorApp::ErrorBiblioteca(format!("Error al codificar BMP: {err}"))
                })?;
        }
        ImageFormat::WebP | ImageFormat::Tiff | ImageFormat::Gif | ImageFormat::Ico => {
            imagen.write_to(&mut escritor, formato).map_err(|err| {
                ErrorApp::ErrorBiblioteca(format!("Error al codificar {formato:?}: {err}"))
            })?;
        }
        otro => {
            return Err(ErrorApp::FormatoNoCompatible(format!(
                "Formato no soportado para escritura: {otro:?}"
            )));
        }
    }

    Ok(())
}
