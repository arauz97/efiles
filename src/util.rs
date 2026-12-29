use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const FOLDER_SVG: &[u8] = include_bytes!("../data/folder.svg");

pub const ATTRS: &str = "standard::*,time::*,unix::mode,unix::uid,unix::gid,unix::device,owner::*,access::*,thumbnail::path,thumbnail::failed,trash::*,recent::*";

thread_local! {
    static FOLDER_TEX: RefCell<Option<gdk::Texture>> = const { RefCell::new(None) };
    static THUMBS: RefCell<HashMap<String, gdk::Texture>> = RefCell::new(HashMap::new());
}

pub fn folder_texture() -> Option<gdk::Texture> {
    FOLDER_TEX.with(|c| {
        if c.borrow().is_none() {
            let bytes = glib::Bytes::from_static(FOLDER_SVG);
            *c.borrow_mut() = gdk::Texture::from_bytes(&bytes).ok();
        }
        c.borrow().clone()
    })
}

pub fn thumb_get(key: &str) -> Option<gdk::Texture> {
    THUMBS.with(|t| t.borrow().get(key).cloned())
}

pub fn thumb_put(key: String, tex: gdk::Texture) {
    THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        if t.len() > 600 {
            t.clear();
        }
        t.insert(key, tex);
    });
}

/// Archivo real asociado a un elemento de la lista.
pub fn file_of(info: &gio::FileInfo) -> Option<gio::File> {
    info.attribute_object("standard::file")
        .and_then(|o| o.downcast::<gio::File>().ok())
}

pub fn is_dir(info: &gio::FileInfo) -> bool {
    matches!(
        info.file_type(),
        gio::FileType::Directory | gio::FileType::Mountable | gio::FileType::Shortcut
    )
}

pub fn is_real_dir(info: &gio::FileInfo) -> bool {
    info.file_type() == gio::FileType::Directory
}

pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a = a.to_lowercase();
    let b = b.to_lowercase();
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(&c) = ai.peek() {
                    if c.is_ascii_digit() {
                        na.push(c);
                        ai.next();
                    } else {
                        break;
                    }
                }
                let mut nb = String::new();
                while let Some(&c) = bi.peek() {
                    if c.is_ascii_digit() {
                        nb.push(c);
                        bi.next();
                    } else {
                        break;
                    }
                }
                let ta = na.trim_start_matches('0');
                let tb = nb.trim_start_matches('0');
                let o = ta.len().cmp(&tb.len()).then(ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(&y);
                }
                ai.next();
                bi.next();
            }
        }
    }
}

/// Separa nombre y extensión (con el punto). Reconoce .tar.gz y similares.
pub fn split_ext(name: &str) -> (&str, &str) {
    for d in [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tar.lzma", ".tar.Z"] {
        if let Some(s) = name.strip_suffix(d) {
            if !s.is_empty() {
                return (s, &name[s.len()..]);
            }
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn exists(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

pub fn copy_name(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = split_ext(name);
    let mut n = 1;
    loop {
        let cand = if n == 1 {
            format!("{stem} (copia){ext}")
        } else {
            format!("{stem} (copia {n}){ext}")
        };
        let p = dir.join(cand);
        if !exists(&p) {
            return p;
        }
        n += 1;
    }
}

pub fn numbered_name(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = split_ext(name);
    let mut n = 2;
    loop {
        let p = dir.join(format!("{stem} ({n}){ext}"));
        if !exists(&p) {
            return p;
        }
        n += 1;
    }
}

/// Nombre libre: "Carpeta sin título", "Carpeta sin título 2", ...
pub fn fresh_name(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !exists(&p) {
        return p;
    }
    let (stem, ext) = split_ext(name);
    let mut n = 2;
    loop {
        let p = dir.join(format!("{stem} {n}{ext}"));
        if !exists(&p) {
            return p;
        }
        n += 1;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Documents,
    Images,
    Video,
    Audio,
    Archives,
    Other,
}

pub fn category_of_name(name: &str) -> Category {
    let lower = name.to_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    if !lower.contains('.') {
        return Category::Other;
    }
    match ext {
        "pdf" | "doc" | "docx" | "odt" | "ods" | "odp" | "xls" | "xlsx" | "ppt" | "pptx" | "txt"
        | "md" | "rtf" | "csv" | "tex" | "epub" | "html" | "htm" | "xml" | "json" | "yaml"
        | "yml" | "toml" | "log" => Category::Documents,
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "svg" | "webp" | "tif" | "tiff" | "heic"
        | "avif" | "ico" | "xcf" | "raw" | "cr2" | "nef" => Category::Images,
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "flv" | "wmv" | "m4v" | "mpg" | "mpeg" | "ogv" => {
            Category::Video
        }
        "mp3" | "flac" | "wav" | "ogg" | "oga" | "m4a" | "aac" | "opus" | "wma" | "mid" => {
            Category::Audio
        }
        "zip" | "tar" | "gz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "tgz" | "txz" | "iso"
        | "deb" | "rpm" | "jar" => Category::Archives,
        _ => Category::Other,
    }
}

pub fn is_archive_name(name: &str) -> bool {
    let l = name.to_lowercase();
    [
        ".zip", ".7z", ".rar", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tbz2", ".tbz", ".tar.zst",
        ".tzst", ".tar.lzma", ".tar.z", ".gz", ".xz", ".bz2", ".zst", ".lzma", ".wim", ".iso", ".cab", ".dmg", ".vhd",
        ".vhdx", ".rpm", ".deb", ".cpio", ".squashfs", ".cbz", ".cbr", ".cb7",
    ]
    .iter()
    .any(|e| l.ends_with(e))
}

pub fn kind_description(info: &gio::FileInfo) -> String {
    match info.file_type() {
        gio::FileType::Directory => "Carpeta".into(),
        gio::FileType::Mountable => "Ubicación de red".into(),
        gio::FileType::Shortcut => "Acceso directo".into(),
        _ => match info.content_type() {
            Some(ct) => gio::content_type_get_description(&ct).to_string(),
            None => "Documento".into(),
        },
    }
}

pub fn format_size(n: u64) -> String {
    glib::format_size(n).to_string()
}

pub fn human_date(dt: &glib::DateTime) -> String {
    let dt = dt.to_local().unwrap_or_else(|_| dt.clone());
    let now = glib::DateTime::now_local().or_else(|_| glib::DateTime::now_utc()).expect("hora del sistema");
    let hm = dt.format("%H:%M").map(|s| s.to_string()).unwrap_or_default();
    if dt.ymd() == now.ymd() {
        return format!("Hoy, {hm}");
    }
    if let Ok(y) = now.add_days(-1) {
        if dt.ymd() == y.ymd() {
            return format!("Ayer, {hm}");
        }
    }
    dt.format("%d %b %Y, %H:%M")
        .map(|s| s.to_string())
        .unwrap_or_default()
}

pub fn date_group(dt: Option<glib::DateTime>) -> (u8, &'static str) {
    let Some(dt) = dt.and_then(|d| d.to_local().ok()) else {
        return (9, "Sin fecha");
    };
    let now = glib::DateTime::now_local().or_else(|_| glib::DateTime::now_utc()).expect("hora del sistema");
    let days = (now.to_unix() - dt.to_unix()) / 86400;
    match days {
        d if d < 1 && dt.ymd() == now.ymd() => (0, "Hoy"),
        d if d < 2 => (1, "Ayer"),
        d if d < 8 => (2, "Últimos 7 días"),
        d if d < 31 => (3, "Últimos 30 días"),
        d if d < 366 => (4, "Este año"),
        _ => (5, "Más antiguos"),
    }
}

pub fn which(name: &str) -> Option<PathBuf> {
    glib::find_program_in_path(name)
}

pub fn find_terminal() -> Option<String> {
    if let Ok(t) = std::env::var("TERMINAL") {
        if which(&t).is_some() {
            return Some(t);
        }
    }
    for t in [
        "kgx",
        "gnome-terminal",
        "ptyxis",
        "konsole",
        "xfce4-terminal",
        "mate-terminal",
        "tilix",
        "alacritty",
        "kitty",
        "foot",
        "wezterm",
        "x-terminal-emulator",
        "xterm",
    ] {
        if which(t).is_some() {
            return Some(t.to_string());
        }
    }
    None
}

pub fn spawn_terminal(dir: &Path) -> bool {
    let Some(t) = find_terminal() else {
        return false;
    };
    std::process::Command::new(t)
        .current_dir(dir)
        .spawn()
        .is_ok()
}

/// Ejecuta un comando dentro de una terminal.
pub fn spawn_in_terminal(dir: &Path, cmd: &str) -> bool {
    let Some(t) = find_terminal() else {
        return false;
    };
    let script = format!("{cmd}; echo; read -p 'Pulsa Intro para cerrar...' _");
    let mut c = std::process::Command::new(&t);
    c.current_dir(dir);
    match t.as_str() {
        "gnome-terminal" | "mate-terminal" | "xfce4-terminal" | "kgx" | "ptyxis" => {
            c.args(["--", "bash", "-c", &script]);
        }
        _ => {
            c.args(["-e", "bash", "-c", &script]);
        }
    }
    c.spawn().is_ok()
}

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn home_dir() -> PathBuf {
    glib::home_dir()
}

pub fn dev_of(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).ok().map(|m| m.dev())
}

pub fn escape_markup(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

/// Fecha de un atributo `time::*` (segundos desde la época).
pub fn info_time(info: &gio::FileInfo, attr: &str) -> Option<glib::DateTime> {
    let secs = info.attribute_uint64(attr);
    if secs == 0 {
        return None;
    }
    glib::DateTime::from_unix_local(secs as i64).ok()
}

/// Coincidencia con comodines `*` y `?` (sin distinguir mayúsculas).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Miniaturadores del estándar freedesktop (`*.thumbnailer`): mime → orden de ejecución.
fn thumbnailers() -> &'static std::collections::HashMap<String, String> {
    use std::sync::OnceLock;
    static MAP: OnceLock<std::collections::HashMap<String, String>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map = std::collections::HashMap::new();
        let mut dirs = vec![
            glib::user_data_dir().join("thumbnailers"),
            PathBuf::from("/usr/local/share/thumbnailers"),
            PathBuf::from("/usr/share/thumbnailers"),
        ];
        for d in glib::system_data_dirs() {
            dirs.push(d.join("thumbnailers"));
        }
        for dir in dirs {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            for f in files {
                if f.extension().and_then(|e| e.to_str()) != Some("thumbnailer") {
                    continue;
                }
                let kf = glib::KeyFile::new();
                if kf.load_from_file(&f, glib::KeyFileFlags::NONE).is_err() {
                    continue;
                }
                let Ok(exec) = kf.string("Thumbnailer Entry", "Exec") else { continue };
                if let Ok(try_exec) = kf.string("Thumbnailer Entry", "TryExec") {
                    let t = try_exec.to_string();
                    let ok = if t.starts_with('/') { Path::new(&t).exists() } else { which(&t).is_some() };
                    if !ok {
                        continue;
                    }
                }
                let Ok(mimes) = kf.string("Thumbnailer Entry", "MimeType") else { continue };
                for m in mimes.split(';').filter(|m| !m.is_empty()) {
                    // Gana el primero encontrado (usuario, luego sistema).
                    map.entry(m.to_string()).or_insert_with(|| exec.to_string());
                }
            }
        }
        map
    })
}

pub fn has_thumbnailer(mime: &str) -> bool {
    thumbnailers().contains_key(mime)
}

/// Ejecuta un programa con límite de tiempo; devuelve si terminó bien.
fn run_with_timeout(args: &[std::ffi::OsString], secs: u64) -> bool {
    use std::process::{Command, Stdio};
    let Some((prog, rest)) = args.split_first() else { return false };
    let Ok(mut child) = Command::new(prog)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return st.success(),
            Ok(None) => {
                if start.elapsed().as_secs() >= secs {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Err(_) => return false,
        }
    }
}

/// Miniatura PNG para vídeos, PDF, documentos…: primero la caché de GNOME, después los
/// miniaturadores instalados (estándar freedesktop) y, por último, `ffmpegthumbnailer`/`pdftoppm`.
pub fn external_thumb(path: &Path, mtime: u64, size: i32, mime: &str) -> Option<PathBuf> {
    // 1. Caché compartida con otros gestores de archivos (~/.cache/thumbnails).
    let uri = gio::File::for_path(path).uri().to_string();
    if let Some(md5) = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &uri) {
        let base = glib::user_cache_dir().join("thumbnails");
        for sub in ["x-large", "large", "normal"] {
            let c = base.join(sub).join(format!("{md5}.png"));
            if let Ok(m) = std::fs::metadata(&c) {
                let newer = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() + 2 >= mtime)
                    .unwrap_or(true);
                if newer {
                    return Some(c);
                }
            }
        }
    }
    // 2. Caché propia.
    let key = format!("{}|{}|{}", path.display(), mtime, size);
    let hash = glib::compute_checksum_for_string(glib::ChecksumType::Sha1, &key)?;
    let dir = glib::user_cache_dir().join("efiles").join("thumbs");
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join(format!("{hash}.png"));
    if out.exists() {
        return Some(out);
    }
    let tmp = dir.join(format!("{hash}.tmp{}.png", std::process::id()));
    let mut ok = false;
    // 3. Miniaturadores del sistema.
    if let Some(exec) = thumbnailers().get(mime) {
        if let Ok(argv) = glib::shell_parse_argv(exec.as_str()) {
            let args: Vec<std::ffi::OsString> = argv
                .iter()
                .map(|a| {
                    let a = a.to_string_lossy().to_string();
                    let a = a
                        .replace("%%", "\u{1}")
                        .replace("%i", &path.to_string_lossy())
                        .replace("%u", &uri)
                        .replace("%o", &tmp.to_string_lossy())
                        .replace("%s", &size.to_string())
                        .replace("\u{1}", "%");
                    std::ffi::OsString::from(a)
                })
                .collect();
            ok = run_with_timeout(&args, 20) && tmp.exists();
        }
    }
    // 4. Herramientas conocidas.
    if !ok && mime.starts_with("video/") && which("ffmpegthumbnailer").is_some() {
        let args = ["ffmpegthumbnailer".into(), "-i".into(), path.into(), "-o".into(), tmp.clone().into(), "-s".into(), size.to_string().into()];
        ok = run_with_timeout(&args, 20) && tmp.exists();
    }
    if !ok && mime == "application/pdf" && which("pdftoppm").is_some() {
        let prefix = dir.join(format!("{hash}.tmp{}", std::process::id()));
        let args = [
            "pdftoppm".into(),
            "-png".into(),
            "-singlefile".into(),
            "-f".into(),
            "1".into(),
            "-l".into(),
            "1".into(),
            "-scale-to".into(),
            size.to_string().into(),
            path.into(),
            prefix.clone().into(),
        ];
        ok = run_with_timeout(&args, 20) && tmp.exists();
    }
    if ok && std::fs::rename(&tmp, &out).is_ok() {
        Some(out)
    } else {
        let _ = std::fs::remove_file(&tmp);
        None
    }
}

/// Valida un nombre de archivo o carpeta escrito por el usuario.
pub fn validate_name(name: &str) -> Result<(), &'static str> {
    let n = name.trim();
    if n.is_empty() {
        Err("El nombre no puede estar vacío")
    } else if n == "." || n == ".." {
        Err("Ese nombre no es válido")
    } else if n.contains('/') {
        Err("El nombre no puede contener «/»")
    } else if n.contains('\0') {
        Err("El nombre contiene caracteres no válidos")
    } else if n.len() > 255 {
        Err("El nombre es demasiado largo (máximo 255 bytes)")
    } else {
        Ok(())
    }
}

/// Escritura atómica: escribe en un temporal y renombra, así un fallo no deja el archivo a medias.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).inspect_err(|_e| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Pone en el tooltip del widget el espacio libre y total del sistema de archivos de `file`.
pub fn fs_usage_tooltip(file: &gio::File, widget: &impl IsA<gtk::Widget>, name: &str) {
    let w = widget.upcast_ref::<gtk::Widget>().downgrade();
    let name = name.to_string();
    file.query_filesystem_info_async(
        "filesystem::free,filesystem::size",
        glib::Priority::LOW,
        gio::Cancellable::NONE,
        move |r| {
            let (Ok(info), Some(w)) = (r, w.upgrade()) else { return };
            if info.has_attribute("filesystem::size") && info.has_attribute("filesystem::free") {
                let (free, size) = (info.attribute_uint64("filesystem::free"), info.attribute_uint64("filesystem::size"));
                w.set_tooltip_text(Some(&format!("{name}\n{} libres de {}", format_size(free), format_size(size))));
            }
        },
    );
}

/// ¿Hay algo en la papelera?
pub fn trash_has_items() -> bool {
    gio::File::for_uri("trash:///")
        .query_info("trash::item-count", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
        .map(|i| i.attribute_uint32("trash::item-count") > 0)
        .unwrap_or(true)
}

/// ¿El punto (x, y) de `root` cae sobre un elemento de una lista/cuadrícula, una cabecera o una barra de desplazamiento?
/// Sirve para saber si un clic ocurrió en el espacio vacío de una vista.
pub fn hits_item(root: &gtk::Widget, x: f64, y: f64) -> bool {
    use gtk::prelude::*;
    let Some(mut w) = root.pick(x, y, gtk::PickFlags::DEFAULT) else { return false };
    loop {
        if &w == root {
            return false;
        }
        match w.css_name().as_str() {
            "child" | "row" | "cell" | "header" | "scrollbar" | "button" => return true,
            _ => {}
        }
        match w.parent() {
            Some(p) => w = p,
            None => return false,
        }
    }
}

/// Nombre final de una ruta; para `/` o rutas sin nombre usa la ruta completa.
pub fn base_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string_lossy().to_string())
}

/// Historial de cambios (CHANGELOG.md) convertido al subconjunto de marcado que admite «Acerca de».
pub fn release_notes_html() -> String {
    let h = changelog_html(include_str!("../CHANGELOG.md"));
    // «Acerca de» ya pone el título «Version X» de la versión actual: se omite el encabezado repetido.
    match h.find("</em></p>") {
        Some(i) if h.starts_with("<p><em>") => h[i + "</em></p>".len()..].to_string(),
        _ => h,
    }
}

pub fn changelog_html(src: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut out = String::new();
    let mut open = false;
    for line in src.lines().map(str::trim_end) {
        if let Some(v) = line.strip_prefix("## ") {
            if open {
                out.push_str("</ul>");
                open = false;
            }
            out.push_str(&format!("<p><em>Versión {}</em></p>", esc(v.trim())));
        } else if let Some(i) = line.strip_prefix("- ") {
            if !open {
                out.push_str("<ul>");
                open = true;
            }
            out.push_str(&format!("<li>{}</li>", esc(i.trim())));
        }
    }
    if open {
        out.push_str("</ul>");
    }
    out
}
