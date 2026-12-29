//! Etiquetas de color guardadas en el atributo extendido estándar `user.xdg.tags`
//! (lo usan también otros gestores de archivos).
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub const TAGS: [(&str, &str); 7] = [
    ("Rojo", "#ff5f57"),
    ("Naranja", "#ff9f0a"),
    ("Amarillo", "#febc2e"),
    ("Verde", "#28c840"),
    ("Azul", "#0a84ff"),
    ("Morado", "#bf5af2"),
    ("Gris", "#8e8e93"),
];
const ATTR: &str = "user.xdg.tags";

pub fn color_of(tag: &str) -> Option<&'static str> {
    TAGS.iter().find(|(n, _)| n.eq_ignore_ascii_case(tag)).map(|(_, c)| *c)
}

pub fn get(path: &Path) -> Vec<String> {
    let (Ok(p), Ok(a)) = (CString::new(path.as_os_str().as_bytes()), CString::new(ATTR)) else {
        return vec![];
    };
    let mut buf = vec![0u8; 512];
    // SAFETY: punteros válidos a cadenas C y a un búfer con la capacidad indicada.
    let n = unsafe { libc::getxattr(p.as_ptr(), a.as_ptr(), buf.as_mut_ptr() as *mut _, buf.len()) };
    if n <= 0 {
        return vec![];
    }
    buf.truncate(n as usize);
    String::from_utf8_lossy(&buf)
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn set(path: &Path, tags: &[String]) -> std::io::Result<()> {
    let p = CString::new(path.as_os_str().as_bytes()).map_err(|_| std::io::ErrorKind::InvalidInput)?;
    let a = CString::new(ATTR).unwrap();
    // SAFETY: igual que en `get`.
    let r = if tags.is_empty() {
        let r = unsafe { libc::removexattr(p.as_ptr(), a.as_ptr()) };
        if r != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ENODATA) {
            0
        } else {
            r
        }
    } else {
        let v = tags.join(",");
        unsafe { libc::setxattr(p.as_ptr(), a.as_ptr(), v.as_ptr() as *const _, v.len(), 0) }
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Alterna `tag` en todos los archivos: si todos ya la tienen se quita; si no, se añade a todos.
pub fn toggle(paths: &[std::path::PathBuf], tag: &str) -> std::io::Result<()> {
    let all = paths.iter().all(|p| get(p).iter().any(|t| t == tag));
    for p in paths {
        let mut t = get(p);
        t.retain(|x| x != tag);
        if !all {
            t.push(tag.to_string());
        }
        set(p, &t)?;
    }
    Ok(())
}

/// Texto con los puntos de color (marcado Pango) para añadir tras el nombre.
pub fn dots_markup(path: &Path) -> String {
    get(path)
        .iter()
        .filter_map(|t| color_of(t))
        .map(|c| format!(" <span foreground=\"{c}\">●</span>"))
        .collect()
}
