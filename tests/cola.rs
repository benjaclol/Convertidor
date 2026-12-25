//! Pruebas de integración del sistema de cola secuencial, cancelación real,
//! reintentos, manejo de errores y verificación de espacio en disco (Fase 5).

use std::fs;
use std::path::Path;
use std::time::Duration;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use tokio::sync::mpsc;

use convertidor_local::cola::gestor::{
    ComandoCola, EventoNotificacion, InstantaneaCola, ParametrosInicioCola, iniciar_gestor_cola,
};
use convertidor_local::cola::tarea::EstadoTarea;
use convertidor_local::config::PoliticaSobrescritura;
use convertidor_local::error::ErrorApp;
use convertidor_local::modelos::conversion::OpcionesImagen;
use convertidor_local::servicios::archivos::{espacio_libre_en_ruta, verificar_espacio_disponible};
use convertidor_local::servicios::ffmpeg::{crear_comando_ffmpeg, resolver_ruta_ffmpeg};
use convertidor_local::servicios::temporales::EspacioTemporal;

fn crear_png_simple(ruta: &Path) {
    let img = RgbImage::from_pixel(64, 64, Rgb([40, 140, 220]));
    DynamicImage::ImageRgb8(img)
        .save_with_format(ruta, ImageFormat::Png)
        .expect("debe crear PNG");
}

async fn esperar_fin_cola(rx: &mut mpsc::UnboundedReceiver<InstantaneaCola>) -> InstantaneaCola {
    let limite = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(limite);

    loop {
        tokio::select! {
            _ = &mut limite => panic!("tiempo de espera agotado esperando el fin de la cola"),
            ev = rx.recv() => {
                let inst = ev.expect("el canal de eventos se cerró inesperadamente");
                let activas = inst
                    .tareas
                    .iter()
                    .filter(|t| matches!(t.estado, EstadoTarea::Preparando | EstadoTarea::Procesando))
                    .count();
                assert!(
                    activas <= 1,
                    "la cola debe ser estrictamente secuencial (máximo 1 tarea activa, vistas: {activas})"
                );
                if !inst.procesando && matches!(inst.evento_notificacion, Some(EventoNotificacion::ColaFinalizada { .. })) {
                    return inst;
                }
            }
        }
    }
}

#[test]
fn verifica_espacio_libre_y_detecta_falta_de_espacio() {
    let tmp = EspacioTemporal::nuevo("espacio").expect("temporal");
    let libre = espacio_libre_en_ruta(tmp.ruta()).expect("debe consultar espacio libre en Windows");
    assert!(libre > 0);

    // Exigir u64::MAX bytes debe producir ErrorApp::EspacioInsuficiente
    let res = verificar_espacio_disponible(tmp.ruta(), u64::MAX);
    assert!(matches!(res, Err(ErrorApp::EspacioInsuficiente(_))));
}

#[tokio::test]
async fn cola_procesa_secuencialmente_continua_tras_error_y_reintenta() {
    let tmp = EspacioTemporal::nuevo("cola_seq").expect("temporal");
    let salida_dir = tmp.ruta_archivo("salidas");
    fs::create_dir_all(&salida_dir).unwrap();

    let img1 = tmp.ruta_archivo("01_valida.png");
    let img_danada = tmp.ruta_archivo("02_danada.png");
    let img3 = tmp.ruta_archivo("03_valida.png");
    crear_png_simple(&img1);
    fs::write(&img_danada, b"contenido corrupto no valido").unwrap();
    crear_png_simple(&img3);

    let (ctrl, mut rx) = iniciar_gestor_cola(&tokio::runtime::Handle::current());
    ctrl.enviar(ComandoCola::AgregarArchivos {
        rutas: vec![img1, img_danada.clone(), img3],
        formato_preferido: Some("JPG".to_string()),
    });
    let _ = rx.recv().await.unwrap();

    ctrl.enviar(ComandoCola::IniciarProcesamiento(Box::new(
        ParametrosInicioCola {
            carpeta_destino: Some(salida_dir.clone()),
            politica: PoliticaSobrescritura::RenombrarAutomaticamente,
            ruta_ffmpeg: None,
            opciones_imagen: Some(OpcionesImagen {
                formato_salida: "JPG".to_string(),
                calidad: 85,
                ..Default::default()
            }),
            opciones_pdf: None,
            opciones_audio: None,
            opciones_video: None,
        },
    )));

    let final1 = esperar_fin_cola(&mut rx).await;
    assert_eq!(final1.tareas.len(), 3);
    assert_eq!(final1.tareas[0].estado, EstadoTarea::Completado);
    assert_eq!(final1.tareas[1].estado, EstadoTarea::Error);
    assert_eq!(
        final1.tareas[2].estado,
        EstadoTarea::Completado,
        "la cola debe continuar tras un error individual"
    );

    // Reparar el archivo 2 y reintentar trabajos fallidos
    crear_png_simple(&img_danada);
    ctrl.enviar(ComandoCola::ReintentarFallidas);
    let tras_reintento = rx.recv().await.unwrap();
    assert_eq!(tras_reintento.tareas[1].estado, EstadoTarea::Pendiente);

    ctrl.enviar(ComandoCola::IniciarProcesamiento(Box::new(
        ParametrosInicioCola {
            carpeta_destino: Some(salida_dir),
            politica: PoliticaSobrescritura::RenombrarAutomaticamente,
            ruta_ffmpeg: None,
            opciones_imagen: Some(OpcionesImagen {
                formato_salida: "JPG".to_string(),
                calidad: 85,
                ..Default::default()
            }),
            opciones_pdf: None,
            opciones_audio: None,
            opciones_video: None,
        },
    )));

    let final2 = esperar_fin_cola(&mut rx).await;
    assert!(
        final2
            .tareas
            .iter()
            .all(|t| t.estado == EstadoTarea::Completado),
        "tras reintentar, todas las tareas deben completarse"
    );

    // Limpiar cola
    ctrl.enviar(ComandoCola::LimpiarCola);
    let limpia = rx.recv().await.unwrap();
    assert!(limpia.tareas.is_empty());
}

#[tokio::test]
async fn cancelacion_real_termina_ffmpeg_y_continua_con_siguiente_trabajo() {
    let ruta_ff = resolver_ruta_ffmpeg(None).expect("ffmpeg.exe");
    let tmp = EspacioTemporal::nuevo("cola_cancel").expect("temporal");
    let salida_dir = tmp.ruta_archivo("salidas");
    fs::create_dir_all(&salida_dir).unwrap();

    // Generar un video largo (30 s a 640x480) para asegurar tiempo real de cancelación con libx264/vp9
    let video_largo = tmp.ruta_archivo("video_largo.mp4");
    let estado = crear_comando_ffmpeg(&ruta_ff)
        .args([
            "-hide_banner",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=15:size=640x480:rate=30",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&video_largo)
        .status()
        .await
        .expect("genera video largo");
    assert!(estado.success());

    // Segundo trabajo rápido (imagen PNG -> JPG)
    let img_siguiente = tmp.ruta_archivo("siguiente.png");
    crear_png_simple(&img_siguiente);

    let (ctrl, mut rx) = iniciar_gestor_cola(&tokio::runtime::Handle::current());
    ctrl.enviar(ComandoCola::AgregarArchivos {
        rutas: vec![video_largo, img_siguiente],
        formato_preferido: None,
    });
    let _ = rx.recv().await.unwrap();

    // Convertir el video a WEBM (VP9 es suficientemente costoso para cancelar en vuelo)
    ctrl.enviar(ComandoCola::ActualizarFormatoPendientes {
        categoria: convertidor_local::modelos::archivo::CategoriaArchivo::Video,
        formato: "WEBM".to_string(),
    });
    let _ = rx.recv().await.unwrap();

    ctrl.enviar(ComandoCola::IniciarProcesamiento(Box::new(
        ParametrosInicioCola {
            carpeta_destino: Some(salida_dir),
            politica: PoliticaSobrescritura::RenombrarAutomaticamente,
            ruta_ffmpeg: None,
            opciones_imagen: Some(OpcionesImagen {
                formato_salida: "JPG".to_string(),
                calidad: 85,
                ..Default::default()
            }),
            opciones_pdf: None,
            opciones_audio: None,
            opciones_video: None,
        },
    )));

    // Esperar a que el video entre en estado Procesando y enviar CancelarActual
    loop {
        let ev = rx.recv().await.unwrap();
        if ev.tareas[0].estado == EstadoTarea::Procesando {
            tokio::time::sleep(Duration::from_millis(250)).await;
            ctrl.enviar(ComandoCola::CancelarActual);
            break;
        }
    }

    let final_inst = esperar_fin_cola(&mut rx).await;
    assert_eq!(
        final_inst.tareas[0].estado,
        EstadoTarea::Cancelado,
        "la tarea cancelada en vuelo debe terminar en estado Cancelado"
    );
    assert_eq!(
        final_inst.tareas[1].estado,
        EstadoTarea::Completado,
        "tras cancelar la tarea activa, la cola debe continuar y completar la siguiente"
    );
}
