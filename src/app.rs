//! Inicialización y coordinación entre la interfaz Slint, el runtime Tokio,
//! el gestor secuencial de la cola y la integración nativa con Windows.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{
    CloseRequestResponse, ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer,
    SharedString, Timer, TimerMode, VecModel,
};

use crate::cola::gestor::{ComandoCola, InstantaneaCola, ParametrosInicioCola, iniciar_gestor_cola};
use crate::cola::tarea::{EstadoTarea, TareaConversion};
use crate::config::{ComportamientoCierre, ConfiguracionApp};
use crate::conversiones::pdf::{
    contar_paginas_pdf, parsear_rango_paginas, renderizar_miniatura_pagina,
};
use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::archivo::{
    CategoriaArchivo, es_formato_audio, es_formato_video, formatear_tamano,
};
use crate::modelos::conversion::{
    OpcionesAudio, OpcionesConversion, OpcionesImagen, OpcionesPdf, OpcionesVideo, OperacionPdf,
    TractoPdf, compactar_paginas_a_texto, resumen_tractos_pdf,
};
use crate::servicios::archivos::{abrir_en_explorador, listar_archivos_de_carpeta};
use crate::servicios::notificaciones::notificar_evento;
use crate::windows::atajos::GestorAtajos;
use crate::windows::bandeja::{AccionBandeja, BandejaSistema};

slint::include_modules!();

const TAMANO_LOTE_MINIATURAS: u32 = 16;
const COLUMNAS_MINIATURAS: usize = 4;

#[derive(Default)]
struct EstadoVista {
    ultima_instantanea: Option<InstantaneaCola>,
    /// 0 = Todos, 1 = Imágenes, 2 = PDF, 3 = Audio, 4 = Video
    filtro_categoria: i32,
    tarea_seleccionada_id: Option<u64>,
}

struct TractoBorrador {
    nombre_archivo: String,
    nombre_personalizado: bool,
    rango_texto: String,
    paginas: Vec<u32>,
}

#[derive(Default)]
struct EstadoModalPdf {
    abierto: bool,
    tarea_id: u64,
    ruta_pdf: PathBuf,
    nombre_base: String,
    total_paginas: u32,
    paginas_solicitadas: u32,
    miniaturas: HashMap<u32, Image>,
    tractos: Vec<TractoBorrador>,
    tracto_activo: usize,
    ultima_pagina_clic: Option<u32>,
    cancelar_render: Arc<AtomicBool>,
    aviso: String,
}

struct MiniaturaLista {
    tarea_id: u64,
    pagina: u32,
    rgba: Vec<u8>,
    ancho: u32,
    alto: u32,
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
    let estado_modal = Rc::new(RefCell::new(EstadoModalPdf::default()));
    let (tx_miniaturas, mut rx_miniaturas) = tokio::sync::mpsc::unbounded_channel::<MiniaturaLista>();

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
                tractos: Vec::new(),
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

    // --- Modal visual de división de PDF por tractos con carga diferida de miniaturas ---
    {
        let ui_weak = ventana.as_weak();
        let vista = Rc::clone(&estado_vista);
        let modal = Rc::clone(&estado_modal);
        let tx_min = tx_miniaturas.clone();
        let handle = runtime.handle().clone();

        ventana.on_abrir_modal_dividir_pdf(move || {
            let tarea_pdf = {
                let v = vista.borrow();
                v.ultima_instantanea.as_ref().and_then(|inst| {
                    v.tarea_seleccionada_id
                        .and_then(|id| inst.tareas.iter().find(|t| t.id == id))
                        .or_else(|| {
                            inst.tareas
                                .iter()
                                .find(|t| t.archivo.categoria == CategoriaArchivo::Pdf)
                        })
                        .filter(|t| t.archivo.categoria == CategoriaArchivo::Pdf)
                        .cloned()
                })
            };

            let Some(tarea) = tarea_pdf else {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_aviso_alerta(SharedString::from(
                        "Agrega y selecciona un archivo PDF en la cola para elegir sus páginas y tractos.",
                    ));
                }
                return;
            };

            let total_paginas = match contar_paginas_pdf(&tarea.archivo.ruta) {
                Ok(n) if n > 0 => n,
                Ok(_) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_aviso_alerta(SharedString::from(
                            "El documento PDF no contiene páginas.",
                        ));
                    }
                    return;
                }
                Err(err) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_aviso_alerta(SharedString::from(err.to_string()));
                    }
                    return;
                }
            };

            let nombre_base = tarea
                .archivo
                .ruta
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("documento")
                .to_string();

            let tractos_iniciales: Vec<TractoBorrador> = match &tarea.opciones {
                OpcionesConversion::Pdf(op) if !op.tractos.is_empty() => op
                    .tractos
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let rango = t.resumen_rango();
                        let nombre = if t.nombre_salida.trim().is_empty() {
                            nombre_tracto_sugerido(&nombre_base, i + 1, &rango)
                        } else {
                            t.nombre_salida.clone()
                        };
                        TractoBorrador {
                            nombre_archivo: nombre,
                            nombre_personalizado: !t.nombre_salida.trim().is_empty(),
                            rango_texto: rango,
                            paginas: t.paginas.clone(),
                        }
                    })
                    .collect(),
                _ => vec![TractoBorrador {
                    nombre_archivo: format!("{nombre_base}_parte1.pdf"),
                    nombre_personalizado: false,
                    rango_texto: String::new(),
                    paginas: Vec::new(),
                }],
            };

            let lote_inicial = total_paginas.min(TAMANO_LOTE_MINIATURAS);
            let cancelar_nuevo = Arc::new(AtomicBool::new(false));
            {
                let mut m = modal.borrow_mut();
                m.cancelar_render.store(true, Ordering::SeqCst);
                m.miniaturas.clear();
                m.abierto = true;
                m.tarea_id = tarea.id;
                m.ruta_pdf = tarea.archivo.ruta.clone();
                m.nombre_base = nombre_base;
                m.total_paginas = total_paginas;
                m.paginas_solicitadas = lote_inicial;
                m.tractos = tractos_iniciales;
                m.tracto_activo = 0;
                m.ultima_pagina_clic = None;
                m.cancelar_render = Arc::clone(&cancelar_nuevo);
                m.aviso.clear();
            }

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_modal_pdf_nombre(SharedString::from(tarea.archivo.nombre.as_str()));
                ui.set_modal_entrada_rapida(SharedString::from(""));
                ui.set_modal_dividir_visible(true);
                refrescar_modal_pdf_ui(&ui, &modal.borrow());
            }

            lanzar_lote_miniaturas(
                &handle,
                tarea.id,
                tarea.archivo.ruta,
                1,
                lote_inicial,
                cancelar_nuevo,
                tx_min.clone(),
            );
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        let tx_min = tx_miniaturas.clone();
        let handle = runtime.handle().clone();

        ventana.on_modal_cargar_mas_miniaturas(move || {
            let datos = {
                let mut m = modal.borrow_mut();
                if !m.abierto || m.paginas_solicitadas >= m.total_paginas {
                    None
                } else {
                    let desde = m.paginas_solicitadas + 1;
                    let hasta = (m.paginas_solicitadas + TAMANO_LOTE_MINIATURAS).min(m.total_paginas);
                    m.paginas_solicitadas = hasta;
                    Some((
                        m.tarea_id,
                        m.ruta_pdf.clone(),
                        desde,
                        hasta,
                        Arc::clone(&m.cancelar_render),
                    ))
                }
            };

            if let Some((tarea_id, ruta, desde, hasta, cancelar)) = datos {
                if let Some(ui) = ui_weak.upgrade() {
                    refrescar_modal_pdf_ui(&ui, &modal.borrow());
                }
                lanzar_lote_miniaturas(&handle, tarea_id, ruta, desde, hasta, cancelar, tx_min.clone());
            }
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        ventana.on_modal_clic_miniatura(move |num_pagina, con_shift| {
            if num_pagina <= 0 {
                return;
            }
            let pag = num_pagina as u32;
            {
                let mut m = modal.borrow_mut();
                if !m.abierto || pag > m.total_paginas {
                    return;
                }
                if m.tractos.is_empty() {
                    let base = m.nombre_base.clone();
                    m.tractos.push(TractoBorrador {
                        nombre_archivo: format!("{base}_parte1.pdf"),
                        nombre_personalizado: false,
                        rango_texto: String::new(),
                        paginas: Vec::new(),
                    });
                    m.tracto_activo = 0;
                }
                let activo = m.tracto_activo.min(m.tractos.len() - 1);
                let paginas_a_asignar: Vec<u32> = if con_shift {
                    if let Some(anterior) = m.ultima_pagina_clic {
                        let (ini, fin) = if anterior <= pag {
                            (anterior, pag)
                        } else {
                            (pag, anterior)
                        };
                        (ini..=fin).collect()
                    } else {
                        vec![pag]
                    }
                } else {
                    vec![pag]
                };

                if !con_shift && m.tractos[activo].paginas.contains(&pag) {
                    // Clic simple sobre una página ya asignada al tracto activo la desmarca.
                    m.tractos[activo].paginas.retain(|&p| p != pag);
                } else {
                    // Quitar esas páginas de otros tractos para que la asignación sea clara.
                    for (idx, tr) in m.tractos.iter_mut().enumerate() {
                        if idx != activo {
                            tr.paginas.retain(|p| !paginas_a_asignar.contains(p));
                        }
                    }
                    for &p in &paginas_a_asignar {
                        if !m.tractos[activo].paginas.contains(&p) {
                            m.tractos[activo].paginas.push(p);
                        }
                    }
                }

                let base = m.nombre_base.clone();
                for (idx, tr) in m.tractos.iter_mut().enumerate() {
                    tr.paginas.sort_unstable();
                    tr.paginas.dedup();
                    tr.rango_texto = compactar_paginas_a_texto(&tr.paginas);
                    if !tr.nombre_personalizado {
                        tr.nombre_archivo = nombre_tracto_sugerido(&base, idx + 1, &tr.rango_texto);
                    }
                }
                m.ultima_pagina_clic = Some(pag);
                m.aviso.clear();
            }

            if let Some(ui) = ui_weak.upgrade() {
                refrescar_modal_pdf_ui(&ui, &modal.borrow());
            }
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        ventana.on_modal_agregar_tracto(move || {
            {
                let mut m = modal.borrow_mut();
                let nuevo_idx = m.tractos.len();
                let nombre = format!("{}_parte{}.pdf", m.nombre_base, nuevo_idx + 1);
                m.tractos.push(TractoBorrador {
                    nombre_archivo: nombre,
                    nombre_personalizado: false,
                    rango_texto: String::new(),
                    paginas: Vec::new(),
                });
                m.tracto_activo = nuevo_idx;
                m.ultima_pagina_clic = None;
                m.aviso.clear();
            }
            if let Some(ui) = ui_weak.upgrade() {
                refrescar_modal_pdf_ui(&ui, &modal.borrow());
            }
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        ventana.on_modal_activar_tracto(move |idx| {
            {
                let mut m = modal.borrow_mut();
                if idx >= 0 && (idx as usize) < m.tractos.len() {
                    m.tracto_activo = idx as usize;
                    m.ultima_pagina_clic = None;
                }
            }
            if let Some(ui) = ui_weak.upgrade() {
                refrescar_modal_pdf_ui(&ui, &modal.borrow());
            }
        });
    }

    {
        let modal = Rc::clone(&estado_modal);
        ventana.on_modal_cambiar_nombre_tracto(move |idx, nombre| {
            let mut m = modal.borrow_mut();
            if idx >= 0 && (idx as usize) < m.tractos.len() {
                let tr = &mut m.tractos[idx as usize];
                tr.nombre_archivo = nombre.to_string();
                tr.nombre_personalizado = !tr.nombre_archivo.trim().is_empty();
            }
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        ventana.on_modal_cambiar_rango_tracto(move |idx, texto| {
            {
                let mut m = modal.borrow_mut();
                if idx < 0 || (idx as usize) >= m.tractos.len() {
                    return;
                }
                let pos = idx as usize;
                let total = m.total_paginas;
                let base = m.nombre_base.clone();
                let limpio = texto.trim().to_string();

                if limpio.is_empty() {
                    m.tractos[pos].rango_texto.clear();
                    m.tractos[pos].paginas.clear();
                    if !m.tractos[pos].nombre_personalizado {
                        m.tractos[pos].nombre_archivo = nombre_tracto_sugerido(&base, pos + 1, "");
                    }
                    m.aviso.clear();
                } else {
                    match parsear_rango_paginas(&limpio, total) {
                        Ok(mut pags) => {
                            pags.sort_unstable();
                            pags.dedup();
                            for (otro_idx, tr) in m.tractos.iter_mut().enumerate() {
                                if otro_idx != pos {
                                    tr.paginas.retain(|p| !pags.contains(p));
                                    tr.rango_texto = compactar_paginas_a_texto(&tr.paginas);
                                }
                            }
                            m.tractos[pos].paginas = pags;
                            m.tractos[pos].rango_texto = limpio;
                            let compacto = compactar_paginas_a_texto(&m.tractos[pos].paginas);
                            if !m.tractos[pos].nombre_personalizado {
                                m.tractos[pos].nombre_archivo =
                                    nombre_tracto_sugerido(&base, pos + 1, &compacto);
                            }
                            m.aviso.clear();
                        }
                        Err(err) => {
                            m.tractos[pos].rango_texto = limpio;
                            m.aviso = err.to_string();
                        }
                    }
                }
            }
            if let Some(ui) = ui_weak.upgrade() {
                refrescar_modal_pdf_ui(&ui, &modal.borrow());
            }
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        ventana.on_modal_eliminar_tracto(move |idx| {
            {
                let mut m = modal.borrow_mut();
                if idx >= 0 && (idx as usize) < m.tractos.len() {
                    m.tractos.remove(idx as usize);
                    if m.tractos.is_empty() {
                        let base = m.nombre_base.clone();
                        m.tractos.push(TractoBorrador {
                            nombre_archivo: format!("{base}_parte1.pdf"),
                            nombre_personalizado: false,
                            rango_texto: String::new(),
                            paginas: Vec::new(),
                        });
                    }
                    m.tracto_activo = m.tracto_activo.min(m.tractos.len() - 1);
                }
            }
            if let Some(ui) = ui_weak.upgrade() {
                refrescar_modal_pdf_ui(&ui, &modal.borrow());
            }
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        ventana.on_modal_aplicar_entrada_rapida(move |entrada| {
            {
                let mut m = modal.borrow_mut();
                let total = m.total_paginas;
                let base = m.nombre_base.clone();
                let segmentos: Vec<&str> = entrada
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();

                if segmentos.is_empty() {
                    m.aviso = "Escribe uno o más rangos separados por coma (ej. 1-5, 6-15, 16)."
                        .to_string();
                } else {
                    let mut nuevos = Vec::with_capacity(segmentos.len());
                    let mut error_msg: Option<String> = None;

                    for (i, seg) in segmentos.iter().enumerate() {
                        match parsear_rango_paginas(seg, total) {
                            Ok(mut pags) => {
                                pags.sort_unstable();
                                pags.dedup();
                                let rango = compactar_paginas_a_texto(&pags);
                                nuevos.push(TractoBorrador {
                                    nombre_archivo: nombre_tracto_sugerido(&base, i + 1, &rango),
                                    nombre_personalizado: false,
                                    rango_texto: rango,
                                    paginas: pags,
                                });
                            }
                            Err(err) => {
                                error_msg = Some(err.to_string());
                                break;
                            }
                        }
                    }

                    if let Some(err) = error_msg {
                        m.aviso = err;
                    } else {
                        m.tractos = nuevos;
                        m.tracto_activo = 0;
                        m.ultima_pagina_clic = None;
                        m.aviso.clear();
                    }
                }
            }
            if let Some(ui) = ui_weak.upgrade() {
                refrescar_modal_pdf_ui(&ui, &modal.borrow());
            }
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        let cola = controlador_cola.clone();
        ventana.on_modal_modo_todas_por_pagina(move || {
            let tarea_id = {
                let mut m = modal.borrow_mut();
                let id = m.tarea_id;
                liberar_recursos_modal(&mut m);
                id
            };
            if let Some(ui) = ui_weak.upgrade() {
                cerrar_modal_ui(&ui);
            }
            cola.enviar(ComandoCola::ActualizarTractosPdf {
                id: tarea_id,
                tractos: Vec::new(),
            });
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        let cola = controlador_cola.clone();
        ventana.on_modal_guardar_division(move || {
            let (tarea_id, tractos_finales) = {
                let mut m = modal.borrow_mut();
                let id = m.tarea_id;
                let tractos: Vec<TractoPdf> = m
                    .tractos
                    .iter()
                    .filter(|t| !t.paginas.is_empty())
                    .map(|t| TractoPdf {
                        nombre_salida: t.nombre_archivo.clone(),
                        paginas: t.paginas.clone(),
                    })
                    .collect();
                liberar_recursos_modal(&mut m);
                (id, tractos)
            };
            if let Some(ui) = ui_weak.upgrade() {
                cerrar_modal_ui(&ui);
            }
            cola.enviar(ComandoCola::ActualizarTractosPdf {
                id: tarea_id,
                tractos: tractos_finales,
            });
        });
    }

    {
        let ui_weak = ventana.as_weak();
        let modal = Rc::clone(&estado_modal);
        ventana.on_modal_cerrar_division(move || {
            liberar_recursos_modal(&mut modal.borrow_mut());
            if let Some(ui) = ui_weak.upgrade() {
                cerrar_modal_ui(&ui);
            }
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

        let modal_timer = Rc::clone(&estado_modal);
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

            // Recibir miniaturas renderizadas en segundo plano para el modal abierto (lazy rendering).
            let mut nuevas_miniaturas = false;
            while let Ok(min) = rx_miniaturas.try_recv() {
                let mut m = modal_timer.borrow_mut();
                if m.abierto && m.tarea_id == min.tarea_id {
                    let buffer =
                        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&min.rgba, min.ancho, min.alto);
                    m.miniaturas.insert(min.pagina, Image::from_rgba8(buffer));
                    nuevas_miniaturas = true;
                }
            }
            if nuevas_miniaturas {
                if let Some(ui) = ui_weak.upgrade() {
                    refrescar_modal_pdf_ui(&ui, &modal_timer.borrow());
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

        let resumen_division = match &tarea.opciones {
            OpcionesConversion::Pdf(op) if !op.tractos.is_empty() => {
                resumen_tractos_pdf(&op.tractos)
            }
            _ => String::new(),
        };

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
            resumen_division: SharedString::from(resumen_division),
        });
    }

    // Actualizar panel derecho dinámico según el destino de la tarea seleccionada.
    if let Some(sel_id) = vista.tarea_seleccionada_id {
        if let Some(tarea_sel) = instantanea.tareas.iter().find(|t| t.id == sel_id) {
            let tipo_panel = calcular_tipo_panel_dinamico(tarea_sel);
            let destino = tarea_sel.opciones.formato_salida();
            let resumen_div_sel = match &tarea_sel.opciones {
                OpcionesConversion::Pdf(op) if !op.tractos.is_empty() => {
                    resumen_tractos_pdf(&op.tractos)
                }
                _ => String::new(),
            };
            ventana.set_tipo_panel_activo(tipo_panel);
            ventana.set_formato_activo(SharedString::from(destino));
            ventana.set_resumen_division_pdf(SharedString::from(resumen_div_sel));
            ventana.set_contexto_panel(SharedString::from(format!(
                "{} → {}",
                tarea_sel.archivo.nombre, destino
            )));
        }
    } else {
        ventana.set_tipo_panel_activo(0);
        ventana.set_formato_activo(SharedString::from("PNG"));
        ventana.set_resumen_division_pdf(SharedString::from(""));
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

fn nombre_tracto_sugerido(nombre_base: &str, indice_1: usize, rango: &str) -> String {
    let limpio = rango.replace(", ", "_").replace(' ', "");
    if limpio.is_empty() {
        format!("{nombre_base}_parte{indice_1}.pdf")
    } else {
        format!("{nombre_base}_pags_{limpio}.pdf")
    }
}

fn lanzar_lote_miniaturas(
    handle: &tokio::runtime::Handle,
    tarea_id: u64,
    ruta: PathBuf,
    desde: u32,
    hasta: u32,
    cancelar: Arc<AtomicBool>,
    tx: tokio::sync::mpsc::UnboundedSender<MiniaturaLista>,
) {
    handle.spawn_blocking(move || {
        for pag in desde..=hasta {
            if cancelar.load(Ordering::SeqCst) {
                break;
            }
            if let Ok((rgba, ancho, alto)) = renderizar_miniatura_pagina(&ruta, pag, 140) {
                if cancelar.load(Ordering::SeqCst) {
                    break;
                }
                let _ = tx.send(MiniaturaLista {
                    tarea_id,
                    pagina: pag,
                    rgba,
                    ancho,
                    alto,
                });
            }
        }
    });
}

fn liberar_recursos_modal(modal: &mut EstadoModalPdf) {
    modal.cancelar_render.store(true, Ordering::SeqCst);
    modal.abierto = false;
    modal.miniaturas.clear();
    modal.miniaturas.shrink_to_fit();
    modal.tractos.clear();
    modal.aviso.clear();
}

fn cerrar_modal_ui(ventana: &VentanaPrincipal) {
    ventana.set_modal_dividir_visible(false);
    ventana.set_modal_filas_miniaturas(ModelRc::from(Rc::new(VecModel::default())));
    ventana.set_modal_tractos(ModelRc::from(Rc::new(VecModel::default())));
    ventana.set_modal_aviso(SharedString::from(""));
}

fn refrescar_modal_pdf_ui(ventana: &VentanaPrincipal, modal: &EstadoModalPdf) {
    // Mapa rápido página -> índice de tracto asignado
    let mut asignacion: HashMap<u32, usize> = HashMap::new();
    for (idx, tr) in modal.tractos.iter().enumerate() {
        for &p in &tr.paginas {
            asignacion.insert(p, idx);
        }
    }

    let mut filas: Vec<FilaMiniaturasUI> = Vec::new();
    let mut fila_actual: Vec<MiniaturaPaginaUI> = Vec::with_capacity(COLUMNAS_MINIATURAS);

    for pag in 1..=modal.paginas_solicitadas {
        let (cargada, imagen) = match modal.miniaturas.get(&pag) {
            Some(img) => (true, img.clone()),
            None => (false, Image::default()),
        };
        let (tracto_indice, etiqueta_tracto) = match asignacion.get(&pag) {
            Some(&idx) => (idx as i32, format!("T{}", idx + 1)),
            None => (-1, String::new()),
        };

        fila_actual.push(MiniaturaPaginaUI {
            numero: pag as i32,
            cargada,
            imagen,
            tracto_indice,
            etiqueta_tracto: SharedString::from(etiqueta_tracto),
        });

        if fila_actual.len() == COLUMNAS_MINIATURAS {
            filas.push(FilaMiniaturasUI {
                paginas: ModelRc::from(Rc::new(VecModel::from(std::mem::take(&mut fila_actual)))),
            });
        }
    }
    if !fila_actual.is_empty() {
        filas.push(FilaMiniaturasUI {
            paginas: ModelRc::from(Rc::new(VecModel::from(fila_actual))),
        });
    }

    let tractos_ui: Vec<TractoPdfUI> = modal
        .tractos
        .iter()
        .enumerate()
        .map(|(idx, tr)| TractoPdfUI {
            indice: idx as i32,
            titulo: SharedString::from(format!("Tracto {}", idx + 1)),
            nombre_archivo: SharedString::from(tr.nombre_archivo.as_str()),
            rango_texto: SharedString::from(tr.rango_texto.as_str()),
            total_paginas: tr.paginas.len() as i32,
            activo: idx == modal.tracto_activo,
        })
        .collect();

    let tractos_resumen: Vec<TractoPdf> = modal
        .tractos
        .iter()
        .map(|t| TractoPdf {
            nombre_salida: t.nombre_archivo.clone(),
            paginas: t.paginas.clone(),
        })
        .collect();

    ventana.set_modal_pdf_total_paginas(modal.total_paginas as i32);
    ventana.set_modal_pdf_paginas_cargadas(modal.miniaturas.len() as i32);
    ventana.set_modal_filas_miniaturas(ModelRc::from(Rc::new(VecModel::from(filas))));
    ventana.set_modal_tractos(ModelRc::from(Rc::new(VecModel::from(tractos_ui))));
    ventana.set_modal_resumen_division(SharedString::from(resumen_tractos_pdf(&tractos_resumen)));
    ventana.set_modal_aviso(SharedString::from(modal.aviso.as_str()));
}
