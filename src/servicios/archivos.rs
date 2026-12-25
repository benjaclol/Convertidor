//! Operaciones seguras sobre archivos, carpetas y generación de nombres de salida.
//!
//! Regla fundamental: nunca se modifican los archivos originales ni se sobrescriben
//! archivos de destino existentes sin autorización explícita.

use std::path::{Path, PathBuf};

use crate::config::PoliticaSobrescritura;
use crate::error::{ErrorApp, ResultadoApp};

/// Resuelve la carpeta de salida efectiva para un archivo de entrada.
///
/// Si el usuario eligió una carpeta de destino, se utiliza esa; en caso contrario,
/// se utiliza la misma carpeta del archivo de origen.
pub fn resolver_carpeta_destino(
    ruta_origen: &Path,
    carpeta_destino: Option<&Path>,
) -> ResultadoApp<PathBuf> {
    let destino = match carpeta_destino {
        Some(dir) => dir.to_path_buf(),
        None => ruta_origen
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| {
                ErrorApp::ErrorConversion(format!(
                    "No se pudo determinar la carpeta de destino para {}",
                    ruta_origen.display()
                ))
            })?,
    };

    if !destino.exists() {
        std::fs::create_dir_all(&destino)?;
    }

    Ok(destino)
}

/// Construye una ruta de salida segura evitando sobrescribir archivos existentes
/// o el archivo original.
pub fn construir_ruta_salida(
    ruta_origen: &Path,
    carpeta_destino: Option<&Path>,
    extension_salida: &str,
    politica: PoliticaSobrescritura,
) -> ResultadoApp<PathBuf> {
    let dir_destino = resolver_carpeta_destino(ruta_origen, carpeta_destino)?;
    let nombre_base = ruta_origen
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("archivo_convertido");

    let ext_limpia = extension_salida
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();

    let mut candidata = dir_destino.join(format!("{nombre_base}.{ext_limpia}"));

    if !candidata.exists() && candidata != ruta_origen {
        return Ok(candidata);
    }

    if politica == PoliticaSobrescritura::Preguntar && candidata != ruta_origen {
        return Err(ErrorApp::DestinoExistente(candidata));
    }

    for indice in 1..=9999u32 {
        candidata = dir_destino.join(format!("{nombre_base} ({indice}).{ext_limpia}"));
        if !candidata.exists() && candidata != ruta_origen {
            return Ok(candidata);
        }
    }

    Err(ErrorApp::ErrorConversion(
        "No se pudo generar un nombre de salida disponible en la carpeta de destino.".to_string(),
    ))
}

/// Abre una carpeta en el Explorador de Windows sin invocar un intérprete de comandos.
pub fn abrir_en_explorador(ruta: &Path) -> ResultadoApp<()> {
    if !ruta.exists() {
        return Err(ErrorApp::ArchivoInexistente(ruta.to_path_buf()));
    }

    std::process::Command::new("explorer.exe")
        .arg(ruta)
        .spawn()
        .map_err(ErrorApp::ErrorIo)?;

    Ok(())
}

/// Recolecta archivos compatibles directamente dentro de una carpeta (nivel superior).
pub fn listar_archivos_de_carpeta(carpeta: &Path) -> ResultadoApp<Vec<PathBuf>> {
    if !carpeta.exists() {
        return Err(ErrorApp::ArchivoInexistente(carpeta.to_path_buf()));
    }

    let mut rutas = Vec::new();
    for entrada in std::fs::read_dir(carpeta)? {
        let entrada = entrada?;
        let ruta = entrada.path();
        if ruta.is_file() {
            rutas.push(ruta);
        }
    }
    rutas.sort();
    Ok(rutas)
}

/// Consulta los bytes libres disponibles en el volumen correspondiente a `carpeta` en Windows.
#[cfg(windows)]
pub fn espacio_libre_en_ruta(carpeta: &Path) -> ResultadoApp<u64> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }

    let ruta_consulta = if carpeta.exists() {
        carpeta.to_path_buf()
    } else {
        carpeta
            .ancestors()
            .find(|a| a.exists())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    };

    let wide: Vec<u16> = ruta_consulta
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut disponible_usuario: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut total_libre: u64 = 0;

    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut disponible_usuario,
            &mut total_bytes,
            &mut total_libre,
        )
    };

    if ok == 0 {
        return Err(ErrorApp::ErrorIo(std::io::Error::last_os_error()));
    }

    Ok(disponible_usuario)
}

/// Comprueba que exista espacio libre suficiente en la carpeta de destino antes de convertir.
pub fn verificar_espacio_disponible(carpeta: &Path, bytes_requeridos: u64) -> ResultadoApp<u64> {
    let libres = espacio_libre_en_ruta(carpeta)?;
    if libres < bytes_requeridos {
        return Err(ErrorApp::EspacioInsuficiente(format!(
            "se requieren al menos {} y solo hay {} disponibles",
            crate::modelos::archivo::formatear_tamano(bytes_requeridos),
            crate::modelos::archivo::formatear_tamano(libres)
        )));
    }
    Ok(libres)
}

/// Transfiere un archivo temporal validado a su destino final de forma eficiente:
/// intenta primero un `rename` O(1) (sin duplicar archivos de varios GB cuando origen y destino
/// comparten volumen) y usa `copy` como respaldo si se encuentran en unidades distintas.
pub fn mover_temporal_a_destino(origen_tmp: &Path, destino: &Path) -> ResultadoApp<u64> {
    if let Some(padre) = destino.parent() {
        std::fs::create_dir_all(padre)?;
    }

    if std::fs::rename(origen_tmp, destino).is_err() {
        std::fs::copy(origen_tmp, destino)?;
    }

    Ok(std::fs::metadata(destino)?.len())
}
