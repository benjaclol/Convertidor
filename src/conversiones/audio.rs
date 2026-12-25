//! Motor de conversión y compresión de audio basado en FFmpeg.
//!
//! Formatos compatibles: MP3, WAV, FLAC, AAC, OGG, M4A y WMA.
//! También admite extracción directa de audio desde archivos de video (`-vn`).

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::conversion::{OpcionesAudio, ResultadoConversion};
use crate::servicios::ffmpeg::{
    ProgresoFfmpeg, ejecutar_ffmpeg_con_progreso, obtener_capacidades_ffmpeg, resolver_ruta_ffmpeg,
};

/// Convierte o comprime un archivo de audio (o extrae audio de un video) de forma asíncrona.
pub async fn convertir_audio_async<F>(
    origen: &Path,
    destino: &Path,
    opciones: &OpcionesAudio,
    ruta_ffmpeg_personalizada: Option<&Path>,
    cancelar: Arc<AtomicBool>,
    al_progresar: F,
) -> ResultadoApp<ResultadoConversion>
where
    F: FnMut(ProgresoFfmpeg),
{
    let ruta_ffmpeg = resolver_ruta_ffmpeg(ruta_ffmpeg_personalizada)?;
    let capacidades = obtener_capacidades_ffmpeg(&ruta_ffmpeg).await?;

    let formato = opciones.formato_salida.trim().to_ascii_uppercase();
    let (codificador, permite_bitrate) = match formato.as_str() {
        "MP3" => ("libmp3lame", true),
        "WAV" => ("pcm_s16le", false),
        "FLAC" => ("flac", false),
        "AAC" => ("aac", true),
        "OGG" => {
            if capacidades.soporta_codificador("libvorbis") {
                ("libvorbis", true)
            } else {
                ("libopus", true)
            }
        }
        "M4A" => ("aac", true),
        "WMA" => ("wmav2", true),
        otro => {
            return Err(ErrorApp::FormatoNoCompatible(format!(
                "Formato de audio no compatible: {otro}"
            )));
        }
    };

    if !capacidades.soporta_codificador(codificador) {
        return Err(ErrorApp::ErrorFfmpeg(format!(
            "La compilación de FFmpeg instalada no incluye el codificador de audio '{codificador}'."
        )));
    }

    let mut args: Vec<OsString> = vec![
        OsString::from("-vn"),
        OsString::from("-c:a"),
        OsString::from(codificador),
    ];

    if permite_bitrate {
        if let Some(kbps) = opciones.bitrate_kbps {
            args.push(OsString::from("-b:a"));
            args.push(OsString::from(format!("{kbps}k")));
        }
    }

    if let Some(hz) = opciones.frecuencia_hz {
        args.push(OsString::from("-ar"));
        args.push(OsString::from(hz.to_string()));
    }

    if let Some(canales) = opciones.canales {
        args.push(OsString::from("-ac"));
        args.push(OsString::from(canales.to_string()));
    }

    ejecutar_ffmpeg_con_progreso(
        &ruta_ffmpeg,
        origen,
        destino,
        &formato,
        args,
        cancelar,
        al_progresar,
    )
    .await
}
