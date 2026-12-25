//! Integración nativa con la bandeja del sistema de Windows mediante `tray-icon`.
//!
//! Mantiene la aplicación activa en segundo plano cuando el usuario cierra la ventana
//! y ofrece opciones para mostrar, ocultar o salir completamente.

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::error::{ErrorApp, ResultadoApp};

/// Acciones disponibles desde el icono o menú de la bandeja del sistema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccionBandeja {
    Mostrar,
    Ocultar,
    Alternar,
    Salir,
}

/// Controlador de la bandeja del sistema de Windows.
pub struct BandejaSistema {
    _icono: TrayIcon,
    id_mostrar: MenuId,
    id_ocultar: MenuId,
    id_salir: MenuId,
}

impl BandejaSistema {
    /// Crea el icono en la bandeja del sistema con su menú contextual en español.
    pub fn nueva() -> ResultadoApp<Self> {
        let menu = Menu::new();
        let item_mostrar = MenuItem::new("Mostrar ventana", true, None);
        let item_ocultar = MenuItem::new("Ocultar ventana", true, None);
        let item_salir = MenuItem::new("Salir completamente", true, None);

        let id_mostrar = item_mostrar.id().clone();
        let id_ocultar = item_ocultar.id().clone();
        let id_salir = item_salir.id().clone();

        menu.append(&item_mostrar)
            .and_then(|_| menu.append(&item_ocultar))
            .and_then(|_| menu.append(&PredefinedMenuItem::separator()))
            .and_then(|_| menu.append(&item_salir))
            .map_err(|err| {
                ErrorApp::ErrorInterfaz(format!(
                    "No se pudo construir el menú de la bandeja del sistema: {err}"
                ))
            })?;

        let icono = construir_icono_rgba()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Convertidor Local — 100 % local")
            .with_icon(icono)
            .build()
            .map_err(|err| {
                ErrorApp::ErrorInterfaz(format!(
                    "No se pudo crear el icono en la bandeja del sistema: {err}"
                ))
            })?;

        Ok(Self {
            _icono: tray,
            id_mostrar,
            id_ocultar,
            id_salir,
        })
    }

    /// Comprueba de forma no bloqueante si el usuario interactuó con el menú o el icono.
    pub fn sondear_accion(&self) -> Option<AccionBandeja> {
        if let Ok(evento_menu) = MenuEvent::receiver().try_recv() {
            if evento_menu.id == self.id_mostrar {
                return Some(AccionBandeja::Mostrar);
            }
            if evento_menu.id == self.id_ocultar {
                return Some(AccionBandeja::Ocultar);
            }
            if evento_menu.id == self.id_salir {
                return Some(AccionBandeja::Salir);
            }
        }

        while let Ok(evento_tray) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = evento_tray
            {
                return Some(AccionBandeja::Alternar);
            }
        }

        None
    }
}

/// Genera un icono RGBA de 32×32 píxeles limpio y reconocible para la bandeja del sistema.
pub fn generar_pixels_icono_32x32() -> (Vec<u8>, u32, u32) {
    let tam = 32u32;
    let mut rgba = vec![0u8; (tam * tam * 4) as usize];

    for y in 0..tam {
        for x in 0..tam {
            let idx = ((y * tam + x) * 4) as usize;
            // Esquinas suavemente redondeadas
            let dx = if x < 6 {
                6 - x
            } else if x >= tam - 6 {
                x - (tam - 7)
            } else {
                0
            };
            let dy = if y < 6 {
                6 - y
            } else if y >= tam - 6 {
                y - (tam - 7)
            } else {
                0
            };
            if dx * dx + dy * dy > 36 {
                continue;
            }

            // Fondo azul acento (#3B82F6) con símbolo central blanco (flechas de conversión)
            let es_simbolo = ((8..=23).contains(&x) && (11..=13).contains(&y))
                || ((8..=23).contains(&x) && (19..=21).contains(&y))
                || ((20..=24).contains(&x) && (9..=15).contains(&y) && (x - 20) <= (15 - y))
                || ((7..=11).contains(&x) && (17..=23).contains(&y) && (11 - x) <= (y - 17));

            if es_simbolo {
                rgba[idx] = 255;
                rgba[idx + 1] = 255;
                rgba[idx + 2] = 255;
                rgba[idx + 3] = 255;
            } else {
                rgba[idx] = 59;
                rgba[idx + 1] = 130;
                rgba[idx + 2] = 246;
                rgba[idx + 3] = 255;
            }
        }
    }

    (rgba, tam, tam)
}

fn construir_icono_rgba() -> ResultadoApp<Icon> {
    let (rgba, ancho, alto) = generar_pixels_icono_32x32();
    Icon::from_rgba(rgba, ancho, alto).map_err(|err| {
        ErrorApp::ErrorInterfaz(format!("No se pudo generar el icono de la bandeja: {err}"))
    })
}
