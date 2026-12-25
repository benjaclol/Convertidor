//! Gestor secuencial de la cola de conversiones basado en Tokio `mpsc`.
//!
//! Procesa una única tarea a la vez en segundo plano y notifica el estado
//! actualizado a la interfaz mediante canales asíncronos.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use tokio::sync::mpsc;

use crate::cola::tarea::{EstadoTarea, TareaConversion};
use crate::config::PoliticaSobrescritura;
use crate::conversiones::{audio, imagenes, pdf, video};
use crate::error::ErrorApp;
use crate::modelos::archivo::{CategoriaArchivo, InfoArchivo};
use crate::modelos::conversion::{
    OpcionesAudio, OpcionesConversion, OpcionesImagen, OpcionesPdf, OpcionesVideo, OperacionPdf,
};
use crate::servicios::archivos::construir_ruta_salida;
use crate::servicios::temporales::EspacioTemporal;

/// Comandos enviados desde la interfaz hacia el gestor de la cola.
#[derive(Debug)]
pub enum ComandoCola {
    /// Valida y agrega una o varias rutas a la cola.
    AgregarArchivos {
        rutas: Vec<PathBuf>,
        formato_preferido: Option<String>,
    },
    /// Elimina una tarea que no esté ejecutándose actualmente.
    EliminarTarea(u64),
    /// Limpia todas las tareas que no estén en ejecución.
    LimpiarCola,
    /// Vuelve a poner en estado `Pendiente` las tareas fallidas o canceladas.
    ReintentarFallidas,
    /// Inicia el procesamiento secuencial de todas las tareas pendientes.
    IniciarProcesamiento {
        carpeta_destino: Option<PathBuf>,
        politica: PoliticaSobrescritura,
        ruta_ffmpeg: Option<PathBuf>,
        opciones_imagen: Option<OpcionesImagen>,
        opciones_pdf: Option<OpcionesPdf>,
        opciones_audio: Option<OpcionesAudio>,
        opciones_video: Option<OpcionesVideo>,
    },
    /// Actualiza el formato de salida de las tareas pendientes compatibles.
    ActualizarFormatoPendientes {
        categoria: CategoriaArchivo,
        formato: String,
    },
    /// Solicita la cancelación de la tarea activa y detiene la cola actual.
    CancelarActual,
}

/// Instantánea del estado global de la cola enviada hacia la interfaz.
#[derive(Debug, Clone)]
pub struct InstantaneaCola {
    pub tareas: Vec<TareaConversion>,
    pub procesando: bool,
    pub mensaje_estado: String,
    pub aviso_alerta: Option<String>,
}

/// Manejador que permite a la UI comunicarse con el gestor en segundo plano.
#[derive(Clone)]
pub struct ControladorCola {
    tx_comandos: mpsc::UnboundedSender<ComandoCola>,
    cancelacion_solicitada: Arc<AtomicBool>,
}

impl ControladorCola {
    /// Envía un comando asíncrono al gestor de la cola.
    pub fn enviar(&self, comando: ComandoCola) {
        if matches!(comando, ComandoCola::CancelarActual) {
            self.cancelacion_solicitada.store(true, Ordering::SeqCst);
        }
        let _ = self.tx_comandos.send(comando);
    }
}

/// Inicia el gestor de cola dentro del runtime de Tokio y devuelve su controlador
/// junto con el receptor de instantáneas para la interfaz.
pub fn iniciar_gestor_cola(
    handle_runtime: &tokio::runtime::Handle,
) -> (ControladorCola, mpsc::UnboundedReceiver<InstantaneaCola>) {
    let (tx_comandos, mut rx_comandos) = mpsc::unbounded_channel::<ComandoCola>();
    let (tx_eventos, rx_eventos) = mpsc::unbounded_channel::<InstantaneaCola>();
    let cancelacion_solicitada = Arc::new(AtomicBool::new(false));
    let cancelacion_worker = Arc::clone(&cancelacion_solicitada);

    handle_runtime.spawn(async move {
        let mut tareas: Vec<TareaConversion> = Vec::new();
        let mut siguiente_id: u64 = 1;

        while let Some(comando) = rx_comandos.recv().await {
            match comando {
                ComandoCola::AgregarArchivos {
                    rutas,
                    formato_preferido,
                } => {
                    let mut agregados = 0usize;
                    let mut rechazados: Vec<String> = Vec::new();

                    for ruta in rutas {
                        match InfoArchivo::desde_ruta(&ruta) {
                            Ok(info) => {
                                let formato = formato_preferido
                                    .as_deref()
                                    .filter(|f| {
                                        info.categoria
                                            .formatos_salida()
                                            .iter()
                                            .any(|s| s.eq_ignore_ascii_case(f))
                                    })
                                    .map(str::to_uppercase)
                                    .unwrap_or_else(|| {
                                        info.categoria.formato_predeterminado(&info.extension)
                                    });

                                let opciones = crear_opciones_iniciales(info.categoria, formato);
                                let detalle_origen = if info.categoria == CategoriaArchivo::Imagen {
                                    imagenes::obtener_info_imagen(&info.ruta)
                                        .ok()
                                        .map(|m| format!("{} × {} px", m.ancho, m.alto))
                                } else {
                                    None
                                };
                                let mut tarea =
                                    TareaConversion::nueva(siguiente_id, info, opciones);
                                tarea.detalle_origen = detalle_origen;
                                tareas.push(tarea);
                                siguiente_id += 1;
                                agregados += 1;
                            }
                            Err(motivo) => rechazados.push(motivo),
                        }
                    }

                    let mensaje_estado = if agregados > 0 {
                        format!(
                            "Se {} {} archivo(s) a la cola.",
                            if agregados == 1 { "agregó" } else { "agregaron" },
                            agregados
                        )
                    } else {
                        "No se agregó ningún archivo compatible.".to_string()
                    };

                    let aviso_alerta = if rechazados.is_empty() {
                        None
                    } else {
                        Some(format!(
                            "Se omitieron {} archivo(s) no compatibles o inaccesibles: {}",
                            rechazados.len(),
                            rechazados[0]
                        ))
                    };

                    emitir(&tx_eventos, &tareas, false, mensaje_estado, aviso_alerta);
                }

                ComandoCola::EliminarTarea(id) => {
                    tareas.retain(|t| t.id != id || !t.estado.puede_eliminarse());
                    emitir(
                        &tx_eventos,
                        &tareas,
                        false,
                        "Cola actualizada.".to_string(),
                        None,
                    );
                }

                ComandoCola::LimpiarCola => {
                    tareas.retain(|t| !t.estado.puede_eliminarse());
                    emitir(
                        &tx_eventos,
                        &tareas,
                        false,
                        "Se limpiaron los trabajos inactivos de la cola.".to_string(),
                        None,
                    );
                }

                ComandoCola::ReintentarFallidas => {
                    let mut reencoladas = 0usize;
                    for tarea in &mut tareas {
                        if matches!(tarea.estado, EstadoTarea::Error | EstadoTarea::Cancelado) {
                            tarea.estado = EstadoTarea::Pendiente;
                            tarea.progreso = Some(0.0);
                            tarea.mensaje_error = None;
                            reencoladas += 1;
                        }
                    }

                    let msg = if reencoladas > 0 {
                        format!("Se reencolaron {reencoladas} trabajo(s) para reintentar.")
                    } else {
                        "No hay trabajos fallidos o cancelados para reintentar.".to_string()
                    };
                    emitir(&tx_eventos, &tareas, false, msg, None);
                }

                ComandoCola::CancelarActual => {
                    cancelacion_worker.store(false, Ordering::SeqCst);
                    emitir(
                        &tx_eventos,
                        &tareas,
                        false,
                        "No había ninguna conversión activa.".to_string(),
                        None,
                    );
                }

                ComandoCola::ActualizarFormatoPendientes { categoria, formato } => {
                    for tarea in &mut tareas {
                        if tarea.estado == EstadoTarea::Pendiente
                            && tarea.archivo.categoria == categoria
                        {
                            match &mut tarea.opciones {
                                OpcionesConversion::Imagen(op) => {
                                    op.formato_salida = formato.clone();
                                }
                                OpcionesConversion::Pdf(op) => {
                                    op.formato_salida = formato.clone();
                                }
                                OpcionesConversion::Audio(op) => {
                                    op.formato_salida = formato.clone();
                                }
                                OpcionesConversion::Video(op) => {
                                    op.formato_salida = formato.clone();
                                }
                            }
                        }
                    }
                    emitir(
                        &tx_eventos,
                        &tareas,
                        false,
                        format!("Formato de salida actualizado a {formato}."),
                        None,
                    );
                }

                ComandoCola::IniciarProcesamiento {
                    carpeta_destino,
                    politica,
                    ruta_ffmpeg,
                    opciones_imagen,
                    opciones_pdf,
                    opciones_audio,
                    opciones_video,
                } => {
                    cancelacion_worker.store(false, Ordering::SeqCst);

                    if let Some(op_img) = opciones_imagen {
                        for tarea in &mut tareas {
                            if tarea.estado == EstadoTarea::Pendiente
                                && tarea.archivo.categoria == CategoriaArchivo::Imagen
                            {
                                tarea.opciones = OpcionesConversion::Imagen(op_img.clone());
                            }
                        }
                    }

                    if let Some(ref op_pdf) = opciones_pdf {
                        for tarea in &mut tareas {
                            if tarea.estado == EstadoTarea::Pendiente
                                && tarea.archivo.categoria == CategoriaArchivo::Pdf
                            {
                                tarea.opciones = OpcionesConversion::Pdf(op_pdf.clone());
                            }
                        }
                    }

                    if let Some(ref op_audio) = opciones_audio {
                        for tarea in &mut tareas {
                            if tarea.estado == EstadoTarea::Pendiente
                                && tarea.archivo.categoria == CategoriaArchivo::Audio
                            {
                                tarea.opciones = OpcionesConversion::Audio(op_audio.clone());
                            }
                        }
                    }

                    if let Some(ref op_video) = opciones_video {
                        for tarea in &mut tareas {
                            if tarea.estado == EstadoTarea::Pendiente
                                && tarea.archivo.categoria == CategoriaArchivo::Video
                            {
                                tarea.opciones = OpcionesConversion::Video(op_video.clone());
                            }
                        }
                    }

                    // Caso especial: unir varios PDFs pendientes en un único documento.
                    if let Some(ref op_pdf) = opciones_pdf {
                        if op_pdf.operacion == OperacionPdf::Unir {
                            let indices_pdf: Vec<usize> = tareas
                                .iter()
                                .enumerate()
                                .filter_map(|(i, t)| {
                                    (t.estado == EstadoTarea::Pendiente
                                        && t.archivo.categoria == CategoriaArchivo::Pdf)
                                        .then_some(i)
                                })
                                .collect();

                            if indices_pdf.len() >= 2 {
                                for &i in &indices_pdf {
                                    tareas[i].estado = EstadoTarea::Procesando;
                                    tareas[i].progreso = None;
                                    tareas[i].mensaje_error = None;
                                }
                                emitir(
                                    &tx_eventos,
                                    &tareas,
                                    true,
                                    format!("Uniendo {} documentos PDF...", indices_pdf.len()),
                                    None,
                                );

                                let rutas_pdf: Vec<PathBuf> = indices_pdf
                                    .iter()
                                    .map(|&i| tareas[i].archivo.ruta.clone())
                                    .collect();
                                let carpeta_clon = carpeta_destino.clone();
                                let inicio_union = Instant::now();

                                let res_union = tokio::task::spawn_blocking(move || {
                                    let primero = &rutas_pdf[0];
                                    let ruta_salida = construir_ruta_salida(
                                        primero,
                                        carpeta_clon.as_deref(),
                                        "pdf",
                                        politica,
                                    )?;
                                    pdf::unir_pdfs(&rutas_pdf, &ruta_salida)
                                })
                                .await;

                                let dur_ms = inicio_union.elapsed().as_millis() as u64;
                                match res_union {
                                    Ok(Ok(res)) => {
                                        for &i in &indices_pdf {
                                            tareas[i].estado = EstadoTarea::Completado;
                                            tareas[i].progreso = Some(1.0);
                                            tareas[i].ruta_salida = Some(res.ruta_salida.clone());
                                            tareas[i].tamano_salida_bytes =
                                                Some(res.tamano_final_bytes);
                                            tareas[i].duracion_ms = Some(dur_ms);
                                        }
                                    }
                                    Ok(Err(err)) => {
                                        for &i in &indices_pdf {
                                            tareas[i].estado = EstadoTarea::Error;
                                            tareas[i].progreso = Some(0.0);
                                            tareas[i].mensaje_error = Some(err.to_string());
                                        }
                                    }
                                    Err(join_err) => {
                                        for &i in &indices_pdf {
                                            tareas[i].estado = EstadoTarea::Error;
                                            tareas[i].progreso = Some(0.0);
                                            tareas[i].mensaje_error = Some(format!(
                                                "Error interno al unir PDFs: {join_err}"
                                            ));
                                        }
                                    }
                                }
                                emitir(
                                    &tx_eventos,
                                    &tareas,
                                    true,
                                    "Unión de documentos PDF finalizada.".to_string(),
                                    None,
                                );
                            }
                        }
                    }

                    let indices_pendientes: Vec<usize> = tareas
                        .iter()
                        .enumerate()
                        .filter_map(|(idx, t)| {
                            (t.estado == EstadoTarea::Pendiente).then_some(idx)
                        })
                        .collect();

                    if indices_pendientes.is_empty() {
                        emitir(
                            &tx_eventos,
                            &tareas,
                            false,
                            "No hay archivos pendientes en la cola.".to_string(),
                            None,
                        );
                        continue;
                    }

                    for idx in indices_pendientes {
                        if cancelacion_worker.load(Ordering::SeqCst) {
                            tareas[idx].estado = EstadoTarea::Cancelado;
                            tareas[idx].progreso = Some(0.0);
                            tareas[idx].mensaje_error =
                                Some("Cancelado por el usuario.".to_string());
                            continue;
                        }

                        tareas[idx].estado = EstadoTarea::Preparando;
                        tareas[idx].progreso = None;
                        tareas[idx].mensaje_error = None;
                        emitir(
                            &tx_eventos,
                            &tareas,
                            true,
                            format!("Preparando {}...", tareas[idx].archivo.nombre),
                            None,
                        );

                        let ruta_origen = tareas[idx].archivo.ruta.clone();
                        let opciones = tareas[idx].opciones.clone();
                        let formato_salida = opciones.formato_salida().to_string();
                        let carpeta_clon = carpeta_destino.clone();

                        tareas[idx].estado = EstadoTarea::Procesando;
                        emitir(
                            &tx_eventos,
                            &tareas,
                            true,
                            format!("Procesando {}...", tareas[idx].archivo.nombre),
                            None,
                        );

                        let inicio = Instant::now();
                        let resultado = match &opciones {
                            OpcionesConversion::Imagen(op) => {
                                let op_clon = op.clone();
                                tokio::task::spawn_blocking(move || {
                                    let _temporal = EspacioTemporal::nuevo("tarea")?;
                                    let ruta_salida = construir_ruta_salida(
                                        &ruta_origen,
                                        carpeta_clon.as_deref(),
                                        &formato_salida,
                                        politica,
                                    )?;
                                    imagenes::convertir_imagen(&ruta_origen, &ruta_salida, &op_clon)
                                })
                                .await
                                .unwrap_or_else(|e| {
                                    Err(ErrorApp::ErrorConversion(format!(
                                        "Error interno al ejecutar la tarea: {e}"
                                    )))
                                })
                            }
                            OpcionesConversion::Pdf(op) => {
                                let op_clon = op.clone();
                                tokio::task::spawn_blocking(move || {
                                    let _temporal = EspacioTemporal::nuevo("tarea")?;
                                    let ruta_salida = construir_ruta_salida(
                                        &ruta_origen,
                                        carpeta_clon.as_deref(),
                                        &formato_salida,
                                        politica,
                                    )?;
                                    pdf::procesar_pdf(&ruta_origen, &ruta_salida, &op_clon)
                                })
                                .await
                                .unwrap_or_else(|e| {
                                    Err(ErrorApp::ErrorConversion(format!(
                                        "Error interno al ejecutar la tarea: {e}"
                                    )))
                                })
                            }
                            OpcionesConversion::Audio(op) => {
                                let ruta_salida_res = construir_ruta_salida(
                                    &ruta_origen,
                                    carpeta_clon.as_deref(),
                                    &formato_salida,
                                    politica,
                                );
                                match ruta_salida_res {
                                    Ok(ruta_salida) => {
                                        let nombre_actual = tareas[idx].archivo.nombre.clone();
                                        let tx_prog = tx_eventos.clone();
                                        let tareas_ref = &mut tareas;
                                        audio::convertir_audio_async(
                                            &ruta_origen,
                                            &ruta_salida,
                                            op,
                                            ruta_ffmpeg.as_deref(),
                                            Arc::clone(&cancelacion_worker),
                                            |prog| {
                                                tareas_ref[idx].progreso = prog.porcentaje;
                                                let detalle_vel = prog
                                                    .velocidad
                                                    .as_deref()
                                                    .map(|v| format!(" ({v})"))
                                                    .unwrap_or_default();
                                                let pct_txt = prog
                                                    .porcentaje
                                                    .map(|p| format!(" {:.0}%", p * 100.0))
                                                    .unwrap_or_default();
                                                emitir(
                                                    &tx_prog,
                                                    tareas_ref,
                                                    true,
                                                    format!(
                                                        "Procesando {nombre_actual}{pct_txt}{detalle_vel}"
                                                    ),
                                                    None,
                                                );
                                            },
                                        )
                                        .await
                                    }
                                    Err(err) => Err(err),
                                }
                            }
                            OpcionesConversion::Video(op) => {
                                let ruta_salida_res = construir_ruta_salida(
                                    &ruta_origen,
                                    carpeta_clon.as_deref(),
                                    &formato_salida,
                                    politica,
                                );
                                match ruta_salida_res {
                                    Ok(ruta_salida) => {
                                        let nombre_actual = tareas[idx].archivo.nombre.clone();
                                        let tx_prog = tx_eventos.clone();
                                        let tareas_ref = &mut tareas;
                                        video::convertir_video_async(
                                            &ruta_origen,
                                            &ruta_salida,
                                            op,
                                            ruta_ffmpeg.as_deref(),
                                            Arc::clone(&cancelacion_worker),
                                            |prog| {
                                                tareas_ref[idx].progreso = prog.porcentaje;
                                                let detalle_vel = prog
                                                    .velocidad
                                                    .as_deref()
                                                    .map(|v| format!(" ({v})"))
                                                    .unwrap_or_default();
                                                let pct_txt = prog
                                                    .porcentaje
                                                    .map(|p| format!(" {:.0}%", p * 100.0))
                                                    .unwrap_or_default();
                                                emitir(
                                                    &tx_prog,
                                                    tareas_ref,
                                                    true,
                                                    format!(
                                                        "Procesando {nombre_actual}{pct_txt}{detalle_vel}"
                                                    ),
                                                    None,
                                                );
                                            },
                                        )
                                        .await
                                    }
                                    Err(err) => Err(err),
                                }
                            }
                        };

                        let duracion_ms = inicio.elapsed().as_millis() as u64;

                        if cancelacion_worker.load(Ordering::SeqCst) {
                            tareas[idx].estado = EstadoTarea::Cancelado;
                            tareas[idx].progreso = Some(0.0);
                            tareas[idx].mensaje_error =
                                Some("Cancelado por el usuario.".to_string());
                        } else {
                            match resultado {
                                Ok(res) => {
                                    tareas[idx].estado = EstadoTarea::Completado;
                                    tareas[idx].progreso = Some(1.0);
                                    tareas[idx].ruta_salida = Some(res.ruta_salida);
                                    tareas[idx].tamano_salida_bytes = Some(res.tamano_final_bytes);
                                    tareas[idx].duracion_ms = Some(duracion_ms);
                                }
                                Err(ErrorApp::Cancelado) => {
                                    tareas[idx].estado = EstadoTarea::Cancelado;
                                    tareas[idx].progreso = Some(0.0);
                                    tareas[idx].mensaje_error =
                                        Some("Operación cancelada por el usuario.".to_string());
                                }
                                Err(err) => {
                                    tareas[idx].estado = EstadoTarea::Error;
                                    tareas[idx].progreso = Some(0.0);
                                    tareas[idx].mensaje_error = Some(err.to_string());
                                }
                            }
                        }

                        emitir(
                            &tx_eventos,
                            &tareas,
                            true,
                            format!("Finalizado intento sobre {}.", tareas[idx].archivo.nombre),
                            None,
                        );
                    }

                    cancelacion_worker.store(false, Ordering::SeqCst);
                    emitir(
                        &tx_eventos,
                        &tareas,
                        false,
                        "Procesamiento de la cola finalizado.".to_string(),
                        None,
                    );
                }
            }
        }
    });

    (
        ControladorCola {
            tx_comandos,
            cancelacion_solicitada,
        },
        rx_eventos,
    )
}

fn crear_opciones_iniciales(
    categoria: CategoriaArchivo,
    formato_salida: String,
) -> OpcionesConversion {
    match categoria {
        CategoriaArchivo::Imagen => OpcionesConversion::Imagen(OpcionesImagen {
            formato_salida,
            ..Default::default()
        }),
        CategoriaArchivo::Pdf => OpcionesConversion::Pdf(OpcionesPdf {
            formato_salida,
            ..Default::default()
        }),
        CategoriaArchivo::Audio => OpcionesConversion::Audio(OpcionesAudio {
            formato_salida,
            ..Default::default()
        }),
        CategoriaArchivo::Video => OpcionesConversion::Video(OpcionesVideo {
            formato_salida,
            ..Default::default()
        }),
    }
}

fn emitir(
    tx: &mpsc::UnboundedSender<InstantaneaCola>,
    tareas: &[TareaConversion],
    procesando: bool,
    mensaje_estado: String,
    aviso_alerta: Option<String>,
) {
    let _ = tx.send(InstantaneaCola {
        tareas: tareas.to_vec(),
        procesando,
        mensaje_estado,
        aviso_alerta,
    });
}
