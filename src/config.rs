use gtk::glib;
use std::cell::RefCell;
use std::path::PathBuf;

pub const ZOOMS: [i32; 5] = [48, 64, 84, 110, 144];
pub const ZOOM_NAMES: [&str; 5] = ["Muy pequeño", "Pequeño", "Mediano", "Grande", "Muy grande"];

#[derive(Clone, Debug)]
pub struct Config {
    pub single_click: bool,
    pub show_hidden: bool,
    pub grid_view: bool,
    /// Vista especial: "" (iconos/lista), "columns" o "gallery".
    pub view_ext: String,
    pub zoom: usize,
    pub thumbnails: bool,
    pub show_ext: bool,
    pub asked_default: bool,
    pub folders_first: bool,
    pub sort_key: String,
    pub sort_asc: bool,
    pub group_by: String,
    pub scheme: String,
    /// Idioma de la interfaz: "es", "en" o "auto".
    pub lang: String,
    pub exec_behavior: String,
    pub columns: Vec<String>,
    pub sidebar_visible: bool,
    pub search_scope: u32,
    pub win_w: i32,
    pub win_h: i32,
    pub maximized: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            single_click: false,
            show_hidden: false,
            grid_view: true,
            view_ext: String::new(),
            zoom: 2,
            thumbnails: true,
            show_ext: true,
            asked_default: false,
            folders_first: true,
            sort_key: "name".into(),
            sort_asc: true,
            group_by: "none".into(),
            scheme: "system".into(),
            lang: "es".into(),
            exec_behavior: "ask".into(),
            columns: vec!["modified".into(), "size".into(), "kind".into()],
            sidebar_visible: true,
            search_scope: 0,
            win_w: 1040,
            win_h: 690,
            maximized: false,
        }
    }
}

thread_local! {
    static CFG: RefCell<Option<Config>> = const { RefCell::new(None) };
}

fn path() -> PathBuf {
    glib::user_config_dir().join("efiles").join("config.ini")
}

fn load() -> Config {
    let mut c = Config::default();
    let kf = glib::KeyFile::new();
    if kf
        .load_from_file(path(), glib::KeyFileFlags::NONE)
        .is_err()
    {
        return c;
    }
    let g = "general";
    if let Ok(v) = kf.boolean(g, "single_click") {
        c.single_click = v;
    }
    if let Ok(v) = kf.boolean(g, "show_hidden") {
        c.show_hidden = v;
    }
    if let Ok(v) = kf.boolean(g, "grid_view") {
        c.grid_view = v;
    }
    if let Ok(v) = kf.string(g, "view_ext") {
        if matches!(v.as_str(), "columns" | "gallery") {
            c.view_ext = v.to_string();
        }
    }
    if let Ok(v) = kf.integer(g, "zoom") {
        c.zoom = (v.max(0) as usize).min(ZOOMS.len() - 1);
    }
    if let Ok(v) = kf.boolean(g, "thumbnails") {
        c.thumbnails = v;
    }
    if let Ok(v) = kf.boolean(g, "show_ext") {
        c.show_ext = v;
    }
    if let Ok(v) = kf.boolean(g, "asked_default") {
        c.asked_default = v;
    }
    if let Ok(v) = kf.boolean(g, "folders_first") {
        c.folders_first = v;
    }
    if let Ok(v) = kf.string(g, "sort_key") {
        c.sort_key = v.to_string();
    }
    if let Ok(v) = kf.boolean(g, "sort_asc") {
        c.sort_asc = v;
    }
    if let Ok(v) = kf.string(g, "group_by") {
        c.group_by = v.to_string();
    }
    if let Ok(v) = kf.string(g, "scheme") {
        c.scheme = v.to_string();
    }
    if let Ok(v) = kf.string(g, "lang") {
        c.lang = v.to_string();
    }
    if let Ok(v) = kf.string(g, "exec_behavior") {
        c.exec_behavior = v.to_string();
    }
    if let Ok(v) = kf.string(g, "columns") {
        c.columns = v.split(';').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
    }
    if let Ok(v) = kf.boolean(g, "sidebar_visible") {
        c.sidebar_visible = v;
    }
    if let Ok(v) = kf.integer(g, "win_w") {
        c.win_w = v.clamp(360, 8000);
    }
    if let Ok(v) = kf.integer(g, "win_h") {
        c.win_h = v.clamp(300, 8000);
    }
    if let Ok(v) = kf.boolean(g, "maximized") {
        c.maximized = v;
    }
    if let Ok(v) = kf.integer(g, "search_scope") {
        c.search_scope = (v.max(0) as u32).min(2);
    }
    c
}

fn save(c: &Config) {
    let kf = glib::KeyFile::new();
    let g = "general";
    kf.set_boolean(g, "single_click", c.single_click);
    kf.set_boolean(g, "show_hidden", c.show_hidden);
    kf.set_boolean(g, "grid_view", c.grid_view);
    kf.set_string(g, "view_ext", &c.view_ext);
    kf.set_integer(g, "zoom", c.zoom as i32);
    kf.set_boolean(g, "thumbnails", c.thumbnails);
    kf.set_boolean(g, "show_ext", c.show_ext);
    kf.set_boolean(g, "asked_default", c.asked_default);
    kf.set_boolean(g, "folders_first", c.folders_first);
    kf.set_string(g, "sort_key", &c.sort_key);
    kf.set_boolean(g, "sort_asc", c.sort_asc);
    kf.set_string(g, "group_by", &c.group_by);
    kf.set_string(g, "scheme", &c.scheme);
    kf.set_string(g, "lang", &c.lang);
    kf.set_string(g, "exec_behavior", &c.exec_behavior);
    kf.set_string(g, "columns", &c.columns.join(";"));
    kf.set_boolean(g, "sidebar_visible", c.sidebar_visible);
    kf.set_integer(g, "search_scope", c.search_scope as i32);
    kf.set_integer(g, "win_w", c.win_w);
    kf.set_integer(g, "win_h", c.win_h);
    kf.set_boolean(g, "maximized", c.maximized);
    let p = path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = kf.save_to_file(p);
}

pub fn get() -> Config {
    CFG.with(|c| {
        if c.borrow().is_none() {
            *c.borrow_mut() = Some(load());
        }
        c.borrow().clone().unwrap()
    })
}

pub fn update(f: impl FnOnce(&mut Config)) {
    let mut cfg = get();
    f(&mut cfg);
    CFG.with(|c| *c.borrow_mut() = Some(cfg.clone()));
    save(&cfg);
}

/// Nombre de la vista activa: "grid", "list", "columns" o "gallery".
pub fn view_name(c: &Config) -> &str {
    if !c.view_ext.is_empty() {
        &c.view_ext
    } else if c.grid_view {
        "grid"
    } else {
        "list"
    }
}
