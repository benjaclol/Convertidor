# Convertidor Local

Aplicación nativa de escritorio para Windows desarrollada 100 % en **Rust** y **Slint**, diseñada para convertir, comprimir y manipular **imágenes, documentos PDF, audio y video** de manera completamente local.

Sin anuncios, sin cuentas, sin suscripciones, sin telemetría y sin subir archivos a la nube.

---

## Características principales

### Imágenes (`image`)
* Formatos: **PNG, JPG/JPEG, WEBP, BMP, TIFF, GIF, ICO** y exportación directa a **PDF**.
* Redimensionamiento proporcional y dimensiones personalizadas (`Lanczos3`).
* Control de calidad JPEG, compresión PNG y preservación de transparencia en formatos compatibles (con aplanamiento limpio sobre blanco al exportar a JPG/BMP).
* Validación de límites reales por formato (p. ej. 256×256 px para ICO).

### Documentos PDF (`lopdf` + `pdfium-render` / `pdfium.dll`)
* Unir varios PDFs en un único documento.
* Dividir un PDF en documentos individuales por página.
* Extraer páginas específicas e intervalos (p. ej. `1, 3-5, 8`).
* Rotar páginas (90°, 180°, 270°) acumulando sobre la rotación previa.
* Convertir una o varias imágenes en PDF.
* Renderizar PDF a **PNG** y **JPG** mediante PDFium local.
* Extraer imágenes incrustadas cuando el formato interno es compatible.

### Audio y Video (`FFmpeg` asíncrono)
* **Audio:** MP3, WAV, FLAC, AAC, OGG, M4A, WMA (control de bitrate, frecuencia de muestreo, canales y extracción de audio desde video).
* **Video:** MP4, MKV, AVI, MOV, WEBM, WMV, MPEG (cambio de resolución, FPS, calidad CRF, conservar/eliminar audio, subtítulos en contenedores compatibles y extracción directa a MP3/WAV).
* Ejecución asíncrona con `tokio::process::Command` sin ventana de consola (`CREATE_NO_WINDOW`), sin concatenación de shell, con seguimiento real del progreso mediante `-progress pipe:1`.

### Cola secuencial, privacidad e integración nativa con Windows
* **Cola secuencial reactiva:** procesa un archivo a la vez sin bloquear la interfaz, con cancelación real de procesos FFmpeg hijos, reintentos, continuación ante errores y verificación de espacio libre en disco (`GetDiskFreeSpaceExW`).
* **Temporales seguros por RAII (`tempfile`):** limpieza automática al finalizar, cancelar o fallar, y transferencia O(1) (`rename`) cuando origen y destino comparten volumen.
* **Arrastrar y soltar nativo (Drag & Drop):** recepción directa de uno o varios archivos vía `winit`.
* **Bandeja del sistema (`tray-icon`):** cerrar la ventana minimiza a la bandeja manteniendo la cola activa; menú con *Mostrar*, *Ocultar* y *Salir completamente*.
* **Atajo global (`global-hotkey`):** `Ctrl + Shift + K` alterna, restaura y enfoca la ventana.
* **Notificaciones (`notify-rust`):** avisos nativos al completar conversiones, terminar la cola o ante errores importantes.

---

## Estructura del proyecto

```text
Convertidor/
├── Cargo.toml
├── build.rs
├── LICENSE
├── THIRD_PARTY_LICENSES.md
├── ui/                         # Interfaz nativa Slint (modo oscuro)
│   ├── main.slint
│   ├── tema.slint
│   └── componentes/
├── src/
│   ├── main.rs                 # Punto de entrada mínimo
│   ├── lib.rs                  # Exportación de módulos
│   ├── app.rs                  # Coordinador UI ↔ Tokio ↔ Windows
│   ├── config.rs               # Preferencias locales (sin historiales)
│   ├── error.rs                # Errores centralizados en español
│   ├── modelos/                # Categorías, archivos y opciones
│   ├── cola/                   # Gestor secuencial y tareas
│   ├── conversiones/           # Motores de imágenes, PDF, audio y video
│   ├── servicios/              # Archivos, temporales, FFmpeg y notificaciones
│   └── windows/                # Bandeja del sistema y atajo global
├── resources/                  # Icono, licencias y binarios externos (ffmpeg.exe, pdfium.dll)
├── installer/
│   └── instalador.iss          # Script de Inno Setup 6
└── tests/                      # Pruebas unitarias y de integración
```

---

## Compilación y pruebas

Requisitos en Windows (x64):
* Rust estable (`x86_64-pc-windows-msvc`) y Visual Studio Build Tools (C++).
* `resources/ffmpeg.exe` y `resources/pdfium.dll` (ver [resources/README.md](resources/README.md)).

```powershell
# Verificar compilación
cargo check --tests

# Ejecutar toda la suite de pruebas
cargo test

# Compilar en modo Release optimizado
cargo build --release
```

### Generación del instalador de Windows (Inno Setup 6)

```powershell
& "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" installer\instalador.iss
```

El instalador generado se guardará en `installer\Output\ConvertidorLocal-Setup-0.1.0.exe` e incluye el ejecutable principal, `ffmpeg.exe`, `pdfium.dll`, el icono, licencias, accesos directos y desinstalador.

---

## Licencias

* Código propio: **MIT** (ver [LICENSE](LICENSE)).
* Componentes de terceros (FFmpeg, PDFium, Slint y crates Rust): ver [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
