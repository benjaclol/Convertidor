//! Servicio de notificaciones nativas de escritorio para Windows usando `notify-rust`.
//!
//! Solo envía avisos para eventos relevantes (conversión completada, fin de cola o error
//! importante), evitando saturar al usuario durante el progreso intermedio.

use notify_rust::Notification;

use crate::cola::gestor::EventoNotificacion;

/// Construye el título y el cuerpo en español para un evento de la cola.
pub fn formatear_notificacion(evento: &EventoNotificacion) -> (String, String) {
    match evento {
        EventoNotificacion::TareaCompletada { nombre_archivo } => (
            "Conversión completada".to_string(),
            format!("Se convirtió correctamente: {nombre_archivo}"),
        ),
        EventoNotificacion::ColaFinalizada {
            completados,
            errores,
            cancelados,
        } => {
            let mut partes = vec![format!("{completados} completado(s)")];
            if *errores > 0 {
                partes.push(format!("{errores} con error"));
            }
            if *cancelados > 0 {
                partes.push(format!("{cancelados} cancelado(s)"));
            }
            (
                "Cola de conversiones finalizada".to_string(),
                partes.join(" · "),
            )
        }
        EventoNotificacion::ErrorImportante {
            nombre_archivo,
            detalle,
        } => (
            "Error en la conversión".to_string(),
            format!("{nombre_archivo}: {detalle}"),
        ),
    }
}

/// Envía una notificación de escritorio en Windows si las notificaciones están habilitadas.
pub fn notificar_evento(evento: &EventoNotificacion, habilitado: bool) {
    if !habilitado {
        return;
    }

    let (titulo, cuerpo) = formatear_notificacion(evento);
    let _ = Notification::new()
        .appname("Convertidor Local")
        .summary(&titulo)
        .body(&cuerpo)
        .show();
}
