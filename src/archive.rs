//! Compresión, extracción y listado de archivos comprimidos.
//!
//! Efiles incluye el motor oficial de 7-Zip (`7zz`, en `/usr/lib/efiles/7zz`), así que no depende de
//! ningún programa externo:
//!  * crea ZIP, 7z, TAR, TAR+GZIP, TAR+XZ, TAR+BZIP2, WIM y, para un solo archivo, GZIP, XZ y BZIP2;
//!  * extrae esos y además RAR, ISO, CAB, DMG, VHD/VHDX, RPM, DEB, SquashFS, etc.
//!
//! Si el motor no se encuentra (p. ej. una compilación sin el paquete) solo queda ZIP, de forma nativa.
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

/// Mensaje de error cuando la persona cancela la operación.
pub const CANCELLED: &str = "Operación cancelada";

// ───────────────────────── formatos ─────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Zip,
    SevenZ,
    Tar,
    TarGz,
    TarXz,
    TarBz2,
    Wim,
    /// Un solo archivo comprimido con GZIP.
    Gz,
    /// Un solo archivo comprimido con XZ.
    Xz,
    /// Un solo archivo comprimido con BZIP2.
    Bz2,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Level {
    Fast,
    Normal,
    Max,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Fast, Level::Normal, Level::Max];
    pub fn label(&self) -> &'static str {
        match self {
            Level::Fast => "Rápida (menos compresión)",
            Level::Normal => "Normal",
            Level::Max => "Máxima (más lenta)",
        }
    }
    fn mx(&self) -> &'static str {
        match self {
            Level::Fast => "-mx=1",
            Level::Normal => "-mx=5",
            Level::Max => "-mx=9",
        }
    }
}

impl Format {
    /// Formatos que admiten varios archivos y carpetas.
    pub const ALL: [Format; 7] =
        [Format::Zip, Format::SevenZ, Format::Tar, Format::TarGz, Format::TarXz, Format::TarBz2, Format::Wim];
    /// Formatos que comprimen un único archivo (no carpetas).
    pub const SINGLE: [Format; 3] = [Format::Gz, Format::Xz, Format::Bz2];

    pub fn ext(&self) -> &'static str {
        match self {
            Format::Zip => ".zip",
            Format::SevenZ => ".7z",
            Format::Tar => ".tar",
            Format::TarGz => ".tar.gz",
            Format::TarXz => ".tar.xz",
            Format::TarBz2 => ".tar.bz2",
            Format::Wim => ".wim",
            Format::Gz => ".gz",
            Format::Xz => ".xz",
            Format::Bz2 => ".bz2",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Format::Zip => "ZIP (.zip) — compatible con todo",
            Format::SevenZ => "7z (.7z) — máxima compresión",
            Format::Tar => "TAR (.tar) — sin compresión",
            Format::TarGz => "TAR + GZIP (.tar.gz)",
            Format::TarXz => "TAR + XZ (.tar.xz)",
            Format::TarBz2 => "TAR + BZIP2 (.tar.bz2)",
            Format::Wim => "WIM (.wim) — imagen de Windows",
            Format::Gz => "GZIP (.gz) — un solo archivo",
            Format::Xz => "XZ (.xz) — un solo archivo",
            Format::Bz2 => "BZIP2 (.bz2) — un solo archivo",
        }
    }
    /// Formatos ofrecidos para esta selección (los de un solo archivo solo con un archivo normal).
    pub fn offered(single_regular_file: bool) -> Vec<Format> {
        let mut v = Format::ALL.to_vec();
        if single_regular_file {
            v.extend(Format::SINGLE);
        }
        if !have_engine() {
            v.retain(|f| *f == Format::Zip);
        }
        v
    }
}

// ───────────────────────── motor 7-Zip ─────────────────────────

/// Ruta del motor `7zz`, si existe.
pub fn engine() -> Option<&'static Path> {
    static E: OnceLock<Option<PathBuf>> = OnceLock::new();
    E.get_or_init(find_engine).as_deref()
}

pub fn have_engine() -> bool {
    engine().is_some()
}

fn find_engine() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = vec![];
    if let Ok(p) = std::env::var("EFILES_7ZZ") {
        c.push(p.into());
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin) = exe.parent() {
            c.push(bin.join("../lib/efiles/7zz"));
            c.push(bin.join("../../vendor/7zz/7zz"));
            c.push(bin.join("../../../vendor/7zz/7zz"));
        }
    }
    c.push("/usr/lib/efiles/7zz".into());
    c.push("/usr/local/lib/efiles/7zz".into());
    c.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/7zz/7zz"));
    for n in ["7zz", "7zzs", "7z", "7za"] {
        if let Some(p) = crate::util::which(n) {
            c.push(p);
        }
    }
    c.into_iter().find(|p| p.is_file() && is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

/// Control de una operación larga: cancelación y porcentaje completado (0–100, 101 = sin dato).
#[derive(Clone)]
pub struct Job {
    pub cancel: Arc<AtomicBool>,
    pub percent: Arc<AtomicU32>,
}

impl Job {
    pub fn new() -> Job {
        Job { cancel: Arc::new(AtomicBool::new(false)), percent: Arc::new(AtomicU32::new(101)) }
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Default for Job {
    fn default() -> Self {
        Job::new()
    }
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

fn spawn_engine(args: &[OsString], cwd: Option<&Path>, stdin: Option<Stdio>) -> Result<std::process::Child, String> {
    let eng = engine().ok_or("No se encontró el motor de compresión (7zz). Reinstala Efiles.")?;
    let mut cmd = Command::new(eng);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(stdin.unwrap_or_else(Stdio::null));
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    cmd.spawn().map_err(|e| format!("No se pudo ejecutar el motor de compresión: {e}"))
}

/// Ejecuta el motor leyendo su salida y su progreso; permite cancelar.
fn run(args: &[OsString], cwd: Option<&Path>, job: &Job) -> Result<Out, String> {
    let mut child = spawn_engine(args, cwd, None)?;
    wait_child(&mut child, job)
}

fn wait_child(child: &mut std::process::Child, job: &Job) -> Result<Out, String> {
    let mut so = child.stdout.take();
    let mut se = child.stderr.take();
    let percent = job.percent.clone();
    let t1 = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(o) = so.as_mut() {
            let mut buf = [0u8; 4096];
            let mut cur = String::new();
            while let Ok(n) = o.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let chunk = String::from_utf8_lossy(&buf[..n]).to_string();
                // El progreso llega como «\r 45% …».
                for part in chunk.split(['\r', '\n', '\u{8}']) {
                    let t = part.trim_start();
                    if let Some(pos) = t.find('%') {
                        if let Ok(v) = t[..pos].trim().parse::<u32>() {
                            percent.store(v.min(100), Ordering::Relaxed);
                            continue;
                        }
                    }
                    if !part.trim().is_empty() {
                        cur.push_str(part);
                        cur.push('\n');
                    }
                }
                if cur.len() > 1 << 20 {
                    cur.clear();
                }
            }
            text = cur;
        }
        text
    });
    let t2 = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = se.as_mut() {
            let mut b = vec![];
            let _ = e.read_to_end(&mut b);
            s = String::from_utf8_lossy(&b).to_string();
        }
        s
    });
    let status = loop {
        if job.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = t1.join();
            let _ = t2.join();
            return Err(CANCELLED.into());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(60)),
            Err(e) => return Err(e.to_string()),
        }
    };
    Ok(Out {
        code: status.code().unwrap_or(2),
        stdout: t1.join().unwrap_or_default(),
        stderr: t2.join().unwrap_or_default(),
    })
}

/// Convierte la salida de error del motor en un mensaje para la persona usuaria.
fn explain(o: &Out) -> String {
    let all = format!("{}\n{}", o.stderr, o.stdout);
    let l = all.to_lowercase();
    if l.contains("wrong password") || l.contains("cannot open encrypted") || l.contains("enter password") {
        return "El archivo está protegido con contraseña (aún no se admiten contraseñas).".into();
    }
    if l.contains("is not supported archive") || l.contains("can not open the file as") || l.contains("cannot open the file as") {
        return "No es un archivo comprimido compatible o está dañado.".into();
    }
    if l.contains("no space left") || l.contains("disk full") {
        return "No hay espacio suficiente en el disco.".into();
    }
    if l.contains("permission denied") || l.contains("access is denied") {
        return "Permiso denegado.".into();
    }
    let lines: Vec<&str> = all
        .lines()
        .map(str::trim)
        .filter(|x| x.starts_with("ERROR") || x.starts_with("WARNING") || x.contains("Error"))
        .collect();
    if lines.is_empty() {
        format!("El motor de compresión terminó con el código {}", o.code)
    } else {
        lines.iter().take(4).copied().collect::<Vec<_>>().join("\n")
    }
}

fn os(s: &str) -> OsString {
    OsString::from(s)
}

fn path_arg(prefix: &str, p: &Path) -> OsString {
    let mut s = OsString::from(prefix);
    s.push(p.as_os_str());
    s
}

/// ¿Es un TAR comprimido (`.tar.gz`, `.tgz`, `.tar.xz`…)? Se trata en dos fases (descomprimir → TAR).
fn tar_wrapped(name: &str) -> bool {
    let l = name.to_lowercase();
    [
        ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tbz2", ".tbz", ".tar.zst", ".tzst", ".tar.lzma", ".tlz",
        ".tar.z", ".taz",
    ]
    .iter()
    .any(|e| l.ends_with(e))
}

// ───────────────────────── crear ─────────────────────────

#[cfg(test)]
pub fn create(paths: &[PathBuf], out: &Path, fmt: Format) -> Result<(), String> {
    create_with(paths, out, fmt, Level::Normal, &Job::new())
}

pub fn create_with(paths: &[PathBuf], out: &Path, fmt: Format, level: Level, job: &Job) -> Result<(), String> {
    if paths.is_empty() {
        return Err("Sin elementos".into());
    }
    let r = if have_engine() {
        create_engine(paths, out, fmt, level, job)
    } else if fmt == Format::Zip {
        create_zip(paths, out).map_err(|e| e.to_string())
    } else {
        Err("No se encontró el motor de compresión (7zz). Reinstala Efiles.".into())
    };
    if r.is_err() {
        let _ = fs::remove_file(out);
    }
    r
}

fn engine_create_cmd(kind: &str, level: Level, out: &Path, names: &[OsString], links: bool) -> Vec<OsString> {
    let mut a = vec![os("a"), os(&format!("-t{kind}")), os(level.mx()), os("-y"), os("-bso0"), os("-bsp1"), os("-spd")];
    if links {
        a.push(os("-snl"));
    }
    a.push(os("--"));
    a.push(out.as_os_str().to_os_string());
    a.extend(names.iter().cloned());
    a
}

fn create_engine(paths: &[PathBuf], out: &Path, fmt: Format, level: Level, job: &Job) -> Result<(), String> {
    let parent = paths[0].parent().ok_or("Nombre no válido")?;
    let mut names: Vec<OsString> = vec![];
    for p in paths {
        if p.parent() != Some(parent) {
            return Err("Los elementos deben estar en la misma carpeta".into());
        }
        names.push(p.file_name().ok_or("Nombre no válido")?.to_os_string());
    }
    let out = if out.is_absolute() { out.to_path_buf() } else { std::env::current_dir().map_err(|e| e.to_string())?.join(out) };
    let single = |kind: &str| -> Result<(), String> {
        if paths.len() != 1 || !paths[0].is_file() {
            return Err("Este formato solo comprime un único archivo (no carpetas)".into());
        }
        finish(run(&engine_create_cmd(kind, level, &out, &names, false), Some(parent), job)?, true)
    };
    match fmt {
        Format::Zip => finish(run(&engine_create_cmd("zip", level, &out, &names, true), Some(parent), job)?, true),
        Format::SevenZ => finish(run(&engine_create_cmd("7z", level, &out, &names, true), Some(parent), job)?, true),
        Format::Tar => finish(run(&engine_create_cmd("tar", level, &out, &names, true), Some(parent), job)?, true),
        Format::Wim => finish(run(&engine_create_cmd("wim", level, &out, &names, true), Some(parent), job)?, true),
        Format::Gz => single("gzip"),
        Format::Xz => single("xz"),
        Format::Bz2 => single("bzip2"),
        Format::TarGz | Format::TarXz | Format::TarBz2 => {
            let kind = match fmt {
                Format::TarGz => "gzip",
                Format::TarXz => "xz",
                _ => "bzip2",
            };
            // Primero un TAR temporal junto al resultado; después se comprime.
            let dir = out.parent().ok_or("Ruta no válida")?;
            let tmp = crate::util::fresh_name(dir, &format!(".efiles-tmp-{}.tar", std::process::id()));
            let r = (|| {
                finish(run(&engine_create_cmd("tar", Level::Fast, &tmp, &names, true), Some(parent), job)?, true)?;
                job.percent.store(101, Ordering::Relaxed);
                finish(run(&engine_create_cmd(kind, level, &out, &[tmp.as_os_str().to_os_string()], false), Some(dir), job)?, true)
            })();
            let _ = fs::remove_file(&tmp);
            r
        }
    }
}

/// `strict`: el código 1 (avisos, p. ej. un archivo ilegible) se considera error.
fn finish(o: Out, strict: bool) -> Result<(), String> {
    match o.code {
        0 => Ok(()),
        1 if !strict => Ok(()),
        _ => Err(explain(&o)),
    }
}

// ───────────────────────── extraer ─────────────────────────

#[cfg(test)]
pub fn extract(archive: &Path, dest: &Path) -> Result<(), String> {
    extract_with(archive, dest, &Job::new())
}

pub fn extract_with(archive: &Path, dest: &Path, job: &Job) -> Result<(), String> {
    if !have_engine() {
        if is_zip(archive) {
            fs::create_dir_all(dest).map_err(|e| e.to_string())?;
            return extract_zip(archive, dest).map_err(|e| e.to_string());
        }
        return Err("No se encontró el motor de compresión (7zz). Reinstala Efiles.".into());
    }
    let archive = if archive.is_absolute() { archive.to_path_buf() } else { std::env::current_dir().map_err(|e| e.to_string())?.join(archive) };
    let existed = dest.exists();
    let parent = dest.parent().ok_or("Ruta de destino no válida")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    // Se extrae en una carpeta temporal y después se coloca en el destino: nunca se sobrescribe nada.
    let tmp = crate::util::fresh_name(parent, &format!(".efiles-extract-{}", std::process::id()));
    fs::create_dir(&tmp).map_err(|e| e.to_string())?;
    let r = extract_into(&archive, &tmp, job).and_then(|_| nest(&tmp, job)).and_then(|_| place(&tmp, dest, existed));
    let _ = fs::remove_dir_all(&tmp);
    if r.is_err() && !existed {
        let _ = fs::remove_dir(dest);
    }
    r
}

fn extract_into(archive: &Path, into: &Path, job: &Job) -> Result<(), String> {
    let name = crate::util::base_name(archive);
    let common = [os("-y"), os("-aou"), os("-spd"), os("-bso0"), os("-bsp1")];
    if tar_wrapped(&name) {
        // Descomprime a la salida estándar y la pasa al lector de TAR.
        let mut a: Vec<OsString> = vec![os("x"), os("-so"), os("-y"), os("-spd"), os("-bso0"), os("-bsp0"), os("--")];
        a.push(archive.as_os_str().to_os_string());
        let mut first = spawn_engine(&a, None, None)?;
        let pipe = first.stdout.take().ok_or("Sin salida del motor")?;
        let mut b: Vec<OsString> = vec![os("x"), os("-si"), os("-ttar"), path_arg("-o", into)];
        b.extend(common.iter().cloned());
        let mut second = spawn_engine(&b, None, Some(Stdio::from(pipe)))?;
        let o2 = wait_child(&mut second, job);
        let o1 = wait_child(&mut first, job);
        let o1 = o1?;
        let o2 = o2?;
        if o1.code > 1 {
            return Err(explain(&o1));
        }
        return finish(o2, false);
    }
    let mut a: Vec<OsString> = vec![os("x"), path_arg("-o", into)];
    a.extend(common.iter().cloned());
    a.push(os("--"));
    a.push(archive.as_os_str().to_os_string());
    finish(run(&a, None, job)?, false)
}

/// Si el resultado es un único TAR/CPIO (p. ej. `.gz` de un tar, o el contenido de un RPM), lo extrae también.
fn nest(dir: &Path, job: &Job) -> Result<(), String> {
    for _ in 0..3 {
        let entries: Vec<_> = fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().collect();
        if entries.len() != 1 {
            return Ok(());
        }
        let p = entries[0].path();
        let n = crate::util::base_name(&p).to_lowercase();
        let ft = entries[0].file_type().map_err(|e| e.to_string())?;
        if !ft.is_file() {
            return Ok(());
        }
        let inner = n.ends_with(".tar") || n.ends_with(".cpio") || n.contains(".cpio.") || n.ends_with(".tar.gz") || n.ends_with(".tar.xz");
        if !inner {
            return Ok(());
        }
        let sub = crate::util::fresh_name(dir, ".efiles-nested");
        fs::create_dir(&sub).map_err(|e| e.to_string())?;
        let r = extract_into(&p, &sub, job).and_then(|_| nest(&sub, job));
        if let Err(e) = r {
            let _ = fs::remove_dir_all(&sub);
            return Err(e);
        }
        fs::remove_file(&p).map_err(|e| e.to_string())?;
        for e in fs::read_dir(&sub).map_err(|e| e.to_string())?.flatten() {
            fs::rename(e.path(), dir.join(e.file_name())).map_err(|e| e.to_string())?;
        }
        let _ = fs::remove_dir(&sub);
    }
    Ok(())
}

/// Coloca el contenido extraído en el destino sin sobrescribir.
fn place(tmp: &Path, dest: &Path, existed: bool) -> Result<(), String> {
    if !existed {
        return fs::rename(tmp, dest).map_err(|e| e.to_string());
    }
    for e in fs::read_dir(tmp).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name();
        let mut to = dest.join(&name);
        if to.symlink_metadata().is_ok() {
            to = crate::util::fresh_name(dest, &name.to_string_lossy());
        }
        fs::rename(e.path(), &to).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ───────────────────────── listar ─────────────────────────

#[cfg(test)]
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

#[cfg(test)]
pub fn list(archive: &Path) -> Result<Vec<Entry>, String> {
    if !have_engine() {
        return list_zip(archive);
    }
    let archive = if archive.is_absolute() { archive.to_path_buf() } else { std::env::current_dir().map_err(|e| e.to_string())?.join(archive) };
    let job = Job::new();
    let name = crate::util::base_name(&archive);
    if tar_wrapped(&name) {
        return pipe_list(&archive, "tar", &job);
    }
    let a: Vec<OsString> = vec![os("l"), os("-slt"), os("-ba"), os("-spd"), os("-y"), os("--"), archive.as_os_str().to_os_string()];
    let o = run(&a, None, &job)?;
    if o.code > 1 {
        return Err(explain(&o));
    }
    let v = parse_listing(&o.stdout);
    // Un único TAR/CPIO dentro (un .gz de un tar, el contenido de un RPM…): se muestra su interior.
    if v.len() == 1 && !v[0].is_dir {
        let n = v[0].name.to_lowercase();
        let kind = if n.ends_with(".tar") {
            Some("tar")
        } else if n.ends_with(".cpio") {
            Some("cpio")
        } else {
            None
        };
        if let Some(k) = kind {
            let inner = if k == "tar" { pipe_list(&archive, k, &job) } else { cpio_list(&archive, v[0].size, &job) };
            if let Ok(inner) = inner {
                if !inner.is_empty() {
                    return Ok(inner);
                }
            }
        }
    }
    Ok(v)
}

/// CPIO no se puede leer por tubería: se extrae a un archivo temporal (con un límite de tamaño).
#[cfg(test)]
fn cpio_list(archive: &Path, size: u64, job: &Job) -> Result<Vec<Entry>, String> {
    if size > 512 << 20 {
        return Err("Demasiado grande para listarlo".into());
    }
    let tmp = crate::util::fresh_name(&std::env::temp_dir(), &format!("efiles-list-{}", std::process::id()));
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let r = (|| {
        extract_into(archive, &tmp, job)?;
        let f = fs::read_dir(&tmp).map_err(|e| e.to_string())?.flatten().next().ok_or("Vacío")?.path();
        let a: Vec<OsString> = vec![os("l"), os("-slt"), os("-ba"), os("-spd"), os("-y"), os("--"), f.as_os_str().to_os_string()];
        let o = run(&a, None, job)?;
        if o.code > 1 {
            return Err(explain(&o));
        }
        Ok(parse_listing(&o.stdout))
    })();
    let _ = fs::remove_dir_all(&tmp);
    r
}

/// Lista el contenido de un TAR/CPIO que sale descomprimido de otro archivo.
#[cfg(test)]
fn pipe_list(archive: &Path, kind: &str, job: &Job) -> Result<Vec<Entry>, String> {
    let a: Vec<OsString> = vec![os("x"), os("-so"), os("-y"), os("-spd"), os("-bso0"), os("-bsp0"), os("--"), archive.as_os_str().to_os_string()];
    let mut first = spawn_engine(&a, None, None)?;
    let pipe = first.stdout.take().ok_or("Sin salida del motor")?;
    let b: Vec<OsString> = vec![os("l"), os("-slt"), os("-ba"), os("-si"), os(&format!("-t{kind}")), os("-spd"), os("-y")];
    let mut second = spawn_engine(&b, None, Some(Stdio::from(pipe)))?;
    let o2 = wait_child(&mut second, job)?;
    let _ = wait_child(&mut first, job);
    if o2.code > 1 {
        return Err(explain(&o2));
    }
    Ok(parse_listing(&o2.stdout))
}

/// Interpreta la salida de `7zz l -slt -ba` (bloques «Clave = Valor» separados por líneas en blanco).
#[cfg(test)]
pub fn parse_listing(text: &str) -> Vec<Entry> {
    let mut v: Vec<Entry> = vec![];
    let mut cur: Option<Entry> = None;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            v.extend(cur.take().filter(|e| !e.name.is_empty()));
            continue;
        }
        let Some((k, val)) = line.split_once(" = ") else { continue };
        if k == "Path" {
            v.extend(cur.take().filter(|e| !e.name.is_empty()));
            cur = Some(Entry { name: val.replace('\\', "/"), size: 0, is_dir: false });
            continue;
        }
        let Some(c) = cur.as_mut() else { continue };
        match k {
            "Size" => c.size = val.trim().parse().unwrap_or(0),
            "Folder" if val.trim() == "+" => c.is_dir = true,
            "Attributes" if val.trim_start().starts_with('D') => c.is_dir = true,
            _ => {}
        }
    }
    v.extend(cur.take().filter(|e| !e.name.is_empty()));
    v
}

#[cfg(test)]
fn list_zip(archive: &Path) -> Result<Vec<Entry>, String> {
    if !is_zip(archive) {
        return Err("No se encontró el motor de compresión (7zz). Reinstala Efiles.".into());
    }
    let mut za = zip::ZipArchive::new(fs::File::open(archive).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let mut v = vec![];
    for i in 0..za.len() {
        let f = za.by_index_raw(i).map_err(|e| e.to_string())?;
        v.push(Entry { name: f.name().to_string(), size: f.size(), is_dir: f.is_dir() });
    }
    Ok(v)
}

// ───────────────────────── explorar dentro de un archivo ─────────────────────────
//
// Para «entrar» en un archivo comprimido se extrae una sola vez a una carpeta de caché y se navega
// por ella como por cualquier carpeta (vistas, búsqueda, vista rápida, abrir, copiar fuera…).
// Es de solo lectura: lo que se cambie ahí no se guarda en el archivo comprimido.

fn cache_base() -> PathBuf {
    if let Ok(p) = std::env::var("EFILES_CACHE_DIR") {
        return PathBuf::from(p).join("archives");
    }
    gtk::glib::user_cache_dir().join("efiles").join("archives")
}

fn cache_id(archive: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let meta = fs::metadata(archive).ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mtime = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let canon = fs::canonicalize(archive).unwrap_or_else(|_| archive.to_path_buf());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (canon.as_os_str(), size, mtime).hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Carpeta de caché con el contenido extraído de `archive` (puede no existir todavía).
pub fn view_dir(archive: &Path) -> PathBuf {
    cache_base().join(cache_id(archive))
}

/// Extrae el archivo a la caché si hace falta y devuelve la carpeta raíz de su contenido.
pub fn open_view(archive: &Path, job: &Job) -> Result<PathBuf, String> {
    let root = view_dir(archive);
    if root.is_dir() {
        return Ok(root);
    }
    let base = cache_base();
    fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let canon = fs::canonicalize(archive).unwrap_or_else(|_| archive.to_path_buf());
    if let Err(e) = extract_with(archive, &root, job) {
        // Otra ventana pudo terminar antes la misma extracción.
        if !root.is_dir() {
            return Err(e);
        }
    }
    let id = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let _ = fs::write(base.join(format!("{id}.src")), canon.to_string_lossy().as_bytes());
    Ok(root)
}

/// Si `path` está dentro de la caché de un archivo abierto: (carpeta raíz, archivo comprimido original).
pub fn view_of(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let rel = path.strip_prefix(cache_base()).ok()?;
    let id = rel.components().next()?.as_os_str().to_string_lossy().to_string();
    if id.starts_with('.') {
        return None;
    }
    let src = fs::read_to_string(cache_base().join(format!("{id}.src"))).ok()?;
    Some((cache_base().join(&id), PathBuf::from(src.trim())))
}

/// Borra la caché: todo (`older_than = None`) o solo lo anterior a cierta antigüedad.
pub fn purge_cache(older_than: Option<std::time::Duration>) {
    let base = cache_base();
    let Ok(rd) = fs::read_dir(&base) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let old = match older_than {
            None => true,
            Some(d) => e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|el| el > d),
        };
        if !old {
            continue;
        }
        if p.is_dir() {
            let _ = fs::remove_dir_all(&p);
        } else {
            let _ = fs::remove_file(&p);
        }
    }
}

// ───────────────────────── ZIP nativo (sin motor) ─────────────────────────

fn ioerr<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

fn create_zip(paths: &[PathBuf], out: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use zip::write::SimpleFileOptions;
    let file = fs::File::create(out)?;
    let mut zw = zip::ZipWriter::new(file);
    let base_opts =
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    fn walk(
        zw: &mut zip::ZipWriter<fs::File>,
        p: &Path,
        rel: &str,
        opts: SimpleFileOptions,
        out: &Path,
    ) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        if p == out {
            return Ok(());
        }
        let meta = fs::symlink_metadata(p)?;
        if meta.is_dir() {
            zw.add_directory(format!("{rel}/"), opts.unix_permissions(meta.permissions().mode()))
                .map_err(ioerr)?;
            for e in fs::read_dir(p)? {
                let e = e?;
                let child = format!("{rel}/{}", e.file_name().to_string_lossy());
                walk(zw, &e.path(), &child, opts, out)?;
            }
        } else if meta.file_type().is_symlink() {
            // Se sigue el enlace solo si apunta a un fichero.
            if let Ok(m) = fs::metadata(p) {
                if m.is_file() {
                    zw.start_file(rel, opts.unix_permissions(m.permissions().mode()))
                        .map_err(ioerr)?;
                    io::copy(&mut fs::File::open(p)?, zw)?;
                }
            }
        } else {
            zw.start_file(rel, opts.unix_permissions(meta.permissions().mode()))
                .map_err(ioerr)?;
            io::copy(&mut fs::File::open(p)?, zw)?;
        }
        Ok(())
    }

    for p in paths {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .ok_or_else(|| ioerr("nombre no válido"))?;
        walk(&mut zw, p, &name, base_opts, out)?;
    }
    zw.finish().map_err(ioerr)?;
    let _ = fs::set_permissions(out, fs::Permissions::from_mode(0o644));
    Ok(())
}

fn extract_zip(archive: &Path, dest: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut za = zip::ZipArchive::new(fs::File::open(archive)?).map_err(ioerr)?;
    for i in 0..za.len() {
        let mut f = za.by_index(i).map_err(ioerr)?;
        let Some(rel) = f.enclosed_name() else {
            continue;
        };
        let out = dest.join(rel);
        if f.is_dir() {
            fs::create_dir_all(&out)?;
        } else {
            if let Some(p) = out.parent() {
                fs::create_dir_all(p)?;
            }
            let mut o = fs::File::create(&out)?;
            io::copy(&mut f, &mut o)?;
            if let Some(mode) = f.unix_mode() {
                let _ = fs::set_permissions(&out, fs::Permissions::from_mode(mode & 0o7777));
            }
        }
    }
    Ok(())
}

fn is_zip(path: &Path) -> bool {
    let mut buf = [0u8; 4];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut buf))
        .map(|_| &buf == b"PK\x03\x04" || &buf == b"PK\x05\x06")
        .unwrap_or(false)
}
