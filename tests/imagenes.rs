//! Pruebas de integración reales para el motor de conversión de imágenes (Fase 2).

use std::fs;
use std::path::Path;

use image::{DynamicImage, GenericImageView, ImageFormat, Rgba, RgbaImage};

use convertidor_local::conversiones::imagenes::{convertir_imagen, obtener_info_imagen};
use convertidor_local::modelos::conversion::OpcionesImagen;
use convertidor_local::servicios::temporales::EspacioTemporal;

/// Crea una imagen PNG de prueba con gradiente y canal alfa (transparencia real).
fn crear_png_prueba(ruta: &Path, ancho: u32, alto: u32) {
    let mut img = RgbaImage::new(ancho, alto);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let r = ((x * 255) / ancho.max(1)) as u8;
        let g = ((y * 255) / alto.max(1)) as u8;
        let b = 140u8;
        let a = if x < ancho / 2 { 128u8 } else { 255u8 };
        *pixel = Rgba([r, g, b, a]);
    }
    DynamicImage::ImageRgba8(img)
        .save_with_format(ruta, ImageFormat::Png)
        .expect("debe crear PNG de prueba");
}

#[test]
fn convierte_png_con_transparencia_a_jpg_sin_alterar_original() {
    let tmp = EspacioTemporal::nuevo("test_png_jpg").expect("crea temporal");
    let origen = tmp.ruta_archivo("foto con espacios áéí.png");
    let destino = tmp.ruta_archivo("salida.jpg");
    crear_png_prueba(&origen, 120, 80);

    let bytes_originales = fs::read(&origen).expect("lee original");

    let resultado = convertir_imagen(
        &origen,
        &destino,
        &OpcionesImagen {
            formato_salida: "JPG".to_string(),
            calidad: 82,
            ..Default::default()
        },
    )
    .expect("la conversión PNG -> JPG debe completarse");

    assert!(destino.exists());
    assert!(resultado.tamano_final_bytes > 0);
    assert_eq!(
        fs::read(&origen).expect("relee original"),
        bytes_originales,
        "el archivo original nunca debe modificarse"
    );

    let decodificada = image::open(&destino).expect("el JPG generado debe ser válido");
    assert_eq!(decodificada.dimensions(), (120, 80));
}

#[test]
fn convierte_jpg_a_png_y_webp_y_otros_formatos() {
    let tmp = EspacioTemporal::nuevo("test_formatos").expect("crea temporal");
    let origen_png = tmp.ruta_archivo("base.png");
    let origen_jpg = tmp.ruta_archivo("base.jpg");
    crear_png_prueba(&origen_png, 96, 64);

    // Generar primero un JPG real
    convertir_imagen(
        &origen_png,
        &origen_jpg,
        &OpcionesImagen {
            formato_salida: "JPG".to_string(),
            calidad: 90,
            ..Default::default()
        },
    )
    .expect("PNG -> JPG");

    // JPG -> PNG
    let destino_png = tmp.ruta_archivo("desde_jpg.png");
    convertir_imagen(
        &origen_jpg,
        &destino_png,
        &OpcionesImagen {
            formato_salida: "PNG".to_string(),
            calidad: 50,
            ..Default::default()
        },
    )
    .expect("JPG -> PNG");
    assert_eq!(
        image::open(&destino_png).expect("PNG válido").dimensions(),
        (96, 64)
    );

    // PNG -> WEBP, BMP, TIFF, GIF, ICO
    for (formato, ext) in [
        ("WEBP", "webp"),
        ("BMP", "bmp"),
        ("TIFF", "tiff"),
        ("GIF", "gif"),
        ("ICO", "ico"),
    ] {
        let salida = tmp.ruta_archivo(&format!("salida.{ext}"));
        let res = convertir_imagen(
            &origen_png,
            &salida,
            &OpcionesImagen {
                formato_salida: formato.to_string(),
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("falló conversión PNG -> {formato}: {e}"));

        assert!(res.tamano_final_bytes > 0);
        let dec = image::open(&salida)
            .unwrap_or_else(|e| panic!("el archivo {formato} generado no es válido: {e}"));
        assert_eq!(dec.dimensions(), (96, 64));

        // Verificar que PNG -> WEBP preserva transparencia
        if formato == "WEBP" {
            assert!(
                dec.color().has_alpha(),
                "WEBP debe conservar el canal de transparencia"
            );
        }
    }
}

#[test]
fn redimensiona_proporcional_y_personalizado() {
    let tmp = EspacioTemporal::nuevo("test_resize").expect("crea temporal");
    let origen = tmp.ruta_archivo("grande.png");
    crear_png_prueba(&origen, 200, 100);

    let info = obtener_info_imagen(&origen).expect("lee info de imagen");
    assert_eq!((info.ancho, info.alto), (200, 100));

    // Solo ancho: debe calcular alto proporcional (50 px)
    let proporcional = tmp.ruta_archivo("proporcional.png");
    convertir_imagen(
        &origen,
        &proporcional,
        &OpcionesImagen {
            formato_salida: "PNG".to_string(),
            ancho: Some(100),
            alto: None,
            mantener_proporcion: true,
            calidad: 85,
        },
    )
    .expect("redimensionamiento proporcional");
    assert_eq!(
        image::open(&proporcional).expect("abre proporcional").dimensions(),
        (100, 50)
    );

    // Dimensiones exactas sin mantener proporción
    let exacto = tmp.ruta_archivo("exacto.png");
    convertir_imagen(
        &origen,
        &exacto,
        &OpcionesImagen {
            formato_salida: "PNG".to_string(),
            ancho: Some(80),
            alto: Some(80),
            mantener_proporcion: false,
            calidad: 85,
        },
    )
    .expect("redimensionamiento exacto");
    assert_eq!(
        image::open(&exacto).expect("abre exacto").dimensions(),
        (80, 80)
    );
}

#[test]
fn valida_limites_y_errores_controlados() {
    let tmp = EspacioTemporal::nuevo("test_errores").expect("crea temporal");

    // Archivo dañado
    let danado = tmp.ruta_archivo("corrupto.png");
    fs::write(&danado, b"esto no es una imagen valida").expect("escribe corrupto");
    let salida = tmp.ruta_archivo("no_debe_crearse.jpg");
    assert!(
        convertir_imagen(&danado, &salida, &OpcionesImagen::default()).is_err(),
        "debe rechazar archivos dañados"
    );

    // ICO mayor a 256 px solicitado explícitamente
    let valido = tmp.ruta_archivo("ok.png");
    crear_png_prueba(&valido, 64, 64);
    let salida_ico = tmp.ruta_archivo("grande.ico");
    assert!(
        convertir_imagen(
            &valido,
            &salida_ico,
            &OpcionesImagen {
                formato_salida: "ICO".to_string(),
                ancho: Some(512),
                alto: Some(512),
                ..Default::default()
            }
        )
        .is_err(),
        "debe rechazar dimensiones explícitas > 256 para ICO"
    );
}
