//! Selector de archivos del sistema.
//!
//! Implementa el backend `org.freedesktop.impl.portal.FileChooser` de xdg-desktop-portal: cuando un
//! navegador u otra aplicación pide abrir o guardar un archivo (o elegir una carpeta), el portal
//! llama a este servicio y se muestra una ventana de Efiles para elegirlo.
use crate::util;
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

thread_local! {
    /// URIs cortados por el selector (para saber si al pegar hay que mover o copiar).
    static CUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub const BACKEND_NAME: &str = "org.freedesktop.impl.portal.desktop.efiles";
pub const PORTAL_ID: &str = "efiles";
/// Marca interna de la vista «Recientes».
const RECENT: &str = "recent:///";
const FC_IFACE: &str = "org.freedesktop.impl.portal.FileChooser";
const REQ_IFACE: &str = "org.freedesktop.impl.portal.Request";

const XML: &str = r#"<node>
 <interface name='org.freedesktop.impl.portal.FileChooser'>
  <method name='OpenFile'>
   <arg type='o' name='handle' direction='in'/><arg type='s' name='app_id' direction='in'/>
   <arg type='s' name='parent_window' direction='in'/><arg type='s' name='title' direction='in'/>
   <arg type='a{sv}' name='options' direction='in'/>
   <arg type='u' name='response' direction='out'/><arg type='a{sv}' name='results' direction='out'/>
  </method>
  <method name='SaveFile'>
   <arg type='o' name='handle' direction='in'/><arg type='s' name='app_id' direction='in'/>
   <arg type='s' name='parent_window' direction='in'/><arg type='s' name='title' direction='in'/>
   <arg type='a{sv}' name='options' direction='in'/>
   <arg type='u' name='response' direction='out'/><arg type='a{sv}' name='results' direction='out'/>
  </method>
  <method name='SaveFiles'>
   <arg type='o' name='handle' direction='in'/><arg type='s' name='app_id' direction='in'/>
   <arg type='s' name='parent_window' direction='in'/><arg type='s' name='title' direction='in'/>
   <arg type='a{sv}' name='options' direction='in'/>
   <arg type='u' name='response' direction='out'/><arg type='a{sv}' name='results' direction='out'/>
  </method>
 </interface>
 <interface name='org.freedesktop.impl.portal.Request'>
  <method name='Close'/>
 </interface>
</node>"#;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Open,
    Save,
    SaveFiles,
}

/// Filtro del portal: lista de reglas `(0 = patrón glob, 1 = tipo MIME)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub name: String,
    pub rules: Vec<(u32, String)>,
}

impl Filter {
    pub fn matches(&self, name: &str, mime: &str) -> bool {
        let lname = name.to_lowercase();
        self.rules.iter().any(|(kind, pat)| {
            if *kind == 0 {
                util::glob_match(&pat.to_lowercase(), &lname)
            } else {
                !mime.is_empty() && gio::content_type_is_a(mime, pat)
            }
        })
    }
}

/// Opción adicional del portal: casilla (sin `options`) o lista desplegable.
#[derive(Clone, Debug)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub initial: String,
}

#[derive(Clone, Debug)]
pub struct Req {
    pub app_id: String,
    pub parent: String,
    pub choices: Vec<Choice>,
    pub mode: Mode,
    pub title: String,
    pub accept: Option<String>,
    pub multiple: bool,
    pub directory: bool,
    pub filters: Vec<Filter>,
    pub filter_idx: usize,
    pub name: String,
    pub folder: Option<PathBuf>,
    pub files: Vec<String>,
}

pub struct Outcome {
    pub choices: Vec<(String, String)>,
    pub uris: Vec<String>,
    pub filter: Option<Filter>,
}

type Done = Box<dyn FnOnce(Option<Outcome>)>;

fn bytes_to_path(mut v: Vec<u8>) -> PathBuf {
    while v.last() == Some(&0) {
        v.pop();
    }
    PathBuf::from(OsString::from_vec(v))
}

pub fn parse(mode: Mode, title: &str, opts: &glib::Variant) -> Req {
    let d = glib::VariantDict::new(Some(opts));
    let flag = |k: &str| d.lookup::<bool>(k).ok().flatten().unwrap_or(false);
    let mut filters: Vec<Filter> = d
        .lookup::<Vec<(String, Vec<(u32, String)>)>>("filters")
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|(name, rules)| Filter { name, rules })
        .collect();
    let mut filter_idx = 0;
    if let Ok(Some((name, rules))) = d.lookup::<(String, Vec<(u32, String)>)>("current_filter") {
        let cf = Filter { name, rules };
        match filters.iter().position(|f| *f == cf) {
            Some(i) => filter_idx = i,
            None => {
                filters.insert(0, cf);
            }
        }
    }
    let mut name = d.lookup::<String>("current_name").ok().flatten().unwrap_or_default();
    let mut folder = d
        .lookup::<Vec<u8>>("current_folder")
        .ok()
        .flatten()
        .map(bytes_to_path)
        .filter(|p| p.is_dir());
    if let Some(f) = d.lookup::<Vec<u8>>("current_file").ok().flatten().map(bytes_to_path) {
        if folder.is_none() {
            folder = f.parent().map(Path::to_path_buf).filter(|p| p.is_dir());
        }
        if name.is_empty() {
            name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        }
    }
    let files = d
        .lookup::<Vec<Vec<u8>>>("files")
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|b| bytes_to_path(b).to_string_lossy().to_string())
        .collect();
    let choices = d
        .lookup::<Vec<(String, String, Vec<(String, String)>, String)>>("choices")
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|(id, label, options, initial)| Choice { id, label, options, initial })
        .collect();
    let accept = d.lookup::<String>("accept_label").ok().flatten().filter(|s| !s.is_empty());
    Req {
        app_id: String::new(),
        parent: String::new(),
        choices,
        mode,
        title: if title.is_empty() {
            match mode {
                Mode::Open => "Abrir".into(),
                _ => "Guardar".into(),
            }
        } else {
            title.into()
        },
        accept,
        multiple: flag("multiple"),
        directory: flag("directory") || mode == Mode::SaveFiles,
        filters,
        filter_idx,
        name,
        folder,
        files,
    }
}

fn last_dir_file() -> PathBuf {
    glib::user_data_dir().join("efiles/chooser-last")
}

/// Última carpeta usada por cada aplicación.
fn app_dir_file(app_id: &str) -> Option<PathBuf> {
    let id: String = app_id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    (!id.is_empty()).then(|| glib::user_data_dir().join(format!("efiles/chooser-app-{id}")))
}

fn read_dir_file(p: &Path) -> Option<PathBuf> {
    let s = std::fs::read_to_string(p).ok()?;
    let d = PathBuf::from(s.trim());
    d.is_dir().then_some(d)
}

fn initial_dir(req: &Req) -> PathBuf {
    if let Some(f) = req.folder.clone() {
        return f;
    }
    if let Some(d) = app_dir_file(&req.app_id).and_then(|f| read_dir_file(&f)) {
        return d;
    }
    if let Some(d) = read_dir_file(&last_dir_file()) {
        return d;
    }
    if req.mode != Mode::Open {
        if let Some(d) = glib::user_special_dir(glib::UserDirectory::Downloads).filter(|d| d.is_dir()) {
            return d;
        }
    }
    util::home_dir()
}

/// Archivo real de un elemento (en «Recientes» el elemento apunta al archivo original).
fn real_file(info: &gio::FileInfo) -> Option<gio::File> {
    info.attribute_string("standard::target-uri")
        .map(|u| gio::File::for_uri(&u))
        .or_else(|| util::file_of(info))
}

/// Posición del elemento de la lista que hay bajo el punto (x, y) de `root`.
fn item_at(root: &gtk::Widget, x: f64, y: f64) -> Option<u32> {
    let mut w = root.pick(x, y, gtk::PickFlags::DEFAULT)?;
    loop {
        if let Some(p) = unsafe { w.data::<gtk::ListItem>("efiles-li").map(|p| p.as_ref().position()) } {
            return Some(p);
        }
        w = w.parent()?;
    }
}

fn uri_of(p: &Path) -> String {
    gio::File::for_path(p).uri().to_string()
}

struct St {
    win: glib::WeakRef<adw::Window>,
    req: Req,
    dl: gtk::DirectoryList,
    sel: gtk::SelectionModel,
    view: gtk::ListView,
    path_entry: gtk::Entry,
    name_entry: Option<gtk::Entry>,
    accept: gtk::Button,
    back: gtk::Button,
    up: gtk::Button,
    side: gtk::ListBox,
    side_paths: RefCell<Vec<PathBuf>>,
    _vm: gio::VolumeMonitor,
    msg: gtk::Label,
    fidx: Rc<Cell<usize>>,
    query: Rc<RefCell<String>>,
    search: gtk::SearchEntry,
    filter: gtk::CustomFilter,
    preview_box: gtk::Box,
    preview: gtk::Picture,
    preview_lbl: gtk::Label,
    choice_getters: Vec<(String, Box<dyn Fn() -> String>)>,
    cur: RefCell<PathBuf>,
    hist: RefCell<Vec<PathBuf>>,
    suppress: Cell<bool>,
    done: RefCell<Option<Done>>,
}

impl St {
    fn go(&self, p: &Path, push: bool) {
        let recent = p == Path::new(RECENT);
        if !recent && !p.is_dir() {
            self.say("Esa carpeta no existe o no es accesible");
            return;
        }
        self.query.borrow_mut().clear();
        self.search.set_text("");
        self.msg.set_text("");
        self.path_entry.remove_css_class("error");
        let prev = self.cur.borrow().clone();
        if push && !prev.as_os_str().is_empty() && prev != p {
            self.hist.borrow_mut().push(prev);
        }
        *self.cur.borrow_mut() = p.to_path_buf();
        if recent {
            self.dl.set_file(Some(&gio::File::for_uri(RECENT)));
            self.path_entry.set_text("Recientes");
            self.up.set_sensitive(false);
        } else {
            self.dl.set_file(Some(&gio::File::for_path(p)));
            self.path_entry.set_text(&p.to_string_lossy());
            self.up.set_sensitive(p.parent().is_some());
        }
        self.back.set_sensitive(!self.hist.borrow().is_empty());
        self.suppress.set(true);
        let idx = self.side_paths.borrow().iter().position(|s| s == p);
        match idx.and_then(|i| self.side.row_at_index(i as i32)) {
            Some(r) => self.side.select_row(Some(&r)),
            None => self.side.unselect_all(),
        }
        self.suppress.set(false);
        self.update();
    }

    /// Reconstruye la lista de sitios (al conectar o quitar dispositivos).
    fn refresh_places(&self) {
        self.suppress.set(true);
        while let Some(c) = self.side.first_child() {
            self.side.remove(&c);
        }
        self.side_paths.borrow_mut().clear();
        build_places(&self.side, &self.side_paths, self.recents_allowed());
        let cur = self.cur.borrow().clone();
        let idx = self.side_paths.borrow().iter().position(|s| *s == cur);
        match idx.and_then(|i| self.side.row_at_index(i as i32)) {
            Some(r) => self.side.select_row(Some(&r)),
            None => self.side.unselect_all(),
        }
        self.suppress.set(false);
    }

    fn recents_allowed(&self) -> bool {
        self.req.mode == Mode::Open && !self.req.directory
    }

    /// Vista previa de imágenes en el panel derecho.
    fn update_preview(&self) {
        let mut shown = false;
        if let [one] = self.selected_infos().as_slice() {
            let mime = one.content_type().map(|m| m.to_string()).unwrap_or_default();
            if !util::is_dir(one) && mime.starts_with("image/") && one.size() < 40_000_000 {
                if let Some(path) = real_file(one).and_then(|f| f.path()) {
                    if let Ok(pb) = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, 280, 280, true) {
                        self.preview.set_paintable(Some(&gtk::gdk::Texture::for_pixbuf(&pb)));
                        let date = util::info_time(one, "time::modified").map(|d| util::human_date(&d)).unwrap_or_default();
                        self.preview_lbl.set_text(&format!(
                            "{}\n{} · {}×{} · {}",
                            one.display_name(),
                            util::format_size(one.size() as u64),
                            pb.width(),
                            pb.height(),
                            date
                        ));
                        shown = true;
                    }
                }
            }
        }
        self.preview_box.set_visible(shown);
    }

    fn say(&self, text: &str) {
        self.msg.add_css_class("error");
        self.msg.set_text(text);
    }

    /// Mensaje informativo (sin el color de error).
    fn note(&self, text: &str) {
        self.msg.remove_css_class("error");
        self.msg.set_text(text);
    }

    fn selected_infos(&self) -> Vec<gio::FileInfo> {
        let m = self.sel.upcast_ref::<gio::ListModel>();
        (0..m.n_items())
            .filter(|&i| self.sel.is_selected(i))
            .filter_map(|i| m.item(i).and_downcast::<gio::FileInfo>())
            .collect()
    }

    /// Archivos seleccionados como `gio::File`.
    fn selected_files(&self) -> Vec<gio::File> {
        self.selected_infos().iter().filter_map(real_file).collect()
    }

    fn parent_window(&self) -> Option<gtk::Window> {
        self.win.upgrade().map(|w| w.upcast())
    }

    /// Copia o corta la selección al portapapeles (compatible con el resto de aplicaciones).
    fn clip_copy(&self, cut: bool) {
        let files = self.selected_files();
        if files.is_empty() {
            self.say("Selecciona algo para copiarlo");
            return;
        }
        let Some(win) = self.win.upgrade() else { return };
        let list = gtk::gdk::FileList::from_array(&files);
        let provider = gtk::gdk::ContentProvider::for_value(&list.to_value());
        let _ = win.clipboard().set_content(Some(&provider));
        CUT.with(|c| *c.borrow_mut() = if cut { files.iter().map(|f| f.uri().to_string()).collect() } else { vec![] });
        let n = files.len();
        self.note(&format!(
            "{} {} elemento{}",
            if cut { "Cortado:" } else { "Copiado:" },
            n,
            if n == 1 { "" } else { "s" }
        ));
    }

    /// Pega el contenido del portapapeles en la carpeta actual.
    fn clip_paste(self: &Rc<Self>) {
        let dest = self.cur.borrow().clone();
        if dest == Path::new(RECENT) || !dest.is_dir() {
            self.say("No se puede pegar en esta ubicación");
            return;
        }
        let Some(win) = self.win.upgrade() else { return };
        let me = self.clone();
        glib::spawn_future_local(async move {
            let clip = win.clipboard();
            let list = clip
                .read_value_future(gtk::gdk::FileList::static_type(), glib::Priority::DEFAULT)
                .await
                .ok()
                .and_then(|v| v.get::<gtk::gdk::FileList>().ok());
            let Some(list) = list else {
                me.say("No hay nada que pegar");
                return;
            };
            let files = list.files();
            let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
            let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
            if paths.is_empty() {
                me.say("No hay nada que pegar");
                return;
            }
            let cut = CUT.with(|c| !c.borrow().is_empty() && *c.borrow() == uris);
            if cut {
                CUT.with(|c| c.borrow_mut().clear());
                let _ = clip.set_content(None::<&gtk::gdk::ContentProvider>);
            }
            me.transfer(paths, dest, cut);
        });
    }

    /// Copia o mueve archivos con progreso, cancelación y aviso de conflictos.
    fn transfer(self: &Rc<Self>, sources: Vec<PathBuf>, dest: PathBuf, mv: bool) {
        for s in &sources {
            if s.is_dir() && dest.starts_with(s) {
                self.say("No se puede copiar o mover una carpeta dentro de sí misma");
                return;
            }
        }
        let Some(parent) = self.parent_window() else { return };
        let title = if mv { "Moviendo elementos…" } else { "Copiando elementos…" };
        let (tx, rx) = async_channel::unbounded::<crate::fileops::Msg>();
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let cancel = cancel.clone();
            let dest = dest.clone();
            std::thread::spawn(move || crate::fileops::run(tx, cancel, sources, dest, mv));
        }
        let me = self.clone();
        glib::spawn_future_local(async move {
            let start = std::time::Instant::now();
            let mut progress: Option<Rc<crate::dialogs::Progress>> = None;
            while let Ok(msg) = rx.recv().await {
                use crate::fileops::Msg;
                match msg {
                    Msg::Progress { done, total, name } => {
                        if progress.is_none() && start.elapsed() > std::time::Duration::from_millis(600) {
                            let c = cancel.clone();
                            let p = crate::dialogs::Progress::new(&parent, title, move || c.store(true, Ordering::Relaxed));
                            p.show();
                            progress = Some(p);
                        }
                        if let Some(p) = &progress {
                            p.update(done, total, &name);
                        }
                    }
                    Msg::Conflict { src, dst, reply } => crate::dialogs::conflict(&parent, &src, &dst, reply),
                    Msg::Finished { results, error } => {
                        if let Some(p) = progress.take() {
                            p.close();
                        }
                        match error {
                            Some(e) => me.say(&e),
                            None => {
                                let n = results.len();
                                me.note(&format!("{} {} elemento{}", if mv { "Movido:" } else { "Copiado:" }, n, if n == 1 { "" } else { "s" }));
                            }
                        }
                        break;
                    }
                }
            }
        });
    }

    /// Pide un nombre y crea una carpeta en la ubicación actual.
    fn new_folder(self: &Rc<Self>) {
        let dir = self.cur.borrow().clone();
        if dir == Path::new(RECENT) || !dir.is_dir() {
            self.say("No se puede crear una carpeta aquí");
            return;
        }
        let Some(parent) = self.parent_window() else { return };
        let initial = util::fresh_name(&dir, "Carpeta sin título")
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let me = self.clone();
        let p2 = parent.clone();
        crate::dialogs::ask_text(&parent, "Nueva carpeta", "", &initial, "Crear", false, move |name| {
            if let Err(m) = util::validate_name(&name) {
                me.say(m);
                return;
            }
            let name = name.trim().to_string();
            match std::fs::create_dir(dir.join(&name)) {
                Ok(()) => {
                    me.note("");
                    me.select_name_later(name);
                }
                Err(e) => crate::dialogs::alert(&p2, "No se pudo crear la carpeta", &e.to_string()),
            }
        });
    }

    /// Selecciona un elemento por nombre cuando la lista ya lo contiene.
    fn select_name_later(self: &Rc<Self>, name: String) {
        let me = self.clone();
        let tries = Cell::new(0);
        glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
            tries.set(tries.get() + 1);
            let m = me.sel.upcast_ref::<gio::ListModel>();
            for i in 0..m.n_items() {
                if let Some(info) = m.item(i).and_downcast::<gio::FileInfo>() {
                    if info.name().to_string_lossy() == name {
                        me.sel.select_item(i, true);
                        return glib::ControlFlow::Break;
                    }
                }
            }
            if tries.get() > 20 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }

    fn name_text(&self) -> String {
        self.name_entry.as_ref().map(|e| e.text().trim().to_string()).unwrap_or_default()
    }

    fn update(&self) {
        let ok = match self.req.mode {
            Mode::Open => {
                self.req.directory || self.selected_infos().iter().any(|i| !util::is_dir(i))
            }
            Mode::SaveFiles => true,
            Mode::Save => !self.name_text().is_empty(),
        };
        self.accept.set_sensitive(ok);
    }

    fn on_selection(&self) {
        if self.req.mode == Mode::Save {
            let sels = self.selected_infos();
            if let [one] = sels.as_slice() {
                if !util::is_dir(one) {
                    if let Some(e) = &self.name_entry {
                        e.set_text(&one.display_name());
                    }
                }
            }
        }
        self.update();
        self.update_preview();
    }

    fn activate_row(self: &Rc<Self>, pos: u32) {
        let Some(info) = self.sel.upcast_ref::<gio::ListModel>().item(pos).and_downcast::<gio::FileInfo>() else {
            return;
        };
        let Some(f) = real_file(&info) else { return };
        let Some(path) = f.path() else { return };
        if util::is_dir(&info) {
            self.go(&path, true);
        } else if self.req.mode == Mode::Open {
            self.finish_ok(vec![f.uri().to_string()]);
        } else if self.req.mode == Mode::Save {
            self.accept();
        }
    }

    fn submit_path(self: &Rc<Self>) {
        let text = self.path_entry.text().to_string();
        let text = text.trim();
        let p = if let Some(rest) = text.strip_prefix('~') {
            util::home_dir().join(rest.trim_start_matches('/'))
        } else if text.starts_with("file://") {
            gio::File::for_uri(text).path().unwrap_or_default()
        } else {
            PathBuf::from(text)
        };
        if p.is_dir() {
            self.go(&p, true);
            self.view.grab_focus();
            return;
        }
        let parent = p.parent().map(Path::to_path_buf).filter(|d| d.is_dir());
        match (self.req.mode, parent) {
            (Mode::Open, Some(d)) if p.is_file() && !self.req.directory => {
                self.go(&d, true);
                self.finish_ok(vec![uri_of(&p)]);
            }
            (Mode::Save, Some(d)) if p.file_name().is_some() => {
                self.go(&d, true);
                if let (Some(e), Some(n)) = (&self.name_entry, p.file_name()) {
                    e.set_text(&n.to_string_lossy());
                }
                self.accept();
            }
            _ => {
                self.path_entry.add_css_class("error");
                self.say("No se encuentra esa ruta");
            }
        }
    }

    fn accept(self: &Rc<Self>) {
        let cur = self.cur.borrow().clone();
        match self.req.mode {
            Mode::Open => {
                let sels = self.selected_infos();
                let uris: Vec<String> = if self.req.directory {
                    if sels.is_empty() {
                        vec![uri_of(&cur)]
                    } else {
                        sels.iter().filter_map(real_file).map(|f| f.uri().to_string()).collect()
                    }
                } else {
                    sels.iter()
                        .filter(|i| !util::is_dir(i))
                        .filter_map(real_file)
                        .map(|f| f.uri().to_string())
                        .collect()
                };
                if !uris.is_empty() {
                    self.finish_ok(uris);
                }
            }
            Mode::Save => {
                let name = self.name_text();
                if let Err(e) = util::validate_name(&name) {
                    self.say(e);
                    if let Some(e) = &self.name_entry {
                        e.add_css_class("error");
                    }
                    return;
                }
                let target = cur.join(&name);
                let uri = uri_of(&target);
                if target.exists() {
                    let me = Rc::downgrade(self);
                    self.confirm_replace(&format!("«{name}» ya existe en esta carpeta. ¿Quieres reemplazarlo?"), move || {
                        if let Some(s) = me.upgrade() {
                            s.finish_ok(vec![uri.clone()]);
                        }
                    });
                } else {
                    self.finish_ok(vec![uri]);
                }
            }
            Mode::SaveFiles => {
                let sels = self.selected_infos();
                let dir = sels
                    .iter()
                    .find(|i| util::is_dir(i))
                    .and_then(real_file)
                    .and_then(|f| f.path())
                    .unwrap_or(cur);
                let targets: Vec<PathBuf> = self.req.files.iter().map(|n| dir.join(n)).collect();
                let uris: Vec<String> = targets.iter().map(|p| uri_of(p)).collect();
                let clash = targets.iter().filter(|p| p.exists()).count();
                if clash > 0 {
                    let me = Rc::downgrade(self);
                    let body = if clash == 1 {
                        "Ya existe un archivo con el mismo nombre en esta carpeta. ¿Quieres reemplazarlo?".to_string()
                    } else {
                        format!("Ya existen {clash} archivos con los mismos nombres en esta carpeta. ¿Quieres reemplazarlos?")
                    };
                    self.confirm_replace(&body, move || {
                        if let Some(s) = me.upgrade() {
                            s.finish_ok(uris.clone());
                        }
                    });
                } else {
                    self.finish_ok(uris);
                }
            }
        }
    }

    fn confirm_replace(&self, body: &str, ok: impl Fn() + 'static) {
        let Some(win) = self.win.upgrade() else { return };
        let d = adw::MessageDialog::new(Some(&win), Some("¿Reemplazar?"), Some(body));
        d.add_response("cancel", "Cancelar");
        d.add_response("replace", "Reemplazar");
        d.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        d.connect_response(None, move |_, r| {
            if r == "replace" {
                ok();
            }
        });
        d.present();
    }

    fn finish_ok(&self, uris: Vec<String>) {
        let _ = std::fs::create_dir_all(glib::user_data_dir().join("efiles"));
        let cur = self.cur.borrow().clone();
        if cur != Path::new(RECENT) {
            let _ = util::write_atomic(&last_dir_file(), cur.to_string_lossy().as_bytes());
            if let Some(f) = app_dir_file(&self.req.app_id) {
                let _ = util::write_atomic(&f, cur.to_string_lossy().as_bytes());
            }
        }
        let filter = self.req.filters.get(self.fidx.get()).cloned();
        let choices = self.choice_getters.iter().map(|(id, g)| (id.clone(), g())).collect();
        self.finish(Some(Outcome { choices, uris, filter }));
    }

    fn finish(&self, out: Option<Outcome>) {
        let cb = self.done.borrow_mut().take();
        if let Some(cb) = cb {
            if let Some(w) = self.win.upgrade() {
                w.set_visible(false);
                w.close();
            }
            cb(out);
        }
    }
}

fn row_item(icon: &str, label: &str) -> gtk::ListBoxRow {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bx.set_margin_start(8);
    bx.set_margin_end(4);
    let img = gtk::Image::from_icon_name(icon);
    img.add_css_class("sb-icon");
    let l = gtk::Label::new(Some(label));
    l.add_css_class("sb-label");
    l.set_xalign(0.0);
    l.set_hexpand(true);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    bx.append(&img);
    bx.append(&l);
    let row = gtk::ListBoxRow::new();
    row.add_css_class("sb-row");
    row.set_focusable(false);
    row.set_child(Some(&bx));
    row
}

fn build_places(side: &gtk::ListBox, paths: &RefCell<Vec<PathBuf>>, recents: bool) {
    let home = util::home_dir();
    if recents {
        side.append(&row_item("document-open-recent-symbolic", "Recientes"));
        paths.borrow_mut().push(PathBuf::from(RECENT));
    }
    let add = |icon: &str, label: &str, p: PathBuf| {
        let row = row_item(icon, label);
        if p.parent().is_none() || p.starts_with("/run/media") || p.starts_with("/media") || p.starts_with("/mnt") {
            util::fs_usage_tooltip(&gio::File::for_path(&p), &row, label);
        }
        side.append(&row);
        paths.borrow_mut().push(p);
    };
    add("user-home-symbolic", &glib::user_name().to_string_lossy(), home.clone());
    use glib::UserDirectory as UD;
    for (dir, icon, name) in [
        (UD::Desktop, "user-desktop-symbolic", "Escritorio"),
        (UD::Documents, "folder-documents-symbolic", "Documentos"),
        (UD::Downloads, "folder-download-symbolic", "Descargas"),
        (UD::Pictures, "folder-pictures-symbolic", "Imágenes"),
        (UD::Music, "folder-music-symbolic", "Música"),
        (UD::Videos, "folder-videos-symbolic", "Vídeos"),
    ] {
        if let Some(p) = glib::user_special_dir(dir) {
            if p != home && p.is_dir() {
                add(icon, name, p);
            }
        }
    }
    add("drive-harddisk-symbolic", "Equipo", PathBuf::from("/"));
    for m in gio::VolumeMonitor::get().mounts() {
        if m.is_shadowed() {
            continue;
        }
        if let Some(p) = m.default_location().path().filter(|p| p != Path::new("/") && p.is_dir()) {
            add("drive-removable-media-symbolic", &m.name(), p);
        }
    }
}

/// Coloca el selector sobre la ventana de la aplicación que lo pidió (X11 o Wayland).
fn attach_parent(win: &adw::Window, parent: &str) {
    if let Some(h) = parent.strip_prefix("x11:") {
        let Ok(xid) = u64::from_str_radix(h.trim_start_matches("0x"), 16) else { return };
        win.connect_realize(move |w| {
            use gtk::prelude::NativeExt;
            let Some(surf) = w.surface() else { return };
            let (Ok(xs), Ok(xd)) = (
                surf.clone().downcast::<gdk4_x11::X11Surface>(),
                surf.display().downcast::<gdk4_x11::X11Display>(),
            ) else {
                return;
            };
            // SAFETY: display y ventana pertenecen a GDK; `xid` es la ventana de la otra aplicación.
            unsafe {
                gdk4_x11::x11::xlib::XSetTransientForHint(xd.xdisplay() as *mut _, xs.xid() as _, xid as _);
            }
        });
    } else if let Some(h) = parent.strip_prefix("wayland:") {
        let handle = h.to_string();
        win.connect_realize(move |w| {
            use gtk::prelude::NativeExt;
            if let Some(tl) = w.surface().and_then(|s| s.downcast::<gdk4_wayland::WaylandToplevel>().ok()) {
                tl.set_transient_for_exported(&handle);
            }
        });
    }
}

/// Muestra la ventana del selector. `done` recibe `None` si se cancela.
pub fn show(app: &adw::Application, req: Req, done: Done) -> adw::Window {
    show_with(app, req, None, done)
}

/// Selector de carpeta en proceso (sin pasar por `xdg-desktop-portal` ni `FileChooserNative`),
/// evitando bloqueos modales y manteniendo el diseño Finder.
pub fn pick_folder(parent: &gtk::Window, title: &str, initial: Option<PathBuf>, cb: impl FnOnce(PathBuf) + 'static) {
    let app = APP
        .with(|a| a.borrow().clone())
        .or_else(|| parent.application().and_downcast::<adw::Application>());
    let Some(app) = app else { return };
    let req = Req {
        app_id: String::new(),
        parent: String::new(),
        choices: vec![],
        mode: Mode::Open,
        title: crate::i18n::tr(title),
        accept: Some(crate::i18n::tr("Seleccionar")),
        multiple: false,
        directory: true,
        filters: vec![],
        filter_idx: 0,
        name: String::new(),
        folder: initial,
        files: vec![],
    };
    show_with(
        &app,
        req,
        Some(parent),
        Box::new(move |out| {
            if let Some(o) = out {
                if let Some(uri) = o.uris.into_iter().next() {
                    if let Some(p) = gio::File::for_uri(&uri).path() {
                        cb(p);
                    }
                }
            }
        }),
    );
}

fn show_with(app: &adw::Application, req: Req, transient: Option<&gtk::Window>, done: Done) -> adw::Window {
    let win = adw::Window::builder()
        .application(app)
        .title(req.title.as_str())
        .default_width(920)
        .default_height(620)
        .build();
    win.add_css_class("efiles");
    win.add_css_class("efiles-chooser");
    if let Some(parent) = transient {
        win.set_transient_for(Some(parent));
        win.set_modal(true);
    } else {
        attach_parent(&win, &req.parent);
    }

    // ----- cabecera -----
    let header = adw::HeaderBar::new();
    header.add_css_class("finder-header");
    header.set_show_start_title_buttons(false);
    header.set_show_end_title_buttons(false);
    let back = gtk::Button::from_icon_name("go-previous-symbolic");
    back.set_tooltip_text(Some("Atrás"));
    let up = gtk::Button::from_icon_name("go-up-symbolic");
    up.set_tooltip_text(Some("Carpeta superior (Alt+↑)"));
    let nav = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    nav.add_css_class("nav-buttons");
    nav.append(&back);
    nav.append(&up);
    let left = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    left.append(&crate::window::traffic_lights());
    left.append(&nav);
    header.pack_start(&left);
    let title_lbl = gtk::Label::new(Some(&req.title));
    title_lbl.add_css_class("finder-title");
    title_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title_lbl.set_max_width_chars(22);
    header.pack_start(&title_lbl);
    let path_entry = gtk::Entry::new();
    path_entry.set_hexpand(true);
    path_entry.add_css_class("chooser-path");
    path_entry.set_placeholder_text(Some("Ruta de la carpeta"));
    header.set_title_widget(Some(&path_entry));
    let hidden_btn = gtk::ToggleButton::new();
    hidden_btn.set_icon_name("view-reveal-symbolic");
    hidden_btn.set_tooltip_text(Some("Mostrar archivos ocultos (Ctrl+H)"));
    header.pack_end(&hidden_btn);
    let newdir_btn = gtk::Button::from_icon_name("folder-new-symbolic");
    newdir_btn.set_tooltip_text(Some("Nueva carpeta (Ctrl+Mayús+N)"));
    header.pack_end(&newdir_btn);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Buscar"));
    search.set_width_chars(12);
    search.add_css_class("finder-search");
    header.pack_end(&search);

    // ----- lista de archivos -----
    let attrs = "standard::name,standard::display-name,standard::type,standard::content-type,\
                 standard::icon,standard::target-uri,standard::size,standard::is-hidden,standard::is-backup,\
                 standard::is-symlink,standard::symlink-target,time::modified,access::can-read";
    let dl = gtk::DirectoryList::new(Some(attrs), None::<&gio::File>);
    dl.set_monitored(true);
    let hidden = Rc::new(Cell::new(false));
    let fidx = Rc::new(Cell::new(req.filter_idx));
    let filters = Rc::new(req.filters.clone());
    let dir_only = req.directory;
    let query: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let filter = {
        let (hidden, fidx, filters, query) = (hidden.clone(), fidx.clone(), filters.clone(), query.clone());
        gtk::CustomFilter::new(move |o| {
            let Some(info) = o.downcast_ref::<gio::FileInfo>() else { return false };
            if !hidden.get() && (info.is_hidden() || info.is_backup()) {
                return false;
            }
            {
                let q = query.borrow();
                if !q.is_empty() && !info.display_name().to_lowercase().contains(q.as_str()) {
                    return false;
                }
            }
            if util::is_dir(info) {
                return true;
            }
            if dir_only {
                return false;
            }
            match filters.get(fidx.get()) {
                Some(f) => f.matches(
                    &info.display_name(),
                    info.content_type().as_deref().unwrap_or(""),
                ),
                None => true,
            }
        })
    };
    let fm = gtk::FilterListModel::new(Some(dl.clone()), Some(filter.clone()));
    let sorter = gtk::CustomSorter::new(|a, b| {
        let (Some(a), Some(b)) = (a.downcast_ref::<gio::FileInfo>(), b.downcast_ref::<gio::FileInfo>()) else {
            return gtk::Ordering::Equal;
        };
        let (da, db) = (util::is_dir(a), util::is_dir(b));
        if da != db {
            return if da { gtk::Ordering::Smaller } else { gtk::Ordering::Larger };
        }
        util::natural_cmp(&a.display_name().to_lowercase(), &b.display_name().to_lowercase()).into()
    });
    let sm = gtk::SortListModel::new(Some(fm), Some(sorter));
    let sel: gtk::SelectionModel = if req.multiple && req.mode == Mode::Open {
        gtk::MultiSelection::new(Some(sm)).upcast()
    } else {
        let s = gtk::SingleSelection::new(Some(sm));
        s.set_autoselect(false);
        s.set_can_unselect(true);
        s.upcast()
    };

    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let bx = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        bx.set_margin_start(8);
        bx.set_margin_end(8);
        bx.set_margin_top(3);
        bx.set_margin_bottom(3);
        let img = gtk::Image::new();
        img.set_pixel_size(20);
        let name = gtk::Label::new(None);
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let size = gtk::Label::new(None);
        size.add_css_class("dim-label");
        size.set_width_chars(9);
        size.set_xalign(1.0);
        let date = gtk::Label::new(None);
        date.add_css_class("dim-label");
        date.set_width_chars(16);
        date.set_xalign(0.0);
        for w in [img.upcast_ref::<gtk::Widget>(), name.upcast_ref(), size.upcast_ref(), date.upcast_ref()] {
            bx.append(w);
        }
        item.set_child(Some(&bx));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let Some(info) = item.item().and_downcast::<gio::FileInfo>() else { return };
        let Some(bx) = item.child().and_downcast::<gtk::Box>() else { return };
        // Para saber a qué elemento corresponde un clic (menú contextual).
        unsafe { bx.set_data("efiles-li", item.clone()) };
        let mut kids = vec![];
        let mut c = bx.first_child();
        while let Some(w) = c {
            c = w.next_sibling();
            kids.push(w);
        }
        if let [img, name, size, date] = kids.as_slice() {
            if let (Some(img), Some(icon)) = (img.downcast_ref::<gtk::Image>(), info.icon()) {
                img.set_from_gicon(&icon);
            }
            if let Some(l) = name.downcast_ref::<gtk::Label>() {
                l.set_text(&info.display_name());
            }
            if let Some(l) = size.downcast_ref::<gtk::Label>() {
                l.set_text(&if util::is_dir(&info) { "—".to_string() } else { util::format_size(info.size() as u64) });
            }
            if let Some(l) = date.downcast_ref::<gtk::Label>() {
                l.set_text(&util::info_time(&info, "time::modified").map(|d| util::human_date(&d)).unwrap_or_default());
            }
        }
    });
    let view = gtk::ListView::new(Some(sel.clone()), Some(factory));
    view.add_css_class("chooser-list");
    view.set_enable_rubberband(req.multiple && req.mode == Mode::Open);
    view.set_vexpand(true);
    let scroller = gtk::ScrolledWindow::builder().child(&view).vexpand(true).hexpand(true).build();

    // ----- barra lateral -----
    let side = gtk::ListBox::new();
    side.set_selection_mode(gtk::SelectionMode::Single);
    side.set_activate_on_single_click(true);
    let side_paths = RefCell::new(vec![]);
    build_places(&side, &side_paths, req.mode == Mode::Open && !req.directory);
    let side_scroll = gtk::ScrolledWindow::builder()
        .child(&side)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let side_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
    side_pane.add_css_class("sidebar-pane");
    side_pane.set_size_request(200, -1);
    side_pane.append(&side_scroll);

    // ----- barra inferior -----
    let bar = gtk::Box::new(gtk::Orientation::Vertical, 8);
    bar.add_css_class("chooser-bar");
    let msg = gtk::Label::new(None);
    msg.set_xalign(0.0);
    msg.add_css_class("error");
    let name_entry = (req.mode == Mode::Save).then(|| {
        let e = gtk::Entry::new();
        e.set_hexpand(true);
        e.set_text(&req.name);
        e.set_placeholder_text(Some("Nombre del archivo"));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let l = gtk::Label::new(Some("Guardar como:"));
        row.append(&l);
        row.append(&e);
        bar.append(&row);
        e
    });
    bar.append(&msg);
    let mut choice_getters: Vec<(String, Box<dyn Fn() -> String>)> = vec![];
    if !req.choices.is_empty() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        for c in &req.choices {
            if c.options.is_empty() {
                let cb = gtk::CheckButton::with_label(&c.label);
                cb.set_active(c.initial == "true");
                row.append(&cb);
                choice_getters.push((
                    c.id.clone(),
                    Box::new(move || if cb.is_active() { "true".into() } else { "false".into() }),
                ));
            } else {
                let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                b.append(&gtk::Label::new(Some(&c.label)));
                let labels: Vec<&str> = c.options.iter().map(|(_, l)| l.as_str()).collect();
                let dd = gtk::DropDown::from_strings(&labels);
                if let Some(i) = c.options.iter().position(|(id, _)| *id == c.initial) {
                    dd.set_selected(i as u32);
                }
                b.append(&dd);
                row.append(&b);
                let ids: Vec<String> = c.options.iter().map(|(id, _)| id.clone()).collect();
                choice_getters.push((
                    c.id.clone(),
                    Box::new(move || ids.get(dd.selected() as usize).cloned().unwrap_or_default()),
                ));
            }
        }
        bar.append(&row);
    }
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    if !req.filters.is_empty() {
        let names: Vec<&str> = req.filters.iter().map(|f| f.name.as_str()).collect();
        let dd = gtk::DropDown::from_strings(&names);
        dd.set_selected(req.filter_idx as u32);
        let (fidx, filter) = (fidx.clone(), filter.clone());
        dd.connect_selected_notify(move |d| {
            fidx.set(d.selected() as usize);
            filter.changed(gtk::FilterChange::Different);
        });
        actions.append(&dd);
    }
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    actions.append(&spacer);
    let cancel = gtk::Button::with_label("Cancelar");
    let default_label = match req.mode {
        Mode::Open if req.directory => "Seleccionar",
        Mode::Open => "Abrir",
        _ => "Guardar",
    };
    let accept = match &req.accept {
        Some(l) => gtk::Button::with_mnemonic(l),
        None => gtk::Button::with_label(default_label),
    };
    accept.add_css_class("suggested-action");
    accept.set_sensitive(false);
    actions.append(&cancel);
    actions.append(&accept);
    bar.append(&actions);

    // ----- montaje -----
    let preview = gtk::Picture::new();
    preview.set_can_shrink(true);
    preview.set_vexpand(false);
    preview.set_valign(gtk::Align::Start);
    preview.set_size_request(240, 200);
    preview.set_content_fit(gtk::ContentFit::Contain);
    let preview_lbl = gtk::Label::new(None);
    preview_lbl.add_css_class("dim-label");
    preview_lbl.set_wrap(true);
    preview_lbl.set_max_width_chars(30);
    preview_lbl.set_justify(gtk::Justification::Center);
    let preview_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    preview_box.set_size_request(260, -1);
    preview_box.set_hexpand(false);
    preview_box.set_hexpand_set(true);
    preview.set_hexpand(false);
    preview.set_hexpand_set(true);
    preview_lbl.set_hexpand(false);
    preview_lbl.set_hexpand_set(true);
    preview_box.set_margin_top(10);
    preview_box.set_margin_bottom(10);
    preview_box.set_margin_start(10);
    preview_box.set_margin_end(10);
    preview_box.append(&preview);
    preview_box.append(&preview_lbl);
    preview_box.set_visible(false);
    let mid = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    mid.set_vexpand(true);
    mid.append(&scroller);
    mid.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    mid.append(&preview_box);
    let main_col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    main_col.append(&mid);
    main_col.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    main_col.append(&bar);
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(&side_pane);
    body.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    body.append(&main_col);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&header);
    root.append(&body);
    win.set_content(Some(&root));

    let st = Rc::new(St {
        win: win.downgrade(),
        req: req.clone(),
        dl,
        sel: sel.clone(),
        view: view.clone(),
        path_entry: path_entry.clone(),
        name_entry: name_entry.clone(),
        accept: accept.clone(),
        back: back.clone(),
        up: up.clone(),
        side: side.clone(),
        side_paths,
        _vm: gio::VolumeMonitor::get(),
        msg,
        fidx,
        query: query.clone(),
        search: search.clone(),
        filter: filter.clone(),
        preview_box,
        preview,
        preview_lbl,
        choice_getters,
        cur: RefCell::new(PathBuf::new()),
        hist: RefCell::new(vec![]),
        suppress: Cell::new(false),
        done: RefCell::new(Some(done)),
    });
    let w = |s: &Rc<St>| -> Weak<St> { Rc::downgrade(s) };

    for sig in ["mount-added", "mount-removed", "mount-changed", "volume-added", "volume-removed"] {
        let me = w(&st);
        st._vm.connect_local(sig, false, move |_| {
            if let Some(s) = me.upgrade() {
                s.refresh_places();
            }
            None
        });
    }
    let me = w(&st);
    sel.connect_selection_changed(move |_, _, _| {
        if let Some(s) = me.upgrade() {
            s.on_selection();
        }
    });
    let me = w(&st);
    view.connect_activate(move |_, pos| {
        if let Some(s) = me.upgrade() {
            s.activate_row(pos);
        }
    });
    let me = w(&st);
    side.connect_row_activated(move |_, row| {
        if let Some(s) = me.upgrade() {
            if s.suppress.get() {
                return;
            }
            let p = s.side_paths.borrow().get(row.index() as usize).cloned();
            if let Some(p) = p {
                s.go(&p, true);
            }
        }
    });
    let me = w(&st);
    back.connect_clicked(move |_| {
        if let Some(s) = me.upgrade() {
            let p = s.hist.borrow_mut().pop();
            if let Some(p) = p {
                s.go(&p, false);
            }
        }
    });
    let me = w(&st);
    up.connect_clicked(move |_| {
        if let Some(s) = me.upgrade() {
            let p = s.cur.borrow().parent().map(Path::to_path_buf);
            if let Some(p) = p {
                s.go(&p, true);
            }
        }
    });
    let me = w(&st);
    path_entry.connect_activate(move |_| {
        if let Some(s) = me.upgrade() {
            s.submit_path();
        }
    });
    let me = w(&st);
    accept.connect_clicked(move |_| {
        if let Some(s) = me.upgrade() {
            s.accept();
        }
    });
    let me = w(&st);
    cancel.connect_clicked(move |_| {
        if let Some(s) = me.upgrade() {
            s.finish(None);
        }
    });
    {
        let (hidden, filter) = (hidden.clone(), filter.clone());
        hidden_btn.connect_toggled(move |b| {
            hidden.set(b.is_active());
            filter.changed(gtk::FilterChange::Different);
        });
    }
    if let Some(e) = &name_entry {
        let me = w(&st);
        e.connect_changed(move |e| {
            e.remove_css_class("error");
            if let Some(s) = me.upgrade() {
                s.msg.set_text("");
                s.update();
            }
        });
        let me = w(&st);
        e.connect_activate(move |_| {
            if let Some(s) = me.upgrade() {
                s.accept();
            }
        });
    }
    {
        let me = w(&st);
        search.connect_search_changed(move |e| {
            if let Some(s) = me.upgrade() {
                *s.query.borrow_mut() = e.text().to_lowercase();
                s.filter.changed(gtk::FilterChange::Different);
            }
        });
    }
    let me = w(&st);
    win.connect_close_request(move |_| {
        if let Some(s) = me.upgrade() {
            s.finish(None);
        }
        glib::Propagation::Proceed
    });

    // Atajos: Esc cancela, Ctrl+L ruta, Ctrl+H ocultos, Alt+↑ subir, Alt+← atrás.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let me = w(&st);
    let (pe, hb) = (path_entry.clone(), hidden_btn.clone());
    keys.connect_key_pressed(move |_, key, _, mods| {
        let Some(s) = me.upgrade() else { return glib::Propagation::Proceed };
        let ctrl = mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
        let alt = mods.contains(gtk::gdk::ModifierType::ALT_MASK);
        use gtk::gdk::Key;
        match key {
            Key::Escape => {
                s.finish(None);
                glib::Propagation::Stop
            }
            Key::l | Key::L if ctrl => {
                pe.grab_focus();
                pe.select_region(0, -1);
                glib::Propagation::Stop
            }
            Key::f | Key::F if ctrl => {
                s.search.grab_focus();
                glib::Propagation::Stop
            }
            Key::h | Key::H if ctrl => {
                hb.set_active(!hb.is_active());
                glib::Propagation::Stop
            }
            Key::Up if alt => {
                s.up.emit_clicked();
                glib::Propagation::Stop
            }
            Key::Left if alt => {
                s.back.emit_clicked();
                glib::Propagation::Stop
            }
            Key::n | Key::N if ctrl && mods.contains(gtk::gdk::ModifierType::SHIFT_MASK) => {
                s.new_folder();
                glib::Propagation::Stop
            }
            Key::c | Key::C | Key::x | Key::X | Key::v | Key::V if ctrl => {
                // En los campos de texto, Ctrl+C/X/V siguen siendo del texto.
                let in_text = s.win.upgrade().and_then(|w| gtk::prelude::GtkWindowExt::focus(&w)).is_some_and(|f| f.is::<gtk::Editable>());
                if in_text {
                    return glib::Propagation::Proceed;
                }
                match key {
                    Key::c | Key::C => s.clip_copy(false),
                    Key::x | Key::X => s.clip_copy(true),
                    _ => s.clip_paste(),
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    win.add_controller(keys);

    // Botón «Nueva carpeta».
    {
        let me = w(&st);
        newdir_btn.connect_clicked(move |_| {
            if let Some(s) = me.upgrade() {
                s.new_folder();
            }
        });
    }

    // Menú contextual del selector: copiar, cortar, pegar y nueva carpeta.
    {
        let me = w(&st);
        let g = gtk::GestureClick::new();
        g.set_button(3);
        g.connect_pressed(move |gesture, _, x, y| {
            let Some(s) = me.upgrade() else { return };
            let Some(widget) = gesture.widget() else { return };
            // Clic derecho: si cae sobre un elemento no seleccionado, lo selecciona; en vacío, quita la selección.
            match item_at(&widget, x, y) {
                Some(pos) => {
                    if !s.sel.is_selected(pos) {
                        s.sel.select_item(pos, true);
                    }
                }
                None => {
                    s.sel.unselect_all();
                }
            }
            let has_sel = !s.selected_infos().is_empty();
            let pop = gtk::Popover::new();
            pop.set_parent(&widget);
            pop.set_has_arrow(false);
            pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let items: [(&str, bool, Box<dyn Fn(&Rc<St>)>); 4] = [
                ("Copiar", has_sel, Box::new(|s| s.clip_copy(false))),
                ("Cortar", has_sel, Box::new(|s| s.clip_copy(true))),
                ("Pegar", true, Box::new(|s| s.clip_paste())),
                ("Nueva carpeta", true, Box::new(|s| s.new_folder())),
            ];
            for (label, enabled, act) in items {
                let b = gtk::Button::with_label(label);
                b.add_css_class("flat");
                if let Some(l) = b.child().and_downcast::<gtk::Label>() {
                    l.set_xalign(0.0);
                }
                b.set_sensitive(enabled);
                let (me2, pop2) = (me.clone(), pop.clone());
                b.connect_clicked(move |_| {
                    pop2.popdown();
                    if let Some(s) = me2.upgrade() {
                        act(&s);
                    }
                });
                bx.append(&b);
            }
            pop.set_child(Some(&bx));
            pop.connect_closed(|p| {
                let p = p.clone();
                glib::idle_add_local_once(move || p.unparent());
            });
            pop.popup();
        });
        scroller.add_controller(g);

        // Clic izquierdo en un espacio vacío: quita la selección.
        let me = w(&st);
        let g = gtk::GestureClick::new();
        g.set_button(1);
        g.set_propagation_phase(gtk::PropagationPhase::Capture);
        g.connect_pressed(move |gesture, _, x, y| {
            let Some(s) = me.upgrade() else { return };
            // Al hacer clic en la lista, el teclado (Ctrl+C/X/V…) pasa a actuar sobre los archivos.
            s.view.grab_focus();
            let mods = gesture.current_event_state();
            if mods.intersects(gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK) {
                return;
            }
            if let Some(widget) = gesture.widget() {
                if !util::hits_item(&widget, x, y) {
                    s.sel.unselect_all();
                }
            }
        });
        scroller.add_controller(g);
    }

    // `win` guarda a `st`; `st` solo guarda una referencia débil de la ventana.
    unsafe { win.set_data("efiles-chooser-state", st.clone()) };

    let start = initial_dir(&req);
    st.go(&start, false);
    win.present();
    match &name_entry {
        Some(e) => {
            e.grab_focus();
            let stem = util::split_ext(&req.name).0.chars().count() as i32;
            e.select_region(0, stem);
        }
        None => {
            view.grab_focus();
        }
    }
    win
}

// ---------------------------------------------------------------------------------------------
//  Servicio D-Bus
// ---------------------------------------------------------------------------------------------

type Job = Box<dyn FnOnce(&adw::Application)>;

thread_local! {
    static OWNED: Cell<bool> = const { Cell::new(false) };
    static APP: RefCell<Option<adw::Application>> = const { RefCell::new(None) };
    static PENDING: RefCell<Vec<Job>> = const { RefCell::new(vec![]) };
}

/// La aplicación ya está lista para mostrar ventanas; atiende las peticiones que llegaron antes.
pub fn set_app(app: &adw::Application) {
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    let jobs: Vec<Job> = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    for j in jobs {
        j(app);
    }
}

fn dispatch(job: Job) {
    match APP.with(|a| a.borrow().clone()) {
        Some(app) => job(&app),
        None => PENDING.with(|p| p.borrow_mut().push(job)),
    }
}

fn results_variant(code: u32, out: Option<Outcome>) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    if let Some(o) = out {
        dict.insert("uris", o.uris);
        dict.insert("writable", true);
        if let Some(f) = o.filter {
            dict.insert("current_filter", (f.name, f.rules));
        }
        if !o.choices.is_empty() {
            dict.insert("choices", o.choices);
        }
    }
    glib::Variant::tuple_from_iter([code.to_variant(), dict.end()])
}

/// Publica el backend del portal en el bus de sesión (una sola vez por proceso).
///
/// Con `wait` espera (hasta 5 s) a tener el nombre. Es imprescindible al arrancar por activación
/// D-Bus: el portal espera de forma síncrona a que el backend aparezca, y si el backend arrancara
/// GTK antes (que a su vez habla con el portal) ambos se bloquearían hasta el tiempo límite.
pub fn own_backend_name(wait: bool) {
    if OWNED.with(|o| o.replace(true)) {
        return;
    }
    let Ok(node) = gio::DBusNodeInfo::for_xml(XML) else { return };
    let (Some(fc), Some(rq)) = (node.lookup_interface(FC_IFACE), node.lookup_interface(REQ_IFACE)) else {
        return;
    };
    let ready = Rc::new(Cell::new(false));
    let (r1, r2) = (ready.clone(), ready.clone());
    let id = gio::bus_own_name(
        gio::BusType::Session,
        BACKEND_NAME,
        gio::BusNameOwnerFlags::DO_NOT_QUEUE,
        move |conn, _| {
            let (rq, conn2) = (rq.clone(), conn.clone());
            let _ = conn
                .register_object("/org/freedesktop/portal/desktop", &fc)
                .method_call(move |_, _, _, _, method, params, inv| {
                    let mode = match method {
                        "OpenFile" => Mode::Open,
                        "SaveFile" => Mode::Save,
                        "SaveFiles" => Mode::SaveFiles,
                        _ => {
                            inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", "Método desconocido");
                            return;
                        }
                    };
                    let handle = params.child_value(0).str().unwrap_or("").to_string();
                    let title = params.child_value(3).get::<String>().unwrap_or_default();
                    let mut req = parse(mode, &title, &params.child_value(4));
                    req.app_id = params.child_value(1).get::<String>().unwrap_or_default();
                    req.parent = params.child_value(2).get::<String>().unwrap_or_default();
                    let (rq, conn2) = (rq.clone(), conn2.clone());
                    dispatch(Box::new(move |app| serve(app, &conn2, &rq, &handle, req, inv)));
                })
                .build();
        },
        move |_, _| r1.set(true),
        move |_, _| r2.set(true),
    );
    // El propietario del nombre vive tanto como la aplicación.
    let _ = id;
    if wait {
        let t = ready.clone();
        glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || t.set(true));
        let ctx = glib::MainContext::default();
        while !ready.get() {
            ctx.iteration(true);
        }
    }
}

/// Espera (sin iniciar GTK) a que llegue la primera petición. Devuelve `false` si no llega a tiempo.
pub fn wait_for_request(secs: u32) -> bool {
    let timeout = Rc::new(Cell::new(false));
    let t = timeout.clone();
    glib::timeout_add_seconds_local_once(secs, move || t.set(true));
    let ctx = glib::MainContext::default();
    while !timeout.get() {
        if PENDING.with(|p| !p.borrow().is_empty()) {
            return true;
        }
        ctx.iteration(true);
    }
    false
}

fn serve(
    app: &adw::Application,
    conn: &gio::DBusConnection,
    rq: &gio::DBusInterfaceInfo,
    handle: &str,
    req: Req,
    inv: gio::DBusMethodInvocation,
) {
    // Objeto Request: el portal puede pedir cerrar el diálogo con Close().
    let win_slot: Rc<RefCell<Option<glib::WeakRef<adw::Window>>>> = Rc::new(RefCell::new(None));
    let reg = {
        let slot = win_slot.clone();
        conn.register_object(handle, rq)
            .method_call(move |_, _, _, _, m, _, inv| {
                if m == "Close" {
                    let w = slot.borrow().as_ref().and_then(|w| w.upgrade());
                    if let Some(w) = w {
                        w.close();
                    }
                }
                inv.return_value(None);
            })
            .build()
            .ok()
    };
    let conn = conn.clone();
    let done: Done = Box::new(move |out| {
        if let Some(r) = reg {
            let _ = conn.unregister_object(r);
        }
        let code = if out.is_some() { 0 } else { 1 };
        inv.return_value(Some(&results_variant(code, out)));
    });
    let win = show(app, req, done);
    *win_slot.borrow_mut() = Some(win.downgrade());
}

// ---------------------------------------------------------------------------------------------
//  Activación como selector del sistema (portals.conf + archivos de servicio de usuario)
// ---------------------------------------------------------------------------------------------

fn portal_conf_dir() -> PathBuf {
    glib::user_config_dir().join("xdg-desktop-portal")
}

/// `portals.conf` principal y los específicos del escritorio actual que ya existan.
fn conf_files(create_main: bool) -> Vec<PathBuf> {
    let dir = portal_conf_dir();
    let main = dir.join("portals.conf");
    let mut v = vec![];
    if create_main || main.exists() {
        v.push(main);
    }
    if let Ok(desk) = std::env::var("XDG_CURRENT_DESKTOP") {
        for d in desk.split(':').filter(|d| !d.is_empty()) {
            let p = dir.join(format!("{}-portals.conf", d.to_lowercase()));
            if p.exists() {
                v.push(p);
            }
        }
    }
    v
}

fn load_kf(p: &Path) -> glib::KeyFile {
    let kf = glib::KeyFile::new();
    let _ = kf.load_from_file(p, glib::KeyFileFlags::KEEP_COMMENTS | glib::KeyFileFlags::KEEP_TRANSLATIONS);
    kf
}

fn user_service_file() -> PathBuf {
    glib::user_data_dir().join(format!("dbus-1/services/{BACKEND_NAME}.service"))
}

/// Archivo `.portal` instalado en el sistema (xdg-desktop-portal solo lo busca ahí).
fn system_portal_file() -> Option<PathBuf> {
    let mut dirs = vec![PathBuf::from("/usr/share")];
    dirs.extend(glib::system_data_dirs());
    dirs.into_iter()
        .map(|d| d.join("xdg-desktop-portal/portals/efiles.portal"))
        .find(|p| p.exists())
}

fn system_service_file() -> Option<PathBuf> {
    glib::system_data_dirs()
        .into_iter()
        .map(|d| d.join(format!("dbus-1/services/{BACKEND_NAME}.service")))
        .find(|p| p.exists())
}

fn prev_file() -> PathBuf {
    glib::user_data_dir().join("efiles/portal-prev.ini")
}

fn first_choice(kf: &glib::KeyFile) -> Option<String> {
    kf.string("preferred", FC_IFACE)
        .ok()
        .and_then(|s| s.split(';').map(str::trim).find(|x| !x.is_empty()).map(String::from))
}

/// ¿Está Efiles configurado como selector de archivos del sistema?
pub fn is_enabled() -> bool {
    conf_files(false).iter().any(|p| first_choice(&load_kf(p)).as_deref() == Some(PORTAL_ID))
}

fn restart_portal() {
    std::thread::spawn(|| {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "try-restart", "xdg-desktop-portal.service"])
            .status();
    });
}

pub fn enable() -> Result<(), String> {
    if system_portal_file().is_none() {
        return Err("falta el archivo del portal (efiles.portal). Instala el paquete .deb o ejecuta «sudo make install PREFIX=/usr»".into());
    }
    if system_service_file().is_none() {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let svc = format!("[D-BUS Service]\nName={BACKEND_NAME}\nExec={} --portal-backend\n", exe.display());
        util::write_atomic(&user_service_file(), svc.as_bytes()).map_err(|e| e.to_string())?;
    }

    let prev = glib::KeyFile::new();
    let _ = prev.load_from_file(prev_file(), glib::KeyFileFlags::NONE);
    for p in conf_files(true) {
        let kf = load_kf(&p);
        let old = kf.string("preferred", FC_IFACE).map(|s| s.to_string()).unwrap_or_default();
        if !old.starts_with(PORTAL_ID) {
            prev.set_string("prev", &p.to_string_lossy(), &old);
        }
        kf.set_string("preferred", FC_IFACE, &format!("{PORTAL_ID};gtk;"));
        util::write_atomic(&p, kf.to_data().as_bytes()).map_err(|e| e.to_string())?;
    }
    util::write_atomic(&prev_file(), prev.to_data().as_bytes()).map_err(|e| e.to_string())?;
    restart_portal();
    Ok(())
}

pub fn disable() -> Result<(), String> {
    let prev = glib::KeyFile::new();
    let _ = prev.load_from_file(prev_file(), glib::KeyFileFlags::NONE);
    for p in conf_files(false) {
        let kf = load_kf(&p);
        if first_choice(&kf).as_deref() != Some(PORTAL_ID) {
            continue;
        }
        let old = prev.string("prev", &p.to_string_lossy()).map(|s| s.to_string()).unwrap_or_default();
        if old.is_empty() {
            let _ = kf.remove_key("preferred", FC_IFACE);
        } else {
            kf.set_string("preferred", FC_IFACE, &old);
        }
        util::write_atomic(&p, kf.to_data().as_bytes()).map_err(|e| e.to_string())?;
    }
    for f in [user_service_file(), prev_file()] {
        match std::fs::remove_file(&f) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    restart_portal();
    Ok(())
}
