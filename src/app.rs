//! Inicialización y coordinación entre la interfaz Slint, el runtime Tokio,
//! el gestor secuencial de la cola y la integración nativa con Windows.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{
    CloseRequestResponse, ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel,
};

use crate::cola::gestor::{ComandoCola, InstantaneaCola, ParametrosInicioCola, iniciar_gestor_cola};
use crate::cola::tarea::{EstadoTarea, TareaConversion};
use crate::config::{ComportamientoCierre, ConfiguracionApp};
use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::archivo::{
    CategoriaArchivo, es_formato_audio, es_formato_video, formatear_tamano,
};
use crate::modelos::conversion::{
    OpcionesAudio, OpcionesImagen, OpcionesPdf, OpcionesVideo, OperacionPdf,
};
use crate::servicios::archivos::{abrir_en_explorador, listar_archivos_de_carpeta};
use crate::servicios::notificaciones::notificar_evento;
use crate::windows::atajos::GestorAtajos;
use crate::windows::bandeja::{AccionBandeja, BandejaSistema};

slint::include_modules!();

#[derive(Default)]
struct EstadoVista {
    ultima_instantanea: Option<InstantaneaCola>,
    /// 0 = Todos, 1 = Imágenes, 2 = PDF, 3 = Audio, 4 = Video
    filtro_categoria: i32,
    tarea_seleccionada_id: Option<u64>,
}

/// Ejecuta la aplicación gráfica nativa de Convertidor Local.
pub fn ejecutar_aplicacion() -> ResultadoApp<()> {
    // Seleccionar explícitamente el backend winit para habilitar drag & drop nativo en Windows.
    let _ = slint::BackendSelector::new()
        .backend_name("winit".into())
        .select();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| ErrorApp::ErrorInterfaz(format!("No se pudo iniciar Tokio: {err}")))?;

    let configuracion = Arc::new(Mutex::new(ConfiguracionApp::cargar()));
    let (controlador_cola, mut rx_eventos) = iniciar_gestor_cola(runtime.handle());
    let estado_vista = Rc::new(RefCell::new(EstadoVista::default()));

    let ventana = VentanaPrincipal::new()
        .map_err(|err| ErrorApp::ErrorInterfaz(format!("No se pudo crear la ventana: {err}")))?;

    // Inicializar valores de configuración en la interfaz.
    if let Ok(cfg) = configuracion.lock() {
        if let Some(ref dir) = cfg.carpeta_destino {
            ventana.set_carpeta_destino_texto(SharedString::from(dir.display().to_string()));
        }
    }

    // Conectar drag & drop nativo de Windows a través de winit.
    {
        let ui_weak = ventana.as_weak();
        let cola = controlador_cola.clone();
        ventana.window().on_winit_window_event(move |_w, evento| {
            match evento {
                WindowEvent::HoveredFile(_) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_arrastrando_archivo(true);
                    }
                }
                WindowEvent::HoveredFileCancelled => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_arrastrando_archivo(false);
                    }
                }
                WindowEvent::DroppedFile(ruta) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_arrastrando_archivo(false);
                    }
                    cola.enviar(ComandoCola::AgregarArchivos {
                        rutas: vec![ruta.clone()],
                        formato_preferido: None,
                    });
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    // Filtro superior de la cola (sin ambigüedad de modo).
    {
        let ui_weak = ventana.as_weak();
        let vista = Rc::clone(&estado_vista);
        ventana.on_cambiar_filtro(move |filtro| {
            vista.borrow_mut().filtro_categoria = filtro;
            if let Some(ui) = ui_weak.upgrade() {
                refrescar_vista_ui(&ui, &vista.borrow());
            }
        });
    }

    // Selección de una fila para enfocar el panel derecho dinámico.
    {
        let ui_weak = ventana.as_weak();
        let vista = Rc::clone(&estado_vista);
        ventana.on_seleccionar_elemento(move |id| {
            if id > 0 {
                vista.borrow_mut().tarea_seleccionada_id = Some(id as u64);
                if let Some(ui) = ui_weak.upgrade() {
                    refrescar_vista_ui(&ui, &vista.borrow());
                }
            }
        });
    }

    // Cambio directo del formato de destino en una fila individual ([ MP4 ] → [ MP3 ▾ ]).
    {
        let vista = Rc::clone(&estado_vista);
        let cola = controlador_cola.clone();
        ventana.on_cambiar_formato_elemento(move |id, formato| {
            if id > 0 {
                vista.borrow_mut().tarea_seleccionada_id = Some(id as u64);
                cola.enviar(ComandoCola::ActualizarFormatoTarea {
                    id: id as u64,
                    formato: formato.to_string(),
                });
            }
        });
    }

    // Selección nativa de archivos (sin bloquear el hilo de interfaz).
    {
        let cola = controlador_cola.clone();
        let handle = runtime.handle().clone();
        ventana.on_seleccionar_archivos(move || {
            let cola_clon = cola.clone();
            handle.spawn_blocking(move || {
                if let Some(archivos) = rfd::FileDialog::new()
                    .set_title("Seleccionar archivos para convertir")
                    .pick_files()
                {
                    if !archivos.is_empty() {
                        cola_clon.enviar(ComandoCola::AgregarArchivos {
                            rutas: archivos,
                            formato_preferido: None,
                        });
                    }
                }
            });
        });
    }

    // Selección nativa de carpeta (sin bloquear el hilo de interfaz).
    {
        let ui_weak = ventana.as_weak();
        let cola = controlador_cola.clone();
        let handle = runtime.handle().clone();
        ventana.on_seleccionar_carpeta(move || {
            let cola_clon = cola.clone();
            let ui_notificar = ui_weak.clone();
            handle.spawn_blocking(move || {
                if let Some(carpeta) = rfd::FileDialog::new()
                    .set_title("Seleccionar carpeta con archivos")
                    .pick_folder()
                {
                    match listar_archivos_de_carpeta(&carpeta) {
                        Ok(rutas) if !rutas.is_empty() => {
                            cola_clon.enviar(ComandoCola::AgregarArchivos {
                                rutas,
                                formato_preferido: None,
                            });
                        }
                        Ok(_) => {
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_notificar.upgrade() {
                                    ui.set_aviso_alerta(SharedString::from(
                                        "La carpeta seleccionada no contiene archivos.",
                                    ));
                                }
                            });
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_notificar.upgrade() {
                                    ui.set_aviso_alerta(SharedString::from(msg));
                                }
                            });
                        }
                    }
                }
            });
        });
    }

    // Acciones de la cola.
    {
        let cola = controlador_cola.clone();
        ventana.on_eliminar_elemento(move |id| {
            if id > 0 {
                cola.enviar(ComandoCola::EliminarTarea(id as u64));
            }
        });
    }

    {
        let cola = controlador_cola.clone();
        ventana.on_reintentar_fallidos(move || {
            cola.enviar(ComandoCola::ReintentarFallidas);
        });
    }

    {
        let cola = controlador_cola.clone();
        ventana.on_limpiar_cola(move || {
            cola.enviar(ComandoCola::LimpiarCola);
        });
    }

    // Selección y apertura de carpeta de destino.
    {
        let ui_weak = ventana.as_weak();
        let cfg_arc = Arc::clone(&configuracion);
        let handle = runtime.handle().clone();
        ventana.on_elegir_carpeta_destino(move || {
            let ui_notificar = ui_weak.clone();
            let cfg_clon = Arc::clone(&cfg_arc);
            handle.spawn_blocking(move || {
                if let Some(carpeta) = rfd::FileDialog::new()
                    .set_title("Elegir carpeta de destino")
                    .pick_folder()
                {
                    let texto = carpeta.display().to_string();
                    if let Ok(mut cfg) = cfg_clon.lock() {
                        cfg.carpeta_destino = Some(carpeta);
                        let _ = cfg.guardar();
                    }
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_notificar.upgrade() {
                            ui.set_carpeta_destino_texto(SharedString::from(texto));
                        }
                    });
                }
            });
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let cfg_arc = Arc::clone(&configuracion);
        ventana.on_abrir_carpeta_destino(move || {
            let ruta = cfg_arc
                .lock()
                .ok()
                .and_then(|cfg| cfg.carpeta_destino.clone());
            match ruta {
                Some(dir) => {
                    if let Err(err) = abrir_en_explorador(&dir) {
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_aviso_alerta(SharedString::from(err.to_string()));
                        }
                    }
                }
                None => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_mensaje_estado(SharedString::from(
                            "Se usará la misma carpeta de cada archivo original. Elige una carpeta fija si deseas abrirla aquí.",
                        ));
                    }
                }
            }
        });
    }

    {
        let ui_weak = ventana.as_weak();
        ventana.on_abrir_archivo(move |ruta_str| {
            let ruta = PathBuf::from(ruta_str.as_str());
            if let Err(err) = abrir_en_explorador(&ruta) {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_aviso_alerta(SharedString::from(err.to_string()));
                }
            }
        });
    }

    {
        let ui_weak = ventana.as_weak();
        ventana.on_abrir_carpeta_archivo(move |ruta_str| {
            let ruta = PathBuf::from(ruta_str.as_str());
            let carpeta = ruta.parent().unwrap_or(&ruta);
            if let Err(err) = abrir_en_explorador(carpeta) {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_aviso_alerta(SharedString::from(err.to_string()));
                }
            }
        });
    }

    // Iniciar y cancelar procesamiento respetando el formato individual de cada fila.
    {
        let ui_weak = ventana.as_weak();
        let cola = controlador_cola.clone();
        let cfg_arc = Arc::clone(&configuracion);
        ventana.on_iniciar_conversion(move || {
            let (carpeta_destino, politica, ruta_ffmpeg) = cfg_arc
                .lock()
                .map(|c| {
                    (
                        c.carpeta_destino.clone(),
                        c.politica_sobrescritura,
                        c.ruta_ffmpeg_personalizada.clone(),
                    )
                })
                .unwrap_or_default();

            let Some(ui) = ui_weak.upgrade() else {
                return;
            };

            let ancho_txt = ui.get_ancho_imagen().trim().to_string();
            let alto_txt = ui.get_alto_imagen().trim().to_string();
            let ancho = if ancho_txt.is_empty() {
                None
            } else {
                match ancho_txt.parse::<u32>() {
                    Ok(v) => Some(v),
                    Err(_) => {
                        ui.set_aviso_alerta(SharedString::from(
                            "El ancho personalizado debe ser un número entero positivo.",
                        ));
                        return;
                    }
                }
            };
            let alto = if alto_txt.is_empty() {
                None
            } else {
                match alto_txt.parse::<u32>() {
                    Ok(v) => Some(v),
                    Err(_) => {
                        ui.set_aviso_alerta(SharedString::from(
                            "El alto personalizado debe ser un número entero positivo.",
                        ));
                        return;
                    }
                }
            };

            let opciones_imagen = Some(OpcionesImagen {
                formato_salida: String::new(),
                ancho,
                alto,
                mantener_proporcion: ui.get_mantener_proporcion(),
                calidad: ui.get_calidad_imagen().clamp(1, 100) as u8,
            });

            let operacion_pdf = match ui.get_operacion_pdf().as_str() {
                "Unir archivos PDF" => OperacionPdf::Unir,
                "Dividir PDF" => OperacionPdf::Dividir,
                "Extraer páginas" => OperacionPdf::ExtraerPaginas,
                "Rotar páginas" => OperacionPdf::RotarPaginas,
                "Extraer imágenes incrustadas" => OperacionPdf::ExtraerImagenes,
                _ => OperacionPdf::RenderizarAImagen,
            };
            let rotacion_grados = match ui.get_rotacion_pdf().as_str() {
                "180°" => 180,
                "270°" => 270,
                _ => 90,
            };
            let opciones_pdf = Some(OpcionesPdf {
                operacion: operacion_pdf,
                formato_salida: String::new(),
                rango_paginas: ui.get_rango_paginas_pdf().to_string(),
                rotacion_grados,
                dpi: 150,
            });

            let bitrate_kbps = match ui.get_bitrate_audio().as_str() {
                "128 kbps" => Some(128),
                "192 kbps" => Some(192),
                "256 kbps" => Some(256),
                "320 kbps" => Some(320),
                _ => None,
            };
            let frecuencia_hz = match ui.get_frecuencia_audio().as_str() {
                "44100 Hz" => Some(44100),
                "48000 Hz" => Some(48000),
                _ => None,
            };
            let opciones_audio = Some(OpcionesAudio {
                formato_salida: String::new(),
                bitrate_kbps,
                frecuencia_hz,
                canales: None,
            });

            let res_txt = ui.get_resolucion_video().to_string();
            let resolucion = if res_txt.eq_ignore_ascii_case("Original") {
                None
            } else {
                Some(res_txt)
            };
            let fps = ui.get_fps_video().trim().parse::<u32>().ok();
            let opciones_video = Some(OpcionesVideo {
                formato_salida: String::new(),
                resolucion,
                fps,
                crf: ui.get_crf_video().clamp(16, 35) as u8,
                conservar_audio: ui.get_conservar_audio(),
                conservar_subtitulos: ui.get_conservar_subtitulos(),
                bitrate_audio_kbps: bitrate_kbps,
                frecuencia_audio_hz: frecuencia_hz,
            });

            cola.enviar(ComandoCola::IniciarProcesamiento(Box::new(
                ParametrosInicioCola {
                    carpeta_destino,
                    politica,
                    ruta_ffmpeg,
                    opciones_imagen,
                    opciones_pdf,
                    opciones_audio,
                    opciones_video,
                },
            )));
        });
    }

    {
        let cola = controlador_cola.clone();
        ventana.on_cancelar_conversion(move || {
            cola.enviar(ComandoCola::CancelarActual);
        });
    }

    // Receptor de eventos de la cola que actualiza la UI y dispara notificaciones relevantes.
    {
        let ui_weak = ventana.as_weak();
        let vista = Rc::clone(&estado_vista);
        let cfg_arc = Arc::clone(&configuracion);
        let handle_notif = runtime.handle().clone();
        let (tx_ui, mut rx_ui) = tokio::sync::mpsc::unbounded_channel::<InstantaneaCola>();

        runtime.spawn(async move {
            while let Some(instantanea) = rx_eventos.recv().await {
                if let Some(evento_notif) = instantanea.evento_notificacion.clone() {
                    let habilitado = cfg_arc
                        .lock()
                        .map(|c| c.notificaciones_activas)
                        .unwrap_or(true);
                    if habilitado {
                        handle_notif.spawn_blocking(move || {
                            notificar_evento(&evento_notif, true);
                        });
                    }
                }
                let _ = tx_ui.send(instantanea);
            }
        });

        let temporizador_ui = Timer::default();
        temporizador_ui.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            let mut ultima = None;
            while let Ok(inst) = rx_ui.try_recv() {
                ultima = Some(inst);
            }
            if let Some(instantanea) = ultima {
                {
                    let mut v = vista.borrow_mut();
                    // Si no había selección o ya no existe, seleccionar el último/primer archivo.
                    let sel_valida = v.tarea_seleccionada_id.is_some_and(|id| {
                        instantanea.tareas.iter().any(|t| t.id == id)
                    });
                    if !sel_valida {
                        v.tarea_seleccionada_id = instantanea.tareas.first().map(|t| t.id);
                    }
                    v.ultima_instantanea = Some(instantanea);
                }
                if let Some(ui) = ui_weak.upgrade() {
                    refrescar_vista_ui(&ui, &vista.borrow());
                }
            }
        });

        // Integración nativa de Windows: bandeja del sistema, atajo global y comportamiento al cerrar.
        let bandeja = BandejaSistema::nueva().ok();
        let atajos = match GestorAtajos::registrar_ctrl_shift_k() {
            Ok(g) => Some(g),
            Err(err) => {
                ventana.set_aviso_alerta(SharedString::from(err.to_string()));
                None
            }
        };

        let ventana_visible = Rc::new(Cell::new(true));

        {
            let ui_weak_cierre = ventana.as_weak();
            let cfg_cierre = Arc::clone(&configuracion);
            let cola_cierre = controlador_cola.clone();
            let vis = Rc::clone(&ventana_visible);
            let tiene_bandeja = bandeja.is_some();

            ventana.window().on_close_requested(move || {
                let comportamiento = cfg_cierre
                    .lock()
                    .map(|c| c.comportamiento_cierre)
                    .unwrap_or(ComportamientoCierre::MinimizarABandeja);

                if tiene_bandeja && comportamiento == ComportamientoCierre::MinimizarABandeja {
                    vis.set(false);
                    if let Some(ui) = ui_weak_cierre.upgrade() {
                        let _ = ui.window().hide();
                    }
                    CloseRequestResponse::HideWindow
                } else {
                    cola_cierre.enviar(ComandoCola::CancelarTodo);
                    let _ = slint::quit_event_loop();
                    CloseRequestResponse::HideWindow
                }
            });
        }

        let temporizador_windows = Timer::default();
        {
            let ui_weak_win = ventana.as_weak();
            let cola_win = controlador_cola.clone();
            let vis = Rc::clone(&ventana_visible);

            temporizador_windows.start(
                TimerMode::Repeated,
                Duration::from_millis(100),
                move || {
                    if let Some(ref b) = bandeja {
                        if let Some(accion) = b.sondear_accion() {
                            match accion {
                                AccionBandeja::Mostrar => {
                                    if let Some(ui) = ui_weak_win.upgrade() {
                                        mostrar_y_enfocar_ventana(&ui, &vis);
                                    }
                                }
                                AccionBandeja::Ocultar => {
                                    if let Some(ui) = ui_weak_win.upgrade() {
                                        ocultar_ventana(&ui, &vis);
                                    }
                                }
                                AccionBandeja::Alternar => {
                                    if let Some(ui) = ui_weak_win.upgrade() {
                                        alternar_ventana(&ui, &vis);
                                    }
                                }
                                AccionBandeja::Salir => {
                                    cola_win.enviar(ComandoCola::CancelarTodo);
                                    let _ = slint::quit_event_loop();
                                }
                            }
                        }
                    }

                    if let Some(ref a) = atajos {
                        if a.fue_pulsado() {
                            if let Some(ui) = ui_weak_win.upgrade() {
                                alternar_ventana(&ui, &vis);
                            }
                        }
                    }
                },
            );
        }

        ventana.show().map_err(|err| {
            ErrorApp::ErrorInterfaz(format!("No se pudo mostrar la ventana: {err}"))
        })?;

        slint::run_event_loop_until_quit()
            .map_err(|err| ErrorApp::ErrorInterfaz(format!("Error en el bucle de eventos: {err}")))?;

        // Mantener vivos ambos temporizadores hasta que concluya el bucle de eventos.
        drop(temporizador_windows);
        drop(temporizador_ui);
    }

    Ok(())
}

fn mostrar_y_enfocar_ventana(ventana: &VentanaPrincipal, visible: &Cell<bool>) {
    let _ = ventana.window().show();
    ventana.window().with_winit_window(|w| {
        w.set_minimized(false);
        w.focus_window();
    });
    visible.set(true);
}

fn ocultar_ventana(ventana: &VentanaPrincipal, visible: &Cell<bool>) {
    let _ = ventana.window().hide();
    visible.set(false);
}

fn alternar_ventana(ventana: &VentanaPrincipal, visible: &Cell<bool>) {
    let esta_minimizada = ventana
        .window()
        .with_winit_window(|w| w.is_minimized().unwrap_or(false))
        .unwrap_or(false);

    if visible.get() && !esta_minimizada {
        ocultar_ventana(ventana, visible);
    } else {
        mostrar_y_enfocar_ventana(ventana, visible);
    }
}

/// Determina qué controles avanzados debe mostrar el panel derecho según el formato de destino.
/// 0 = Imagen, 1 = PDF, 2 = Audio (incluye Video -> Audio), 3 = Video, 4 = Video -> GIF.
fn calcular_tipo_panel_dinamico(tarea: &TareaConversion) -> i32 {
    let destino = tarea.opciones.formato_salida();
    if es_formato_audio(destino) {
        2
    } else if tarea.archivo.categoria == CategoriaArchivo::Video && destino.eq_ignore_ascii_case("GIF") {
        4
    } else if es_formato_video(destino) {
        3
    } else if tarea.archivo.categoria == CategoriaArchivo::Pdf {
        1
    } else {
        0
    }
}

fn calcular_cambio_tamano(original_bytes: u64, final_bytes: u64) -> (String, bool) {
    if original_bytes == 0 {
        return (String::new(), true);
    }
    let delta = ((final_bytes as f64 - original_bytes as f64) / original_bytes as f64) * 100.0;
    if final_bytes <= original_bytes {
        let reduccion = delta.abs();
        if reduccion < 0.05 {
            ("0%".to_string(), true)
        } else {
            (format!("-{reduccion:.1}%"), true)
        }
    } else {
        (format!("+{delta:.1}%"), false)
    }
}

fn refrescar_vista_ui(ventana: &VentanaPrincipal, vista: &EstadoVista) {
    let Some(ref instantanea) = vista.ultima_instantanea else {
        return;
    };

    let mut pendientes = 0i32;
    let mut completados = 0i32;
    let mut errores = 0i32;
    let mut progreso_acumulado = 0.0f32;

    let mut elementos_ui = Vec::new();
    for tarea in &instantanea.tareas {
        match tarea.estado {
            EstadoTarea::Pendiente => {
                pendientes += 1;
            }
            EstadoTarea::Preparando | EstadoTarea::Procesando => {
                pendientes += 1;
                progreso_acumulado += tarea.progreso.unwrap_or(0.15).clamp(0.0, 0.99);
            }
            EstadoTarea::Completado => {
                completados += 1;
                progreso_acumulado += 1.0;
            }
            EstadoTarea::Error => {
                errores += 1;
                progreso_acumulado += 1.0;
            }
            EstadoTarea::Cancelado => {
                progreso_acumulado += 1.0;
            }
        }

        // Aplicar filtro superior de la cola (0 = Todos, 1 = Imágenes, 2 = PDF, 3 = Audio, 4 = Video)
        let coincide_filtro = match vista.filtro_categoria {
            1 => tarea.archivo.categoria == CategoriaArchivo::Imagen,
            2 => tarea.archivo.categoria == CategoriaArchivo::Pdf,
            3 => tarea.archivo.categoria == CategoriaArchivo::Audio,
            4 => tarea.archivo.categoria == CategoriaArchivo::Video,
            _ => true,
        };

        if !coincide_filtro {
            continue;
        }

        let tamano_con_detalle = match &tarea.detalle_origen {
            Some(det) => format!("{} ({det})", tarea.archivo.tamano_legible()),
            None => tarea.archivo.tamano_legible(),
        };

        let (resumen_salida, cambio_tamano_texto, cambio_tamano_reduccion) =
            match (&tarea.ruta_salida, tarea.tamano_salida_bytes, tarea.duracion_ms) {
                (Some(ruta), Some(bytes), Some(ms)) => {
                    let nombre_salida = ruta
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("archivo");
                    let (pct_txt, es_red) =
                        calcular_cambio_tamano(tarea.archivo.tamano_bytes, bytes);
                    (
                        format!(
                            "Generado: {nombre_salida} ({}) en {:.2} s",
                            formatear_tamano(bytes),
                            ms as f64 / 1000.0
                        ),
                        pct_txt,
                        es_red,
                    )
                }
                _ => (String::new(), String::new(), true),
            };

        let formatos_compatibles: Vec<SharedString> = tarea
            .archivo
            .formatos_destino_compatibles()
            .iter()
            .map(|f| SharedString::from(*f))
            .collect();

        elementos_ui.push(ElementoColaUI {
            id: tarea.id as i32,
            nombre: SharedString::from(tarea.archivo.nombre.as_str()),
            extension: SharedString::from(tarea.archivo.extension.as_str()),
            tamano: SharedString::from(tamano_con_detalle),
            categoria_codigo: tarea.archivo.categoria.a_indice(),
            formato_salida: SharedString::from(tarea.opciones.formato_salida()),
            formatos_compatibles: ModelRc::from(Rc::new(VecModel::from(formatos_compatibles))),
            seleccionado: vista.tarea_seleccionada_id == Some(tarea.id),
            estado_texto: SharedString::from(tarea.estado.etiqueta()),
            estado_codigo: tarea.estado.codigo_ui(),
            progreso: tarea.progreso.unwrap_or(0.0),
            progreso_indeterminado: tarea.progreso.is_none(),
            mensaje_error: SharedString::from(tarea.mensaje_error.as_deref().unwrap_or("")),
            puede_eliminar: tarea.estado.puede_eliminarse(),
            ruta_salida: SharedString::from(
                tarea
                    .ruta_salida
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            ),
            resumen_salida: SharedString::from(resumen_salida),
            cambio_tamano_texto: SharedString::from(cambio_tamano_texto),
            cambio_tamano_reduccion,
        });
    }

    // Actualizar panel derecho dinámico según el destino de la tarea seleccionada.
    if let Some(sel_id) = vista.tarea_seleccionada_id {
        if let Some(tarea_sel) = instantanea.tareas.iter().find(|t| t.id == sel_id) {
            let tipo_panel = calcular_tipo_panel_dinamico(tarea_sel);
            let destino = tarea_sel.opciones.formato_salida();
            ventana.set_tipo_panel_activo(tipo_panel);
            ventana.set_formato_activo(SharedString::from(destino));
            ventana.set_contexto_panel(SharedString::from(format!(
                "{} → {}",
                tarea_sel.archivo.nombre, destino
            )));
        }
    } else {
        ventana.set_tipo_panel_activo(0);
        ventana.set_formato_activo(SharedString::from("PNG"));
        ventana.set_contexto_panel(SharedString::from("Configuración predeterminada"));
    }

    let total = instantanea.tareas.len() as f32;
    let progreso_global = if total <= 0.0 {
        0.0
    } else if !instantanea.procesando && pendientes == 0 {
        1.0
    } else {
        (progreso_acumulado / total).clamp(0.0, 0.99)
    };

    ventana.set_elementos_cola(ModelRc::from(Rc::new(VecModel::from(elementos_ui))));
    ventana.set_total_en_cola(instantanea.tareas.len() as i32);
    ventana.set_procesando(instantanea.procesando);
    ventana.set_mensaje_estado(SharedString::from(instantanea.mensaje_estado.as_str()));
    ventana.set_aviso_alerta(SharedString::from(
        instantanea.aviso_alerta.as_deref().unwrap_or(""),
    ));
    ventana.set_total_pendientes(pendientes);
    ventana.set_total_completados(completados);
    ventana.set_total_errores(errores);
    ventana.set_progreso_global(progreso_global);
}
