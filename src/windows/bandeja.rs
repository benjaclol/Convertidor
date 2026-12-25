//! Integración con la bandeja del sistema de Windows mediante `tray-icon` (Fase 6).

/// Controlador de la bandeja del sistema.
#[derive(Debug, Default)]
pub struct BandejaSistema;

impl BandejaSistema {
    /// Crea la instancia base (la integración completa con `tray-icon` se activa en la Fase 6).
    pub fn nueva() -> Self {
        Self
    }
}
