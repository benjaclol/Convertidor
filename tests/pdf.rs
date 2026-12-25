//! Pruebas de integración reales para el motor de documentos PDF (Fase 3).

use std::fs;
use std::path::Path;

use image::{DynamicImage, GenericImageView, ImageFormat, Rgb, RgbImage};
use lopdf::Document;

use convertidor_local::conversiones::pdf::{
    contar_paginas_pdf, dividir_pdf, dividir_pdf_por_tractos, extraer_imagenes_incrustadas,
    extraer_paginas, imagenes_a_pdf, parsear_rango_paginas, renderizar_miniatura_pagina,
    renderizar_pdf_a_imagenes, rotar_paginas, unir_pdfs,
};
use convertidor_local::modelos::conversion::{TractoPdf, resumen_tractos_pdf};
use convertidor_local::servicios::temporales::EspacioTemporal;

fn crear_imagen_solida(ruta: &Path, ancho: u32, alto: u32, color: [u8; 3]) {
    let mut img = RgbImage::new(ancho, alto);
    for p in img.pixels_mut() {
        *p = Rgb(color);
    }
    DynamicImage::ImageRgb8(img)
        .save_with_format(ruta, ImageFormat::Png)
        .expect("debe crear imagen de prueba");
}

#[test]
fn parsea_rangos_e_intervalos_de_paginas() {
    assert_eq!(parsear_rango_paginas("", 4).unwrap(), vec![1, 2, 3, 4]);
    assert_eq!(
        parsear_rango_paginas("1, 3-5, 2", 5).unwrap(),
        vec![1, 3, 4, 5, 2]
    );
    assert!(parsear_rango_paginas("5-2", 5).is_err());
    assert!(parsear_rango_paginas("0", 5).is_err());
    assert!(parsear_rango_paginas("6", 5).is_err());
}

#[test]
fn convierte_imagenes_a_pdf_y_verifica_integridad() {
    let tmp = EspacioTemporal::nuevo("pdf_img").expect("temporal");
    let img1 = tmp.ruta_archivo("hoja 1.png");
    let img2 = tmp.ruta_archivo("hoja 2.png");
    crear_imagen_solida(&img1, 160, 120, [220, 60, 60]);
    crear_imagen_solida(&img2, 120, 160, [60, 120, 220]);

    let pdf_salida = tmp.ruta_archivo("album.pdf");
    let res = imagenes_a_pdf(&[img1, img2], &pdf_salida).expect("imágenes a PDF");
    assert!(pdf_salida.exists());
    assert!(res.tamano_final_bytes > 0);

    let doc = Document::load(&pdf_salida).expect("PDF generado debe ser válido");
    assert_eq!(doc.get_pages().len(), 2);
}

#[test]
fn une_divide_extrae_y_rota_paginas_pdf() {
    let tmp = EspacioTemporal::nuevo("pdf_ops").expect("temporal");
    let img_a = tmp.ruta_archivo("a.png");
    let img_b = tmp.ruta_archivo("b.png");
    let img_c = tmp.ruta_archivo("c.png");
    crear_imagen_solida(&img_a, 100, 100, [200, 50, 50]);
    crear_imagen_solida(&img_b, 100, 100, [50, 200, 50]);
    crear_imagen_solida(&img_c, 100, 100, [50, 50, 200]);

    let pdf1 = tmp.ruta_archivo("doc1.pdf");
    let pdf2 = tmp.ruta_archivo("doc2.pdf");
    imagenes_a_pdf(&[img_a], &pdf1).expect("doc1");
    imagenes_a_pdf(&[img_b, img_c], &pdf2).expect("doc2");

    let bytes_pdf1 = fs::read(&pdf1).unwrap();

    // 1. Unir PDFs (1 + 2 = 3 páginas)
    let unido = tmp.ruta_archivo("unido.pdf");
    unir_pdfs(&[pdf1.clone(), pdf2], &unido).expect("unir PDFs");
    assert_eq!(
        Document::load(&unido).expect("carga unido").get_pages().len(),
        3
    );
    assert_eq!(
        fs::read(&pdf1).unwrap(),
        bytes_pdf1,
        "el PDF original no debe modificarse"
    );

    // 2. Dividir PDF (3 archivos de 1 página)
    let carpeta_div = tmp.ruta_archivo("dividido");
    let partes = dividir_pdf(&unido, &carpeta_div).expect("dividir PDF");
    assert_eq!(partes.len(), 3);
    for parte in &partes {
        assert_eq!(
            Document::load(parte).expect("carga parte").get_pages().len(),
            1
        );
    }

    // 3. Extraer páginas específicas ("1, 3")
    let extraido = tmp.ruta_archivo("extraido.pdf");
    extraer_paginas(&unido, &extraido, "1, 3").expect("extraer páginas");
    assert_eq!(
        Document::load(&extraido)
            .expect("carga extraido")
            .get_pages()
            .len(),
        2
    );

    // 4. Rotar página 2 en 90° y luego otros 90° (= 180°)
    let rot90 = tmp.ruta_archivo("rot90.pdf");
    rotar_paginas(&unido, &rot90, "2", 90).expect("rotar 90");
    let doc90 = Document::load(&rot90).expect("carga rot90");
    let pag2_id = *doc90.get_pages().get(&2).unwrap();
    assert_eq!(
        doc90
            .get_dictionary(pag2_id)
            .unwrap()
            .get(b"Rotate")
            .unwrap()
            .as_i64()
            .unwrap(),
        90
    );

    let rot180 = tmp.ruta_archivo("rot180.pdf");
    rotar_paginas(&rot90, &rot180, "2", 90).expect("rotar otros 90");
    let doc180 = Document::load(&rot180).expect("carga rot180");
    let pag2_id_180 = *doc180.get_pages().get(&2).unwrap();
    assert_eq!(
        doc180
            .get_dictionary(pag2_id_180)
            .unwrap()
            .get(b"Rotate")
            .unwrap()
            .as_i64()
            .unwrap(),
        180
    );
}

#[test]
fn renderiza_pdf_a_png_y_jpg_y_extrae_imagenes_incrustadas() {
    let tmp = EspacioTemporal::nuevo("pdf_render_ext").expect("temporal");
    let img1 = tmp.ruta_archivo("pagina1.png");
    let img2 = tmp.ruta_archivo("pagina2.png");
    crear_imagen_solida(&img1, 180, 120, [240, 180, 40]);
    crear_imagen_solida(&img2, 180, 120, [40, 180, 240]);

    let pdf_origen = tmp.ruta_archivo("documento de prueba.pdf");
    imagenes_a_pdf(&[img1, img2], &pdf_origen).expect("genera PDF base");

    // Renderizar a PNG usando PDFium real (resources/pdfium.dll)
    let dir_png = tmp.ruta_archivo("salida_png");
    let pngs = renderizar_pdf_a_imagenes(&pdf_origen, &dir_png, "PNG", 120, "")
        .expect("renderizado PDF -> PNG con PDFium");
    assert_eq!(pngs.len(), 2);
    for ruta in &pngs {
        let dec = image::open(ruta).expect("PNG renderizado debe ser válido");
        assert!(dec.dimensions().0 > 50 && dec.dimensions().1 > 50);
    }

    // Renderizar página 1 a JPG usando PDFium real
    let dir_jpg = tmp.ruta_archivo("salida_jpg");
    let jpgs = renderizar_pdf_a_imagenes(&pdf_origen, &dir_jpg, "JPG", 120, "1")
        .expect("renderizado PDF -> JPG con PDFium");
    assert_eq!(jpgs.len(), 1);
    let dec_jpg = image::open(&jpgs[0]).expect("JPG renderizado debe ser válido");
    assert!(dec_jpg.dimensions().0 > 50 && dec_jpg.dimensions().1 > 50);

    // Extraer imágenes incrustadas con lopdf
    let dir_extraidas = tmp.ruta_archivo("imagenes_extraidas");
    let extraidas = extraer_imagenes_incrustadas(&pdf_origen, &dir_extraidas)
        .expect("extracción de imágenes incrustadas");
    assert_eq!(extraidas.len(), 2);
    for ruta in &extraidas {
        let dec = image::open(ruta).expect("imagen extraída debe ser válida");
        assert_eq!(dec.dimensions(), (180, 120));
    }
}

#[test]
fn divide_pdf_por_tractos_personalizados_y_renderiza_miniaturas_en_memoria() {
    let tmp = EspacioTemporal::nuevo("pdf_tractos").expect("temporal");
    let mut imagenes = Vec::new();
    for i in 0..6u8 {
        let ruta = tmp.ruta_archivo(&format!("hoja_{}.png", i + 1));
        crear_imagen_solida(&ruta, 120, 160, [30 + i * 35, 100, 220 - i * 25]);
        imagenes.push(ruta);
    }

    let pdf_origen = tmp.ruta_archivo("manual_completo.pdf");
    imagenes_a_pdf(&imagenes, &pdf_origen).expect("genera PDF de 6 páginas");
    let bytes_originales = fs::read(&pdf_origen).unwrap();

    // 1. Conteo rápido y renderizado de miniatura en memoria (baja resolución, cero disco)
    assert_eq!(contar_paginas_pdf(&pdf_origen).expect("cuenta páginas"), 6);
    let (rgba, w, h) = renderizar_miniatura_pagina(&pdf_origen, 3, 140)
        .expect("renderiza miniatura en memoria");
    assert!(w <= 140 && w > 0 && h > 0);
    assert_eq!(rgba.len(), (w * h * 4) as usize);

    // 2. Dividir en 3 tractos personalizados: [1-2], [3-5], [6]
    let tractos = vec![
        TractoPdf {
            nombre_salida: "introduccion.pdf".to_string(),
            paginas: vec![1, 2],
        },
        TractoPdf {
            nombre_salida: String::new(),
            paginas: vec![3, 4, 5],
        },
        TractoPdf {
            nombre_salida: "anexo_final".to_string(),
            paginas: vec![6],
        },
    ];
    assert_eq!(
        resumen_tractos_pdf(&tractos),
        "3 archivos de salida: [1-2], [3-5], [6]"
    );

    let dir_salida = tmp.ruta_archivo("tractos_salida");
    let generados =
        dividir_pdf_por_tractos(&pdf_origen, &dir_salida, &tractos).expect("divide por tractos");

    assert_eq!(generados.len(), 3);
    assert!(generados[0].ends_with("introduccion.pdf"));
    assert!(
        generados[1]
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap()
            .contains("pags_3-5.pdf")
    );
    assert!(generados[2].ends_with("anexo_final.pdf"));

    assert_eq!(Document::load(&generados[0]).unwrap().get_pages().len(), 2);
    assert_eq!(Document::load(&generados[1]).unwrap().get_pages().len(), 3);
    assert_eq!(Document::load(&generados[2]).unwrap().get_pages().len(), 1);

    assert_eq!(
        fs::read(&pdf_origen).unwrap(),
        bytes_originales,
        "el PDF original nunca debe modificarse"
    );
}
