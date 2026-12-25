//! Pruebas de integración reales para audio y video con FFmpeg (Fase 4).

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use convertidor_local::conversiones::audio::convertir_audio_async;
use convertidor_local::conversiones::video::convertir_video_async;
use convertidor_local::modelos::conversion::{OpcionesAudio, OpcionesVideo};
use convertidor_local::servicios::ffmpeg::{
    crear_comando_ffmpeg, obtener_capacidades_ffmpeg, obtener_duracion_segundos,
    parsear_duracion_stderr, resolver_ruta_ffmpeg, verificar_ffmpeg,
};
use convertidor_local::servicios::temporales::EspacioTemporal;

async fn generar_wav_prueba(ruta_ffmpeg: &Path, salida: &Path) {
    let estado = crear_comando_ffmpeg(ruta_ffmpeg)
        .args([
            "-hide_banner",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
        ])
        .arg(salida)
        .status()
        .await
        .expect("debe ejecutar ffmpeg para generar WAV de prueba");
    assert!(estado.success(), "generación de WAV de prueba falló");
}

async fn generar_mp4_prueba(ruta_ffmpeg: &Path, salida: &Path) {
    let estado = crear_comando_ffmpeg(ruta_ffmpeg)
        .args([
            "-hide_banner",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=2:size=320x240:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660:duration=2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(salida)
        .status()
        .await
        .expect("debe ejecutar ffmpeg para generar MP4 de prueba");
    assert!(estado.success(), "generación de MP4 de prueba falló");
}

#[test]
fn parsea_duracion_desde_stderr_ffmpeg() {
    let muestra = "  Duration: 00:01:23.45, start: 0.000000, bitrate: 128 kb/s\n";
    let dur = parsear_duracion_stderr(muestra).expect("debe parsear duración");
    assert!((dur - 83.45).abs() < 0.01);
}

#[tokio::test]
async fn verifica_ffmpeg_y_capacidades_disponibles() {
    let ruta = resolver_ruta_ffmpeg(None).expect("resources/ffmpeg.exe debe existir");
    let version = verificar_ffmpeg(&ruta)
        .await
        .expect("ffmpeg -version debe funcionar");
    assert!(version.to_ascii_lowercase().contains("ffmpeg"));

    let cap = obtener_capacidades_ffmpeg(&ruta)
        .await
        .expect("debe listar capacidades");
    assert!(cap.soporta_codificador("libmp3lame"));
    assert!(cap.soporta_codificador("libx264"));
    assert!(cap.soporta_codificador("aac"));
}

#[tokio::test]
async fn convierte_audio_entre_formatos_y_reporta_progreso() {
    let ruta_ff = resolver_ruta_ffmpeg(None).expect("ffmpeg.exe");
    let tmp = EspacioTemporal::nuevo("test_audio").expect("temporal");
    let origen = tmp.ruta_archivo("tono con espacios áéí.wav");
    generar_wav_prueba(&ruta_ff, &origen).await;

    let bytes_originales = fs::read(&origen).unwrap();

    // WAV -> MP3 con bitrate y frecuencia personalizados
    let salida_mp3 = tmp.ruta_archivo("convertido.mp3");
    let mut eventos_progreso = 0usize;
    let res_mp3 = convertir_audio_async(
        &origen,
        &salida_mp3,
        &OpcionesAudio {
            formato_salida: "MP3".to_string(),
            bitrate_kbps: Some(192),
            frecuencia_hz: Some(44100),
            canales: Some(2),
        },
        None,
        Arc::new(AtomicBool::new(false)),
        |p| {
            eventos_progreso += 1;
            if let Some(pct) = p.porcentaje {
                assert!((0.0..=1.0).contains(&pct));
            }
        },
    )
    .await
    .expect("WAV -> MP3 debe completarse");

    assert!(salida_mp3.exists());
    assert!(res_mp3.tamano_final_bytes > 0);
    assert!(eventos_progreso > 0, "debe reportar progreso real vía -progress pipe:1");
    assert_eq!(
        fs::read(&origen).unwrap(),
        bytes_originales,
        "el archivo original nunca debe modificarse"
    );

    let dur_mp3 = obtener_duracion_segundos(&ruta_ff, &salida_mp3)
        .await
        .expect("el MP3 generado debe ser legible por FFmpeg");
    assert!(dur_mp3 >= 1.8 && dur_mp3 <= 2.3);

    // MP3 -> FLAC y OGG
    for (formato, ext) in [("FLAC", "flac"), ("OGG", "ogg"), ("M4A", "m4a")] {
        let dest = tmp.ruta_archivo(&format!("audio.{ext}"));
        let res = convertir_audio_async(
            &salida_mp3,
            &dest,
            &OpcionesAudio {
                formato_salida: formato.to_string(),
                bitrate_kbps: Some(160),
                frecuencia_hz: Some(44100),
                canales: None,
            },
            None,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .await
        .unwrap_or_else(|e| panic!("falló MP3 -> {formato}: {e}"));
        assert!(res.tamano_final_bytes > 0);
    }
}

#[tokio::test]
async fn convierte_video_cambia_resolucion_y_extrae_audio() {
    let ruta_ff = resolver_ruta_ffmpeg(None).expect("ffmpeg.exe");
    let tmp = EspacioTemporal::nuevo("test_video").expect("temporal");
    let origen = tmp.ruta_archivo("clip de prueba.mp4");
    generar_mp4_prueba(&ruta_ff, &origen).await;

    // 1. MP4 -> MKV cambiando resolución (160x120), FPS (15) y compresión (CRF 28)
    let salida_mkv = tmp.ruta_archivo("comprimido.mkv");
    let mut recibio_progreso = false;
    let res_mkv = convertir_video_async(
        &origen,
        &salida_mkv,
        &OpcionesVideo {
            formato_salida: "MKV".to_string(),
            resolucion: Some("160x120".to_string()),
            fps: Some(15),
            crf: 28,
            conservar_audio: true,
            conservar_subtitulos: true,
            ..Default::default()
        },
        None,
        Arc::new(AtomicBool::new(false)),
        |_| {
            recibio_progreso = true;
        },
    )
    .await
    .expect("MP4 -> MKV debe completarse");

    assert!(salida_mkv.exists());
    assert!(res_mkv.tamano_final_bytes > 0);
    assert!(recibio_progreso);
    let dur_mkv = obtener_duracion_segundos(&ruta_ff, &salida_mkv)
        .await
        .expect("el MKV generado debe ser válido");
    assert!(dur_mkv >= 1.8);

    // 2. Extracción de audio de video: MP4 -> MP3
    let audio_extraido = tmp.ruta_archivo("extraido.mp3");
    let res_audio = convertir_video_async(
        &origen,
        &audio_extraido,
        &OpcionesVideo {
            formato_salida: "MP3".to_string(),
            ..Default::default()
        },
        None,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await
    .expect("extracción MP4 -> MP3 debe completarse");

    assert!(audio_extraido.exists());
    assert!(res_audio.tamano_final_bytes > 0);
    let dur_audio = obtener_duracion_segundos(&ruta_ff, &audio_extraido)
        .await
        .expect("el audio extraído debe ser válido");
    assert!(dur_audio >= 1.8);

    // 3. Conversión de video a GIF animado con paleta optimizada
    let salida_gif = tmp.ruta_archivo("animacion.gif");
    let res_gif = convertir_video_async(
        &origen,
        &salida_gif,
        &OpcionesVideo {
            formato_salida: "GIF".to_string(),
            resolucion: Some("160x120".to_string()),
            fps: Some(10),
            ..Default::default()
        },
        None,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await
    .expect("conversión MP4 -> GIF debe completarse");

    assert!(salida_gif.exists());
    assert!(res_gif.tamano_final_bytes > 0);
}
