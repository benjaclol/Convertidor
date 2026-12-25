//! Gestor centralizado y secuencial de la cola de conversiones basado en Tokio `mpsc`.
//!
//! Características:
//! - Procesamiento estrictamente secuencial (una sola conversión activa a la vez).
//! - Receptivo a nuevos comandos (agregar, eliminar, cancelar, reintentar) incluso mientras
//!   una conversión larga está en curso.
//! - Cancelación real por tarea: termina procesos FFmpeg hijos, limpia temporales por RAII,
//!   marca la tarea como `Cancelado` y continúa con el siguiente trabajo pendiente.
//! - Verificación de espacio disponible en disco antes de iniciar cada trabajo.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::cola::tarea::{EstadoTarea, TareaConversion};
use crate::config::PoliticaSobrescritura;
use crate::conversiones::{audio, imagenes, pdf, video};
use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::archivo::{CategoriaArchivo, InfoArchivo, es_conversion_valida};
use crate::modelos::conversion::{
    OpcionesAudio, OpcionesConversion, OpcionesImagen, OpcionesPdf, OpcionesVideo, OperacionPdf,
    ResultadoConversion, TractoPdf, resumen_tractos_pdf,
};
use crate::servicios::archivos::{
    construir_ruta_salida, resolver_carpeta_destino, verificar_espacio_disponible,
};
use crate::servicios::temporales::EspacioTemporal;

/// Parámetros agrupados para iniciar el procesamiento de la cola (en `Box` para reducir el tamaño del enum).
#[derive(Debug)]
pub struct ParametrosInicioCola {
    pub carpeta_destino: Option<PathBuf>,
    pub politica: PoliticaSobrescritura,
    pub ruta_ffmpeg: Option<PathBuf>,
    pub opciones_imagen: Option<OpcionesImagen>,
    pub opciones_pdf: Option<OpcionesPdf>,
    pub opciones_audio: Option<OpcionesAudio>,
    pub opciones_video: Option<OpcionesVideo>,
}

/// Comandos enviados desde la interfaz o el ciclo de vida hacia el gestor de la cola.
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
    /// Actualiza el formato de salida de una tarea individual validando compatibilidad estricta.
    ActualizarFormatoTarea {
        id: u64,
        formato: String,
    },
    /// Actualiza los tractos/grupos personalizados para dividir un PDF individual.
    ActualizarTractosPdf {
        id: u64,
        tractos: Vec<TractoPdf>,
    },
    /// Actualiza el formato de salida de las tareas pendientes compatibles.
    ActualizarFormatoPendientes {
        categoria: CategoriaArchivo,
        formato: String,
    },
    /// Inicia el procesamiento secuencial de todas las tareas pendientes.
    IniciarProcesamiento(Box<ParametrosInicioCola>),
    /// Cancela únicamente la conversión activa y continúa con la siguiente pendiente.
    CancelarActual,
    /// Cancela la conversión activa y detiene el resto de la cola (p. ej. al salir de la app).
    CancelarTodo,
}

/// Eventos clave para notificaciones de escritorio (sin saturar en progreso intermedio).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventoNotificacion {
    TareaCompletada {
        nombre_archivo: String,
    },
    ColaFinalizada {
        completados: usize,
        errores: usize,
        cancelados: usize,
    },
    ErrorImportante {
        nombre_archivo: String,
        detalle: String,
    },
}

/// Instantánea del estado global de la cola enviada hacia la interfaz.
#[derive(Debug, Clone)]
pub struct InstantaneaCola {
    pub tareas: Vec<TareaConversion>,
    pub procesando: bool,
    pub mensaje_estado: String,
    pub aviso_alerta: Option<String>,
    pub evento_notificacion: Option<EventoNotificacion>,
}

/// Manejador clonable para enviar comandos al gestor en segundo plano.
#[derive(Clone)]
pub struct ControladorCola {
    tx_comandos: mpsc::UnboundedSender<ComandoCola>,
}

impl ControladorCola {
    /// Envía un comando asíncrono al gestor de la cola.
    pub fn enviar(&self, comando: ComandoCola) {
        let _ = self.tx_comandos.send(comando);
    }
}

struct ContextoEjecucion {
    carpeta_destino: Option<PathBuf>,
    politica: PoliticaSobrescritura,
    ruta_ffmpeg: Option<PathBuf>,
}

struct TareaEnEjecucion {
    indices: Vec<usize>,
    cancelar: Arc<AtomicBool>,
    inicio: Instant,
    handle: JoinHandle<ResultadoApp<ResultadoConversion>>,
}

struct ActualizacionProgreso {
    indice: usize,
    porcentaje: Option<f32>,
    mensaje: String,
}

/// Inicia el gestor de cola dentro del runtime de Tokio y devuelve su controlador
/// junto con el receptor de instantáneas para la interfaz.
pub fn iniciar_gestor_cola(
    handle_runtime: &tokio::runtime::Handle,
) -> (ControladorCola, mpsc::UnboundedReceiver<InstantaneaCola>) {
    let (tx_comandos, mut rx_comandos) = mpsc::unbounded_channel::<ComandoCola>();
    let (tx_eventos, rx_eventos) = mpsc::unbounded_channel::<InstantaneaCola>();
    let (tx_progreso, mut rx_progreso) = mpsc::unbounded_channel::<ActualizacionProgreso>();

    handle_runtime.spawn(async move {
        let mut tareas: Vec<TareaConversion> = Vec::new();
        let mut siguiente_id: u64 = 1;
        let mut cola_activa = false;
        let mut contexto: Option<ContextoEjecucion> = None;
        let mut ejecucion_actual: Option<TareaEnEjecucion> = None;
        let mut lote_completados = 0usize;
        let mut lote_errores = 0usize;
        let mut lote_cancelados = 0usize;

        loop {
            // Si la cola está activa y no hay ningún trabajo corriendo, lanzar el siguiente (1 a la vez).
            if cola_activa && ejecucion_actual.is_none() {
                if let Some(ref ctx) = contexto {
                    if let Some(nueva_ej) = lanzar_siguiente_trabajo(
                        &mut tareas,
                        ctx,
                        &tx_eventos,
                        &tx_progreso,
                    ) {
                        ejecucion_actual = Some(nueva_ej);
                    } else {
                        cola_activa = false;
                        contexto = None;
                        let notificacion = if lote_completados + lote_errores + lote_cancelados > 0
                        {
                            Some(EventoNotificacion::ColaFinalizada {
                                completados: lote_completados,
                                errores: lote_errores,
                                cancelados: lote_cancelados,
                            })
                        } else {
                            None
                        };
                        emitir(
                            &tx_eventos,
                            &tareas,
                            false,
                            "Procesamiento de la cola finalizado. ".to_string(),
                            None,
                            notificacion,
                        );
                        lote_completados = 0;
                        lote_errores = 0;
                        lote_cancelados = 0;
                    }
                }
            }

            if let Some(mut ej) = ejecucion_actual.take() {
                tokio::select! {
                    biased;

                    res_join = &mut ej.handle => {
                        let duracion_ms = ej.inicio.elapsed().as_millis() as u64;
                        let fue_cancelada = ej.cancelar.load(Ordering::SeqCst);
                        let resultado = res_join.unwrap_or_else(|e| {
                            Err(ErrorApp::ErrorConversion(format!(
                                "Error interno al ejecutar la tarea: {e}"
                            )))
                        });

                        let nombre_ref = ej
                            .indices
                            .first()
                            .and_then(|&i| tareas.get(i))
                            .map(|t| t.archivo.nombre.clone())
                            .unwrap_or_else(|| "archivo".to_string());

                        if fue_cancelada || matches!(resultado, Err(ErrorApp::Cancelado)) {
                            for &i in &ej.indices {
                                if let Some(t) = tareas.get_mut(i) {
                                    t.estado = EstadoTarea::Cancelado;
                                    t.progreso = Some(0.0);
                                    t.mensaje_error = Some("Operación cancelada por el usuario.".to_string());
                                }
                            }
                            lote_cancelados += ej.indices.len();
                            emitir(
                                &tx_eventos,
                                &tareas,
                                cola_activa,
                                format!("Conversión cancelada: {nombre_ref}."),
                                None,
                                None,
                            );
                        } else {
                            match resultado {
                                Ok(res) => {
                                    for &i in &ej.indices {
                                        if let Some(t) = tareas.get_mut(i) {
                                            t.estado = EstadoTarea::Completado;
                                            t.progreso = Some(1.0);
                                            t.ruta_salida = Some(res.ruta_salida.clone());
                                            t.tamano_salida_bytes = Some(res.tamano_final_bytes);
                                            t.duracion_ms = Some(duracion_ms);
                                            t.mensaje_error = None;
                                        }
                                    }
                                    lote_completados += ej.indices.len();
                                    let notificacion = Some(EventoNotificacion::TareaCompletada {
                                        nombre_archivo: nombre_ref.clone(),
                                    });
                                    emitir(
                                        &tx_eventos,
                                        &tareas,
                                        cola_activa,
                                        format!("Completado: {nombre_ref}."),
                                        None,
                                        notificacion,
                                    );
                                }
                                Err(err) => {
                                    let detalle = err.to_string();
                                    for &i in &ej.indices {
                                        if let Some(t) = tareas.get_mut(i) {
                                            t.estado = EstadoTarea::Error;
                                            t.progreso = Some(0.0);
                                            t.mensaje_error = Some(detalle.clone());
                                        }
                                    }
                                    lote_errores += ej.indices.len();
                                    let notificacion = Some(EventoNotificacion::ErrorImportante {
                                        nombre_archivo: nombre_ref.clone(),
                                        detalle,
                                    });
                                    emitir(
                                        &tx_eventos,
                                        &tareas,
                                        cola_activa,
                                        format!("Error al procesar {nombre_ref}. Continuando con la cola..."),
                                        None,
                                        notificacion,
                                    );
                                }
                            }
                        }
                    }

                    Some(prog) = rx_progreso.recv() => {
                        if let Some(t) = tareas.get_mut(prog.indice) {
                            if t.estado == EstadoTarea::Procesando {
                                t.progreso = prog.porcentaje;
                                emitir(&tx_eventos, &tareas, true, prog.mensaje, None, None);
                            }
                        }
                        ejecucion_actual = Some(ej);
                    }

                    maybe_cmd = rx_comandos.recv() => {
                        let Some(comando) = maybe_cmd else {
                            ej.cancelar.store(true, Ordering::SeqCst);
                            let _ = ej.handle.await;
                            break;
                        };
                        match comando {
                            ComandoCola::CancelarActual => {
                                ej.cancelar.store(true, Ordering::SeqCst);
                                emitir(
                                    &tx_eventos,
                                    &tareas,
                                    true,
                                    "Cancelando la conversión actual...".to_string(),
                                    None,
                                    None,
                                );
                            }
                            ComandoCola::CancelarTodo => {
                                ej.cancelar.store(true, Ordering::SeqCst);
                                cola_activa = false;
                                contexto = None;
                                emitir(
                                    &tx_eventos,
                                    &tareas,
                                    true,
                                    "Deteniendo la cola de conversiones...".to_string(),
                                    None,
                                    None,
                                );
                            }
                            otro => {
                                manejar_comando_inactivo(
                                    otro,
                                    &mut tareas,
                                    &mut siguiente_id,
                                    &mut cola_activa,
                                    &mut contexto,
                                    true,
                                    &tx_eventos,
                                );
                            }
                        }
                        ejecucion_actual = Some(ej);
                    }
                }
            } else {
                let Some(comando) = rx_comandos.recv().await else {
                    break;
                };
                match comando {
                    ComandoCola::CancelarActual | ComandoCola::CancelarTodo => {
                        cola_activa = false;
                        contexto = None;
                        emitir(
                            &tx_eventos,
                            &tareas,
                            false,
                            "No había ninguna conversión activa.".to_string(),
                            None,
                            None,
                        );
                    }
                    otro => {
                        manejar_comando_inactivo(
                            otro,
                            &mut tareas,
                            &mut siguiente_id,
                            &mut cola_activa,
                            &mut contexto,
                            false,
                            &tx_eventos,
                        );
                    }
                }
            }
        }
    });

    (ControladorCola { tx_comandos }, rx_eventos)
}

fn manejar_comando_inactivo(
    comando: ComandoCola,
    tareas: &mut Vec<TareaConversion>,
    siguiente_id: &mut u64,
    cola_activa: &mut bool,
    contexto: &mut Option<ContextoEjecucion>,
    procesando: bool,
    tx_eventos: &mpsc::UnboundedSender<InstantaneaCola>,
) {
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
                        let mut tarea = TareaConversion::nueva(*siguiente_id, info, opciones);
                        tarea.detalle_origen = detalle_origen;
                        tareas.push(tarea);
                        *siguiente_id += 1;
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

            emitir(
                tx_eventos,
                tareas,
                procesando,
                mensaje_estado,
                aviso_alerta,
                None,
            );
        }

        ComandoCola::EliminarTarea(id) => {
            tareas.retain(|t| t.id != id || !t.estado.puede_eliminarse());
            emitir(
                tx_eventos,
                tareas,
                procesando,
                "Cola actualizada.".to_string(),
                None,
                None,
            );
        }

        ComandoCola::LimpiarCola => {
            tareas.retain(|t| !t.estado.puede_eliminarse());
            emitir(
                tx_eventos,
                tareas,
                procesando,
                "Se limpiaron los trabajos inactivos de la cola.".to_string(),
                None,
                None,
            );
        }

        ComandoCola::ReintentarFallidas => {
            let mut reencoladas = 0usize;
            for tarea in tareas.iter_mut() {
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
            emitir(tx_eventos, tareas, procesando, msg, None, None);
        }

        ComandoCola::ActualizarFormatoTarea { id, formato } => {
            let mut aviso: Option<String> = None;
            let mut msg = "Cola actualizada.".to_string();

            if let Some(tarea) = tareas.iter_mut().find(|t| t.id == id) {
                if !tarea.estado.puede_eliminarse() {
                    aviso = Some("No se puede cambiar el formato mientras la tarea está en ejecución.".to_string());
                } else if !es_conversion_valida(&tarea.archivo.extension, &formato) {
                    aviso = Some(format!(
                        "No es posible convertir .{} hacia {}.",
                        tarea.archivo.extension, formato
                    ));
                } else {
                    let fmt_upper = formato.trim().to_ascii_uppercase();
                    match &mut tarea.opciones {
                        OpcionesConversion::Imagen(op) => op.formato_salida = fmt_upper.clone(),
                        OpcionesConversion::Pdf(op) => op.formato_salida = fmt_upper.clone(),
                        OpcionesConversion::Audio(op) => op.formato_salida = fmt_upper.clone(),
                        OpcionesConversion::Video(op) => op.formato_salida = fmt_upper.clone(),
                    }
                    if matches!(tarea.estado, EstadoTarea::Completado | EstadoTarea::Error | EstadoTarea::Cancelado) {
                        tarea.estado = EstadoTarea::Pendiente;
                        tarea.progreso = Some(0.0);
                        tarea.mensaje_error = None;
                    }
                    msg = format!("{} → {fmt_upper}", tarea.archivo.nombre);
                }
            }
            emitir(tx_eventos, tareas, procesando, msg, aviso, None);
        }

        ComandoCola::ActualizarTractosPdf { id, tractos } => {
            let mut msg = "Configuración de división PDF actualizada.".to_string();
            if let Some(tarea) = tareas.iter_mut().find(|t| t.id == id) {
                if let OpcionesConversion::Pdf(ref mut op_pdf) = tarea.opciones {
                    op_pdf.operacion = OperacionPdf::Dividir;
                    op_pdf.formato_salida = "PDF".to_string();
                    op_pdf.tractos = tractos;
                    if matches!(
                        tarea.estado,
                        EstadoTarea::Completado | EstadoTarea::Error | EstadoTarea::Cancelado
                    ) {
                        tarea.estado = EstadoTarea::Pendiente;
                        tarea.progreso = Some(0.0);
                        tarea.mensaje_error = None;
                    }
                    let resumen = resumen_tractos_pdf(&op_pdf.tractos);
                    msg = if resumen.is_empty() {
                        format!("{}: dividir en 1 archivo por página.", tarea.archivo.nombre)
                    } else {
                        format!("{}: {resumen}", tarea.archivo.nombre)
                    };
                }
            }
            emitir(tx_eventos, tareas, procesando, msg, None, None);
        }

        ComandoCola::ActualizarFormatoPendientes { categoria, formato } => {
            for tarea in tareas.iter_mut() {
                if tarea.estado == EstadoTarea::Pendiente && tarea.archivo.categoria == categoria {
                    match &mut tarea.opciones {
                        OpcionesConversion::Imagen(op) => op.formato_salida = formato.clone(),
                        OpcionesConversion::Pdf(op) => op.formato_salida = formato.clone(),
                        OpcionesConversion::Audio(op) => op.formato_salida = formato.clone(),
                        OpcionesConversion::Video(op) => op.formato_salida = formato.clone(),
                    }
                }
            }
            emitir(
                tx_eventos,
                tareas,
                procesando,
                format!("Formato de salida actualizado a {formato}."),
                None,
                None,
            );
        }

        ComandoCola::IniciarProcesamiento(params) => {
            let ParametrosInicioCola {
                carpeta_destino,
                politica,
                ruta_ffmpeg,
                opciones_imagen,
                opciones_pdf,
                opciones_audio,
                opciones_video,
            } = *params;
            if let Some(op_img) = opciones_imagen {
                for tarea in tareas.iter_mut() {
                    if tarea.estado == EstadoTarea::Pendiente
                        && tarea.archivo.categoria == CategoriaArchivo::Imagen
                    {
                        let formato_actual = tarea.opciones.formato_salida().to_string();
                        let mut fusion = op_img.clone();
                        fusion.formato_salida = formato_actual;
                        tarea.opciones = OpcionesConversion::Imagen(fusion);
                    }
                }
            }
            if let Some(op_pdf) = opciones_pdf {
                for tarea in tareas.iter_mut() {
                    if tarea.estado == EstadoTarea::Pendiente
                        && tarea.archivo.categoria == CategoriaArchivo::Pdf
                    {
                        let formato_actual = tarea.opciones.formato_salida().to_string();
                        let tractos_actuales = match &tarea.opciones {
                            OpcionesConversion::Pdf(prev) => prev.tractos.clone(),
                            _ => Vec::new(),
                        };
                        let mut fusion = op_pdf.clone();
                        fusion.formato_salida = formato_actual;
                        fusion.tractos = tractos_actuales;
                        tarea.opciones = OpcionesConversion::Pdf(fusion);
                    }
                }
            }
            if let Some(op_audio) = opciones_audio {
                for tarea in tareas.iter_mut() {
                    if tarea.estado == EstadoTarea::Pendiente
                        && tarea.archivo.categoria == CategoriaArchivo::Audio
                    {
                        let formato_actual = tarea.opciones.formato_salida().to_string();
                        let mut fusion = op_audio.clone();
                        fusion.formato_salida = formato_actual;
                        tarea.opciones = OpcionesConversion::Audio(fusion);
                    }
                }
            }
            if let Some(op_video) = opciones_video {
                for tarea in tareas.iter_mut() {
                    if tarea.estado == EstadoTarea::Pendiente
                        && tarea.archivo.categoria == CategoriaArchivo::Video
                    {
                        let formato_actual = tarea.opciones.formato_salida().to_string();
                        let mut fusion = op_video.clone();
                        fusion.formato_salida = formato_actual;
                        tarea.opciones = OpcionesConversion::Video(fusion);
                    }
                }
            }

            let hay_pendientes = tareas.iter().any(|t| t.estado == EstadoTarea::Pendiente);
            if !hay_pendientes {
                emitir(
                    tx_eventos,
                    tareas,
                    procesando,
                    "No hay archivos pendientes en la cola.".to_string(),
                    None,
                    None,
                );
                return;
            }

            *contexto = Some(ContextoEjecucion {
                carpeta_destino,
                politica,
                ruta_ffmpeg,
            });
            *cola_activa = true;
        }

        ComandoCola::CancelarActual | ComandoCola::CancelarTodo => {}
    }
}

fn lanzar_siguiente_trabajo(
    tareas: &mut [TareaConversion],
    ctx: &ContextoEjecucion,
    tx_eventos: &mpsc::UnboundedSender<InstantaneaCola>,
    tx_progreso: &mpsc::UnboundedSender<ActualizacionProgreso>,
) -> Option<TareaEnEjecucion> {
    let idx = tareas
        .iter()
        .position(|t| t.estado == EstadoTarea::Pendiente)?;

    // Caso especial: si la siguiente tarea es PDF con OperacionPdf::Unir y hay >= 2 PDFs pendientes.
    if let OpcionesConversion::Pdf(ref op_pdf) = tareas[idx].opciones {
        if op_pdf.operacion == OperacionPdf::Unir {
            let indices_pdf: Vec<usize> = tareas
                .iter()
                .enumerate()
                .filter_map(|(i, t)| {
                    (t.estado == EstadoTarea::Pendiente
                        && matches!(
                            t.opciones,
                            OpcionesConversion::Pdf(OpcionesPdf {
                                operacion: OperacionPdf::Unir,
                                ..
                            })
                        ))
                    .then_some(i)
                })
                .collect();

            if indices_pdf.len() >= 2 {
                let rutas_pdf: Vec<PathBuf> = indices_pdf
                    .iter()
                    .map(|&i| tareas[i].archivo.ruta.clone())
                    .collect();
                let bytes_estimados: u64 = indices_pdf
                    .iter()
                    .map(|&i| tareas[i].archivo.tamano_bytes)
                    .sum();
                for &i in &indices_pdf {
                    tareas[i].estado = EstadoTarea::Procesando;
                    tareas[i].progreso = None;
                    tareas[i].mensaje_error = None;
                }
                emitir(
                    tx_eventos,
                    tareas,
                    true,
                    format!("Uniendo {} documentos PDF...", indices_pdf.len()),
                    None,
                    None,
                );

                let carpeta_clon = ctx.carpeta_destino.clone();
                let politica = ctx.politica;
                let cancelar = Arc::new(AtomicBool::new(false));
                let handle = tokio::spawn(async move {
                    tokio::task::spawn_blocking(move || {
                        let primero = &rutas_pdf[0];
                        let dir = resolver_carpeta_destino(primero, carpeta_clon.as_deref())?;
                        verificar_espacio_disponible(&dir, bytes_estimados)?;
                        let ruta_salida = construir_ruta_salida(
                            primero,
                            carpeta_clon.as_deref(),
                            "pdf",
                            politica,
                        )?;
                        pdf::unir_pdfs(&rutas_pdf, &ruta_salida)
                    })
                    .await
                    .unwrap_or_else(|e| {
                        Err(ErrorApp::ErrorConversion(format!(
                            "Error interno al unir PDFs: {e}"
                        )))
                    })
                });

                return Some(TareaEnEjecucion {
                    indices: indices_pdf,
                    cancelar,
                    inicio: Instant::now(),
                    handle,
                });
            }
        }
    }

    tareas[idx].estado = EstadoTarea::Preparando;
    tareas[idx].progreso = None;
    tareas[idx].mensaje_error = None;
    let nombre_actual = tareas[idx].archivo.nombre.clone();
    emitir(
        tx_eventos,
        tareas,
        true,
        format!("Preparando {nombre_actual}..."),
        None,
        None,
    );

    tareas[idx].estado = EstadoTarea::Procesando;
    emitir(
        tx_eventos,
        tareas,
        true,
        format!("Procesando {nombre_actual}..."),
        None,
        None,
    );

    let ruta_origen = tareas[idx].archivo.ruta.clone();
    let tamano_origen = tareas[idx].archivo.tamano_bytes;
    let opciones = tareas[idx].opciones.clone();
    let formato_salida = opciones.formato_salida().to_string();
    let carpeta_clon = ctx.carpeta_destino.clone();
    let politica = ctx.politica;
    let ruta_ffmpeg = ctx.ruta_ffmpeg.clone();
    let cancelar = Arc::new(AtomicBool::new(false));
    let cancelar_clon = Arc::clone(&cancelar);
    let tx_prog = tx_progreso.clone();

    let handle = tokio::spawn(async move {
        let dir_destino = resolver_carpeta_destino(&ruta_origen, carpeta_clon.as_deref())?;
        verificar_espacio_disponible(&dir_destino, tamano_origen.max(1024))?;
        let ruta_salida = construir_ruta_salida(
            &ruta_origen,
            carpeta_clon.as_deref(),
            &formato_salida,
            politica,
        )?;

        match opciones {
            OpcionesConversion::Imagen(op) => tokio::task::spawn_blocking(move || {
                let _temporal = EspacioTemporal::nuevo("tarea_img")?;
                imagenes::convertir_imagen(&ruta_origen, &ruta_salida, &op)
            })
            .await
            .unwrap_or_else(|e| {
                Err(ErrorApp::ErrorConversion(format!(
                    "Error interno al convertir imagen: {e}"
                )))
            }),
            OpcionesConversion::Pdf(op) => tokio::task::spawn_blocking(move || {
                let _temporal = EspacioTemporal::nuevo("tarea_pdf")?;
                pdf::procesar_pdf(&ruta_origen, &ruta_salida, &op)
            })
            .await
            .unwrap_or_else(|e| {
                Err(ErrorApp::ErrorConversion(format!(
                    "Error interno al procesar PDF: {e}"
                )))
            }),
            OpcionesConversion::Audio(op) => {
                audio::convertir_audio_async(
                    &ruta_origen,
                    &ruta_salida,
                    &op,
                    ruta_ffmpeg.as_deref(),
                    cancelar_clon,
                    |prog| {
                        let detalle_vel = prog
                            .velocidad
                            .as_deref()
                            .map(|v| format!(" ({v})"))
                            .unwrap_or_default();
                        let pct_txt = prog
                            .porcentaje
                            .map(|p| format!(" {:.0}%", p * 100.0))
                            .unwrap_or_default();
                        let _ = tx_prog.send(ActualizacionProgreso {
                            indice: idx,
                            porcentaje: prog.porcentaje,
                            mensaje: format!("Procesando {nombre_actual}{pct_txt}{detalle_vel}"),
                        });
                    },
                )
                .await
            }
            OpcionesConversion::Video(op) => {
                video::convertir_video_async(
                    &ruta_origen,
                    &ruta_salida,
                    &op,
                    ruta_ffmpeg.as_deref(),
                    cancelar_clon,
                    |prog| {
                        let detalle_vel = prog
                            .velocidad
                            .as_deref()
                            .map(|v| format!(" ({v})"))
                            .unwrap_or_default();
                        let pct_txt = prog
                            .porcentaje
                            .map(|p| format!(" {:.0}%", p * 100.0))
                            .unwrap_or_default();
                        let _ = tx_prog.send(ActualizacionProgreso {
                            indice: idx,
                            porcentaje: prog.porcentaje,
                            mensaje: format!("Procesando {nombre_actual}{pct_txt}{detalle_vel}"),
                        });
                    },
                )
                .await
            }
        }
    });

    Some(TareaEnEjecucion {
        indices: vec![idx],
        cancelar,
        inicio: Instant::now(),
        handle,
    })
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
    evento_notificacion: Option<EventoNotificacion>,
) {
    let _ = tx.send(InstantaneaCola {
        tareas: tareas.to_vec(),
        procesando,
        mensaje_estado,
        aviso_alerta,
        evento_notificacion,
    });
}
