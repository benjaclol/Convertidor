# Recursos externos de Convertidor Local

Los binarios nativos grandes (`*.dll`, `*.exe`) se excluyen del historial de Git mediante `.gitignore` y se empaquetan en el instalador de Windows durante la Fase 8.

## Motores incluidos en compilación/distribución

1. **`pdfium.dll`** (Windows x64)
   - Origen: `bblanchon/pdfium-binaries` (compilación precompilada de Chromium PDFium).
   - Licencia: BSD-3-Clause (ver `LICENSE-PDFIUM.txt`).
   - Uso: renderizado local de páginas PDF a imágenes PNG y JPG.

2. **`ffmpeg.exe`** (Windows x64)
   - Origen: Gyan.dev `ffmpeg-release-essentials` (compilación estable oficial referenciada por ffmpeg.org).
   - Licencia: GPL v3 (ver `LICENSE-FFMPEG.txt`). Se invoca como proceso externo independiente sin enlace estático.
   - Uso: conversión, compresión y extracción local de audio y video.
