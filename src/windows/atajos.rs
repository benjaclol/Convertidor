//! Registro de atajos globales de teclado mediante `global-hotkey` (Fase 6).

/// Gestor del atajo global `Ctrl + Shift + K`.
#[derive(Debug, Default)]
pub struct GestorAtajos;

impl GestorAtajos {
    /// Crea la instancia base (el registro con `global-hotkey` se activa en la Fase 6).
    pub fn nuevo() -> Self {
        Self
    }
}
