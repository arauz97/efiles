//! Marcadores en el formato estándar de GTK (~/.config/gtk-3.0/bookmarks).
use gtk::glib;
use std::path::PathBuf;

pub fn file() -> PathBuf {
    glib::user_config_dir().join("gtk-3.0").join("bookmarks")
}

/// Devuelve (uri, etiqueta opcional).
pub fn load() -> Vec<(String, Option<String>)> {
    let Ok(text) = std::fs::read_to_string(file()) else {
        return vec![];
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| match l.split_once(' ') {
            Some((u, lbl)) => (u.to_string(), Some(lbl.trim().to_string())),
            None => (l.trim().to_string(), None),
        })
        .collect()
}

fn save(items: &[(String, Option<String>)]) {
    let p = file();
    let text: String = items
        .iter()
        .map(|(u, l)| match l {
            Some(l) if !l.is_empty() => format!("{u} {l}\n"),
            _ => format!("{u}\n"),
        })
        .collect();
    let _ = crate::util::write_atomic(&p, text.as_bytes());
}

pub fn add(uri: &str, label: Option<&str>) {
    let mut items = load();
    if items.iter().any(|(u, _)| u == uri) {
        return;
    }
    items.push((uri.to_string(), label.map(|s| s.to_string())));
    save(&items);
}

pub fn remove(uri: &str) {
    let items: Vec<_> = load().into_iter().filter(|(u, _)| u != uri).collect();
    save(&items);
}

pub fn rename(uri: &str, label: &str) {
    let mut items = load();
    for it in items.iter_mut() {
        if it.0 == uri {
            it.1 = if label.is_empty() {
                None
            } else {
                Some(label.to_string())
            };
        }
    }
    save(&items);
}
