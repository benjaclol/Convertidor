# Avisos legales y licencias de terceros

**Convertidor Local** incorpora y utiliza los siguientes componentes de software libre y de código abierto:

## 1. Componentes binarios redistribuidos

### FFmpeg (`ffmpeg.exe`)
* **Origen:** Compilación estable oficial de Windows x64 (`ffmpeg-release-essentials` de Gyan.dev, referenciada por [ffmpeg.org](https://ffmpeg.org/)).
* **Licencia:** GNU General Public License v3.0 (GPLv3). Ver el texto completo en `resources/LICENSE-FFMPEG.txt`.
* **Uso:** Convertidor Local invoca `ffmpeg.exe` como proceso externo independiente sin enlace estático. El código fuente correspondiente de FFmpeg puede obtenerse en [https://ffmpeg.org/download.html](https://ffmpeg.org/download.html).

### PDFium (`pdfium.dll`)
* **Origen:** Compilación precompilada Windows x64 de `bblanchon/pdfium-binaries` basada en Chromium PDFium.
* **Licencia:** BSD 3-Clause License. Ver el texto completo en `resources/LICENSE-PDFIUM.txt`.
* **Uso:** Cargado dinámicamente en tiempo de ejecución mediante `pdfium-render` para renderizar páginas PDF a PNG y JPG de forma local.

## 2. Bibliotecas Rust principales

| Crate | Licencia | Uso principal |
| :--- | :--- | :--- |
| `slint` / `slint-build` | GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-commercial | Interfaz gráfica nativa |
| `tokio` | MIT | Runtime asíncrono y canales `mpsc` |
| `image` | MIT OR Apache-2.0 | Procesamiento y codificación de imágenes |
| `lopdf` | MIT | Manipulación estructural de documentos PDF |
| `pdfium-render` | MIT OR Apache-2.0 | Enlace dinámico seguro a `pdfium.dll` |
| `tempfile` | MIT OR Apache-2.0 | Directorios temporales con limpieza RAII |
| `tray-icon` | MIT OR Apache-2.0 | Bandeja del sistema de Windows |
| `global-hotkey` | MIT OR Apache-2.0 | Atajo global `Ctrl + Shift + K` |
| `notify-rust` | MIT OR Apache-2.0 | Notificaciones de escritorio |
| `rfd` | MIT | Diálogos nativos de archivos y carpetas |
| `serde` / `toml` | MIT OR Apache-2.0 | Persistencia de preferencias locales |
| `directories` | MIT OR Apache-2.0 | Rutas estándar de perfil de Windows |
| `thiserror` | MIT OR Apache-2.0 | Manejo centralizado de errores |

> **Nota sobre Slint:** Si se distribuye comercialmente con código propietario, revisa los términos de la licencia *Slint Royalty-free 2.0* o *Slint Commercial*; en distribución bajo licencia compatible con GPLv3 se cumplen íntegramente sus requisitos.
