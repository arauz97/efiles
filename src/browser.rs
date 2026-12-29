//! Contenido de una pestaña: vista de iconos / lista, búsqueda, barra de ruta y menús contextuales.
use crate::config::{self, Config};
use crate::{ext, ops, util, window::Ctx};
use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::cmp::Ordering as CmpOrd;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const NOCANCEL: Option<&gio::Cancellable> = None;

thread_local! {
    static PROBING: Cell<bool> = const { Cell::new(false) };
    static PROBE_KEY: Cell<Option<&'static str>> = const { Cell::new(None) };
    static EXT_CACHE: RefCell<std::collections::HashMap<String, String>> = RefCell::new(std::collections::HashMap::new());
}

pub const COLUMNS: [(&str, &str, i32); 8] = [
    ("name", "Nombre", 0),
    ("modified", "Fecha de modificación", 170),
    ("accessed", "Fecha de acceso", 170),
    ("created", "Fecha de creación", 170),
    ("size", "Tamaño", 90),
    ("kind", "Tipo", 170),
    ("owner", "Propietario", 110),
    ("perms", "Permisos", 100),
];

#[derive(Default)]
struct State {
    uri: String,
    history: Vec<String>,
    hidx: usize,
    searching: bool,
    search_cancel: Option<Arc<AtomicBool>>,
    all: Vec<gio::FileInfo>,
}

pub struct Browser {
    pub ctx: Weak<Ctx>,
    pub root: gtk::Box,
    pub page: RefCell<Option<adw::TabPage>>,
    pub store: gio::ListStore,
    pub model: crate::viewmodel::ViewModel,
    last_w: Cell<i32>,
    pub selection: gtk::MultiSelection,
    stack: gtk::Stack,
    grid: gtk::GridView,
    list: gtk::ColumnView,
    strip: gtk::ListView,
    gal_pic: gtk::Picture,
    gal_lbl: gtk::Label,
    columns: RefCell<Option<Rc<crate::columns::Columns>>>,
    cols: RefCell<Vec<(String, gtk::ColumnViewColumn)>>,
    empty: adw::StatusPage,
    status: gtk::Label,
    pathbar: gtk::Box,
    banner: gtk::Revealer,
    banner_label: gtk::Label,
    pathscroll: gtk::ScrolledWindow,
    pub search_box: gtk::Box,
    pub search_entry: gtk::SearchEntry,
    kind_dd: gtk::DropDown,
    scope_dd: gtk::DropDown,
    st: RefCell<State>,
    gen: Cell<u64>,
    search_gen: Cell<u64>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    suppress: Cell<bool>,
    pending_select: RefCell<Option<String>>,
    reload_timer: RefCell<Option<glib::SourceId>>,
    search_timer: RefCell<Option<glib::SourceId>>,
    free_space: RefCell<String>,
    last_error: RefCell<Option<String>>,
    loaded_uri: RefCell<String>,
    monitored_uri: RefCell<String>,
    watchdog: Cell<bool>,
    pathbar_uri: RefCell<String>,
    search_capped: Cell<bool>,
}

// ───────────────────────── utilidades de presentación ─────────────────────────

/// Nombre del elemento seguido de sus etiquetas de color (si tiene).
fn set_name_label(l: &gtk::Label, info: &gio::FileInfo) {
    let dots = util::file_of(info).and_then(|f| f.path()).map(|p| crate::tags::dots_markup(&p)).unwrap_or_default();
    if dots.is_empty() {
        l.set_text(&display_label(info));
    } else {
        l.set_markup(&format!("{}{dots}", util::escape_markup(&display_label(info))));
    }
}

pub fn display_label(info: &gio::FileInfo) -> String {
    let name = info.display_name().to_string();
    if !config::get().show_ext && !util::is_dir(info) {
        let (stem, _) = util::split_ext(&name);
        return stem.to_string();
    }
    name
}

fn perms_string(mode: u32) -> String {
    let mut s = String::new();
    for (i, c) in "rwxrwxrwx".chars().enumerate() {
        s.push(if mode & (1 << (8 - i)) != 0 { c } else { '-' });
    }
    s
}

pub fn cell_text(info: &gio::FileInfo, key: &str) -> String {
    match key {
        "modified" => info
            .modification_date_time()
            .map(|d| util::human_date(&d))
            .unwrap_or_default(),
        "accessed" => util::info_time(info, "time::access")
            .map(|d| util::human_date(&d))
            .unwrap_or_default(),
        "created" => util::info_time(info, "time::created")
            .map(|d| util::human_date(&d))
            .unwrap_or_default(),
        "size" => {
            if util::is_dir(info) {
                "--".into()
            } else {
                util::format_size(info.size().max(0) as u64)
            }
        }
        "kind" => util::kind_description(info),
        "owner" => info
            .attribute_string("owner::user")
            .map(|s| s.to_string())
            .unwrap_or_default(),
        "perms" => perms_string(info.attribute_uint32("unix::mode")),
        "deleted" => info
            .attribute_string("trash::deletion-date")
            .and_then(|s| glib::DateTime::from_iso8601(&s, Some(&glib::TimeZone::local())).ok())
            .map(|d| util::human_date(&d))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn time_of(info: &gio::FileInfo, key: &str) -> i64 {
    match key {
        "accessed" => util::info_time(info, "time::access"),
        "created" => util::info_time(info, "time::created"),
        _ => info.modification_date_time(),
    }
    .map(|d| d.to_unix())
    .unwrap_or(0)
}

fn group_key(info: &gio::FileInfo, group: &str) -> u8 {
    match group {
        "type" => {
            if util::is_dir(info) {
                0
            } else {
                1 + util::category_of_name(&info.display_name()) as u8
            }
        }
        "date" => util::date_group(info.modification_date_time()).0,
        _ => 0,
    }
}

/// Claves de ordenación precalculadas (evita recalcular en cada comparación).
struct SortKey {
    dir: bool,
    group: u8,
    name: String,
    raw: String,
    size: i64,
    time: i64,
    kind: String,
}

fn sort_key_of(info: &gio::FileInfo, cfg: &Config) -> SortKey {
    let key = cfg.sort_key.as_str();
    SortKey {
        dir: util::is_dir(info),
        group: if cfg.group_by != "none" { group_key(info, &cfg.group_by) } else { 0 },
        name: info.display_name().to_string(),
        raw: info.name().to_string_lossy().to_string(),
        size: if key == "size" { info.size() } else { 0 },
        time: if matches!(key, "modified" | "accessed" | "created") { time_of(info, key) } else { 0 },
        kind: if key == "kind" {
            info.content_type().map(|c| c.to_string()).unwrap_or_default()
        } else {
            String::new()
        },
    }
}

/// Orden total: siempre termina desempatando por el nombre real del archivo.
fn cmp_keys(a: &SortKey, b: &SortKey, cfg: &Config) -> CmpOrd {
    if a.group != b.group {
        return a.group.cmp(&b.group);
    }
    if cfg.folders_first && a.dir != b.dir {
        return b.dir.cmp(&a.dir);
    }
    let name_cmp = util::natural_cmp(&a.name, &b.name).then_with(|| a.raw.cmp(&b.raw));
    let o = match cfg.sort_key.as_str() {
        "size" => a.size.cmp(&b.size).then(name_cmp),
        "kind" => a.kind.cmp(&b.kind).then(name_cmp),
        "modified" | "accessed" | "created" => a.time.cmp(&b.time).then(name_cmp),
        _ => name_cmp,
    };
    if cfg.sort_asc {
        o
    } else {
        o.reverse()
    }
}

/// Averigua qué columna ordena la vista y en qué sentido, sin la API de GTK ≥ 4.10:
/// se compara un par de objetos de prueba y se anota qué sorter de columna responde primero.
fn probe_sort(s: &gtk::Sorter) -> Option<(&'static str, bool)> {
    PROBE_KEY.with(|c| c.set(None));
    PROBING.with(|p| p.set(true));
    let (a, b) = (gio::FileInfo::new(), gio::FileInfo::new());
    let r = s.compare(&a, &b);
    PROBING.with(|p| p.set(false));
    let key = PROBE_KEY.with(|c| c.take())?;
    Some((key, r != gtk::Ordering::Larger))
}

pub fn sort_items(items: &mut [gio::FileInfo], cfg: &Config) {
    let mut v: Vec<(SortKey, gio::FileInfo)> =
        items.iter().map(|i| (sort_key_of(i, cfg), i.clone())).collect();
    v.sort_by(|a, b| cmp_keys(&a.0, &b.0, cfg));
    for (i, (_, it)) in v.into_iter().enumerate() {
        items[i] = it;
    }
}

fn is_image(info: &gio::FileInfo) -> bool {
    info.content_type()
        .map(|c| c.starts_with("image/") && !c.contains("xcf") && !c.contains("photoshop"))
        .unwrap_or(false)
}

fn fill_icon(img: &gtk::Image, info: &gio::FileInfo, size: i32, li: &gtk::ListItem) {
    img.set_pixel_size(size);
    img.set_paintable(None::<&gdk::Paintable>);
    img.remove_css_class("broken-link");
    if info.file_type() == gio::FileType::SymbolicLink {
        img.set_icon_name(Some("text-x-generic"));
        img.add_css_class("broken-link");
        return;
    }
    if info.file_type() == gio::FileType::Directory {
        if let Some(t) = util::folder_texture() {
            img.set_paintable(Some(&t));
            return;
        }
    }
    let cfg = config::get();
    if cfg.thumbnails && size >= 40 && !util::is_dir(info) {
        if !info.boolean("thumbnail::failed") {
            if let Some(tp) = info.attribute_byte_string("thumbnail::path") {
                img.set_from_file(Some(PathBuf::from(tp.to_string())));
                return;
            }
        }
        let kind = thumb_kind(info);
        if let Some(kind) = kind {
            if let Some(file) = util::file_of(info) {
                if let Some(path) = file.path() {
                    load_thumb(img, li, info, path, size, kind);
                    if let Some(icon) = info.icon() {
                        img.set_from_gicon(&icon);
                    }
                    return;
                }
            }
        }
    }
    match info.icon() {
        Some(icon) => img.set_from_gicon(&icon),
        None => img.set_icon_name(Some("text-x-generic")),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum ThumbKind {
    Image,
    Video,
    Pdf,
    Other,
}

fn thumb_kind(info: &gio::FileInfo) -> Option<ThumbKind> {
    let ct = info.content_type()?.to_string();
    if is_image(info) && info.size() < 40 * 1024 * 1024 {
        Some(ThumbKind::Image)
    } else if ct.starts_with("video/") && (util::has_thumbnailer(&ct) || util::which("ffmpegthumbnailer").is_some()) {
        Some(ThumbKind::Video)
    } else if ct == "application/pdf" && (util::has_thumbnailer(&ct) || util::which("pdftoppm").is_some()) {
        Some(ThumbKind::Pdf)
    } else if util::has_thumbnailer(&ct) && info.size() < 300 * 1024 * 1024 && !ct.starts_with("image/") {
        Some(ThumbKind::Other)
    } else {
        None
    }
}

fn load_thumb(img: &gtk::Image, li: &gtk::ListItem, info: &gio::FileInfo, path: PathBuf, size: i32, kind: ThumbKind) {
    let key = format!("{}@{}", path.display(), size);
    if let Some(t) = util::thumb_get(&key) {
        img.set_paintable(Some(&t));
        return;
    }
    let img = img.clone();
    let li = li.downgrade();
    let info = info.clone();
    let mtime = info.attribute_uint64("time::modified");
    let mime = info.content_type().map(|c| c.to_string()).unwrap_or_default();
    glib::spawn_future_local(async move {
        let p2 = path.clone();
        let res = gio::spawn_blocking(move || {
            let source = match kind {
                ThumbKind::Image => p2.clone(),
                _ => util::external_thumb(&p2, mtime, size * 2, &mime)?,
            };
            let pb = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&source, size * 2, size * 2, true).ok()?;
            let pb = match pb.apply_embedded_orientation() {
                Some(p) => p,
                None => pb,
            };
            let bytes = pb.read_pixel_bytes();
            Some((
                bytes.as_ref().to_vec(),
                pb.width(),
                pb.height(),
                pb.rowstride(),
                pb.has_alpha(),
            ))
        })
        .await;
        if let Ok(Some((data, w, h, rs, alpha))) = res {
            let tex = gdk::MemoryTexture::new(
                w,
                h,
                if alpha {
                    gdk::MemoryFormat::R8g8b8a8
                } else {
                    gdk::MemoryFormat::R8g8b8
                },
                &glib::Bytes::from_owned(data),
                rs as usize,
            );
            let tex: gdk::Texture = tex.upcast();
            util::thumb_put(key, tex.clone());
            let still = li
                .upgrade()
                .and_then(|l| l.item())
                .map(|o| o == *info.upcast_ref::<glib::Object>())
                .unwrap_or(false);
            if still {
                img.set_paintable(Some(&tex));
            }
        }
    });
}

fn mi_str(label: &str, action: &str, target: &str) -> gio::MenuItem {
    let it = gio::MenuItem::new(Some(label), None);
    it.set_action_and_target_value(Some(action), Some(&target.to_variant()));
    it
}

fn mi_int(label: &str, action: &str, target: i32) -> gio::MenuItem {
    let it = gio::MenuItem::new(Some(label), None);
    it.set_action_and_target_value(Some(action), Some(&target.to_variant()));
    it
}

fn scripts_menu(nodes: &[ext::ScriptNode]) -> gio::Menu {
    let m = gio::Menu::new();
    for n in nodes {
        if n.is_dir {
            m.append_submenu(Some(&n.name), &scripts_menu(&n.children));
        } else {
            m.append_item(&mi_str(&n.name, "win.script", &n.path.to_string_lossy()));
        }
    }
    m
}

// ───────────────────────── Browser ─────────────────────────

impl Browser {
    pub fn new(ctx: &Rc<Ctx>, uri: &str) -> Rc<Browser> {
        let store = gio::ListStore::new::<gio::FileInfo>();
        let model = crate::viewmodel::ViewModel::new(&store);
        let selection = gtk::MultiSelection::new(Some(model.clone()));

        let grid = gtk::GridView::new(Some(selection.clone()), None::<gtk::SignalListItemFactory>);
        grid.set_max_columns(40);
        grid.set_enable_rubberband(true);
        grid.add_css_class("file-grid");
        let list = gtk::ColumnView::new(Some(selection.clone()));
        list.set_enable_rubberband(true);
        list.add_css_class("file-list");
        list.set_show_column_separators(false);
        list.set_show_row_separators(false);

        let grid_sc = gtk::ScrolledWindow::builder().child(&grid).build();
        let list_sc = gtk::ScrolledWindow::builder().child(&list).build();
        let empty = adw::StatusPage::new();
        empty.set_icon_name(Some("folder-symbolic"));
        empty.set_title("Esta carpeta está vacía");
        empty.add_css_class("compact");
        empty.add_css_class("finder-empty");

        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.set_hexpand(true);
        stack.add_named(&grid_sc, Some("grid"));
        stack.add_named(&list_sc, Some("list"));
        stack.add_named(&empty, Some("empty"));

        // Galería: vista previa grande y tira de miniaturas.
        let gal_pic = gtk::Picture::new();
        gal_pic.set_can_shrink(true);
        gal_pic.set_content_fit(gtk::ContentFit::Contain);
        gal_pic.set_vexpand(true);
        gal_pic.set_hexpand(true);
        gal_pic.add_css_class("gallery-preview");
        let gal_lbl = gtk::Label::new(None);
        gal_lbl.add_css_class("dim-label");
        gal_lbl.set_ellipsize(pango::EllipsizeMode::Middle);
        let strip = gtk::ListView::new(Some(selection.clone()), None::<gtk::SignalListItemFactory>);
        strip.set_orientation(gtk::Orientation::Horizontal);
        strip.add_css_class("gallery-strip");
        let strip_sc = gtk::ScrolledWindow::builder()
            .child(&strip)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .min_content_height(124)
            .build();
        let gallery = gtk::Box::new(gtk::Orientation::Vertical, 6);
        gallery.append(&gal_pic);
        gallery.append(&gal_lbl);
        gallery.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        gallery.append(&strip_sc);
        stack.add_named(&gallery, Some("gallery"));

        let search_entry = gtk::SearchEntry::new();
        search_entry.set_hexpand(true);
        search_entry.set_placeholder_text(Some("Buscar por nombre…"));
        let kind_dd = gtk::DropDown::from_strings(&[
            "Todos los tipos",
            "Documentos",
            "Imágenes",
            "Vídeos",
            "Audio",
            "Comprimidos",
            "Carpetas",
        ]);
        let scope_dd = gtk::DropDown::from_strings(&[
            "Esta carpeta y subcarpetas",
            "Solo esta carpeta",
            "Índice del sistema (LocalSearch)",
        ]);
        let search_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        search_box.add_css_class("search-box");
        search_entry.set_visible(false); // el campo visible está en la barra superior
        search_box.append(&search_entry);
        search_box.append(&kind_dd);
        search_box.append(&scope_dd);
        search_box.set_visible(false);

        let pathbar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        pathbar.add_css_class("pathbar");
        let pathscroll = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .child(&pathbar)
            .build();
        let status = gtk::Label::new(None);
        status.add_css_class("status-label");
        status.add_css_class("dim-label");
        let bottom = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bottom.add_css_class("bottom-bar");
        bottom.append(&pathscroll);
        bottom.append(&status);

        // Aviso (como un «banner» de libadwaita 1.3, que no existe en Debian 12).
        let banner_label = gtk::Label::new(None);
        banner_label.set_hexpand(true);
        banner_label.set_xalign(0.0);
        banner_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let banner_btn = gtk::Button::with_label("Extraer todo…");
        banner_btn.set_valign(gtk::Align::Center);
        let banner_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        banner_box.add_css_class("archive-banner");
        banner_box.append(&gtk::Image::from_icon_name("package-x-generic-symbolic"));
        banner_box.append(&banner_label);
        banner_box.append(&banner_btn);
        let banner = gtk::Revealer::new();
        banner.set_child(Some(&banner_box));
        banner.set_reveal_child(false);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&banner);
        root.append(&search_box);
        root.append(&stack);
        root.append(&bottom);

        let b = Rc::new(Browser {
            ctx: Rc::downgrade(ctx),
            root,
            page: RefCell::new(None),
            store,
            model,
            last_w: Cell::new(0),
            selection,
            stack,
            grid,
            list,
            strip,
            gal_pic,
            gal_lbl,
            columns: RefCell::new(None),
            cols: RefCell::new(vec![]),
            empty,
            status,
            pathbar,
            banner,
            banner_label,
            pathscroll,
            search_box,
            search_entry,
            kind_dd,
            scope_dd,
            st: RefCell::new(State::default()),
            gen: Cell::new(0),
            search_gen: Cell::new(0),
            monitor: RefCell::new(None),
            suppress: Cell::new(false),
            pending_select: RefCell::new(None),
            reload_timer: RefCell::new(None),
            search_timer: RefCell::new(None),
            free_space: RefCell::new(String::new()),
            last_error: RefCell::new(None),
            loaded_uri: RefCell::new(String::new()),
            monitored_uri: RefCell::new(String::new()),
            watchdog: Cell::new(false),
            pathbar_uri: RefCell::new(String::new()),
            search_capped: Cell::new(false),
        });
        {
            let wb = Rc::downgrade(&b);
            banner_btn.connect_clicked(move |_| {
                let Some(b) = wb.upgrade() else { return };
                let Some(ctx) = b.ctx.upgrade() else { return };
                if let Some((_, archive)) = b.archive_ctx() {
                    crate::ops::extract(&ctx, archive, None);
                }
            });
        }
        let cv = crate::columns::Columns::new(&b);
        b.stack.add_named(&cv.widget, Some("columns"));
        *b.columns.borrow_mut() = Some(cv);
        b.init();
        b.navigate(uri, true);
        b
    }

    fn init(self: &Rc<Self>) {
        let wb = Rc::downgrade(self);
        self.selection.connect_selection_changed(move |sel, _, _| {
            if let Some(b) = wb.upgrade() {
                // Los encabezados de sección y el relleno nunca quedan seleccionados.
                if b.model.is_grouped() {
                    let cur = sel.selection();
                    for pos in b.model.fake_positions() {
                        if cur.contains(pos) {
                            sel.unselect_item(pos);
                        }
                    }
                }
                b.update_status();
                if let Some(c) = b.ctx.upgrade() {
                    c.update_sensitivity();
                }
            }
        });
        let wb = Rc::downgrade(self);
        self.grid.connect_activate(move |_, pos| {
            if let Some(b) = wb.upgrade() {
                b.activate_pos(pos);
            }
        });
        let wb = Rc::downgrade(self);
        self.list.connect_activate(move |_, pos| {
            if let Some(b) = wb.upgrade() {
                b.activate_pos(pos);
            }
        });
        let wb = Rc::downgrade(self);
        self.strip.connect_activate(move |_, pos| {
            if let Some(b) = wb.upgrade() {
                b.activate_pos(pos);
            }
        });
        let wb = Rc::downgrade(self);
        self.selection.connect_selection_changed(move |_, _, _| {
            if let Some(b) = wb.upgrade() {
                if config::get().view_ext == "gallery" {
                    b.update_gallery_preview();
                }
            }
        });

        self.build_columns();
        self.rebuild_grid_factory();
        self.update_grouping();
        // El número de columnas de la cuadrícula agrupada depende del ancho disponible.
        let wb = Rc::downgrade(self);
        self.grid.add_tick_callback(move |g, _| {
            let Some(b) = wb.upgrade() else { return glib::ControlFlow::Break };
            if b.model.is_grouped() {
                let w = g.width();
                if w != b.last_w.get() {
                    b.last_w.set(w);
                    b.update_grouping();
                }
            }
            glib::ControlFlow::Continue
        });

        // Menú contextual del fondo y destino de arrastre.
        let g = gtk::GestureClick::new();
        g.set_button(3);
        let wb = Rc::downgrade(self);
        g.connect_pressed(move |gesture, _, x, y| {
            if let Some(b) = wb.upgrade() {
                b.selection.unselect_all();
                if let Some(w) = gesture.widget() {
                    b.show_context_menu(&w, x, y, false);
                }
            }
        });
        self.stack.add_controller(g);

        // Clic izquierdo en un espacio vacío: quita la selección.
        let g = gtk::GestureClick::new();
        g.set_button(1);
        g.set_propagation_phase(gtk::PropagationPhase::Capture);
        let wb = Rc::downgrade(self);
        g.connect_pressed(move |gesture, _, x, y| {
            let Some(b) = wb.upgrade() else { return };
            let mods = gesture.current_event_state();
            if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK) {
                return;
            }
            let page = b.stack.visible_child_name().unwrap_or_default();
            if page != "grid" && page != "list" {
                return;
            }
            let Some(w) = gesture.widget() else { return };
            if !util::hits_item(&w, x, y) {
                b.selection.unselect_all();
            }
        });
        self.stack.add_controller(g);

        let dt = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        let wb = Rc::downgrade(self);
        dt.connect_drop(move |t, value, _, _| {
            let Some(b) = wb.upgrade() else { return false };
            let Some(ctx) = b.ctx.upgrade() else { return false };
            let Some(dest) = b.writable_dir() else { return false };
            let Ok(list) = value.get::<gdk::FileList>() else { return false };
            let ctrl = t.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
            ops::drop_files(&ctx, list.files(), dest, ctrl);
            true
        });
        self.stack.add_controller(dt);

        // Búsqueda.
        let wb = Rc::downgrade(self);
        self.search_entry.connect_search_changed(move |_| {
            if let Some(b) = wb.upgrade() {
                b.schedule_search();
            }
        });
        let wb = Rc::downgrade(self);
        self.search_entry.connect_stop_search(move |_| {
            if let Some(b) = wb.upgrade() {
                b.hide_search();
            }
        });
        let wb = Rc::downgrade(self);
        self.search_entry.connect_activate(move |_| {
            if let Some(b) = wb.upgrade() {
                b.run_search();
            }
        });
        let wb = Rc::downgrade(self);
        self.kind_dd.connect_selected_notify(move |_| {
            if let Some(b) = wb.upgrade() {
                b.run_search();
            }
        });
        let wb = Rc::downgrade(self);
        self.scope_dd.connect_selected_notify(move |_| {
            if let Some(b) = wb.upgrade() {
                b.run_search();
            }
        });

        self.scope_dd.set_selected(config::get().search_scope);

        // Escribir con la vista enfocada abre la búsqueda.
        let kc = gtk::EventControllerKey::new();
        kc.set_propagation_phase(gtk::PropagationPhase::Capture);
        let wb = Rc::downgrade(self);
        kc.connect_key_pressed(move |_, key, _, state| {
            let mods = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK;
            if state.intersects(mods) {
                return glib::Propagation::Proceed;
            }
            if let (Some(b), Some(ch)) = (wb.upgrade(), key.to_unicode()) {
                if ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-' | '(' | '[') {
                    b.show_search(Some(&ch.to_string()));
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        self.stack.add_controller(kc);
        self.apply_config();
    }

    // ───────── acceso a estado ─────────

    pub fn uri(&self) -> String {
        self.st.borrow().uri.clone()
    }

    pub fn is_searching(&self) -> bool {
        self.st.borrow().searching
    }

    pub fn is_trash(&self) -> bool {
        self.uri().starts_with("trash:")
    }

    pub fn is_virtual(&self) -> bool {
        let u = self.uri();
        u.starts_with("trash:") || u.starts_with("recent:") || u.starts_with("network:")
    }

    /// Si se está navegando dentro de un archivo comprimido: (carpeta raíz de su contenido, archivo original).
    pub fn archive_ctx(&self) -> Option<(PathBuf, PathBuf)> {
        let path = gio::File::for_uri(&self.uri()).path()?;
        crate::archive::view_of(&path)
    }

    fn update_banner(&self) {
        match self.archive_ctx() {
            Some((_, archive)) => {
                self.banner_label.set_text(
                    &crate::i18n::tr("Contenido de «{}» — solo lectura (los cambios no se guardan en el archivo)")
                        .replace("{}", &util::base_name(&archive)),
                );
                self.banner.set_reveal_child(true);
            }
            None => self.banner.set_reveal_child(false),
        }
    }

    pub fn dir_file(&self) -> gio::File {
        gio::File::for_uri(&self.uri())
    }

    /// Carpeta local donde se puede escribir (no en búsquedas ni ubicaciones virtuales).
    pub fn writable_dir(&self) -> Option<PathBuf> {
        if self.is_virtual() || self.is_searching() || self.archive_ctx().is_some() {
            return None;
        }
        let p = self.dir_file().path()?;
        if p.is_dir() {
            Some(p)
        } else {
            None
        }
    }

    pub fn can_back(&self) -> bool {
        self.st.borrow().hidx > 0
    }

    pub fn can_forward(&self) -> bool {
        let st = self.st.borrow();
        st.hidx + 1 < st.history.len()
    }

    pub fn history(&self) -> Vec<String> {
        self.st.borrow().history.clone()
    }

    pub fn history_index(&self) -> usize {
        self.st.borrow().hidx
    }

    pub fn go_history(self: &Rc<Self>, idx: usize) {
        let uri = {
            let mut st = self.st.borrow_mut();
            if idx >= st.history.len() {
                return;
            }
            st.hidx = idx;
            st.history[idx].clone()
        };
        self.navigate(&uri, false);
    }

    pub fn selected_infos(&self) -> Vec<gio::FileInfo> {
        let sel = self.selection.selection();
        let mut v = vec![];
        for i in 0..sel.size() {
            let pos = sel.nth(i as u32);
            if let Some(info) = self.model.item(pos).and_downcast::<gio::FileInfo>() {
                if crate::viewmodel::fake_kind(&info).is_none() {
                    v.push(info);
                }
            }
        }
        v
    }

    pub fn selected_files(&self) -> Vec<gio::File> {
        self.selected_infos().iter().filter_map(util::file_of).collect()
    }

    pub fn title(&self) -> (&'static str, String) {
        let st = self.st.borrow();
        if st.searching {
            return ("system-search-symbolic", "Resultados de la búsqueda".into());
        }
        let u = &st.uri;
        if u.starts_with("recent:") {
            return ("document-open-recent-symbolic", "Recientes".into());
        }
        if u.starts_with("trash:") {
            return ("user-trash-symbolic", "Papelera".into());
        }
        if u.starts_with("network:") {
            return ("network-workgroup-symbolic", "Red".into());
        }
        let f = gio::File::for_uri(u);
        if let Some(path) = f.path() {
            if let Some((root, archive)) = crate::archive::view_of(&path) {
                return if path == root {
                    ("package-x-generic-symbolic", util::base_name(&archive))
                } else {
                    ("folder-symbolic", util::base_name(&path))
                };
            }
        }
        if f.path().as_deref() == Some(util::home_dir().as_path()) {
            return ("user-home-symbolic", glib::user_name().to_string_lossy().to_string());
        }
        match f.basename() {
            Some(n) if f.parent().is_some() => ("folder-symbolic", n.to_string_lossy().to_string()),
            _ => ("drive-harddisk-symbolic", {
                if f.uri_scheme().as_deref() == Some("file") {
                    "Equipo".to_string()
                } else {
                    f.parse_name().to_string()
                }
            }),
        }
    }

    // ───────── navegación ─────────

    pub fn navigate(self: &Rc<Self>, uri: &str, push: bool) {
        {
            let mut st = self.st.borrow_mut();
            if let Some(c) = st.search_cancel.take() {
                c.store(true, Ordering::Relaxed);
            }
            st.searching = false;
            st.uri = uri.to_string();
            if push {
                if !st.history.is_empty() {
                    let keep = st.hidx + 1;
                    st.history.truncate(keep);
                }
                if st.history.last().map(|s| s.as_str()) != Some(uri) {
                    st.history.push(uri.to_string());
                }
                st.hidx = st.history.len() - 1;
            }
        }
        self.search_gen.set(self.search_gen.get() + 1);
        if self.search_box.is_visible() {
            self.search_box.set_visible(false);
        }
        self.search_entry.set_text("");
        // Otra carpeta: se recrea la lista (y se vuelve arriba) en lugar de fusionar.
        self.loaded_uri.borrow_mut().clear();
        self.monitored_uri.borrow_mut().clear();
        self.update_trash_column();
        self.update_banner();
        self.reload();
    }

    /// La columna «Fecha de eliminación» solo existe en la papelera.
    fn update_trash_column(&self) {
        let trash = self.is_trash();
        for (key, col) in self.cols.borrow().iter() {
            if key == "deleted" {
                col.set_visible(trash);
            }
        }
    }

    pub fn back(self: &Rc<Self>) {
        let uri = {
            let mut st = self.st.borrow_mut();
            if st.hidx == 0 {
                return;
            }
            st.hidx -= 1;
            st.history[st.hidx].clone()
        };
        self.navigate(&uri, false);
    }

    pub fn forward(self: &Rc<Self>) {
        let uri = {
            let mut st = self.st.borrow_mut();
            if st.hidx + 1 >= st.history.len() {
                return;
            }
            st.hidx += 1;
            st.history[st.hidx].clone()
        };
        self.navigate(&uri, false);
    }

    pub fn go_up(self: &Rc<Self>) {
        if self.is_virtual() {
            return;
        }
        // En la raíz de un archivo comprimido, «subir» sale a la carpeta que lo contiene.
        if let (Some((root, archive)), Some(path)) = (self.archive_ctx(), self.dir_file().path()) {
            if path == root {
                if let Some(dir) = archive.parent() {
                    self.select_after_load(&util::base_name(&archive));
                    self.navigate(gio::File::for_path(dir).uri().as_str(), true);
                }
                return;
            }
        }
        if let Some(p) = self.dir_file().parent() {
            self.navigate(p.uri().as_str(), true);
        }
    }

    pub fn select_after_load(&self, name: &str) {
        *self.pending_select.borrow_mut() = Some(name.to_string());
    }

    pub fn reload(self: &Rc<Self>) {
        if self.is_searching() {
            return;
        }
        let gen = self.gen.get() + 1;
        self.gen.set(gen);
        let uri = self.uri();
        let me = self.clone();
        glib::spawn_future_local(async move {
            let Some(ctx) = me.ctx.upgrade() else { return };
            let dir = gio::File::for_uri(&uri);
            let remote = dir
                .uri_scheme()
                .map(|s| !matches!(s.as_str(), "file" | "recent" | "trash" | "network"))
                .unwrap_or(false);
            if remote && dir.find_enclosing_mount(NOCANCEL).is_err() {
                let op = gtk::MountOperation::new(Some(&ctx.window));
                if let Err(e) = dir
                    .mount_enclosing_volume_future(gio::MountMountFlags::NONE, Some(&op))
                    .await
                {
                    if !e.matches(gio::IOErrorEnum::AlreadyMounted) && me.gen.get() == gen {
                        me.show_error(e.message());
                        return;
                    }
                }
            }
            let items = match Self::enumerate(&dir, &uri).await {
                Ok(v) => v,
                Err(e) => {
                    if me.gen.get() == gen {
                        // La carpeta ya no existe (borrada o desmontada): se sube al primer ancestro disponible.
                        if e.matches(gio::IOErrorEnum::NotFound) {
                            if let Some(path) = dir.path() {
                                if let Some(anc) = path.ancestors().skip(1).find(|p| p.is_dir()) {
                                    ctx.toast("La carpeta ya no existe; se ha vuelto a la carpeta superior");
                                    me.navigate(gio::File::for_path(anc).uri().as_str(), true);
                                    return;
                                }
                            }
                        }
                        me.show_error(e.message());
                    }
                    return;
                }
            };
            if me.gen.get() != gen {
                return;
            }
            *me.last_error.borrow_mut() = None;
            me.set_items(items);
            me.setup_monitor(&dir);
            if let Ok(info) = dir
                .query_filesystem_info_future("filesystem::free", glib::Priority::DEFAULT)
                .await
            {
                let free = info.attribute_uint64("filesystem::free");
                *me.free_space.borrow_mut() = if free > 0 {
                    format!("{} disponibles", util::format_size(free))
                } else {
                    String::new()
                };
                me.update_status();
            }
            ctx.refresh_chrome();
        });
        if let Some(ctx) = self.ctx.upgrade() {
            ctx.refresh_chrome();
        }
    }

    async fn enumerate(dir: &gio::File, uri: &str) -> Result<Vec<gio::FileInfo>, glib::Error> {
        let en = dir
            .enumerate_children_future(util::ATTRS, gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT)
            .await?;
        let cfg = config::get();
        let virtual_loc = uri.starts_with("trash:") || uri.starts_with("recent:") || uri.starts_with("network:");
        let mut out = vec![];
        loop {
            let batch = en.next_files_future(300, glib::Priority::DEFAULT).await?;
            if batch.is_empty() {
                break;
            }
            for info in batch {
                if !cfg.show_hidden && !virtual_loc {
                    let n = info.name();
                    let n = n.to_string_lossy();
                    if info.is_hidden() || n.starts_with('.') || n.ends_with('~') {
                        continue;
                    }
                }
                let file = match info.attribute_string("standard::target-uri") {
                    Some(t) if uri.starts_with("recent:") || uri.starts_with("network:") => {
                        gio::File::for_uri(&t)
                    }
                    _ => dir.child(info.name()),
                };
                info.set_attribute_object("standard::file", &file);
                out.push(info);
            }
        }
        Ok(out)
    }

    fn show_error(&self, msg: &str) {
        self.store.remove_all();
        self.st.borrow_mut().all.clear();
        self.empty.set_icon_name(Some("dialog-warning-symbolic"));
        self.empty.set_title("No se pudo abrir la ubicación");
        self.empty.set_description(Some(msg));
        self.stack.set_visible_child_name("empty");
        *self.last_error.borrow_mut() = Some(msg.to_string());
        self.update_status();
        if let Some(c) = self.ctx.upgrade() {
            c.refresh_chrome();
        }
    }

    fn selected_uris(&self) -> HashSet<String> {
        self.selected_files().iter().map(|f| f.uri().to_string()).collect()
    }

    fn select_uris(&self, uris: &HashSet<String>) {
        if uris.is_empty() {
            return;
        }
        let sel = gtk::Bitset::new_empty();
        for i in 0..self.model.n_items() {
            if let Some(info) = self.model.item(i).and_downcast::<gio::FileInfo>() {
                if let Some(f) = util::file_of(&info) {
                    if uris.contains(f.uri().as_str()) {
                        sel.add(i);
                    }
                }
            }
        }
        let mask = gtk::Bitset::new_range(0, self.model.n_items());
        self.selection.set_selection(&sel, &mask);
    }

    fn set_items(self: &Rc<Self>, mut items: Vec<gio::FileInfo>) {
        let cfg = config::get();
        sort_items(&mut items, &cfg);
        let keep = self.selected_uris();
        self.st.borrow_mut().all = items.clone();
        let uri = self.uri();
        let same_dir = *self.loaded_uri.borrow() == uri && self.store.n_items() > 0 && !items.is_empty();
        if same_dir && self.merge_items(&items, &cfg) {
            // Fusionado sin recrear la lista: se conserva el desplazamiento y la selección.
        } else {
            let n = self.store.n_items();
            self.store.splice(0, n, &items);
        }
        *self.loaded_uri.borrow_mut() = uri;
        self.update_view_page();
        self.select_uris(&keep);
        if let Some(name) = self.pending_select.borrow_mut().take() {
            for i in 0..self.model.n_items() {
                let Some(info) = self.model.item(i).and_downcast::<gio::FileInfo>() else { continue };
                if crate::viewmodel::fake_kind(&info).is_none() && info.display_name() == name {
                    self.selection.select_item(i, true);
                    let w: gtk::Widget = if self.grid.is_visible() {
                        self.grid.clone().upcast()
                    } else {
                        self.list.clone().upcast()
                    };
                    let _ = w.activate_action("list.scroll-to-item", Some(&i.to_variant()));
                    break;
                }
            }
        }
        self.update_status();
    }

    /// Aplica solo las diferencias entre la lista actual y la nueva.
    /// Devuelve `false` si hay demasiados cambios (entonces conviene recrear la lista).
    fn merge_items(&self, new: &[gio::FileInfo], cfg: &Config) -> bool {
        fn key_of(i: &gio::FileInfo) -> Option<String> {
            util::file_of(i).map(|f| f.uri().to_string())
        }
        fn changed(a: &gio::FileInfo, b: &gio::FileInfo) -> bool {
            a.size() != b.size()
                || a.attribute_uint64("time::modified") != b.attribute_uint64("time::modified")
                || a.attribute_uint32("unix::mode") != b.attribute_uint32("unix::mode")
                || a.content_type() != b.content_type()
                || a.file_type() != b.file_type()
        }
        let mut pending: std::collections::HashMap<String, gio::FileInfo> = new
            .iter()
            .filter_map(|i| key_of(i).map(|k| (k, i.clone())))
            .collect();
        let old_n = self.store.n_items();
        let mut additions = pending.len() as i64 - old_n as i64;
        if additions.abs() > 400 {
            return false;
        }
        // 1) Quitar lo que ya no existe y reemplazar lo que cambió.
        let mut i = 0;
        while i < self.store.n_items() {
            let Some(old) = self.store.item(i).and_downcast::<gio::FileInfo>() else {
                self.store.remove(i);
                continue;
            };
            match key_of(&old).and_then(|k| pending.remove(&k)) {
                None => {
                    self.store.remove(i);
                    additions += 1;
                }
                Some(n) => {
                    if changed(&old, &n) {
                        self.store.splice(i, 1, &[n]);
                    }
                    i += 1;
                }
            }
        }
        if pending.len() > 400 {
            return false;
        }
        // 2) Insertar lo nuevo en su posición ordenada (búsqueda binaria).
        for (_, n) in pending {
            let key = sort_key_of(&n, cfg);
            let (mut lo, mut hi) = (0u32, self.store.n_items());
            while lo < hi {
                let mid = (lo + hi) / 2;
                let less = self
                    .store
                    .item(mid)
                    .and_downcast::<gio::FileInfo>()
                    .map(|m| cmp_keys(&sort_key_of(&m, cfg), &key, cfg) == CmpOrd::Less)
                    .unwrap_or(false);
                if less {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            self.store.insert(lo, &n);
        }
        let _ = additions;
        true
    }

    fn update_view_page(&self) {
        let searching = self.is_searching();
        if self.store.n_items() == 0 {
            let (icon, title, desc) = if searching {
                ("system-search-symbolic", "Sin resultados", "Prueba con otro nombre o cambia los filtros.")
            } else if self.is_trash() {
                ("user-trash-symbolic", "La papelera está vacía", "")
            } else if self.uri().starts_with("recent:") {
                ("document-open-recent-symbolic", "Sin archivos recientes", "")
            } else if self.uri().starts_with("network:") {
                ("network-workgroup-symbolic", "No se encontraron equipos en la red", "Usa «Conectar con servidor…» para añadir uno.")
            } else {
                ("folder-symbolic", "Esta carpeta está vacía", "")
            };
            self.empty.set_icon_name(Some(icon));
            self.empty.set_title(title);
            self.empty.set_description(if desc.is_empty() { None } else { Some(desc) });
            self.stack.set_visible_child_name("empty");
        } else if matches!(config::get().view_ext.as_str(), "columns" | "gallery") {
            let v = config::get().view_ext;
            if v == "columns" {
                let cv = self.columns.borrow().clone();
                if let Some(cv) = cv {
                    cv.set_root(&self.uri());
                }
            } else {
                self.update_gallery_preview();
            }
            self.stack.set_visible_child_name(&v);
        } else if config::get().grid_view {
            self.stack.set_visible_child_name("grid");
        } else {
            self.stack.set_visible_child_name("list");
        }
    }

    fn setup_monitor(self: &Rc<Self>, dir: &gio::File) {
        let uri = dir.uri().to_string();
        if *self.monitored_uri.borrow() == uri && self.monitor.borrow().is_some() {
            return;
        }
        *self.monitored_uri.borrow_mut() = uri;
        *self.monitor.borrow_mut() = None;
        self.start_watchdog();
        if let Ok(m) = dir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, NOCANCEL) {
            let wb = Rc::downgrade(self);
            m.connect_changed(move |_, _, _, _| {
                if let Some(b) = wb.upgrade() {
                    b.schedule_reload();
                }
            });
            *self.monitor.borrow_mut() = Some(m);
        }
    }

    /// Red de seguridad: si la carpeta local abierta desaparece y el monitor no avisa, se recarga.
    fn start_watchdog(self: &Rc<Self>) {
        if self.watchdog.replace(true) {
            return;
        }
        let wb = Rc::downgrade(self);
        glib::timeout_add_seconds_local(3, move || {
            let Some(b) = wb.upgrade() else { return glib::ControlFlow::Break };
            if !b.is_searching() {
                let uri = b.monitored_uri.borrow().clone();
                if uri.starts_with("file://") {
                    if let Some(p) = gio::File::for_uri(&uri).path() {
                        if !p.exists() {
                            b.reload();
                        }
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }

    fn schedule_reload(self: &Rc<Self>) {
        if self.reload_timer.borrow().is_some() {
            return;
        }
        let wb = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(400), move || {
            if let Some(b) = wb.upgrade() {
                b.reload_timer.borrow_mut().take();
                b.reload();
            }
        });
        *self.reload_timer.borrow_mut() = Some(id);
    }

    pub fn update_status(&self) {
        let n = self.store.n_items();
        let sel = self.selection.selection();
        let ns = sel.size();
        let mut text = if let Some(e) = self.last_error.borrow().as_ref() {
            e.clone()
        } else if ns > 0 {
            let mut total = 0u64;
            for i in 0..ns {
                if let Some(info) = self.model.item(sel.nth(i as u32)).and_downcast::<gio::FileInfo>() {
                    if !util::is_dir(&info) {
                        total += info.size().max(0) as u64;
                    }
                }
            }
            format!(
                "{ns} de {n} seleccionado{} ({})",
                if ns == 1 { "" } else { "s" },
                util::format_size(total)
            )
        } else {
            format!("{n} elemento{}", if n == 1 { "" } else { "s" })
        };
        if self.is_searching() && self.search_capped.get() {
            text.push_str(" (se muestran los primeros 5000)");
        }
        if ns == 0 && !self.free_space.borrow().is_empty() && !self.is_virtual() {
            text.push_str(", ");
            text.push_str(&self.free_space.borrow());
        }
        self.status.set_text(&text);
    }

    // ───────── configuración y vistas ─────────

    pub fn apply_config(self: &Rc<Self>) {
        let cfg = config::get();
        self.grid.set_single_click_activate(cfg.single_click);
        self.list.set_single_click_activate(cfg.single_click);
        self.rebuild_grid_factory();
        self.rebuild_strip_factory();
        self.update_grouping();
        for (key, col) in self.cols.borrow().iter() {
            if key != "name" && key != "deleted" {
                col.set_visible(cfg.columns.iter().any(|c| c == key));
            }
        }
        self.update_trash_column();
        self.sync_sort_indicator();
        if self.store.n_items() > 0 {
            self.resort();
        }
        self.update_view_page();
    }

    /// Activa o desactiva los encabezados de sección según la configuración y el ancho de la cuadrícula.
    pub fn update_grouping(self: &Rc<Self>) {
        let cfg = config::get();
        let cols = if cfg.grid_view {
            let tile = (config::ZOOMS[cfg.zoom] + 34).max(100) + 24;
            ((self.grid.width().max(320) - 30) / tile).max(1) as u32
        } else {
            1
        };
        let group_by = if cfg.view_ext.is_empty() { cfg.group_by.clone() } else { "none".to_string() };
        match group_by.as_str() {
            g @ ("type" | "date") => {
                let g = g.to_string();
                self.model.set_grouping(
                    Some(Box::new(move |info| {
                        if g == "type" {
                            let k = group_key(info, "type");
                            let l = match k {
                                0 => "Carpetas",
                                1 => "Documentos",
                                2 => "Imágenes",
                                3 => "Vídeos",
                                4 => "Audio",
                                5 => "Comprimidos",
                                _ => "Otros",
                            };
                            (k, l.to_string())
                        } else {
                            let (k, l) = util::date_group(info.modification_date_time());
                            (k, l.to_string())
                        }
                    })),
                    cols,
                );
                self.grid.set_min_columns(1);
                self.grid.set_max_columns(cols);
                self.grid.set_min_columns(cols);
            }
            _ => {
                self.model.set_grouping(None, 1);
                self.grid.set_min_columns(1);
                self.grid.set_max_columns(40);
            }
        }
    }

    pub fn resort(self: &Rc<Self>) {
        let cfg = config::get();
        self.update_grouping();
        let mut items: Vec<gio::FileInfo> = (0..self.store.n_items())
            .filter_map(|i| self.store.item(i).and_downcast::<gio::FileInfo>())
            .collect();
        if items.is_empty() {
            return;
        }
        let keep = self.selected_uris();
        sort_items(&mut items, &cfg);
        let n = self.store.n_items();
        self.store.splice(0, n, &items);
        self.select_uris(&keep);
    }

    pub fn sync_sort_indicator(&self) {
        let cfg = config::get();
        self.suppress.set(true);
        for (key, col) in self.cols.borrow().iter() {
            if *key == cfg.sort_key {
                self.list.sort_by_column(
                    Some(col),
                    if cfg.sort_asc {
                        gtk::SortType::Ascending
                    } else {
                        gtk::SortType::Descending
                    },
                );
            }
        }
        self.suppress.set(false);
    }

    fn build_columns(self: &Rc<Self>) {
        let all = COLUMNS.iter().copied().chain(std::iter::once(("deleted", "Fecha de eliminación", 170)));
        for (key, title, width) in all {
            let factory = gtk::SignalListItemFactory::new();
            let k = key.to_string();
            let wb = Rc::downgrade(self);
            let name_col = key == "name";
            factory.connect_setup(move |_, obj| {
                let Some(b) = wb.upgrade() else { return };
                let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
                if name_col {
                    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    bx.add_css_class("name-cell");
                    let img = gtk::Image::new();
                    img.set_pixel_size(22);
                    let l = gtk::Label::new(None);
                    l.set_ellipsize(pango::EllipsizeMode::Middle);
                    l.set_xalign(0.0);
                    l.set_hexpand(true);
                    bx.append(&img);
                    bx.append(&l);
                    li.set_child(Some(&bx));
                    b.attach_controllers(bx.upcast_ref(), li);
                } else {
                    let l = gtk::Label::new(None);
                    l.set_xalign(0.0);
                    l.set_ellipsize(pango::EllipsizeMode::End);
                    l.add_css_class("dim-cell");
                    li.set_child(Some(&l));
                    b.attach_controllers(l.upcast_ref(), li);
                }
            });
            let k2 = k.clone();
            factory.connect_bind(move |_, obj| {
                let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
                let Some(info) = li.item().and_downcast::<gio::FileInfo>() else { return };
                let fake = crate::viewmodel::fake_kind(&info);
                if k2 == "name" {
                    let bx = li.child().and_downcast::<gtk::Box>().unwrap();
                    let img = bx.first_child().and_downcast::<gtk::Image>().unwrap();
                    let l = bx.last_child().and_downcast::<gtk::Label>().unwrap();
                    if fake.is_some() {
                        img.set_visible(false);
                        l.set_text(&crate::viewmodel::header_label(&info).unwrap_or_default());
                        bx.add_css_class("group-header");
                        bx.remove_css_class("hidden-file");
                        return;
                    }
                    img.set_visible(true);
                    bx.remove_css_class("group-header");
                    fill_icon(&img, &info, 22, li);
                    set_name_label(&l, &info);
                    if info.is_hidden() {
                        bx.add_css_class("hidden-file");
                    } else {
                        bx.remove_css_class("hidden-file");
                    }
                } else {
                    let l = li.child().and_downcast::<gtk::Label>().unwrap();
                    if fake.is_some() {
                        l.set_text("");
                    } else {
                        l.set_text(&cell_text(&info, &k2));
                    }
                }
            });
            let col = gtk::ColumnViewColumn::new(Some(&crate::i18n::tr(title)), Some(factory));
            col.set_resizable(true);
            if key == "deleted" {
                col.set_visible(false);
            }
            if key == "name" {
                col.set_expand(true);
            } else {
                col.set_fixed_width(width);
            }
            if matches!(key, "name" | "modified" | "accessed" | "created" | "size" | "kind") {
                // El sorter solo sirve para pintar la flecha y detectar la columna pulsada
                // (ver `probe_sort`); la ordenación real la hace `sort_items`.
                let k: &'static str = key;
                col.set_sorter(Some(&gtk::CustomSorter::new(move |_, _| {
                    if PROBING.with(|p| p.get()) {
                        PROBE_KEY.with(|c| {
                            if c.get().is_none() {
                                c.set(Some(k));
                            }
                        });
                        gtk::Ordering::Smaller
                    } else {
                        gtk::Ordering::Equal
                    }
                })));
            }
            self.list.append_column(&col);
            self.cols.borrow_mut().push((key.to_string(), col));
        }
        // Columnas aportadas por extensiones (se calculan bajo demanda).
        for (ci, c) in ext::loaded().columns.iter().enumerate() {
            let factory = gtk::SignalListItemFactory::new();
            factory.connect_setup(|_, obj| {
                let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
                let l = gtk::Label::new(None);
                l.set_xalign(0.0);
                l.set_ellipsize(pango::EllipsizeMode::End);
                l.add_css_class("dim-cell");
                li.set_child(Some(&l));
            });
            let exec = c.exec.clone();
            factory.connect_bind(move |_, obj| {
                let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
                let Some(info) = li.item().and_downcast::<gio::FileInfo>() else { return };
                let l = li.child().and_downcast::<gtk::Label>().unwrap();
                l.set_text("");
                if util::is_dir(&info) {
                    return;
                }
                let Some(path) = util::file_of(&info).and_then(|f| f.path()) else { return };
                let key = format!("{ci}|{}|{}", path.display(), info.attribute_uint64("time::modified"));
                if let Some(v) = EXT_CACHE.with(|c| c.borrow().get(&key).cloned()) {
                    l.set_text(&v);
                    return;
                }
                let (exec, wli, info2) = (exec.clone(), li.downgrade(), info.clone());
                glib::spawn_future_local(async move {
                    let p2 = path.clone();
                    let out = gio::spawn_blocking(move || ext::run_info(&exec, &p2)).await.unwrap_or_default();
                    EXT_CACHE.with(|c| {
                        let mut c = c.borrow_mut();
                        if c.len() > 5000 {
                            c.clear();
                        }
                        c.insert(key, out.clone());
                    });
                    if let Some(li) = wli.upgrade() {
                        if li.item().map(|o| o == *info2.upcast_ref::<glib::Object>()).unwrap_or(false) {
                            if let Some(l) = li.child().and_downcast::<gtk::Label>() {
                                l.set_text(&out);
                            }
                        }
                    }
                });
            });
            let col = gtk::ColumnViewColumn::new(Some(&c.name), Some(factory));
            col.set_resizable(true);
            col.set_fixed_width(130);
            self.list.append_column(&col);
        }
        if let Some(s) = self.list.sorter() {
            let wb = Rc::downgrade(self);
            s.connect_changed(move |s, _| {
                let Some(b) = wb.upgrade() else { return };
                if b.suppress.get() {
                    return;
                }
                let Some((key, asc)) = probe_sort(s) else { return };
                config::update(|c| {
                    c.sort_key = key.to_string();
                    c.sort_asc = asc;
                });
                b.resort();
                if let Some(c) = b.ctx.upgrade() {
                    c.sync_menu_states();
                }
            });
        }
    }

    fn rebuild_strip_factory(self: &Rc<Self>) {
        let f = gtk::SignalListItemFactory::new();
        let wb = Rc::downgrade(self);
        f.connect_setup(move |_, obj| {
            let Some(b) = wb.upgrade() else { return };
            let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let vbox = gtk::Box::new(gtk::Orientation::Vertical, 3);
            vbox.add_css_class("file-tile");
            vbox.set_size_request(96, -1);
            let img = gtk::Image::new();
            img.set_pixel_size(64);
            let label = gtk::Label::new(None);
            label.add_css_class("file-name");
            label.set_ellipsize(pango::EllipsizeMode::Middle);
            label.set_max_width_chars(12);
            vbox.append(&img);
            vbox.append(&label);
            li.set_child(Some(&vbox));
            b.attach_controllers(vbox.upcast_ref(), li);
        });
        f.connect_bind(|_, obj| {
            let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(info) = li.item().and_downcast::<gio::FileInfo>() else { return };
            let vbox = li.child().and_downcast::<gtk::Box>().unwrap();
            let img = vbox.first_child().and_downcast::<gtk::Image>().unwrap();
            let label = vbox.last_child().and_downcast::<gtk::Label>().unwrap();
            let fake = crate::viewmodel::fake_kind(&info).is_some();
            vbox.set_visible(!fake);
            if fake {
                return;
            }
            fill_icon(&img, &info, 64, li);
            label.set_text(&display_label(&info));
        });
        self.strip.set_factory(Some(&f));
    }

    /// Muestra en la galería el elemento seleccionado (o el primero si no hay selección).
    fn update_gallery_preview(&self) {
        let n = self.model.n_items();
        let mut pos = (0..n).find(|&i| self.selection.is_selected(i) && !self.model.is_fake(i));
        if pos.is_none() {
            pos = (0..n).find(|&i| !self.model.is_fake(i));
            if let Some(p) = pos {
                self.selection.select_item(p, true);
                return; // el cambio de selección vuelve a llamar a esta función
            }
        }
        let Some(info) = pos.and_then(|p| self.model.item(p)).and_downcast::<gio::FileInfo>() else {
            self.gal_pic.set_paintable(None::<&gdk::Paintable>);
            self.gal_lbl.set_text("");
            return;
        };
        let mime = info.content_type().map(|m| m.to_string()).unwrap_or_default();
        let mut tex: Option<gdk::Paintable> = None;
        if let Some(path) = util::file_of(&info).and_then(|f| f.path()) {
            if mime.starts_with("image/") && info.size() < 60_000_000 {
                if let Ok(pb) = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, 1200, 1200, true) {
                    tex = Some(gdk::Texture::for_pixbuf(&pb).upcast());
                }
            }
        }
        if tex.is_none() {
            if let Some(tp) = info.attribute_byte_string("thumbnail::path").filter(|_| !info.boolean("thumbnail::failed")) {
                tex = gdk::Texture::from_filename(PathBuf::from(tp.to_string())).ok().map(|t| t.upcast());
            }
        }
        if tex.is_none() {
            if let (Some(icon), Some(disp)) = (info.icon(), gdk::Display::default()) {
                let theme = gtk::IconTheme::for_display(&disp);
                tex = Some(
                    theme
                        .lookup_by_gicon(&icon, 256, 1, gtk::TextDirection::None, gtk::IconLookupFlags::empty())
                        .upcast(),
                );
            }
        }
        self.gal_pic.set_paintable(tex.as_ref());
        self.gal_lbl.set_text(&format!(
            "{} — {} — {}",
            info.display_name(),
            util::kind_description(&info),
            if util::is_dir(&info) { "--".to_string() } else { util::format_size(info.size().max(0) as u64) }
        ));
    }

    fn rebuild_grid_factory(self: &Rc<Self>) {
        let size = config::ZOOMS[config::get().zoom];
        let f = gtk::SignalListItemFactory::new();
        let wb = Rc::downgrade(self);
        f.connect_setup(move |_, obj| {
            let Some(b) = wb.upgrade() else { return };
            let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let vbox = gtk::Box::new(gtk::Orientation::Vertical, 5);
            vbox.add_css_class("file-tile");
            vbox.set_size_request((size + 34).max(100), -1);
            let wrap = gtk::Box::new(gtk::Orientation::Vertical, 0);
            wrap.add_css_class("icon-wrap");
            wrap.set_halign(gtk::Align::Center);
            let img = gtk::Image::new();
            img.set_pixel_size(size);
            wrap.append(&img);
            let label = gtk::Label::new(None);
            label.add_css_class("file-name");
            label.set_wrap(true);
            label.set_wrap_mode(pango::WrapMode::WordChar);
            label.set_lines(2);
            label.set_ellipsize(pango::EllipsizeMode::Middle);
            label.set_justify(gtk::Justification::Center);
            label.set_max_width_chars(((size + 20) / 7).max(11));
            label.set_halign(gtk::Align::Center);
            vbox.append(&wrap);
            vbox.append(&label);
            li.set_child(Some(&vbox));
            b.attach_controllers(vbox.upcast_ref(), li);
        });
        f.connect_bind(move |_, obj| {
            let li = obj.downcast_ref::<gtk::ListItem>().unwrap();
            let Some(info) = li.item().and_downcast::<gio::FileInfo>() else { return };
            let vbox = li.child().and_downcast::<gtk::Box>().unwrap();
            let wrap = vbox.first_child().and_downcast::<gtk::Box>().unwrap();
            let img = wrap.first_child().and_downcast::<gtk::Image>().unwrap();
            let label = vbox.last_child().and_downcast::<gtk::Label>().unwrap();
            if let Some(kind) = crate::viewmodel::fake_kind(&info) {
                wrap.set_visible(false);
                vbox.set_tooltip_text(None);
                vbox.remove_css_class("hidden-file");
                vbox.remove_css_class("group-header");
                vbox.remove_css_class("group-pad");
                label.set_wrap(false);
                label.set_ellipsize(pango::EllipsizeMode::End);
                if let Some(t) = kind.strip_prefix("header:") {
                    vbox.add_css_class("group-header");
                    label.set_text(t);
                    label.set_halign(gtk::Align::Start);
                    label.set_xalign(0.0);
                } else {
                    vbox.add_css_class("group-pad");
                    label.set_text("");
                }
                return;
            }
            vbox.remove_css_class("group-header");
            vbox.remove_css_class("group-pad");
            wrap.set_visible(true);
            label.set_wrap(true);
            label.set_ellipsize(pango::EllipsizeMode::Middle);
            label.set_halign(gtk::Align::Center);
            fill_icon(&img, &info, size, li);
            set_name_label(&label, &info);
            vbox.set_tooltip_text(Some(&info.display_name()));
            if info.is_hidden() {
                vbox.add_css_class("hidden-file");
            } else {
                vbox.remove_css_class("hidden-file");
            }
        });
        self.grid.set_factory(Some(&f));
    }

    /// Controladores comunes a cada celda: menú contextual, arrastrar y soltar, clic central.
    fn attach_controllers(self: &Rc<Self>, widget: &gtk::Widget, li: &gtk::ListItem) {
        // Menú contextual.
        let g = gtk::GestureClick::new();
        g.set_button(3);
        let wb = Rc::downgrade(self);
        let wli = li.downgrade();
        g.connect_pressed(move |gesture, _, x, y| {
            let (Some(b), Some(li)) = (wb.upgrade(), wli.upgrade()) else { return };
            let pos = li.position();
            if b.model.is_fake(pos) {
                return;
            }
            if !b.selection.is_selected(pos) {
                b.selection.select_item(pos, true);
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Some(w) = gesture.widget() {
                b.show_context_menu(&w, x, y, true);
            }
        });
        widget.add_controller(g);

        // Clic central: abrir carpeta en una pestaña nueva.
        let g = gtk::GestureClick::new();
        g.set_button(2);
        let wb = Rc::downgrade(self);
        let wli = li.downgrade();
        g.connect_released(move |gesture, _, _, _| {
            let (Some(b), Some(li)) = (wb.upgrade(), wli.upgrade()) else { return };
            if let (Some(info), Some(ctx)) = (li.item().and_downcast::<gio::FileInfo>(), b.ctx.upgrade()) {
                if util::is_dir(&info) {
                    if let Some(f) = util::file_of(&info) {
                        ctx.open_tab(f.uri().as_str());
                    }
                }
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
        });
        widget.add_controller(g);

        // Arrastrar.
        let ds = gtk::DragSource::new();
        ds.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE);
        let wb = Rc::downgrade(self);
        let wli = li.downgrade();
        ds.connect_prepare(move |_, _, _| {
            let (b, li) = (wb.upgrade()?, wli.upgrade()?);
            let pos = li.position();
            if b.model.is_fake(pos) {
                return None;
            }
            if !b.selection.is_selected(pos) {
                b.selection.select_item(pos, true);
            }
            let files = b.selected_files();
            if files.is_empty() {
                return None;
            }
            let list = gdk::FileList::from_array(&files);
            Some(gdk::ContentProvider::for_value(&list.to_value()))
        });
        ds.connect_drag_begin(move |src, _| {
            if let Some(w) = src.widget() {
                let p = gtk::WidgetPaintable::new(Some(&w));
                src.set_icon(Some(&p), 0, 0);
            }
        });
        widget.add_controller(ds);

        // Soltar sobre una carpeta.
        let dt = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        let wb = Rc::downgrade(self);
        let wli = li.downgrade();
        dt.connect_drop(move |t, value, _, _| {
            let (Some(b), Some(li)) = (wb.upgrade(), wli.upgrade()) else { return false };
            let Some(ctx) = b.ctx.upgrade() else { return false };
            let Some(info) = li.item().and_downcast::<gio::FileInfo>() else { return false };
            if !util::is_real_dir(&info) {
                return false;
            }
            let Some(dest) = util::file_of(&info).and_then(|f| f.path()) else { return false };
            let Ok(list) = value.get::<gdk::FileList>() else { return false };
            let ctrl = t.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
            ops::drop_files(&ctx, list.files(), dest, ctrl);
            true
        });
        widget.add_controller(dt);
    }

    // ───────── selección ─────────

    pub fn select_all(&self) {
        self.selection.select_all();
    }

    pub fn invert_selection(&self) {
        let n = self.model.n_items();
        let cur = self.selection.selection();
        let inv = gtk::Bitset::new_empty();
        for i in 0..n {
            if !cur.contains(i) && !self.model.is_fake(i) {
                inv.add(i);
            }
        }
        let mask = gtk::Bitset::new_range(0, n);
        self.selection.set_selection(&inv, &mask);
    }

    pub fn select_matching(&self, pattern: &str) {
        let sel = gtk::Bitset::new_empty();
        for i in 0..self.model.n_items() {
            if let Some(info) = self.model.item(i).and_downcast::<gio::FileInfo>() {
                if crate::viewmodel::fake_kind(&info).is_none() && util::glob_match(pattern, &info.display_name()) {
                    sel.add(i);
                }
            }
        }
        let mask = gtk::Bitset::new_range(0, self.model.n_items());
        self.selection.set_selection(&sel, &mask);
    }

    fn activate_pos(self: &Rc<Self>, pos: u32) {
        let Some(ctx) = self.ctx.upgrade() else { return };
        if let Some(info) = self.model.item(pos).and_downcast::<gio::FileInfo>() {
            if crate::viewmodel::fake_kind(&info).is_some() {
                return;
            }
            if self.is_trash() {
                ctx.toast("Restaura el elemento para poder abrirlo");
                return;
            }
            ops::open_info(&ctx, &info);
        }
    }

    pub fn open_selected(self: &Rc<Self>) {
        let Some(ctx) = self.ctx.upgrade() else { return };
        let infos = self.selected_infos();
        if self.is_trash() {
            return;
        }
        let dirs: Vec<_> = infos.iter().filter(|i| util::is_dir(i)).collect();
        if infos.len() == 1 || dirs.len() != infos.len() {
            for i in &infos {
                ops::open_info(&ctx, i);
            }
        } else {
            for (n, i) in dirs.iter().enumerate() {
                if let Some(f) = util::file_of(i) {
                    if n == 0 {
                        self.navigate(f.uri().as_str(), true);
                    } else {
                        ctx.open_tab(f.uri().as_str());
                    }
                }
            }
        }
    }

    // ───────── menús contextuales ─────────

    pub fn show_context_menu(self: &Rc<Self>, widget: &gtk::Widget, x: f64, y: f64, on_item: bool) {
        let Some(ctx) = self.ctx.upgrade() else { return };
        let menu = if on_item {
            self.item_menu(&ctx)
        } else {
            self.background_menu()
        };
        let pop = gtk::PopoverMenu::from_model(Some(&crate::i18n::menu(menu.upcast_ref())));
        pop.set_parent(widget);
        pop.set_has_arrow(false);
        pop.set_halign(gtk::Align::Start);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        pop.popup();
    }

    fn item_menu(self: &Rc<Self>, ctx: &Rc<Ctx>) -> gio::Menu {
        let infos = self.selected_infos();
        let single = infos.len() == 1;
        let menu = gio::Menu::new();
        if self.is_trash() {
            let s = gio::Menu::new();
            s.append(Some("Restaurar"), Some("win.restore"));
            s.append(Some("Eliminar permanentemente"), Some("win.delete"));
            menu.append_section(None, &s);
            let s = gio::Menu::new();
            s.append(Some("Vaciar la papelera"), Some("win.empty-trash"));
            menu.append_section(None, &s);
            return menu;
        }
        let all_dirs = infos.iter().all(util::is_dir);
        let first_ct = infos
            .first()
            .and_then(|i| i.content_type())
            .map(|c| c.to_string());

        // Abrir.
        let s = gio::Menu::new();
        s.append(Some("Abrir"), Some("win.open"));
        if let (Some(ct), true) = (&first_ct, !all_dirs) {
            let apps: Vec<gio::AppInfo> = gio::AppInfo::recommended_for_type(ct)
                .into_iter()
                .filter(|a| a.should_show())
                .collect();
            let sub = gio::Menu::new();
            if !apps.is_empty() {
                let sec = gio::Menu::new();
                for (i, a) in apps.iter().enumerate() {
                    sec.append_item(&mi_int(&a.name(), "win.open-with", i as i32));
                }
                sub.append_section(None, &sec);
            }
            let sec = gio::Menu::new();
            sec.append(Some("Otra aplicación…"), Some("win.open-with-dialog"));
            sec.append(Some("Cambiar aplicación predeterminada…"), Some("win.set-default-app"));
            sub.append_section(None, &sec);
            *ctx.open_with.borrow_mut() = apps;
            s.append_submenu(Some("Abrir con"), &sub);
        }
        if single && all_dirs {
            s.append(Some("Abrir en una pestaña nueva"), Some("win.open-new-tab"));
            s.append(Some("Abrir en una ventana nueva"), Some("win.open-new-window"));
            s.append(Some("Abrir terminal aquí"), Some("win.terminal"));
        }
        if self.is_searching() || self.uri().starts_with("recent:") {
            s.append(Some("Mostrar en la carpeta contenedora"), Some("win.show-containing"));
        }
        menu.append_section(None, &s);

        // Portapapeles.
        let s = gio::Menu::new();
        s.append(Some("Cortar"), Some("win.cut"));
        s.append(Some("Copiar"), Some("win.copy"));
        s.append(Some("Duplicar"), Some("win.duplicate"));
        menu.append_section(None, &s);

        // Organizar.
        let s = gio::Menu::new();
        if single {
            s.append(Some("Renombrar…"), Some("win.rename"));
        } else {
            s.append(Some("Renombrar en lote…"), Some("win.batch-rename"));
        }
        s.append_submenu(Some("Etiquetas"), &crate::window::tags_menu());
        s.append(Some("Mover a…"), Some("win.move-to"));
        s.append(Some("Copiar a…"), Some("win.copy-to"));
        menu.append_section(None, &s);

        // Archivos comprimidos.
        let s = gio::Menu::new();
        s.append(Some("Comprimir…"), Some("win.compress"));
        if single && util::is_archive_name(&infos[0].display_name()) {
            if self.archive_ctx().is_none() {
                s.append(Some("Extraer aquí"), Some("win.extract-here"));
            }
            s.append(Some("Extraer en…"), Some("win.extract-to"));
        }
        menu.append_section(None, &s);

        // Marcadores, scripts y extensiones.
        let s = gio::Menu::new();
        if single && all_dirs {
            s.append(Some("Añadir a marcadores"), Some("win.bookmark-selected"));
        }
        let scripts = ext::scripts();
        if !scripts.is_empty() {
            s.append_submenu(Some("Scripts"), &scripts_menu(&scripts));
        }
        let loaded = ext::loaded();
        let cts: Vec<String> = infos
            .iter()
            .map(|i| i.content_type().map(|c| c.to_string()).unwrap_or_default())
            .collect();
        let ext_menu = gio::Menu::new();
        for (i, e) in loaded.actions.iter().enumerate() {
            if ext::matches_mime(e, &cts) {
                ext_menu.append_item(&mi_int(&e.name, "win.ext-action", i as i32));
            }
        }
        if ext_menu.n_items() > 0 {
            s.append_submenu(Some("Extensiones"), &ext_menu);
        }
        if s.n_items() > 0 {
            menu.append_section(None, &s);
        }

        // Papelera.
        let s = gio::Menu::new();
        s.append(Some("Mover a la papelera"), Some("win.trash"));
        s.append(Some("Eliminar permanentemente…"), Some("win.delete"));
        menu.append_section(None, &s);

        let s = gio::Menu::new();
        s.append(Some("Propiedades"), Some("win.properties"));
        menu.append_section(None, &s);
        menu
    }

    fn background_menu(self: &Rc<Self>) -> gio::Menu {
        let menu = gio::Menu::new();
        if self.is_trash() {
            let s = gio::Menu::new();
            s.append(Some("Vaciar la papelera"), Some("win.empty-trash"));
            s.append(Some("Seleccionar todo"), Some("win.select-all"));
            menu.append_section(None, &s);
            return menu;
        }
        let writable = self.writable_dir().is_some();
        if writable {
            let s = gio::Menu::new();
            s.append(Some("Nueva carpeta"), Some("win.new-folder"));
            let tm = gio::Menu::new();
            tm.append_item(&mi_str("Documento de texto vacío", "win.new-doc", ""));
            if let Some(td) = glib::user_special_dir(glib::UserDirectory::Templates) {
                if let Ok(rd) = std::fs::read_dir(td) {
                    let mut files: Vec<_> = rd.flatten().filter(|e| e.path().is_file()).collect();
                    files.sort_by_key(|e| e.file_name());
                    for e in files.iter().take(30) {
                        let n = e.file_name().to_string_lossy().to_string();
                        tm.append_item(&mi_str(&n, "win.new-doc", &e.path().to_string_lossy()));
                    }
                }
            }
            s.append_submenu(Some("Nuevo documento"), &tm);
            menu.append_section(None, &s);
            let s = gio::Menu::new();
            s.append(Some("Pegar"), Some("win.paste"));
            s.append(Some("Seleccionar todo"), Some("win.select-all"));
            menu.append_section(None, &s);
            let s = gio::Menu::new();
            s.append(Some("Abrir terminal aquí"), Some("win.terminal"));
            s.append(Some("Añadir esta carpeta a marcadores"), Some("win.bookmark-add"));
            let scripts = ext::scripts();
            if !scripts.is_empty() {
                s.append_submenu(Some("Scripts"), &scripts_menu(&scripts));
            }
            menu.append_section(None, &s);
        } else {
            let s = gio::Menu::new();
            s.append(Some("Seleccionar todo"), Some("win.select-all"));
            menu.append_section(None, &s);
        }
        let s = gio::Menu::new();
        s.append(Some("Mostrar archivos ocultos"), Some("win.show-hidden"));
        menu.append_section(None, &s);
        if writable {
            let s = gio::Menu::new();
            s.append(Some("Propiedades"), Some("win.properties"));
            menu.append_section(None, &s);
        }
        menu
    }

    // ───────── barra de ruta ─────────

    pub fn update_pathbar(self: &Rc<Self>) {
        let uri = self.uri();
        if *self.pathbar_uri.borrow() == uri && self.pathbar.first_child().is_some() {
            return;
        }
        *self.pathbar_uri.borrow_mut() = uri.clone();
        while let Some(c) = self.pathbar.first_child() {
            self.pathbar.remove(&c);
        }
        let special = |icon: &str, label: &str| {
            let b = Self::path_button(icon, label);
            self.pathbar.append(&b);
        };
        if uri.starts_with("recent:") {
            special("document-open-recent-symbolic", "Recientes");
            return;
        }
        if uri.starts_with("trash:") {
            special("user-trash-symbolic", "Papelera");
            return;
        }
        if uri.starts_with("network:") {
            special("network-workgroup-symbolic", "Red");
            return;
        }
        let home = util::home_dir();
        let arch = self.archive_ctx();
        let mut chain = vec![];
        let mut f = Some(gio::File::for_uri(&uri));
        while let Some(cur) = f {
            let is_home = cur.path().as_deref() == Some(home.as_path());
            let is_arch_root = arch.as_ref().is_some_and(|(r, _)| cur.path().as_deref() == Some(r.as_path()));
            chain.push(cur.clone());
            if is_home || is_arch_root {
                break;
            }
            f = cur.parent();
        }
        chain.reverse();
        for (i, cur) in chain.iter().enumerate() {
            if i > 0 {
                let sep = gtk::Label::new(Some("›"));
                sep.add_css_class("path-sep");
                self.pathbar.append(&sep);
            }
            let is_home = cur.path().as_deref() == Some(home.as_path());
            let is_arch_root = arch.as_ref().is_some_and(|(r, _)| cur.path().as_deref() == Some(r.as_path()));
            let (icon, label) = if is_arch_root {
                ("package-x-generic-symbolic", arch.as_ref().map(|(_, a)| util::base_name(a)).unwrap_or_default())
            } else if is_home {
                ("user-home-symbolic", glib::user_name().to_string_lossy().to_string())
            } else if cur.parent().is_none() {
                (
                    "drive-harddisk-symbolic",
                    if cur.uri_scheme().as_deref() == Some("file") {
                        "Equipo".to_string()
                    } else {
                        cur.parse_name().to_string()
                    },
                )
            } else {
                (
                    "folder-symbolic",
                    cur.basename().map(|b| b.to_string_lossy().to_string()).unwrap_or_default(),
                )
            };
            let btn = Self::path_button(icon, &label);
            let target = cur.uri().to_string();
            let wb = Rc::downgrade(self);
            btn.connect_clicked(move |_| {
                if let Some(b) = wb.upgrade() {
                    b.navigate(&target, true);
                }
            });
            if i + 1 == chain.len() {
                btn.add_css_class("current");
            }
            self.pathbar.append(&btn);
        }
        let sc = self.pathscroll.clone();
        glib::idle_add_local_once(move || {
            let adj = sc.hadjustment();
            adj.set_value(adj.upper());
        });
    }

    fn path_button(icon: &str, label: &str) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("flat");
        b.add_css_class("path-button");
        let bx = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        bx.append(&gtk::Image::from_icon_name(icon));
        bx.append(&gtk::Label::new(Some(label)));
        b.set_child(Some(&bx));
        b
    }

    // ───────── búsqueda ─────────

    /// Muestra la barra de filtros de búsqueda sin mover el foco.
    pub fn open_search_bar(self: &Rc<Self>) {
        self.search_box.set_visible(true);
    }

    pub fn show_search(self: &Rc<Self>, initial: Option<&str>) {
        let was_visible = self.search_box.is_visible();
        self.search_box.set_visible(true);
        if let Some(t) = initial {
            // Escribir desde la vista: se añade al texto ya existente, sin seleccionarlo.
            let cur = if was_visible { self.search_entry.text().to_string() } else { String::new() };
            self.search_entry.set_text(&format!("{cur}{t}"));
        }
        if let Some(c) = self.ctx.upgrade() {
            c.refresh_chrome();
            c.focus_search();
            let e = c.top_search_entry();
            glib::idle_add_local_once(move || e.set_position(-1));
        }
    }

    pub fn hide_search(self: &Rc<Self>) {
        let was = self.is_searching();
        self.search_box.set_visible(false);
        self.search_gen.set(self.search_gen.get() + 1);
        {
            let mut st = self.st.borrow_mut();
            if let Some(c) = st.search_cancel.take() {
                c.store(true, Ordering::Relaxed);
            }
            st.searching = false;
        }
        self.search_entry.set_text("");
        self.kind_dd.set_selected(0);
        if was {
            self.loaded_uri.borrow_mut().clear();
            self.monitored_uri.borrow_mut().clear();
            self.reload();
        } else if let Some(c) = self.ctx.upgrade() {
            c.refresh_chrome();
        }
        match self.stack.visible_child_name().as_deref() {
            Some("list") => {
                self.list.grab_focus();
            }
            _ => {
                self.grid.grab_focus();
            }
        }
    }

    pub fn focus_view(&self) {
        match self.stack.visible_child_name().as_deref() {
            Some("list") => {
                self.list.grab_focus();
            }
            Some("grid") => {
                self.grid.grab_focus();
            }
            _ => {}
        }
    }

    pub fn search_visible(&self) -> bool {
        self.search_box.is_visible()
    }

    fn schedule_search(self: &Rc<Self>) {
        if let Some(id) = self.search_timer.borrow_mut().take() {
            id.remove();
        }
        let wb = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(Duration::from_millis(280), move || {
            if let Some(b) = wb.upgrade() {
                b.search_timer.borrow_mut().take();
                b.run_search();
            }
        });
        *self.search_timer.borrow_mut() = Some(id);
    }

    fn run_search(self: &Rc<Self>) {
        let q = self.search_entry.text().to_string();
        let kind = self.kind_dd.selected();
        let terms: Vec<String> = q
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .collect();
        if terms.is_empty() && kind == 0 {
            if self.is_searching() {
                {
                    let mut st = self.st.borrow_mut();
                    if let Some(c) = st.search_cancel.take() {
                        c.store(true, Ordering::Relaxed);
                    }
                    st.searching = false;
                }
                self.search_gen.set(self.search_gen.get() + 1);
                self.loaded_uri.borrow_mut().clear();
                self.monitored_uri.borrow_mut().clear();
                self.reload();
            } else {
                self.restore_all();
            }
            return;
        }
        let gen = self.search_gen.get() + 1;
        self.search_gen.set(gen);

        // Ubicaciones virtuales: se filtra la lista cargada.
        if self.is_virtual() {
            self.filter_loaded(&terms, kind);
            return;
        }

        let cfg = config::get();
        let origin = self.dir_file();
        let Some(root) = origin.path() else {
            self.filter_loaded(&terms, kind);
            return;
        };
        let scope = self.scope_dd.selected();
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut st = self.st.borrow_mut();
            if let Some(c) = st.search_cancel.replace(cancel.clone()) {
                c.store(true, Ordering::Relaxed);
            }
            st.searching = true;
        }
        self.gen.set(self.gen.get() + 1);
        *self.monitor.borrow_mut() = None;
        self.monitored_uri.borrow_mut().clear();
        self.loaded_uri.borrow_mut().clear();
        self.search_capped.set(false);
        self.store.remove_all();
        self.update_view_page();
        self.empty.set_title("Buscando…");
        self.empty.set_description(None);
        if let Some(c) = self.ctx.upgrade() {
            c.refresh_chrome();
        }

        let (tx, rx) = async_channel::unbounded::<SearchMsg>();
        let hidden = cfg.show_hidden;
        let terms2 = terms.clone();
        let cancel2 = cancel.clone();
        std::thread::spawn(move || {
            if scope == 2 {
                search_indexed(&terms2, kind, hidden, tx, cancel2);
            } else {
                search_walk(root, terms2, kind, scope == 0, hidden, tx, cancel2);
            }
        });
        let me = self.clone();
        glib::spawn_future_local(async move {
            let mut all: Vec<gio::FileInfo> = vec![];
            while let Ok(msg) = rx.recv().await {
                if me.search_gen.get() != gen {
                    return;
                }
                match msg {
                    SearchMsg::Batch(paths) => {
                        let mut new = vec![];
                        for p in paths {
                            let f = gio::File::for_path(&p);
                            if let Ok(info) =
                                f.query_info(util::ATTRS, gio::FileQueryInfoFlags::NONE, NOCANCEL)
                            {
                                info.set_attribute_object("standard::file", &f);
                                new.push(info);
                            }
                        }
                        me.store.extend_from_slice(&new);
                        all.extend(new);
                        me.update_view_page();
                        me.update_status();
                    }
                    SearchMsg::Capped => {
                        me.search_capped.set(true);
                    }
                    SearchMsg::Missing => {
                        if let Some(c) = me.ctx.upgrade() {
                            c.toast("LocalSearch no está instalado: se usa la búsqueda normal");
                        }
                        me.scope_dd.set_selected(0);
                        return;
                    }
                    SearchMsg::Done => break,
                }
            }
            if me.search_gen.get() != gen {
                return;
            }
            let cfg = config::get();
            sort_items(&mut all, &cfg);
            let n = me.store.n_items();
            me.store.splice(0, n, &all);
            me.st.borrow_mut().all = all;
            me.update_view_page();
            me.empty.set_title("Sin resultados");
            me.update_status();
        });
    }

    fn filter_loaded(self: &Rc<Self>, terms: &[String], kind: u32) {
        self.st.borrow_mut().searching = false;
        let all = self.st.borrow().all.clone();
        let items: Vec<gio::FileInfo> = all
            .into_iter()
            .filter(|i| {
                let name = i.display_name().to_lowercase();
                terms.iter().all(|t| name.contains(t.as_str())) && kind_matches(i, kind)
            })
            .collect();
        let n = self.store.n_items();
        self.store.splice(0, n, &items);
        self.update_view_page();
        self.update_status();
    }

    fn restore_all(&self) {
        let all = self.st.borrow().all.clone();
        if self.store.n_items() as usize != all.len() {
            let n = self.store.n_items();
            self.store.splice(0, n, &all);
            self.update_view_page();
            self.update_status();
        }
    }

    pub fn show_in_containing_folder(self: &Rc<Self>) {
        let infos = self.selected_infos();
        let Some(f) = infos.first().and_then(util::file_of) else { return };
        let Some(ctx) = self.ctx.upgrade() else { return };
        if let Some(parent) = f.parent() {
            ctx.open_tab(parent.uri().as_str());
            if let Some(b) = ctx.cur() {
                if let Some(n) = f.basename() {
                    b.select_after_load(&n.to_string_lossy());
                }
            }
        }
    }
}

enum SearchMsg {
    Batch(Vec<PathBuf>),
    Capped,
    Missing,
    Done,
}

fn kind_matches(info: &gio::FileInfo, kind: u32) -> bool {
    use util::Category::*;
    let is_dir = util::is_dir(info);
    let cat = util::category_of_name(&info.display_name());
    match kind {
        0 => true,
        1 => !is_dir && cat == Documents,
        2 => !is_dir && cat == Images,
        3 => !is_dir && cat == Video,
        4 => !is_dir && cat == Audio,
        5 => !is_dir && cat == Archives,
        6 => is_dir,
        _ => true,
    }
}

fn kind_ok(name: &str, is_dir: bool, kind: u32) -> bool {
    use util::Category::*;
    let cat = util::category_of_name(name);
    match kind {
        0 => true,
        1 => !is_dir && cat == Documents,
        2 => !is_dir && cat == Images,
        3 => !is_dir && cat == Video,
        4 => !is_dir && cat == Audio,
        5 => !is_dir && cat == Archives,
        6 => is_dir,
        _ => true,
    }
}

fn search_walk(
    root: PathBuf,
    terms: Vec<String>,
    kind: u32,
    recursive: bool,
    hidden: bool,
    tx: async_channel::Sender<SearchMsg>,
    cancel: Arc<AtomicBool>,
) {
    let mut queue = VecDeque::new();
    queue.push_back(root);
    let mut batch = vec![];
    let mut count = 0usize;
    'outer: while let Some(dir) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !hidden && name.starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            let is_dir = ft.is_dir();
            let lname = name.to_lowercase();
            if terms.iter().all(|t| lname.contains(t.as_str())) && kind_ok(&name, is_dir, kind) {
                batch.push(e.path());
                count += 1;
            }
            if is_dir && recursive {
                queue.push_back(e.path());
            }
            if batch.len() >= 40
                && tx.send_blocking(SearchMsg::Batch(std::mem::take(&mut batch))).is_err() {
                    return;
                }
            if count >= 5000 {
                let _ = tx.send_blocking(SearchMsg::Capped);
                break 'outer;
            }
        }
    }
    if !batch.is_empty() {
        let _ = tx.send_blocking(SearchMsg::Batch(batch));
    }
    let _ = tx.send_blocking(SearchMsg::Done);
}

fn search_indexed(
    terms: &[String],
    kind: u32,
    hidden: bool,
    tx: async_channel::Sender<SearchMsg>,
    cancel: Arc<AtomicBool>,
) {
    let bin = ["localsearch", "tracker3"].into_iter().find(|b| util::which(b).is_some());
    let Some(bin) = bin else {
        let _ = tx.send_blocking(SearchMsg::Missing);
        return;
    };
    if terms.is_empty() {
        let _ = tx.send_blocking(SearchMsg::Done);
        return;
    }
    let out = std::process::Command::new(bin)
        .args(["search", "--files", "--limit=400"])
        .args(terms)
        .output();
    let Ok(out) = out else {
        let _ = tx.send_blocking(SearchMsg::Missing);
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut paths = vec![];
    for line in text.lines() {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        if let Some(i) = line.find("file://") {
            let uri = line[i..].trim();
            if let Some(p) = gio::File::for_uri(uri).path() {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                if (!hidden && name.starts_with('.')) || !kind_ok(&name, p.is_dir(), kind) {
                    continue;
                }
                paths.push(p);
            }
        }
    }
    if !paths.is_empty() {
        let _ = tx.send_blocking(SearchMsg::Batch(paths));
    }
    let _ = tx.send_blocking(SearchMsg::Done);
}
