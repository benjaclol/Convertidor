//! Registro del atajo global de teclado `Ctrl + Shift + K` mediante `global-hotkey`.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::error::{ErrorApp, ResultadoApp};

/// Gestor del atajo global `Ctrl + Shift + K`.
pub struct GestorAtajos {
    _manager: GlobalHotKeyManager,
    atajo: HotKey,
}

impl GestorAtajos {
    /// Registra el atajo global `Ctrl + Shift + K` en Windows.
    ///
    /// Si otra aplicación ya tiene registrado ese atajo, devuelve un error controlado
    /// para que la aplicación informe al usuario sin interrumpir su ejecución.
    pub fn registrar_ctrl_shift_k() -> ResultadoApp<Self> {
        let manager = GlobalHotKeyManager::new().map_err(|err| {
            ErrorApp::ErrorInterfaz(format!(
                "No se pudo inicializar el gestor de atajos globales: {err}"
            ))
        })?;

        let atajo = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyK);
        manager.register(atajo).map_err(|err| {
            ErrorApp::ErrorInterfaz(format!(
                "No se pudo registrar el atajo global Ctrl + Shift + K (puede estar en uso por otra aplicación): {err}"
            ))
        })?;

        Ok(Self {
            _manager: manager,
            atajo,
        })
    }

    /// Comprueba de forma no bloqueante si se pulsó `Ctrl + Shift + K`.
    pub fn fue_pulsado(&self) -> bool {
        let mut activado = false;
        while let Ok(evento) = GlobalHotKeyEvent::receiver().try_recv() {
            if evento.id == self.atajo.id() && evento.state == HotKeyState::Pressed {
                activado = true;
            }
        }
        activado
    }
}
