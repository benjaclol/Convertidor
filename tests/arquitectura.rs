//! Pruebas base de arquitectura, gestión de archivos, temporales y cola (Fase 1).

use std::fs;
use std::path::PathBuf;

use convertidor_local::cola::gestor::{ComandoCola, iniciar_gestor_cola};
use convertidor_local::cola::tarea::EstadoTarea;
use convertidor_local::config::PoliticaSobrescritura;
use convertidor_local::modelos::archivo::{
    CategoriaArchivo, InfoArchivo, es_conversion_valida, formatos_destino_validos, formatear_tamano,
};
use convertidor_local::servicios::archivos::construir_ruta_salida;
use convertidor_local::servicios::temporales::EspacioTemporal;

#[test]
fn detecta_categorias_por_extension() {
    assert_eq!(
        CategoriaArchivo::desde_extension("PNG"),
        Some(CategoriaArchivo::Imagen)
    );
    assert_eq!(
        CategoriaArchivo::desde_extension("pdf"),
        Some(CategoriaArchivo::Pdf)
    );
    assert_eq!(
        CategoriaArchivo::desde_extension("mp3"),
        Some(CategoriaArchivo::Audio)
    );
    assert_eq!(
        CategoriaArchivo::desde_extension("mkv"),
        Some(CategoriaArchivo::Video)
    );
    assert_eq!(CategoriaArchivo::desde_extension("exe"), None);

    // Diccionario estricto de conversiones válidas
    assert!(es_conversion_valida("png", "WEBP"));
    assert!(es_conversion_valida("png", "PDF"));
    assert!(!es_conversion_valida("png", "MP3"));
    assert!(es_conversion_valida("mp4", "MP3"));
    assert!(es_conversion_valida("mp4", "GIF"));
    assert!(!es_conversion_valida("mp4", "PDF"));
    assert!(es_conversion_valida("mp3", "FLAC"));
    assert!(!es_conversion_valida("mp3", "MP4"));
    assert!(formatos_destino_validos("pdf").contains(&"PNG"));
    assert!(!formatos_destino_validos("pdf").contains(&"MP3"));
}

#[test]
fn espacio_temporal_se_limpia_automaticamente_al_salir_de_ambito() {
    let ruta_guardada: PathBuf;
    {
        let temporal = EspacioTemporal::nuevo("prueba").expect("debe crear directorio temporal");
        let archivo = temporal.ruta_archivo("intermedio.tmp");
        fs::write(&archivo, b"datos temporales").expect("debe escribir archivo temporal");
        assert!(archivo.exists());
        ruta_guardada = temporal.ruta().to_path_buf();
    }
    assert!(
        !ruta_guardada.exists(),
        "el directorio temporal debe eliminarse automáticamente por RAII"
    );
}

#[test]
fn construir_ruta_salida_evita_sobrescribir_archivos_existentes() {
    let temporal = EspacioTemporal::nuevo("salida").expect("debe crear temporal");
    let origen = temporal.ruta_archivo("foto de prueba áéí.png");
    fs::write(&origen, b"original").expect("debe crear origen");

    // Si el destino tiene la misma extensión y existe, genera un nombre alternativo.
    let salida = construir_ruta_salida(
        &origen,
        Some(temporal.ruta()),
        "png",
        PoliticaSobrescritura::RenombrarAutomaticamente,
    )
    .expect("debe construir ruta alternativa");

    assert_ne!(salida, origen);
    assert!(
        salida
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .contains("(1)")
    );
}

#[test]
fn info_archivo_valida_existencia_y_formato() {
    let temporal = EspacioTemporal::nuevo("info").expect("debe crear temporal");
    let valido = temporal.ruta_archivo("imagen.jpg");
    fs::write(&valido, vec![0u8; 2048]).expect("debe escribir archivo");

    let info = InfoArchivo::desde_ruta(&valido).expect("debe aceptar archivo jpg");
    assert_eq!(info.categoria, CategoriaArchivo::Imagen);
    assert_eq!(info.extension, "JPG");
    assert_eq!(formatear_tamano(2048), "2.0 KB");

    let invalido = temporal.ruta_archivo("archivo.xyz");
    fs::write(&invalido, b"hola").expect("debe escribir archivo");
    assert!(InfoArchivo::desde_ruta(&invalido).is_err());
}

#[tokio::test]
async fn cola_agrega_y_elimina_tareas_sin_bloquear() {
    let temporal = EspacioTemporal::nuevo("cola").expect("debe crear temporal");
    let archivo1 = temporal.ruta_archivo("ejemplo.png");
    fs::write(&archivo1, b"contenido").expect("debe crear archivo");

    let (controlador, mut rx) = iniciar_gestor_cola(&tokio::runtime::Handle::current());
    controlador.enviar(ComandoCola::AgregarArchivos {
        rutas: vec![archivo1],
        formato_preferido: Some("JPG".to_string()),
    });

    let instantanea = rx.recv().await.expect("debe recibir instantánea de la cola");
    assert_eq!(instantanea.tareas.len(), 1);
    assert_eq!(instantanea.tareas[0].estado, EstadoTarea::Pendiente);
    assert_eq!(instantanea.tareas[0].opciones.formato_salida(), "JPG");

    let id = instantanea.tareas[0].id;
    controlador.enviar(ComandoCola::EliminarTarea(id));
    let tras_eliminar = rx.recv().await.expect("debe recibir instantánea actualizada");
    assert!(tras_eliminar.tareas.is_empty());
}
