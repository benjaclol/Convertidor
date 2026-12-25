//! Pruebas de integración de componentes de Windows: icono de bandeja,
//! formato de notificaciones y registro de atajo global (Fase 6).

use convertidor_local::cola::gestor::EventoNotificacion;
use convertidor_local::servicios::notificaciones::{formatear_notificacion, notificar_evento};
use convertidor_local::windows::bandeja::generar_pixels_icono_32x32;

#[test]
fn genera_icono_bandeja_rgba_valido() {
    let (pixels, ancho, alto) = generar_pixels_icono_32x32();
    assert_eq!((ancho, alto), (32, 32));
    assert_eq!(pixels.len(), (32 * 32 * 4) as usize);
    // El píxel central debe ser opaco
    let centro = ((16 * 32 + 16) * 4) as usize;
    assert_eq!(pixels[centro + 3], 255);
}

#[test]
fn formatea_notificaciones_en_espanol_correctamente() {
    let (t1, c1) = formatear_notificacion(&EventoNotificacion::TareaCompletada {
        nombre_archivo: "vacaciones.png".to_string(),
    });
    assert!(t1.contains("completada"));
    assert!(c1.contains("vacaciones.png"));

    let (t2, c2) = formatear_notificacion(&EventoNotificacion::ColaFinalizada {
        completados: 3,
        errores: 1,
        cancelados: 0,
    });
    assert!(t2.contains("finalizada"));
    assert!(c2.contains("3 completado"));
    assert!(c2.contains("1 con error"));

    let (t3, c3) = formatear_notificacion(&EventoNotificacion::ErrorImportante {
        nombre_archivo: "video.mp4".to_string(),
        detalle: "Archivo dañado".to_string(),
    });
    assert!(t3.contains("Error"));
    assert!(c3.contains("video.mp4"));

    // Deshabilitado no debe fallar ni bloquear
    notificar_evento(
        &EventoNotificacion::TareaCompletada {
            nombre_archivo: "prueba.png".to_string(),
        },
        false,
    );
}
