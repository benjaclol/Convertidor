//! Pruebas de rendimiento, imágenes de alta resolución (4K), rutas Unicode complejas,
//! caché de capacidades de FFmpeg y privacidad de configuración (Fase 7).

use std::fs;
use std::time::Instant;

use image::{DynamicImage, GenericImageView, ImageFormat, Rgb, RgbImage};

use convertidor_local::config::ConfiguracionApp;
use convertidor_local::conversiones::imagenes::convertir_imagen;
use convertidor_local::conversiones::pdf::{imagenes_a_pdf, renderizar_pdf_a_imagenes};
use convertidor_local::modelos::conversion::OpcionesImagen;
use convertidor_local::servicios::archivos::mover_temporal_a_destino;
use convertidor_local::servicios::ffmpeg::{obtener_capacidades_ffmpeg, resolver_ruta_ffmpeg};
use convertidor_local::servicios::temporales::EspacioTemporal;

#[test]
fn procesa_imagen_4k_y_redimensiona_a_1080p() {
    let tmp = EspacioTemporal::nuevo("stress_4k").expect("temporal");
    let origen = tmp.ruta_archivo("captura_4k.png");
    let destino = tmp.ruta_archivo("salida_1080p.jpg");

    // Crear imagen real 4K (3840 × 2160)
    let img_4k = RgbImage::from_fn(3840, 2160, |x, y| {
        Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
    });
    DynamicImage::ImageRgb8(img_4k)
        .save_with_format(&origen, ImageFormat::Png)
        .expect("guarda PNG 4K");

    let res = convertir_imagen(
        &origen,
        &destino,
        &OpcionesImagen {
            formato_salida: "JPG".to_string(),
            ancho: Some(1920),
            alto: Some(1080),
            mantener_proporcion: true,
            calidad: 82,
        },
    )
    .expect("conversión 4K -> 1080p JPG");

    assert!(res.tamano_final_bytes > 0);
    let dec = image::open(&destino).expect("abre 1080p");
    assert_eq!(dec.dimensions(), (1920, 1080));
}

#[test]
fn soporta_rutas_con_espacios_parentesis_y_unicode_en_imagenes_y_pdf() {
    let tmp = EspacioTemporal::nuevo("unicode").expect("temporal");
    let subcarpeta = tmp.ruta_archivo("carpeta (prueba) ñandú — 2026");
    fs::create_dir_all(&subcarpeta).expect("crea subcarpeta unicode");

    let img_origen = subcarpeta.join("diseño final #1 áéíóú.png");
    let img = RgbImage::from_pixel(120, 90, Rgb([59, 130, 246]));
    DynamicImage::ImageRgb8(img)
        .save_with_format(&img_origen, ImageFormat::Png)
        .expect("crea PNG unicode");

    let pdf_destino = subcarpeta.join("documento final (copia) ñ.pdf");
    imagenes_a_pdf(std::slice::from_ref(&img_origen), &pdf_destino)
        .expect("imagen unicode -> PDF");
    assert!(pdf_destino.exists());

    let dir_render = subcarpeta.join("salidas renderizadas");
    let paginas = renderizar_pdf_a_imagenes(&pdf_destino, &dir_render, "PNG", 100, "")
        .expect("render PDF unicode -> PNG");
    assert_eq!(paginas.len(), 1);
    assert!(paginas[0].exists());
}

#[tokio::test]
async fn cache_de_capacidades_ffmpeg_acelera_consultas_repetidas() {
    let ruta = resolver_ruta_ffmpeg(None).expect("ffmpeg.exe");
    let cap1 = obtener_capacidades_ffmpeg(&ruta).await.expect("primera consulta");
    assert!(!cap1.codificadores.is_empty());

    let inicio = Instant::now();
    let cap2 = obtener_capacidades_ffmpeg(&ruta).await.expect("segunda consulta desde caché");
    let duracion = inicio.elapsed();

    assert_eq!(cap1.codificadores.len(), cap2.codificadores.len());
    assert!(
        duracion.as_millis() < 50,
        "la consulta en caché debe ser prácticamente instantánea (tomó {:?})",
        duracion
    );
}

#[test]
fn mover_temporal_a_destino_preserva_contenido_y_config_no_guarda_historiales() {
    let tmp = EspacioTemporal::nuevo("mover").expect("temporal");
    let archivo_tmp = tmp.ruta_archivo("intermedio.bin");
    let destino = tmp.ruta_archivo("sub/final.bin");
    fs::write(&archivo_tmp, b"datos de prueba sin duplicacion").unwrap();

    let bytes = mover_temporal_a_destino(&archivo_tmp, &destino).expect("mueve temporal");
    assert_eq!(bytes, 31);
    assert!(destino.exists());
    assert_eq!(fs::read(&destino).unwrap(), b"datos de prueba sin duplicacion");

    // Verificar que la serialización de configuración solo contiene preferencias limpias
    let cfg = ConfiguracionApp::default();
    let toml_str = toml::to_string_pretty(&cfg).expect("serializa config");
    assert!(!toml_str.contains("historial"));
    assert!(toml_str.contains("calidad_predeterminada"));
}
