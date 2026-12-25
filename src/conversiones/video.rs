//! Motor de conversión, compresión y extracción de audio para video usando FFmpeg.
//!
//! Formatos compatibles: MP4, MKV, AVI, MOV, WEBM, WMV, MPEG (y extracción a MP3/WAV).

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::conversiones::audio::convertir_audio_async;
use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::archivo::es_formato_audio;
use crate::modelos::conversion::{OpcionesAudio, OpcionesVideo, ResultadoConversion};
use crate::servicios::ffmpeg::{
    CapacidadesFfmpeg, ProgresoFfmpeg, ejecutar_ffmpeg_con_progreso, obtener_capacidades_ffmpeg,
    resolver_ruta_ffmpeg,
};

/// Convierte o comprime un archivo de video (o extrae su pista de audio) de forma asíncrona.
pub async fn convertir_video_async<F>(
    origen: &Path,
    destino: &Path,
    opciones: &OpcionesVideo,
    ruta_ffmpeg_personalizada: Option<&Path>,
    cancelar: Arc<AtomicBool>,
    al_progresar: F,
) -> ResultadoApp<ResultadoConversion>
where
    F: FnMut(ProgresoFfmpeg),
{
    let formato = opciones.formato_salida.trim().to_ascii_uppercase();

    // Extracción directa de audio desde video cuando el destino es un formato de audio.
    if es_formato_audio(&formato) {
        let op_audio = OpcionesAudio {
            formato_salida: formato,
            bitrate_kbps: opciones.bitrate_audio_kbps.or(Some(192)),
            frecuencia_hz: opciones.frecuencia_audio_hz,
            canales: None,
        };
        return convertir_audio_async(
            origen,
            destino,
            &op_audio,
            ruta_ffmpeg_personalizada,
            cancelar,
            al_progresar,
        )
        .await;
    }

    let ruta_ffmpeg = resolver_ruta_ffmpeg(ruta_ffmpeg_personalizada)?;

    // Conversión de video a GIF animado con paleta optimizada.
    if formato == "GIF" {
        let fps_gif = opciones.fps.unwrap_or(12).clamp(5, 30);
        let escala = match opciones.resolucion.as_deref().and_then(parsear_resolucion) {
            Some((w, h)) => format!("scale={w}:{h}:flags=lanczos"),
            None => "scale=480:-1:flags=lanczos".to_string(),
        };
        let filtro = format!(
            "fps={fps_gif},{escala},split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse"
        );
        let args = vec![
            OsString::from("-an"),
            OsString::from("-vf"),
            OsString::from(filtro),
            OsString::from("-loop"),
            OsString::from("0"),
        ];
        return ejecutar_ffmpeg_con_progreso(
            &ruta_ffmpeg,
            origen,
            destino,
            "GIF",
            args,
            cancelar,
            al_progresar,
        )
        .await;
    }

    let capacidades = obtener_capacidades_ffmpeg(&ruta_ffmpeg).await?;

    let (codec_video, codec_audio, soporta_crf, soporta_subtitulos) =
        seleccionar_codecs_video(&formato, &capacidades)?;

    let mut args: Vec<OsString> = vec![
        OsString::from("-c:v"),
        OsString::from(codec_video),
    ];

    if soporta_crf {
        let crf = opciones.crf.clamp(14, 40);
        args.push(OsString::from("-crf"));
        args.push(OsString::from(crf.to_string()));
        if codec_video == "libvpx-vp9" || codec_video == "libvpx" {
            args.push(OsString::from("-b:v"));
            args.push(OsString::from("0"));
        }
    } else {
        // Para códecs sin CRF (mpeg4, wmv2, mpeg2video), mapear calidad aproximada a -q:v.
        let qv = ((opciones.crf.clamp(16, 35) as i32 - 14) / 2).clamp(2, 12);
        args.push(OsString::from("-q:v"));
        args.push(OsString::from(qv.to_string()));
    }

    if let Some(ref resolucion) = opciones.resolucion {
        if let Some((w, h)) = parsear_resolucion(resolucion) {
            args.push(OsString::from("-vf"));
            args.push(OsString::from(format!("scale={w}:{h}")));
        }
    }

    if let Some(fps) = opciones.fps {
        if fps > 0 {
            args.push(OsString::from("-r"));
            args.push(OsString::from(fps.to_string()));
        }
    }

    if opciones.conservar_audio {
        args.push(OsString::from("-c:a"));
        args.push(OsString::from(codec_audio));
        args.push(OsString::from("-b:a"));
        args.push(OsString::from("160k"));
    } else {
        args.push(OsString::from("-an"));
    }

    if opciones.conservar_subtitulos && soporta_subtitulos {
        if formato == "MP4" || formato == "MOV" {
            args.push(OsString::from("-c:s"));
            args.push(OsString::from("mov_text"));
        } else if formato == "MKV" {
            args.push(OsString::from("-c:s"));
            args.push(OsString::from("copy"));
        }
    } else {
        args.push(OsString::from("-sn"));
    }

    // Compatibilidad de píxeles para reproductores de Windows en H.264/MP4/MOV.
    if codec_video == "libx264" {
        args.push(OsString::from("-pix_fmt"));
        args.push(OsString::from("yuv420p"));
        args.push(OsString::from("-preset"));
        args.push(OsString::from("medium"));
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

fn seleccionar_codecs_video(
    formato: &str,
    cap: &CapacidadesFfmpeg,
) -> ResultadoApp<(&'static str, &'static str, bool, bool)> {
    let seleccion = match formato {
        "MP4" | "MOV" => {
            let v = if cap.soporta_codificador("libx264") {
                ("libx264", true)
            } else {
                ("mpeg4", false)
            };
            (v.0, "aac", v.1, true)
        }
        "MKV" => {
            let v = if cap.soporta_codificador("libx264") {
                ("libx264", true)
            } else {
                ("mpeg4", false)
            };
            (v.0, "aac", v.1, true)
        }
        "WEBM" => {
            let v = if cap.soporta_codificador("libvpx-vp9") {
                ("libvpx-vp9", true)
            } else if cap.soporta_codificador("libvpx") {
                ("libvpx", true)
            } else {
                return Err(ErrorApp::ErrorFfmpeg(
                    "La compilación de FFmpeg no incluye un codificador VP8/VP9 para WEBM."
                        .to_string(),
                ));
            };
            let a = if cap.soporta_codificador("libopus") {
                "libopus"
            } else {
                "libvorbis"
            };
            (v.0, a, v.1, false)
        }
        "AVI" => ("mpeg4", "libmp3lame", false, false),
        "WMV" => ("wmv2", "wmav2", false, false),
        "MPEG" => ("mpeg2video", "mp2", false, false),
        otro => {
            return Err(ErrorApp::FormatoNoCompatible(format!(
                "Formato de video no compatible: {otro}"
            )));
        }
    };

    if !cap.soporta_codificador(seleccion.0) {
        return Err(ErrorApp::ErrorFfmpeg(format!(
            "El codificador de video '{}' no está disponible en el binario de FFmpeg.",
            seleccion.0
        )));
    }
    if !cap.soporta_codificador(seleccion.1) {
        return Err(ErrorApp::ErrorFfmpeg(format!(
            "El codificador de audio '{}' no está disponible en el binario de FFmpeg.",
            seleccion.1
        )));
    }

    Ok(seleccion)
}

fn parsear_resolucion(texto: &str) -> Option<(u32, u32)> {
    let limpio = texto.trim();
    if limpio.is_empty() || limpio.eq_ignore_ascii_case("original") {
        return None;
    }
    let (w_str, h_str) = limpio.split_once('x').or_else(|| limpio.split_once('X'))?;
    let w: u32 = w_str.trim().parse().ok()?;
    let h: u32 = h_str.trim().parse().ok()?;
    if w >= 16 && h >= 16 {
        Some((w, h))
    } else {
        None
    }
}
