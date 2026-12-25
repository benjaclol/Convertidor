//! Definición de tareas individuales de conversión y sus estados.

use std::path::PathBuf;

use crate::modelos::archivo::InfoArchivo;
use crate::modelos::conversion::OpcionesConversion;

/// Estados claramente diferenciados del ciclo de vida de una tarea.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EstadoTarea {
    Pendiente,
    Preparando,
    Procesando,
    Completado,
    Cancelado,
    Error,
}

impl EstadoTarea {
    /// Etiqueta visible en español para la interfaz gráfica.
    pub fn etiqueta(self) -> &'static str {
        match self {
            Self::Pendiente => "Pendiente",
            Self::Preparando => "Preparando",
            Self::Procesando => "Procesando",
            Self::Completado => "Completado",
            Self::Cancelado => "Cancelado",
            Self::Error => "Error",
        }
    }

    /// Código numérico del estado para estilos visuales en Slint.
    pub fn codigo_ui(self) -> i32 {
        match self {
            Self::Pendiente => 0,
            Self::Preparando => 1,
            Self::Procesando => 2,
            Self::Completado => 3,
            Self::Cancelado => 4,
            Self::Error => 5,
        }
    }

    /// Indica si la tarea puede eliminarse de la cola de forma segura.
    pub fn puede_eliminarse(self) -> bool {
        !matches!(self, Self::Preparando | Self::Procesando)
    }
}

/// Trabajo individual dentro de la cola de conversiones.
#[derive(Debug, Clone)]
pub struct TareaConversion {
    pub id: u64,
    pub archivo: InfoArchivo,
    pub opciones: OpcionesConversion,
    pub estado: EstadoTarea,
    /// Información adicional del archivo de origen (p. ej. dimensiones en píxeles).
    pub detalle_origen: Option<String>,
    /// Progreso real entre `0.0` y `1.0`, o `None` si el porcentaje no es determinable.
    pub progreso: Option<f32>,
    pub mensaje_error: Option<String>,
    pub ruta_salida: Option<PathBuf>,
    pub tamano_salida_bytes: Option<u64>,
    pub duracion_ms: Option<u64>,
}

impl TareaConversion {
    /// Crea una nueva tarea en estado `Pendiente`.
    pub fn nueva(id: u64, archivo: InfoArchivo, opciones: OpcionesConversion) -> Self {
        Self {
            id,
            archivo,
            opciones,
            estado: EstadoTarea::Pendiente,
            detalle_origen: None,
            progreso: Some(0.0),
            mensaje_error: None,
            ruta_salida: None,
            tamano_salida_bytes: None,
            duracion_ms: None,
        }
    }
}
