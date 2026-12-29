//! Scripts del usuario (carpeta ~/.local/share/efiles/scripts) y extensiones declarativas.
use gtk::glib;
use gtk::prelude::FileExt;
use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct ScriptNode {
    pub name: String,
    pub path: PathBuf,
    pub children: Vec<ScriptNode>,
    pub is_dir: bool,
}

pub fn scripts_dirs() -> Vec<PathBuf> {
    vec![
        glib::user_data_dir().join("efiles").join("scripts"),
        // Carpeta de scripts de otros exploradores (solo lectura; no hace falta tener Nautilus instalado).
        glib::user_data_dir().join("nautilus").join("scripts"),
    ]
}

fn scan(dir: &Path, depth: u32) -> Vec<ScriptNode> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        if path.is_dir() {
            if depth < 3 {
                let children = scan(&path, depth + 1);
                if !children.is_empty() {
                    out.push(ScriptNode { name, path, children, is_dir: true });
                }
            }
        } else if std::fs::metadata(&path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
        {
            out.push(ScriptNode { name, path, children: vec![], is_dir: false });
        }
    }
    out
}

pub fn scripts() -> Vec<ScriptNode> {
    let mut all = vec![];
    for d in scripts_dirs() {
        all.extend(scan(&d, 0));
    }
    all
}

#[derive(Clone, Debug, Default)]
pub struct Extension {
    pub name: String,
    pub exec: String,
    pub mime: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct InfoExt {
    pub name: String,
    pub exec: String,
}

#[derive(Clone, Debug, Default)]
pub struct Loaded {
    pub actions: Vec<Extension>,
    pub infos: Vec<InfoExt>,
    pub columns: Vec<InfoExt>,
}

thread_local! {
    static LOADED: RefCell<Option<Loaded>> = const { RefCell::new(None) };
}

fn dirs() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/share/efiles/extensions"),
        PathBuf::from("/usr/local/share/efiles/extensions"),
        glib::user_config_dir().join("efiles").join("extensions"),
    ]
}

fn load_all() -> Loaded {
    let mut out = Loaded::default();
    for d in dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for p in files {
            if p.extension().and_then(|e| e.to_str()) != Some("ini") {
                continue;
            }
            let kf = glib::KeyFile::new();
            if kf.load_from_file(&p, glib::KeyFileFlags::NONE).is_err() {
                continue;
            }
            for g in kf.groups() {
                let g = g.to_string();
                let name = kf.string(&g, "Name").map(|s| s.to_string()).unwrap_or_default();
                let exec = kf.string(&g, "Exec").map(|s| s.to_string()).unwrap_or_default();
                if name.is_empty() || exec.is_empty() {
                    continue;
                }
                if g.starts_with("Action") {
                    let mime = kf
                        .string(&g, "Mime")
                        .map(|s| {
                            s.split(';')
                                .map(|x| x.trim().to_string())
                                .filter(|x| !x.is_empty())
                                .collect()
                        })
                        .unwrap_or_default();
                    out.actions.push(Extension { name, exec, mime });
                } else if g.starts_with("Info") {
                    out.infos.push(InfoExt { name, exec });
                } else if g.starts_with("Column") {
                    out.columns.push(InfoExt { name, exec });
                }
            }
        }
    }
    out
}

pub fn loaded() -> Loaded {
    LOADED.with(|l| {
        if l.borrow().is_none() {
            *l.borrow_mut() = Some(load_all());
        }
        l.borrow().clone().unwrap()
    })
}

pub fn matches_mime(ext: &Extension, content_types: &[String]) -> bool {
    if ext.mime.is_empty() {
        return true;
    }
    content_types
        .iter()
        .all(|ct| ext.mime.iter().any(|m| ct.starts_with(m.as_str())))
}

/// Sustituye %f, %F, %d y %u en el comando.
pub fn expand(cmd: &str, files: &[PathBuf], cwd: &Path, uris: &[String]) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let first = files.first().map(|p| q(&p.to_string_lossy())).unwrap_or_default();
    let all: Vec<String> = files.iter().map(|p| q(&p.to_string_lossy())).collect();
    cmd.replace("%F", &all.join(" "))
        .replace("%f", &first)
        .replace("%d", &q(&cwd.to_string_lossy()))
        .replace("%u", &uris.first().map(|u| q(u)).unwrap_or_default())
}

/// Ejecuta el comando de una extensión de información para un archivo y devuelve la primera línea.
pub fn run_info(exec: &str, path: &Path) -> String {
    let cwd = path.parent().unwrap_or(Path::new("/")).to_path_buf();
    let uri = gtk::gio::File::for_path(path).uri().to_string();
    let cmd = expand(exec, &[path.to_path_buf()], &cwd, &[uri]);
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(&cwd)
        .output();
    match out {
        Ok(o) => {
            let t = String::from_utf8_lossy(&o.stdout);
            let line = t.lines().next().unwrap_or("").trim().to_string();
            line.chars().take(120).collect()
        }
        Err(_) => String::new(),
    }
}
