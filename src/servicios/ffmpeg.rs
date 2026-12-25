//! Integración asíncrona con FFmpeg externo mediante `tokio::process::Command`.
//!
//! - No utiliza intérpretes de comandos (shell); cada argumento se pasa por separado.
//! - Maneja rutas con espacios y caracteres Unicode.
//! - Oculta la ventana de consola en Windows (`CREATE_NO_WINDOW`).
//! - Lee progreso real estructurado mediante `-progress pipe:1` y diagnósticos desde `stderr`.
//! - Permite cancelación real terminando el proceso hijo para evitar procesos huérfanos.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::conversion::ResultadoConversion;
use crate::servicios::archivos::mover_temporal_a_destino;
use crate::servicios::temporales::EspacioTemporal;

static CACHE_CAPACIDADES: OnceLock<Mutex<HashMap<PathBuf, CapacidadesFfmpeg>>> = OnceLock::new();

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Información estructurada de progreso reportada por FFmpeg (`-progress pipe:1`).
#[derive(Debug, Clone)]
pub struct ProgresoFfmpeg {
    pub tiempo_procesado_s: f64,
    pub duracion_total_s: Option<f64>,
    /// Porcentaje entre `0.0` y `1.0` cuando se conoce la duración total.
    pub porcentaje: Option<f32>,
    pub velocidad: Option<String>,
    pub finalizado: bool,
}

/// Códecs y formatos disponibles en el ejecutable de FFmpeg instalado.
#[derive(Debug, Clone, Default)]
pub struct CapacidadesFfmpeg {
    pub codificadores: HashSet<String>,
    pub formatos: HashSet<String>,
}

impl CapacidadesFfmpeg {
    /// Comprueba si un codificador específico (p. ej. `libx264`, `libmp3lame`) está disponible.
    pub fn soporta_codificador(&self, nombre: &str) -> bool {
        self.codificadores.contains(nombre)
    }

    /// Comprueba si un contenedor/formato (p. ej. `mp4`, `matroska`) está disponible.
    pub fn soporta_formato(&self, nombre: &str) -> bool {
        self.formatos.contains(nombre)
    }
}

/// Construye un `tokio::process::Command` para FFmpeg ocultando la ventana de consola en Windows.
pub fn crear_comando_ffmpeg(ruta_ffmpeg: &Path) -> Command {
    let mut cmd = Command::new(ruta_ffmpeg);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Resuelve la ubicación de `ffmpeg.exe` dando prioridad a una ruta personalizada,
/// luego junto al ejecutable y finalmente en `resources/ffmpeg.exe`.
pub fn resolver_ruta_ffmpeg(ruta_personalizada: Option<&Path>) -> ResultadoApp<PathBuf> {
    if let Some(ruta) = ruta_personalizada {
        if ruta.is_file() {
            return Ok(ruta.to_path_buf());
        }
        return Err(ErrorApp::FfmpegAusente(format!(
            "La ruta configurada para FFmpeg no existe: {}",
            ruta.display()
        )));
    }

    if let Ok(exe_actual) = std::env::current_exe() {
        if let Some(dir_exe) = exe_actual.parent() {
            for candidata in [
                dir_exe.join("ffmpeg.exe"),
                dir_exe.join("resources").join("ffmpeg.exe"),
            ] {
                if candidata.is_file() {
                    return Ok(candidata);
                }
            }
        }
    }

    let local = PathBuf::from("resources").join("ffmpeg.exe");
    if local.is_file() {
        return Ok(local);
    }

    if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let desde_manifest = PathBuf::from(manifest_dir)
            .join("resources")
            .join("ffmpeg.exe");
        if desde_manifest.is_file() {
            return Ok(desde_manifest);
        }
    }

    Err(ErrorApp::FfmpegAusente(
        "No se encontró ffmpeg.exe en la carpeta de la aplicación ni en resources/. Verifica la instalación o configura una ruta alternativa.".to_string(),
    ))
}

/// Comprueba que `ffmpeg.exe` responde correctamente y devuelve su línea de versión.
pub async fn verificar_ffmpeg(ruta_ffmpeg: &Path) -> ResultadoApp<String> {
    let salida = crear_comando_ffmpeg(ruta_ffmpeg)
        .arg("-version")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|err| {
            ErrorApp::FfmpegAusente(format!(
                "No se pudo ejecutar {}: {err}",
                ruta_ffmpeg.display()
            ))
        })?;

    if !salida.status.success() {
        return Err(ErrorApp::FfmpegAusente(
            "El ejecutable de FFmpeg devolvió un error al consultar su versión.".to_string(),
        ));
    }

    let texto = String::from_utf8_lossy(&salida.stdout);
    let primera_linea = texto
        .lines()
        .next()
        .unwrap_or("FFmpeg disponible")
        .trim()
        .to_string();
    Ok(primera_linea)
}

/// Inspecciona los codificadores y formatos realmente compilados en el binario de FFmpeg,
/// almacenando el resultado en caché por ruta para evitar consultas repetidas en lotes.
pub async fn obtener_capacidades_ffmpeg(ruta_ffmpeg: &Path) -> ResultadoApp<CapacidadesFfmpeg> {
    let clave = ruta_ffmpeg.to_path_buf();
    let mapa = CACHE_CAPACIDADES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = mapa.lock() {
        if let Some(en_cache) = guard.get(&clave) {
            return Ok(en_cache.clone());
        }
    }

    let mut capacidades = CapacidadesFfmpeg::default();

    let out_enc = crear_comando_ffmpeg(ruta_ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .map_err(|err| ErrorApp::FfmpegAusente(format!("Error consultando codificadores: {err}")))?;

    for linea in String::from_utf8_lossy(&out_enc.stdout).lines() {
        let partes: Vec<&str> = linea.split_whitespace().collect();
        if partes.len() >= 2 && partes[0].len() == 6 {
            capacidades.codificadores.insert(partes[1].to_string());
        }
    }

    let out_fmt = crear_comando_ffmpeg(ruta_ffmpeg)
        .args(["-hide_banner", "-formats"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .map_err(|err| ErrorApp::FfmpegAusente(format!("Error consultando formatos: {err}")))?;

    for linea in String::from_utf8_lossy(&out_fmt.stdout).lines() {
        let partes: Vec<&str> = linea.split_whitespace().collect();
        if partes.len() >= 2 && (partes[0].contains('E') || partes[0].contains('D')) {
            for nombre in partes[1].split(',') {
                capacidades.formatos.insert(nombre.to_string());
            }
        }
    }

    if let Ok(mut guard) = mapa.lock() {
        guard.insert(clave, capacidades.clone());
    }

    Ok(capacidades)
}

/// Obtiene la duración total en segundos de un archivo multimedia usando únicamente `ffmpeg -i`.
pub async fn obtener_duracion_segundos(ruta_ffmpeg: &Path, archivo: &Path) -> Option<f64> {
    let salida = crear_comando_ffmpeg(ruta_ffmpeg)
        .arg("-hide_banner")
        .arg("-i")
        .arg(archivo)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .ok()?;

    let stderr = String::from_utf8_lossy(&salida.stderr);
    parsear_duracion_stderr(&stderr)
}

/// Extrae `Duration: HH:MM:SS.xx` de la salida diagnóstica de FFmpeg.
pub fn parsear_duracion_stderr(stderr: &str) -> Option<f64> {
    for linea in stderr.lines() {
        if let Some(pos) = linea.find("Duration:") {
            let resto = linea[pos + "Duration:".len()..].trim();
            let token = resto.split(',').next()?.trim();
            if token.eq_ignore_ascii_case("N/A") {
                return None;
            }
            let partes: Vec<&str> = token.split(':').collect();
            if partes.len() == 3 {
                let h: f64 = partes[0].parse().ok()?;
                let m: f64 = partes[1].parse().ok()?;
                let s: f64 = partes[2].parse().ok()?;
                let total = h * 3600.0 + m * 60.0 + s;
                if total > 0.0 {
                    return Some(total);
                }
            }
        }
    }
    None
}

/// Ejecuta FFmpeg de forma asíncrona sobre un archivo temporal seguro, reportando progreso real
/// y soportando cancelación inmediata con terminación limpia del proceso hijo.
pub async fn ejecutar_ffmpeg_con_progreso<F>(
    ruta_ffmpeg: &Path,
    origen: &Path,
    destino: &Path,
    extension_salida: &str,
    argumentos_salida: Vec<OsString>,
    cancelar: Arc<AtomicBool>,
    mut al_progresar: F,
) -> ResultadoApp<ResultadoConversion>
where
    F: FnMut(ProgresoFfmpeg),
{
    let inicio = Instant::now();

    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }
    if origen == destino {
        return Err(ErrorApp::ErrorConversion(
            "La ruta de salida no puede coincidir con el archivo original.".to_string(),
        ));
    }

    let duracion_total = obtener_duracion_segundos(ruta_ffmpeg, origen).await;

    let espacio_tmp = EspacioTemporal::nuevo("ffmpeg")?;
    let ext_limpia = extension_salida
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let ruta_tmp = espacio_tmp.ruta_archivo(&format!("salida.{ext_limpia}"));

    let mut cmd = crear_comando_ffmpeg(ruta_ffmpeg);
    cmd.arg("-hide_banner")
        .arg("-y")
        .arg("-nostdin")
        .arg("-i")
        .arg(origen)
        .args(&argumentos_salida)
        .arg("-progress")
        .arg("pipe:1")
        .arg("-nostats")
        .arg(&ruta_tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut hijo = cmd.spawn().map_err(|err| {
        ErrorApp::FfmpegAusente(format!(
            "No se pudo iniciar FFmpeg ({}): {err}",
            ruta_ffmpeg.display()
        ))
    })?;

    let stdout = hijo
        .stdout
        .take()
        .ok_or_else(|| ErrorApp::ErrorFfmpeg("No se pudo abrir stdout de FFmpeg.".to_string()))?;
    let mut stderr = hijo
        .stderr
        .take()
        .ok_or_else(|| ErrorApp::ErrorFfmpeg("No se pudo abrir stderr de FFmpeg.".to_string()))?;

    // Leer stderr en una tarea paralela para evitar bloqueos del pipe y conservar diagnósticos.
    let tarea_stderr = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        String::from_utf8_lossy(&buf).into_owned()
    });

    let mut lector_stdout = BufReader::new(stdout).lines();
    let mut tiempo_procesado_s = 0.0f64;
    let mut velocidad: Option<String> = None;
    let mut ultimo_reporte = Instant::now() - Duration::from_secs(1);

    loop {
        if cancelar.load(Ordering::SeqCst) {
            let _ = hijo.kill().await;
            let _ = hijo.wait().await;
            let _ = tarea_stderr.await;
            return Err(ErrorApp::Cancelado);
        }

        let lectura = tokio::time::timeout(Duration::from_millis(120), lector_stdout.next_line()).await;
        match lectura {
            Err(_) => {
                // Tiempo de espera para revisar bandera de cancelación periódicamente.
                continue;
            }
            Ok(Ok(Some(linea))) => {
                if let Some((clave, valor)) = linea.split_once('=') {
                    match clave.trim() {
                        "out_time_us" | "out_time_ms" => {
                            if let Ok(us) = valor.trim().parse::<i64>() {
                                if us >= 0 {
                                    tiempo_procesado_s = us as f64 / 1_000_000.0;
                                }
                            }
                        }
                        "speed" => {
                            let v = valor.trim();
                            if !v.is_empty() && v != "N/A" {
                                velocidad = Some(v.to_string());
                            }
                        }
                        "progress" => {
                            let finalizado = valor.trim() == "end";
                            if finalizado || ultimo_reporte.elapsed() >= Duration::from_millis(150) {
                                let porcentaje = duracion_total.map(|tot| {
                                    if finalizado {
                                        1.0
                                    } else {
                                        (tiempo_procesado_s / tot).clamp(0.0, 0.99) as f32
                                    }
                                });
                                al_progresar(ProgresoFfmpeg {
                                    tiempo_procesado_s,
                                    duracion_total_s: duracion_total,
                                    porcentaje,
                                    velocidad: velocidad.clone(),
                                    finalizado,
                                });
                                ultimo_reporte = Instant::now();
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Ok(None)) => break,
            Ok(Err(_)) => break,
        }
    }

    let estado = hijo.wait().await?;
    let diagnostico_stderr = tarea_stderr.await.unwrap_or_default();

    if cancelar.load(Ordering::SeqCst) {
        return Err(ErrorApp::Cancelado);
    }

    if !estado.success() {
        let resumen_err = diagnostico_stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("FFmpeg finalizó con un error desconocido.")
            .trim()
            .to_string();
        return Err(ErrorApp::ErrorFfmpeg(resumen_err));
    }

    if !ruta_tmp.exists() {
        return Err(ErrorApp::ErrorFfmpeg(
            "FFmpeg finalizó pero no generó el archivo de salida esperado.".to_string(),
        ));
    }

    let tamano_final_bytes = mover_temporal_a_destino(&ruta_tmp, destino)?;

    Ok(ResultadoConversion {
        ruta_salida: destino.to_path_buf(),
        tamano_final_bytes,
        duracion: inicio.elapsed(),
    })
}
