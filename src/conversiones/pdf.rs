//! Motor completo de manipulaciÃƒÂ³n y renderizado de documentos PDF.
//!
//! - ManipulaciÃƒÂ³n estructural (unir, dividir, extraer/rotar pÃƒÂ¡ginas, imÃƒÂ¡genes a PDF,
//!   extraer imÃƒÂ¡genes incrustadas): `lopdf`.
//! - Renderizado de PDF a imÃƒÂ¡genes (PNG/JPG): `pdfium-render` + `pdfium.dll`.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GrayImage, ImageFormat, ImageReader, Rgb, RgbImage};
use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, ObjectId, Stream, dictionary};
use pdfium_render::prelude::{PdfRenderConfig, Pdfium};

use crate::error::{ErrorApp, ResultadoApp};
use crate::modelos::conversion::{OpcionesPdf, OperacionPdf, ResultadoConversion, TractoPdf};
use crate::servicios::archivos::mover_temporal_a_destino;
use crate::servicios::temporales::EspacioTemporal;

/// Ejecuta la operaciÃƒÂ³n PDF configurada sobre un documento individual.
pub fn procesar_pdf(
    origen: &Path,
    destino: &Path,
    opciones: &OpcionesPdf,
) -> ResultadoApp<ResultadoConversion> {
    let inicio = Instant::now();

    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }

    let carpeta_destino = destino.parent().unwrap_or_else(|| Path::new("."));

    match opciones.operacion {
        OperacionPdf::RenderizarAImagen => {
            let generados = renderizar_pdf_a_imagenes(
                origen,
                carpeta_destino,
                &opciones.formato_salida,
                opciones.dpi,
                &opciones.rango_paginas,
            )?;
            resumir_lote_generado(&generados, inicio)
        }
        OperacionPdf::Dividir => {
            let generados = if opciones.tractos.is_empty() {
                dividir_pdf(origen, carpeta_destino)?
            } else {
                dividir_pdf_por_tractos(origen, carpeta_destino, &opciones.tractos)?
            };
            resumir_lote_generado(&generados, inicio)
        }
        OperacionPdf::ExtraerPaginas => {
            extraer_paginas(origen, destino, &opciones.rango_paginas)
        }
        OperacionPdf::RotarPaginas => {
            rotar_paginas(origen, destino, &opciones.rango_paginas, opciones.rotacion_grados)
        }
        OperacionPdf::ExtraerImagenes => {
            let generados = extraer_imagenes_incrustadas(origen, carpeta_destino)?;
            resumir_lote_generado(&generados, inicio)
        }
        OperacionPdf::Unir => Err(ErrorApp::ErrorConversion(
            "Para unir documentos PDF, agrega al menos 2 archivos PDF a la cola.".to_string(),
        )),
    }
}

/// Parsea una expresiÃƒÂ³n de pÃƒÂ¡ginas e intervalos (p. ej. `"1, 3-5, 8"`).
/// Si la cadena estÃƒÂ¡ vacÃƒÂ­a o es `"todas"`, devuelve todas las pÃƒÂ¡ginas `1..=total_paginas`.
pub fn parsear_rango_paginas(rango: &str, total_paginas: u32) -> ResultadoApp<Vec<u32>> {
    if total_paginas == 0 {
        return Err(ErrorApp::ArchivoDanado(
            "El documento PDF no contiene pÃƒÂ¡ginas.".to_string(),
        ));
    }

    let limpio = rango.trim();
    if limpio.is_empty() || limpio.eq_ignore_ascii_case("todas") {
        return Ok((1..=total_paginas).collect());
    }

    let mut seleccionadas = Vec::new();
    let mut vistas = HashSet::new();

    for segmento in limpio.split(',') {
        let parte = segmento.trim();
        if parte.is_empty() {
            continue;
        }

        if let Some((ini_str, fin_str)) = parte.split_once('-') {
            let ini: u32 = ini_str.trim().parse().map_err(|_| {
                ErrorApp::ErrorConversion(format!("Intervalo de pÃƒÂ¡ginas invÃƒÂ¡lido: '{parte}'"))
            })?;
            let fin: u32 = fin_str.trim().parse().map_err(|_| {
                ErrorApp::ErrorConversion(format!("Intervalo de pÃƒÂ¡ginas invÃƒÂ¡lido: '{parte}'"))
            })?;

            if ini == 0 || fin == 0 || ini > fin || fin > total_paginas {
                return Err(ErrorApp::ErrorConversion(format!(
                    "El intervalo '{parte}' estÃƒÂ¡ fuera del rango vÃƒÂ¡lido (1..={total_paginas})."
                )));
            }

            for p in ini..=fin {
                if vistas.insert(p) {
                    seleccionadas.push(p);
                }
            }
        } else {
            let pagina: u32 = parte.parse().map_err(|_| {
                ErrorApp::ErrorConversion(format!("NÃƒÂºmero de pÃƒÂ¡gina invÃƒÂ¡lido: '{parte}'"))
            })?;
            if pagina == 0 || pagina > total_paginas {
                return Err(ErrorApp::ErrorConversion(format!(
                    "La pÃƒÂ¡gina {pagina} estÃƒÂ¡ fuera del rango vÃƒÂ¡lido (1..={total_paginas})."
                )));
            }
            if vistas.insert(pagina) {
                seleccionadas.push(pagina);
            }
        }
    }

    if seleccionadas.is_empty() {
        return Err(ErrorApp::ErrorConversion(
            "No se especificÃƒÂ³ ninguna pÃƒÂ¡gina vÃƒÂ¡lida.".to_string(),
        ));
    }

    Ok(seleccionadas)
}

/// Convierte una o varias imÃƒÂ¡genes en un documento PDF (una pÃƒÂ¡gina por imagen).
pub fn imagenes_a_pdf(imagenes: &[PathBuf], destino: &Path) -> ResultadoApp<ResultadoConversion> {
    let inicio = Instant::now();

    if imagenes.is_empty() {
        return Err(ErrorApp::ErrorConversion(
            "Debes proporcionar al menos una imagen para generar un PDF.".to_string(),
        ));
    }

    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let mut page_ids: Vec<Object> = Vec::with_capacity(imagenes.len());

    for ruta_img in imagenes {
        if !ruta_img.exists() {
            return Err(ErrorApp::ArchivoInexistente(ruta_img.clone()));
        }

        let imagen = ImageReader::open(ruta_img)?
            .with_guessed_format()
            .map_err(|err| ErrorApp::ArchivoDanado(format!("No se pudo leer la imagen: {err}")))?
            .decode()
            .map_err(|err| ErrorApp::ArchivoDanado(format!("Imagen invÃƒÂ¡lida o daÃƒÂ±ada: {err}")))?;

        let rgb = aplanar_sobre_blanco(&imagen);
        let (ancho_px, alto_px) = rgb.dimensions();

        // Codificar a JPEG de alta calidad para incrustar como XObject /DCTDecode.
        let mut jpeg_bytes = Vec::new();
        {
            let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, 92);
            encoder.encode_image(&rgb).map_err(|err| {
                ErrorApp::ErrorBiblioteca(format!("Error al preparar imagen para PDF: {err}"))
            })?;
        }

        let ancho_pt = ((ancho_px as f32) * 72.0 / 96.0).max(1.0);
        let alto_pt = ((alto_px as f32) * 72.0 / 96.0).max(1.0);

        let image_stream = Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => ancho_px as i64,
                "Height" => alto_px as i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
            },
            jpeg_bytes,
        );
        let image_id = doc.add_object(image_stream);

        let recursos_id = doc.add_object(dictionary! {
            "XObject" => dictionary! {
                "Im0" => image_id,
            },
        });

        let contenido = Content {
            operations: vec![
                Operation::new("q", vec![]),
                Operation::new(
                    "cm",
                    vec![
                        ancho_pt.into(),
                        0.into(),
                        0.into(),
                        alto_pt.into(),
                        0.into(),
                        0.into(),
                    ],
                ),
                Operation::new("Do", vec![Object::Name(b"Im0".to_vec())]),
                Operation::new("Q", vec![]),
            ],
        };
        let contenido_bytes = contenido.encode().map_err(|err| {
            ErrorApp::ErrorBiblioteca(format!("Error al construir pÃƒÂ¡gina PDF: {err}"))
        })?;
        let contenido_id = doc.add_object(Stream::new(dictionary! {}, contenido_bytes));

        let pagina_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), ancho_pt.into(), alto_pt.into()],
            "Resources" => recursos_id,
            "Contents" => contenido_id,
        });
        page_ids.push(pagina_id.into());
    }

    let pages_dict = dictionary! {
        "Type" => "Pages",
        "Kids" => page_ids.clone(),
        "Count" => page_ids.len() as i64,
    };
    doc.objects.insert(pages_id, Object::Dictionary(pages_dict));

    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.compress();

    guardar_documento_seguro(&mut doc, destino, inicio)
}

/// Une varios archivos PDF en un ÃƒÂºnico documento en el orden recibido.
pub fn unir_pdfs(rutas: &[PathBuf], destino: &Path) -> ResultadoApp<ResultadoConversion> {
    let inicio = Instant::now();

    if rutas.len() < 2 {
        return Err(ErrorApp::ErrorConversion(
            "Se necesitan al menos 2 archivos PDF para unir documentos.".to_string(),
        ));
    }

    let mut documentos = Vec::with_capacity(rutas.len());
    for ruta in rutas {
        if !ruta.exists() {
            return Err(ErrorApp::ArchivoInexistente(ruta.clone()));
        }
        let doc = Document::load(ruta).map_err(|err| {
            ErrorApp::ArchivoDanado(format!("No se pudo abrir el PDF {}: {err}", ruta.display()))
        })?;
        documentos.push(doc);
    }

    let mut max_id = 1u32;
    let mut paginas_combinadas: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut objetos_combinados: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut orden_paginas: Vec<ObjectId> = Vec::new();

    for mut doc in documentos {
        doc.renumber_objects_with(max_id);
        max_id = doc.max_id + 1;

        let paginas_doc: Vec<ObjectId> = doc.get_pages().into_values().collect();
        let conjunto_paginas: HashSet<ObjectId> = paginas_doc.iter().copied().collect();

        for page_id in paginas_doc {
            if let Ok(obj) = doc.get_object(page_id) {
                paginas_combinadas.insert(page_id, obj.clone());
                orden_paginas.push(page_id);
            }
        }

        for (obj_id, obj) in doc.objects {
            if conjunto_paginas.contains(&obj_id) {
                continue;
            }
            match obj.type_name().unwrap_or_default() {
                b"Catalog" | b"Pages" | b"Outlines" | b"Outline" => {}
                _ => {
                    objetos_combinados.insert(obj_id, obj);
                }
            }
        }
    }

    if orden_paginas.is_empty() {
        return Err(ErrorApp::ArchivoDanado(
            "Los documentos PDF seleccionados no contienen pÃƒÂ¡ginas vÃƒÂ¡lidas.".to_string(),
        ));
    }

    let mut resultado = Document::with_version("1.5");
    resultado.objects = objetos_combinados;
    resultado.max_id = max_id;

    let pages_id = resultado.new_object_id();
    let mut kids: Vec<Object> = Vec::with_capacity(orden_paginas.len());

    for page_id in orden_paginas {
        if let Some(mut obj_pagina) = paginas_combinadas.remove(&page_id) {
            if let Ok(dic) = obj_pagina.as_dict_mut() {
                dic.set("Parent", pages_id);
            }
            resultado.objects.insert(page_id, obj_pagina);
            kids.push(page_id.into());
        }
    }

    let pages_dict = dictionary! {
        "Type" => "Pages",
        "Kids" => kids.clone(),
        "Count" => kids.len() as i64,
    };
    resultado
        .objects
        .insert(pages_id, Object::Dictionary(pages_dict));

    let catalog_id = resultado.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    resultado.trailer.set("Root", catalog_id);
    resultado.renumber_objects();

    guardar_documento_seguro(&mut resultado, destino, inicio)
}

/// Extrae las pÃƒÂ¡ginas o intervalos indicados hacia un nuevo documento PDF.
pub fn extraer_paginas(
    origen: &Path,
    destino: &Path,
    rango: &str,
) -> ResultadoApp<ResultadoConversion> {
    let inicio = Instant::now();
    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }

    let mut doc = Document::load(origen).map_err(|err| {
        ErrorApp::ArchivoDanado(format!("No se pudo abrir el PDF {}: {err}", origen.display()))
    })?;

    let total = doc.get_pages().len() as u32;
    let conservar: HashSet<u32> = parsear_rango_paginas(rango, total)?.into_iter().collect();

    let eliminar: Vec<u32> = (1..=total).filter(|p| !conservar.contains(p)).collect();
    if !eliminar.is_empty() {
        doc.delete_pages(&eliminar);
        doc.prune_objects();
    }

    guardar_documento_seguro(&mut doc, destino, inicio)
}

/// Divide un documento PDF en archivos individuales (uno por cada pÃƒÂ¡gina).
pub fn dividir_pdf(origen: &Path, carpeta_destino: &Path) -> ResultadoApp<Vec<PathBuf>> {
    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }

    let doc_base = Document::load(origen).map_err(|err| {
        ErrorApp::ArchivoDanado(format!("No se pudo abrir el PDF {}: {err}", origen.display()))
    })?;

    let total = doc_base.get_pages().len() as u32;
    if total == 0 {
        return Err(ErrorApp::ArchivoDanado(
            "El documento PDF no contiene pÃƒÂ¡ginas.".to_string(),
        ));
    }

    fs::create_dir_all(carpeta_destino)?;
    let nombre_base = origen
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("documento");

    let mut generados = Vec::with_capacity(total as usize);
    for pagina in 1..=total {
        let mut copia = doc_base.clone();
        let eliminar: Vec<u32> = (1..=total).filter(|&p| p != pagina).collect();
        if !eliminar.is_empty() {
            copia.delete_pages(&eliminar);
            copia.prune_objects();
        }
        let ruta_salida = ruta_disponible(
            carpeta_destino,
            &format!("{nombre_base}_pagina_{pagina:03}"),
            "pdf",
        );
        guardar_documento_seguro(&mut copia, &ruta_salida, Instant::now())?;
        generados.push(ruta_salida);
    }

    Ok(generados)
}

/// Divide un documento PDF en mÃºltiples archivos de salida segÃºn los tractos/grupos definidos.
///
/// Nunca modifica el PDF original y limpia automÃ¡ticamente cualquier temporal mediante RAII.
pub fn dividir_pdf_por_tractos(
    origen: &Path,
    carpeta_destino: &Path,
    tractos: &[TractoPdf],
) -> ResultadoApp<Vec<PathBuf>> {
    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }

    let doc_base = Document::load(origen).map_err(|err| {
        ErrorApp::ArchivoDanado(format!("No se pudo abrir el PDF {}: {err}", origen.display()))
    })?;

    let total = doc_base.get_pages().len() as u32;
    if total == 0 {
        return Err(ErrorApp::ArchivoDanado(
            "El documento PDF no contiene pÃ¡ginas.".to_string(),
        ));
    }

    let tractos_validos: Vec<&TractoPdf> = tractos
        .iter()
        .filter(|t| !t.paginas.is_empty())
        .collect();

    if tractos_validos.is_empty() {
        return Err(ErrorApp::ErrorConversion(
            "Debes definir al menos un tracto con pÃ¡ginas vÃ¡lidas para dividir el PDF.".to_string(),
        ));
    }

    fs::create_dir_all(carpeta_destino)?;
    let nombre_base = origen
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("documento");

    let mut generados = Vec::with_capacity(tractos_validos.len());

    for (idx, tracto) in tractos_validos.iter().enumerate() {
        let mut conservar = HashSet::new();
        for &p in &tracto.paginas {
            if p == 0 || p > total {
                return Err(ErrorApp::ErrorConversion(format!(
                    "La pÃ¡gina {p} del tracto {} estÃ¡ fuera del rango vÃ¡lido (1..={total}).",
                    idx + 1
                )));
            }
            conservar.insert(p);
        }

        let mut copia = doc_base.clone();
        let eliminar: Vec<u32> = (1..=total).filter(|p| !conservar.contains(p)).collect();
        if !eliminar.is_empty() {
            copia.delete_pages(&eliminar);
            copia.prune_objects();
        }

        let nombre_limpio = sanear_nombre_tracto(&tracto.nombre_salida, nombre_base, idx + 1, &tracto.resumen_rango());
        let ruta_salida = ruta_disponible(carpeta_destino, &nombre_limpio, "pdf");
        guardar_documento_seguro(&mut copia, &ruta_salida, Instant::now())?;
        generados.push(ruta_salida);
    }

    Ok(generados)
}

fn sanear_nombre_tracto(
    nombre_usuario: &str,
    nombre_base: &str,
    indice_1: usize,
    rango_resumen: &str,
) -> String {
    let recortado = nombre_usuario.trim();
    let sin_ext = recortado
        .strip_suffix(".pdf")
        .or_else(|| recortado.strip_suffix(".PDF"))
        .unwrap_or(recortado);

    let limpio: String = sin_ext
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            otro => otro,
        })
        .collect::<String>()
        .trim()
        .to_string();

    if !limpio.is_empty() {
        return limpio;
    }

    let rango_archivo = rango_resumen.replace(", ", "_").replace(' ', "");
    if rango_archivo.is_empty() {
        format!("{nombre_base}_parte{indice_1}")
    } else {
        format!("{nombre_base}_pags_{rango_archivo}")
    }
}

/// Cuenta rÃ¡pidamente las pÃ¡ginas de un documento PDF sin renderizarlas.
pub fn contar_paginas_pdf(origen: &Path) -> ResultadoApp<u32> {
    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }

    if let Ok(pdfium_mutex) = obtener_pdfium() {
        if let Ok(guard) = pdfium_mutex.lock() {
            if let Ok(doc) = guard.load_pdf_from_file(origen, None) {
                return Ok(doc.pages().len() as u32);
            }
        }
    }

    let doc = Document::load(origen).map_err(|err| {
        ErrorApp::ArchivoDanado(format!("No se pudo abrir el PDF {}: {err}", origen.display()))
    })?;
    Ok(doc.get_pages().len() as u32)
}

/// Renderiza una sola pÃ¡gina de un PDF en baja resoluciÃ³n directamente en memoria (RGBA8),
/// sin crear archivos temporales en disco, ideal para la carga diferida de miniaturas.
pub fn renderizar_miniatura_pagina(
    origen: &Path,
    pagina_1_idx: u32,
    ancho_objetivo_px: u32,
) -> ResultadoApp<(Vec<u8>, u32, u32)> {
    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }
    if pagina_1_idx == 0 {
        return Err(ErrorApp::ErrorConversion(
            "El nÃºmero de pÃ¡gina debe ser mayor o igual a 1.".to_string(),
        ));
    }

    let pdfium_guard = obtener_pdfium()?
        .lock()
        .map_err(|_| ErrorApp::ErrorBiblioteca("Error al adquirir bloqueo de PDFium.".to_string()))?;

    let documento = pdfium_guard.load_pdf_from_file(origen, None).map_err(|err| {
        ErrorApp::ArchivoDanado(format!("PDFium no pudo abrir el documento: {err}"))
    })?;

    let pagina = documento
        .pages()
        .get((pagina_1_idx - 1) as i32)
        .map_err(|err| {
            ErrorApp::ErrorBiblioteca(format!(
                "No se pudo acceder a la pÃ¡gina {pagina_1_idx}: {err}"
            ))
        })?;

    let ancho = ancho_objetivo_px.clamp(64, 240) as i32;
    let config = PdfRenderConfig::new().set_target_width(ancho);

    let imagen = pagina
        .render_with_config(&config)
        .map_err(|err| {
            ErrorApp::ErrorBiblioteca(format!(
                "Error al renderizar miniatura de la pÃ¡gina {pagina_1_idx}: {err}"
            ))
        })?
        .as_image()
        .map_err(|err| {
            ErrorApp::ErrorBiblioteca(format!(
                "Error al convertir miniatura de la pÃ¡gina {pagina_1_idx}: {err}"
            ))
        })?;

    let rgba = imagen.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((rgba.into_raw(), w, h))
}

/// Rota las pÃƒÂ¡ginas seleccionadas (o todas) en 90Ã‚Â°, 180Ã‚Â° o 270Ã‚Â° en sentido horario.
pub fn rotar_paginas(
    origen: &Path,
    destino: &Path,
    rango: &str,
    grados: u16,
) -> ResultadoApp<ResultadoConversion> {
    let inicio = Instant::now();
    if !matches!(grados, 90 | 180 | 270) {
        return Err(ErrorApp::ErrorConversion(format!(
            "ÃƒÂngulo de rotaciÃƒÂ³n no vÃƒÂ¡lido ({grados}Ã‚Â°). Usa 90Ã‚Â°, 180Ã‚Â° o 270Ã‚Â°."
        )));
    }
    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }

    let mut doc = Document::load(origen).map_err(|err| {
        ErrorApp::ArchivoDanado(format!("No se pudo abrir el PDF {}: {err}", origen.display()))
    })?;

    let paginas = doc.get_pages();
    let total = paginas.len() as u32;
    let objetivo = parsear_rango_paginas(rango, total)?;

    for num_pagina in objetivo {
        if let Some(&obj_id) = paginas.get(&num_pagina) {
            if let Ok(dic) = doc.get_dictionary_mut(obj_id) {
                let actual = dic
                    .get(b"Rotate")
                    .ok()
                    .and_then(|o| o.as_i64().ok())
                    .unwrap_or(0);
                let nueva_rotacion = (actual + grados as i64).rem_euclid(360);
                dic.set("Rotate", nueva_rotacion);
            }
        }
    }

    guardar_documento_seguro(&mut doc, destino, inicio)
}

static PDFIUM_INSTANCIA: OnceLock<Mutex<Pdfium>> = OnceLock::new();

fn obtener_pdfium() -> ResultadoApp<&'static Mutex<Pdfium>> {
    if let Some(instancia) = PDFIUM_INSTANCIA.get() {
        return Ok(instancia);
    }

    let ruta_dll = resolver_ruta_pdfium()?;
    let bindings = Pdfium::bind_to_library(&ruta_dll).map_err(|err| {
        ErrorApp::ErrorBiblioteca(format!(
            "No se pudo cargar el motor PDFium ({}): {err}",
            ruta_dll.display()
        ))
    })?;
    let _ = PDFIUM_INSTANCIA.set(Mutex::new(Pdfium::new(bindings)));
    PDFIUM_INSTANCIA.get().ok_or_else(|| {
        ErrorApp::ErrorBiblioteca("No se pudo inicializar la instancia global de PDFium.".to_string())
    })
}

/// Renderiza las pÃƒÂ¡ginas de un PDF a imÃƒÂ¡genes PNG o JPG mediante `pdfium-render` (`pdfium.dll`).
pub fn renderizar_pdf_a_imagenes(
    origen: &Path,
    carpeta_destino: &Path,
    formato: &str,
    dpi: u16,
    rango: &str,
) -> ResultadoApp<Vec<PathBuf>> {
    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }

    let fmt_upper = formato.trim().to_ascii_uppercase();
    let (image_format, ext) = match fmt_upper.as_str() {
        "PNG" => (ImageFormat::Png, "png"),
        "JPG" | "JPEG" => (ImageFormat::Jpeg, "jpg"),
        otro => {
            return Err(ErrorApp::FormatoNoCompatible(format!(
                "El renderizado de PDF admite PNG o JPG (recibido: {otro})."
            )));
        }
    };

    let pdfium_guard = obtener_pdfium()?
        .lock()
        .map_err(|_| ErrorApp::ErrorBiblioteca("Error al adquirir bloqueo de PDFium.".to_string()))?;

    let documento = pdfium_guard.load_pdf_from_file(origen, None).map_err(|err| {
        ErrorApp::ArchivoDanado(format!("PDFium no pudo abrir el documento: {err}"))
    })?;

    let total = documento.pages().len() as u32;
    let seleccionadas = parsear_rango_paginas(rango, total)?;

    fs::create_dir_all(carpeta_destino)?;
    let nombre_base = origen
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("documento");
    let dpi_efectivo = dpi.clamp(72, 600) as f32;

    let espacio_tmp = EspacioTemporal::nuevo("pdf_render")?;
    let mut generados = Vec::with_capacity(seleccionadas.len());

    for num_pagina in seleccionadas {
        let pagina = documento
            .pages()
            .get((num_pagina - 1) as i32)
            .map_err(|err| {
                ErrorApp::ErrorBiblioteca(format!("Error al acceder a la pÃƒÂ¡gina {num_pagina}: {err}"))
            })?;

        let ancho_objetivo = (pagina.width().to_inches() * dpi_efectivo).round().max(1.0) as i32;
        let config = PdfRenderConfig::new().set_target_width(ancho_objetivo);

        let imagen = pagina
            .render_with_config(&config)
            .map_err(|err| {
                ErrorApp::ErrorBiblioteca(format!(
                    "Error al renderizar la pÃƒÂ¡gina {num_pagina}: {err}"
                ))
            })?
            .as_image()
            .map_err(|err| {
                ErrorApp::ErrorBiblioteca(format!(
                    "Error al convertir la pÃƒÂ¡gina {num_pagina} a imagen: {err}"
                ))
            })?;

        let ruta_tmp = espacio_tmp.ruta_archivo(&format!("pag_{num_pagina:03}.{ext}"));
        if image_format == ImageFormat::Jpeg {
            let rgb = aplanar_sobre_blanco(&imagen);
            let archivo = File::create(&ruta_tmp)?;
            let mut escritor = BufWriter::new(archivo);
            let mut encoder = JpegEncoder::new_with_quality(&mut escritor, 90);
            encoder.encode_image(&rgb).map_err(|err| {
                ErrorApp::ErrorBiblioteca(format!("Error al guardar JPG renderizado: {err}"))
            })?;
        } else {
            imagen.save_with_format(&ruta_tmp, image_format).map_err(|err| {
                ErrorApp::ErrorBiblioteca(format!("Error al guardar PNG renderizado: {err}"))
            })?;
        }

        let ruta_salida = ruta_disponible(
            carpeta_destino,
            &format!("{nombre_base}_pagina_{num_pagina:03}"),
            ext,
        );
        mover_temporal_a_destino(&ruta_tmp, &ruta_salida)?;
        generados.push(ruta_salida);
    }

    Ok(generados)
}

/// Extrae imÃƒÂ¡genes incrustadas (XObject /Image) cuando el formato interno es compatible.
pub fn extraer_imagenes_incrustadas(
    origen: &Path,
    carpeta_destino: &Path,
) -> ResultadoApp<Vec<PathBuf>> {
    if !origen.exists() {
        return Err(ErrorApp::ArchivoInexistente(origen.to_path_buf()));
    }

    let doc = Document::load(origen).map_err(|err| {
        ErrorApp::ArchivoDanado(format!("No se pudo abrir el PDF {}: {err}", origen.display()))
    })?;

    fs::create_dir_all(carpeta_destino)?;
    let nombre_base = origen
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("documento");

    let mut extraidas = Vec::new();
    let mut indice = 1u32;

    for obj in doc.objects.values() {
        let Ok(stream) = obj.as_stream() else {
            continue;
        };
        let es_imagen = stream
            .dict
            .get(b"Subtype")
            .ok()
            .and_then(|o| o.as_name().ok())
            .is_some_and(|n| n == b"Image");

        if !es_imagen {
            continue;
        }

        let filtro = stream
            .dict
            .get(b"Filter")
            .ok()
            .and_then(|o| o.as_name().ok())
            .map(|n| n.to_vec());

        // Caso 1: stream JPEG directo (/DCTDecode)
        if filtro.as_deref() == Some(b"DCTDecode") {
            let ruta_salida = ruta_disponible(
                carpeta_destino,
                &format!("{nombre_base}_imagen_{indice:03}"),
                "jpg",
            );
            fs::write(&ruta_salida, &stream.content)?;
            extraidas.push(ruta_salida);
            indice += 1;
            continue;
        }

        // Caso 2: mapa de bits RGB o escala de grises de 8 bits (comprimido con Flate o crudo)
        let ancho = stream
            .dict
            .get(b"Width")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0) as u32;
        let alto = stream
            .dict
            .get(b"Height")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0) as u32;
        let bpc = stream
            .dict
            .get(b"BitsPerComponent")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(8);

        if ancho == 0 || alto == 0 || bpc != 8 {
            continue;
        }

        let datos = match stream.decompressed_content() {
            Ok(d) => d,
            Err(_) => stream.content.clone(),
        };

        let color_space = stream
            .dict
            .get(b"ColorSpace")
            .ok()
            .and_then(|o| o.as_name().ok());

        let imagen_reconstruida = match color_space {
            Some(b"DeviceRGB") => {
                RgbImage::from_raw(ancho, alto, datos).map(DynamicImage::ImageRgb8)
            }
            Some(b"DeviceGray") => {
                GrayImage::from_raw(ancho, alto, datos).map(DynamicImage::ImageLuma8)
            }
            _ => None,
        };

        if let Some(img) = imagen_reconstruida {
            let ruta_salida = ruta_disponible(
                carpeta_destino,
                &format!("{nombre_base}_imagen_{indice:03}"),
                "png",
            );
            img.save_with_format(&ruta_salida, ImageFormat::Png)
                .map_err(|err| {
                    ErrorApp::ErrorBiblioteca(format!("Error al guardar imagen extraÃƒÂ­da: {err}"))
                })?;
            extraidas.push(ruta_salida);
            indice += 1;
        }
    }

    if extraidas.is_empty() {
        return Err(ErrorApp::ErrorConversion(
            "No se encontraron imÃƒÂ¡genes incrustadas extraÃƒÂ­bles en este documento PDF.".to_string(),
        ));
    }

    Ok(extraidas)
}

/// Resuelve la ruta de `pdfium.dll` junto al ejecutable o en `resources/`.
pub fn resolver_ruta_pdfium() -> ResultadoApp<PathBuf> {
    if let Ok(exe_actual) = std::env::current_exe() {
        if let Some(dir_exe) = exe_actual.parent() {
            for candidata in [
                dir_exe.join("pdfium.dll"),
                dir_exe.join("resources").join("pdfium.dll"),
            ] {
                if candidata.is_file() {
                    return Ok(candidata);
                }
            }
        }
    }

    let local = PathBuf::from("resources").join("pdfium.dll");
    if local.is_file() {
        return Ok(local);
    }

    if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let desde_manifest = PathBuf::from(manifest_dir)
            .join("resources")
            .join("pdfium.dll");
        if desde_manifest.is_file() {
            return Ok(desde_manifest);
        }
    }

    Err(ErrorApp::ErrorBiblioteca(
        "No se encontrÃƒÂ³ pdfium.dll en la carpeta de la aplicaciÃƒÂ³n ni en resources/. Es necesario para renderizar PDF a imÃƒÂ¡genes.".to_string(),
    ))
}

fn guardar_documento_seguro(
    doc: &mut Document,
    destino: &Path,
    inicio: Instant,
) -> ResultadoApp<ResultadoConversion> {
    let espacio_tmp = EspacioTemporal::nuevo("pdf")?;
    let ruta_tmp = espacio_tmp.ruta_archivo("resultado.pdf");

    doc.save(&ruta_tmp)
        .map_err(|err| ErrorApp::ErrorBiblioteca(format!("No se pudo guardar el PDF: {err}")))?;

    let tamano_final_bytes = mover_temporal_a_destino(&ruta_tmp, destino)?;

    Ok(ResultadoConversion {
        ruta_salida: destino.to_path_buf(),
        tamano_final_bytes,
        duracion: inicio.elapsed(),
    })
}

fn resumir_lote_generado(
    generados: &[PathBuf],
    inicio: Instant,
) -> ResultadoApp<ResultadoConversion> {
    let primero = generados.first().ok_or_else(|| {
        ErrorApp::ErrorConversion("No se generÃƒÂ³ ningÃƒÂºn archivo de salida.".to_string())
    })?;
    let total_bytes: u64 = generados
        .iter()
        .filter_map(|p| fs::metadata(p).ok().map(|m| m.len()))
        .sum();

    Ok(ResultadoConversion {
        ruta_salida: primero.clone(),
        tamano_final_bytes: total_bytes,
        duracion: inicio.elapsed(),
    })
}

fn ruta_disponible(carpeta: &Path, nombre_base: &str, ext: &str) -> PathBuf {
    let inicial = carpeta.join(format!("{nombre_base}.{ext}"));
    if !inicial.exists() {
        return inicial;
    }
    for i in 1..=9999u32 {
        let candidata = carpeta.join(format!("{nombre_base} ({i}).{ext}"));
        if !candidata.exists() {
            return candidata;
        }
    }
    inicial
}

fn aplanar_sobre_blanco(imagen: &DynamicImage) -> RgbImage {
    if !imagen.color().has_alpha() {
        return imagen.to_rgb8();
    }
    let rgba = imagen.to_rgba8();
    let (ancho, alto) = rgba.dimensions();
    let mut salida = RgbImage::new(ancho, alto);
    for (x, y, pixel) in rgba.enumerate_pixels() {
        let [r, g, b, a] = pixel.0;
        let alfa = a as f32 / 255.0;
        let inv = 1.0 - alfa;
        let rf = (r as f32 * alfa + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
        let gf = (g as f32 * alfa + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
        let bf = (b as f32 * alfa + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
        salida.put_pixel(x, y, Rgb([rf, gf, bf]));
    }
    salida
}
