//! Inicialización y coordinación entre la interfaz Slint, el runtime Tokio
//! y el gestor secuencial de la cola de conversiones.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::cola::gestor::{ComandoCola, InstantaneaCola, ParametrosInicioCola, iniciar_gestor_cola};
use crate::cola::tarea::EstadoTarea;
use crate::config::{ComportamientoCierre, ConfiguracionApp};
use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::archivo::{CategoriaArchivo, formatear_tamano};
use crate::modelos::conversion::{
    OpcionesAudio, OpcionesImagen, OpcionesPdf, OpcionesVideo, OperacionPdf,
};
use crate::servicios::archivos::{abrir_en_explorador, listar_archivos_de_carpeta};
use crate::servicios::notificaciones::notificar_evento;
use crate::windows::atajos::GestorAtajos;
use crate::windows::bandeja::{AccionBandeja, BandejaSistema};

slint::include_modules!();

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

    let ventana = VentanaPrincipal::new()
        .map_err(|err| ErrorApp::ErrorInterfaz(format!("No se pudo crear la ventana: {err}")))?;

    // Inicializar valores de configuración en la interfaz.
    if let Ok(cfg) = configuracion.lock() {
        if let Some(ref dir) = cfg.carpeta_destino {
            ventana.set_carpeta_destino_texto(SharedString::from(dir.display().to_string()));
        }
    }
    actualizar_formatos_ui(&ventana, CategoriaArchivo::Imagen);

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
                    let formato_pref = ui_weak.upgrade().map(|ui| {
                        ui.set_arrastrando_archivo(false);
                        ui.get_formato_seleccionado().to_string()
                    });
                    cola.enviar(ComandoCola::AgregarArchivos {
                        rutas: vec![ruta.clone()],
                        formato_preferido: formato_pref,
                    });
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    // Cambio de categoría en el encabezado.
    {
        let ui_weak = ventana.as_weak();
        ventana.on_cambiar_categoria(move |indice| {
            if let Some(ui) = ui_weak.upgrade() {
                let categoria = CategoriaArchivo::desde_indice(indice);
                actualizar_formatos_ui(&ui, categoria);
            }
        });
    }

    // Cambio de formato de salida.
    {
        let ui_weak = ventana.as_weak();
        let cola = controlador_cola.clone();
        ventana.on_cambiar_formato(move |formato| {
            if let Some(ui) = ui_weak.upgrade() {
                let categoria = CategoriaArchivo::desde_indice(ui.get_categoria_activa());
                ui.set_formato_seleccionado(formato.clone());
                cola.enviar(ComandoCola::ActualizarFormatoPendientes {
                    categoria,
                    formato: formato.to_string(),
                });
            }
        });
    }

    // Selección nativa de archivos (sin bloquear el hilo de interfaz).
    {
        let ui_weak = ventana.as_weak();
        let cola = controlador_cola.clone();
        let handle = runtime.handle().clone();
        ventana.on_seleccionar_archivos(move || {
            let formato_pref = ui_weak
                .upgrade()
                .map(|ui| ui.get_formato_seleccionado().to_string());
            let cola_clon = cola.clone();
            handle.spawn_blocking(move || {
                if let Some(archivos) = rfd::FileDialog::new()
                    .set_title("Seleccionar archivos para convertir")
                    .pick_files()
                {
                    if !archivos.is_empty() {
                        cola_clon.enviar(ComandoCola::AgregarArchivos {
                            rutas: archivos,
                            formato_preferido: formato_pref,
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
            let formato_pref = ui_weak
                .upgrade()
                .map(|ui| ui.get_formato_seleccionado().to_string());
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
                                formato_preferido: formato_pref,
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

    // Iniciar y cancelar procesamiento.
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

            let opciones_imagen = ui_weak.upgrade().and_then(|ui| {
                let categoria = CategoriaArchivo::desde_indice(ui.get_categoria_activa());
                if categoria != CategoriaArchivo::Imagen {
                    return None;
                }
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
                            return None;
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
                            return None;
                        }
                    }
                };

                Some(OpcionesImagen {
                    formato_salida: ui.get_formato_seleccionado().to_string(),
                    ancho,
                    alto,
                    mantener_proporcion: ui.get_mantener_proporcion(),
                    calidad: ui.get_calidad_imagen().clamp(1, 100) as u8,
                })
            });

            let opciones_pdf = ui_weak.upgrade().and_then(|ui| {
                let categoria = CategoriaArchivo::desde_indice(ui.get_categoria_activa());
                if categoria != CategoriaArchivo::Pdf {
                    return None;
                }
                let operacion = match ui.get_operacion_pdf().as_str() {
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
                let formato_salida = match operacion {
                    OperacionPdf::RenderizarAImagen => {
                        let f = ui.get_formato_seleccionado().to_string();
                        if f.eq_ignore_ascii_case("PDF") {
                            "PNG".to_string()
                        } else {
                            f
                        }
                    }
                    _ => "PDF".to_string(),
                };

                Some(OpcionesPdf {
                    operacion,
                    formato_salida,
                    rango_paginas: ui.get_rango_paginas_pdf().to_string(),
                    rotacion_grados,
                    dpi: 150,
                })
            });

            let opciones_audio = ui_weak.upgrade().and_then(|ui| {
                let categoria = CategoriaArchivo::desde_indice(ui.get_categoria_activa());
                if categoria != CategoriaArchivo::Audio {
                    return None;
                }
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
                Some(OpcionesAudio {
                    formato_salida: ui.get_formato_seleccionado().to_string(),
                    bitrate_kbps,
                    frecuencia_hz,
                    canales: None,
                })
            });

            let opciones_video = ui_weak.upgrade().and_then(|ui| {
                let categoria = CategoriaArchivo::desde_indice(ui.get_categoria_activa());
                if categoria != CategoriaArchivo::Video {
                    return None;
                }
                let res_txt = ui.get_resolucion_video().to_string();
                let resolucion = if res_txt.eq_ignore_ascii_case("Original") {
                    None
                } else {
                    Some(res_txt)
                };
                let fps = ui.get_fps_video().trim().parse::<u32>().ok();
                Some(OpcionesVideo {
                    formato_salida: ui.get_formato_seleccionado().to_string(),
                    resolucion,
                    fps,
                    crf: ui.get_crf_video().clamp(16, 35) as u8,
                    conservar_audio: ui.get_conservar_audio(),
                    conservar_subtitulos: ui.get_conservar_subtitulos(),
                })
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
        let cfg_arc = Arc::clone(&configuracion);
        let handle_notif = runtime.handle().clone();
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
                let ui_ref = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_ref.upgrade() {
                        aplicar_instantanea_ui(&ui, instantanea);
                    }
                });
            }
        });
    }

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

    // Al cerrar la ventana con la X, minimizar a la bandeja sin detener la cola (si está configurado).
    {
        let ui_weak = ventana.as_weak();
        let cfg_arc = Arc::clone(&configuracion);
        let cola = controlador_cola.clone();
        let vis = Rc::clone(&ventana_visible);
        let tiene_bandeja = bandeja.is_some();

        ventana.window().on_close_requested(move || {
            let comportamiento = cfg_arc
                .lock()
                .map(|c| c.comportamiento_cierre)
                .unwrap_or(ComportamientoCierre::MinimizarABandeja);

            if tiene_bandeja && comportamiento == ComportamientoCierre::MinimizarABandeja {
                vis.set(false);
                if let Some(ui) = ui_weak.upgrade() {
                    let _ = ui.window().hide();
                }
                CloseRequestResponse::HideWindow
            } else {
                cola.enviar(ComandoCola::CancelarTodo);
                let _ = slint::quit_event_loop();
                CloseRequestResponse::HideWindow
            }
        });
    }

    // Temporizador ligero (100 ms) en el hilo principal para atender eventos de bandeja y Ctrl+Shift+K.
    let temporizador_windows = Timer::default();
    {
        let ui_weak = ventana.as_weak();
        let cola = controlador_cola.clone();
        let vis = Rc::clone(&ventana_visible);

        temporizador_windows.start(TimerMode::Repeated, Duration::from_millis(100), move || {
            if let Some(ref b) = bandeja {
                if let Some(accion) = b.sondear_accion() {
                    match accion {
                        AccionBandeja::Mostrar => {
                            if let Some(ui) = ui_weak.upgrade() {
                                mostrar_y_enfocar_ventana(&ui, &vis);
                            }
                        }
                        AccionBandeja::Ocultar => {
                            if let Some(ui) = ui_weak.upgrade() {
                                ocultar_ventana(&ui, &vis);
                            }
                        }
                        AccionBandeja::Alternar => {
                            if let Some(ui) = ui_weak.upgrade() {
                                alternar_ventana(&ui, &vis);
                            }
                        }
                        AccionBandeja::Salir => {
                            cola.enviar(ComandoCola::CancelarTodo);
                            let _ = slint::quit_event_loop();
                        }
                    }
                }
            }

            if let Some(ref a) = atajos {
                if a.fue_pulsado() {
                    if let Some(ui) = ui_weak.upgrade() {
                        alternar_ventana(&ui, &vis);
                    }
                }
            }
        });
    }

    ventana
        .show()
        .map_err(|err| ErrorApp::ErrorInterfaz(format!("No se pudo mostrar la ventana: {err}")))?;

    slint::run_event_loop_until_quit()
        .map_err(|err| ErrorApp::ErrorInterfaz(format!("Error en el bucle de eventos: {err}")))?;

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

fn actualizar_formatos_ui(ventana: &VentanaPrincipal, categoria: CategoriaArchivo) {
    let formatos: Vec<SharedString> = categoria
        .formatos_salida()
        .iter()
        .map(|f| SharedString::from(*f))
        .collect();
    if let Some(primero) = formatos.first() {
        ventana.set_formato_seleccionado(primero.clone());
    }
    ventana.set_formatos_disponibles(ModelRc::from(Rc::new(VecModel::from(formatos))));
}

fn aplicar_instantanea_ui(ventana: &VentanaPrincipal, instantanea: InstantaneaCola) {
    let mut pendientes = 0i32;
    let mut completados = 0i32;
    let mut errores = 0i32;

    let mut elementos_ui = Vec::with_capacity(instantanea.tareas.len());
    for tarea in &instantanea.tareas {
        match tarea.estado {
            EstadoTarea::Pendiente | EstadoTarea::Preparando | EstadoTarea::Procesando => {
                pendientes += 1;
            }
            EstadoTarea::Completado => completados += 1,
            EstadoTarea::Error => errores += 1,
            EstadoTarea::Cancelado => {}
        }

        let tamano_con_detalle = match &tarea.detalle_origen {
            Some(det) => format!("{} ({det})", tarea.archivo.tamano_legible()),
            None => tarea.archivo.tamano_legible(),
        };

        let resumen_salida = match (&tarea.ruta_salida, tarea.tamano_salida_bytes, tarea.duracion_ms)
        {
            (Some(ruta), Some(bytes), Some(ms)) => {
                let nombre_salida = ruta
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("archivo");
                format!(
                    "Generado: {nombre_salida} ({}) en {:.2} s",
                    formatear_tamano(bytes),
                    ms as f64 / 1000.0
                )
            }
            _ => String::new(),
        };

        elementos_ui.push(ElementoColaUI {
            id: tarea.id as i32,
            nombre: SharedString::from(tarea.archivo.nombre.as_str()),
            extension: SharedString::from(tarea.archivo.extension.as_str()),
            tamano: SharedString::from(tamano_con_detalle),
            formato_salida: SharedString::from(tarea.opciones.formato_salida()),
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
        });
    }

    let total = instantanea.tareas.len() as f32;
    let terminados = (completados + errores) as f32;
    let progreso_global = if total > 0.0 { terminados / total } else { 0.0 };

    ventana.set_elementos_cola(ModelRc::from(Rc::new(VecModel::from(elementos_ui))));
    ventana.set_procesando(instantanea.procesando);
    ventana.set_mensaje_estado(SharedString::from(instantanea.mensaje_estado));
    ventana.set_aviso_alerta(SharedString::from(
        instantanea.aviso_alerta.unwrap_or_default(),
    ));
    ventana.set_total_pendientes(pendientes);
    ventana.set_total_completados(completados);
    ventana.set_total_errores(errores);
    ventana.set_progreso_global(progreso_global);
}
