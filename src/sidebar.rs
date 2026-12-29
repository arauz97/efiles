//! Barra lateral estilo Finder: Favoritos, Marcadores, Ubicaciones (volúmenes, red, papelera).
use crate::{bookmarks, ops, util, window::Ctx};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

#[derive(Clone)]
enum Kind {
    Place(String),
    Bookmark(String),
    Mount(gio::Mount),
    Volume(gio::Volume),
    Trash,
    Connect,
}

pub struct Sidebar {
    ctx: Weak<Ctx>,
    pub widget: gtk::ScrolledWindow,
    list: gtk::ListBox,
    rows: RefCell<Vec<(gtk::ListBoxRow, Kind)>>,
    current: RefCell<String>,
    pending: Cell<bool>,
    suppress: Cell<bool>,
    _monitors: RefCell<Vec<gio::FileMonitor>>,
    /// El monitor de volúmenes es un singleton de referencia débil: si no se conserva, se destruye
    /// y deja de avisar de los dispositivos que se conectan.
    _vm: gio::VolumeMonitor,
}

fn same(a: &str, b: &str) -> bool {
    a == b || gio::File::for_uri(a).equal(&gio::File::for_uri(b))
}

impl Sidebar {
    pub fn new(ctx: &Rc<Ctx>) -> Rc<Sidebar> {
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.set_activate_on_single_click(true);
        let widget = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        let sb = Rc::new(Sidebar {
            ctx: Rc::downgrade(ctx),
            widget,
            list,
            rows: RefCell::new(vec![]),
            current: RefCell::new(String::new()),
            pending: Cell::new(false),
            suppress: Cell::new(false),
            _monitors: RefCell::new(vec![]),
            _vm: gio::VolumeMonitor::get(),
        });

        let wsb = Rc::downgrade(&sb);
        sb.list.connect_row_activated(move |_, row| {
            if let Some(sb) = wsb.upgrade() {
                sb.activate(row);
            }
        });

        let vm = sb._vm.clone();
        for sig in ["mount-added", "mount-removed", "mount-changed"] {
            let wsb = Rc::downgrade(&sb);
            vm.connect_local(sig, false, move |_| {
                if let Some(s) = wsb.upgrade() {
                    s.schedule_rebuild();
                }
                None
            });
        }
        for sig in ["volume-added", "volume-removed", "volume-changed"] {
            let wsb = Rc::downgrade(&sb);
            vm.connect_local(sig, false, move |_| {
                if let Some(s) = wsb.upgrade() {
                    s.schedule_rebuild();
                }
                None
            });
        }
        // Cambios en el fichero de marcadores (también desde otras aplicaciones).
        let bf = gio::File::for_path(bookmarks::file());
        if let Some(d) = bf.parent() {
            let _ = std::fs::create_dir_all(d.path().unwrap_or_default());
        }
        if let Ok(m) = bf.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
            let wsb = Rc::downgrade(&sb);
            m.connect_changed(move |_, _, _, _| {
                if let Some(s) = wsb.upgrade() {
                    s.schedule_rebuild();
                }
            });
            sb._monitors.borrow_mut().push(m);
        }
        sb.rebuild();
        sb
    }

    fn schedule_rebuild(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }
        let wsb = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            if let Some(s) = wsb.upgrade() {
                s.pending.set(false);
                s.rebuild();
            }
        });
    }

    fn header(&self, text: &str) {
        let l = gtk::Label::new(Some(text));
        l.add_css_class("sb-header");
        l.set_xalign(0.0);
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&l));
        row.set_selectable(false);
        row.set_activatable(false);
        self.list.append(&row);
    }

    fn add_row(
        self: &Rc<Self>,
        icon: &str,
        label: &str,
        kind: Kind,
        drop_dest: Option<PathBuf>,
        eject: Option<gio::Mount>,
    ) {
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
        if let Some(m) = eject {
            let b = gtk::Button::from_icon_name("media-eject-symbolic");
            b.add_css_class("flat");
            b.add_css_class("circular");
            b.add_css_class("eject-btn");
            b.set_tooltip_text(Some(if m.can_eject() { "Expulsar" } else { "Desmontar" }));
            b.set_valign(gtk::Align::Center);
            let wsb = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(s) = wsb.upgrade() {
                    s.unmount(m.clone());
                }
            });
            bx.append(&b);
        }
        let row = gtk::ListBoxRow::new();
        row.add_css_class("sb-row");
        row.set_child(Some(&bx));
        self.list.append(&row);
        match &kind {
            Kind::Mount(m) => util::fs_usage_tooltip(&m.default_location(), &row, label),
            Kind::Place(u) if u == "file:///" => util::fs_usage_tooltip(&gio::File::for_uri(u), &row, label),
            _ => {}
        }

        // Menú contextual.
        let g = gtk::GestureClick::new();
        g.set_button(3);
        let wsb = Rc::downgrade(self);
        let k2 = kind.clone();
        let wrow = row.downgrade();
        g.connect_pressed(move |gesture, _, x, y| {
            if let (Some(s), Some(r)) = (wsb.upgrade(), wrow.upgrade()) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                s.context_menu(&r, &k2, x, y);
            }
        });
        row.add_controller(g);

        // Soltar archivos sobre un lugar de la barra lateral.
        if let Some(dest) = drop_dest {
            let dt = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
            let wsb = Rc::downgrade(self);
            dt.connect_drop(move |t, value, _, _| {
                let Some(s) = wsb.upgrade() else { return false };
                let Some(ctx) = s.ctx.upgrade() else { return false };
                let Ok(list) = value.get::<gdk::FileList>() else { return false };
                let ctrl = t.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
                ops::drop_files(&ctx, list.files(), dest.clone(), ctrl);
                true
            });
            row.add_controller(dt);
        }
        self.rows.borrow_mut().push((row, kind));
    }

    pub fn rebuild(self: &Rc<Self>) {
        self.suppress.set(true);
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        self.rows.borrow_mut().clear();
        let home = util::home_dir();

        // Favoritos
        self.header("Favoritos");
        self.add_row("document-open-recent-symbolic", "Recientes", Kind::Place("recent:///".into()), None, None);
        let hu = gio::File::for_path(&home).uri().to_string();
        self.add_row("user-home-symbolic", &glib::user_name().to_string_lossy(), Kind::Place(hu), Some(home.clone()), None);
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
                    let uri = gio::File::for_path(&p).uri().to_string();
                    self.add_row(icon, name, Kind::Place(uri), Some(p), None);
                }
            }
        }

        // Marcadores
        let marks = bookmarks::load();
        if !marks.is_empty() {
            self.header("Marcadores");
            for (uri, label) in marks {
                let f = gio::File::for_uri(&uri);
                let name = label.unwrap_or_else(|| {
                    f.basename()
                        .map(|b| b.to_string_lossy().to_string())
                        .unwrap_or_else(|| f.parse_name().to_string())
                });
                let local = f.path().filter(|p| p.is_dir());
                self.add_row("folder-symbolic", &name, Kind::Bookmark(uri), local, None);
            }
        }

        // Ubicaciones
        self.header("Ubicaciones");
        self.add_row("drive-harddisk-symbolic", "Equipo", Kind::Place("file:///".into()), None, None);
        let vm = gio::VolumeMonitor::get();
        let mut shown_mount_roots: Vec<String> = vec![];
        for m in vm.mounts() {
            if m.is_shadowed() {
                continue;
            }
            let root = m.default_location();
            let uri = root.uri().to_string();
            if root.path().as_deref() == Some(std::path::Path::new("/")) {
                continue;
            }
            shown_mount_roots.push(uri.clone());
            let icon = m
                .symbolic_icon()
                .to_string()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "drive-harddisk-symbolic".into());
            let eject = (m.can_eject() || m.can_unmount()).then(|| m.clone());
            self.add_row(&icon_name(&icon), &m.name(), Kind::Mount(m.clone()), root.path(), eject);
        }
        for v in vm.volumes() {
            if v.get_mount().is_some() || !v.can_mount() {
                continue;
            }
            let icon = v
                .symbolic_icon()
                .to_string()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "drive-removable-media-symbolic".into());
            self.add_row(&icon_name(&icon), &v.name(), Kind::Volume(v.clone()), None, None);
        }
        self.add_row("network-workgroup-symbolic", "Red", Kind::Place("network:///".into()), None, None);
        self.add_row("user-trash-symbolic", "Papelera", Kind::Trash, None, None);
        self.add_row("network-server-symbolic", "Conectar con servidor…", Kind::Connect, None, None);

        self.suppress.set(false);
        let cur = self.current.borrow().clone();
        self.select_uri(&cur);
    }

    pub fn select_uri(&self, uri: &str) {
        *self.current.borrow_mut() = uri.to_string();
        self.suppress.set(true);
        let mut found = None;
        for (row, kind) in self.rows.borrow().iter() {
            let u = match kind {
                Kind::Place(u) | Kind::Bookmark(u) => Some(u.clone()),
                Kind::Mount(m) => Some(m.default_location().uri().to_string()),
                Kind::Trash => Some("trash:///".to_string()),
                _ => None,
            };
            if let Some(u) = u {
                if !uri.is_empty() && same(&u, uri) {
                    found = Some(row.clone());
                    break;
                }
            }
        }
        match found {
            Some(r) => self.list.select_row(Some(&r)),
            None => self.list.unselect_all(),
        }
        self.suppress.set(false);
    }

    fn kind_of(&self, row: &gtk::ListBoxRow) -> Option<Kind> {
        self.rows.borrow().iter().find(|(r, _)| r == row).map(|(_, k)| k.clone())
    }

    fn activate(self: &Rc<Self>, row: &gtk::ListBoxRow) {
        if self.suppress.get() {
            return;
        }
        let Some(ctx) = self.ctx.upgrade() else { return };
        match self.kind_of(row) {
            Some(Kind::Place(u)) | Some(Kind::Bookmark(u)) => {
                ctx.navigate(&u);
                ctx.focus_view();
            }
            Some(Kind::Trash) => {
                ctx.navigate("trash:///");
                ctx.focus_view();
            }
            Some(Kind::Mount(m)) => {
                ctx.navigate(m.default_location().uri().as_str());
                ctx.focus_view();
            }
            Some(Kind::Volume(v)) => self.mount_volume(v),
            Some(Kind::Connect) => {
                let cur = ctx.cur().map(|b| b.uri()).unwrap_or_default();
                ctx.connect_server_dialog();
                let _ = cur;
                // Se restaura la selección anterior.
                let c = self.current.borrow().clone();
                self.select_uri(&c);
            }
            None => {}
        }
    }

    fn mount_volume(self: &Rc<Self>, v: gio::Volume) {
        let Some(ctx) = self.ctx.upgrade() else { return };
        let op = gtk::MountOperation::new(Some(&ctx.window));
        glib::spawn_future_local(async move {
            match v.mount_future(gio::MountMountFlags::NONE, Some(&op)).await {
                Ok(()) => {
                    if let Some(m) = v.get_mount() {
                        ctx.navigate(m.default_location().uri().as_str());
                    }
                }
                Err(e) => ctx.toast(&format!("No se pudo montar: {}", e.message())),
            }
        });
    }

    fn unmount(self: &Rc<Self>, m: gio::Mount) {
        let Some(ctx) = self.ctx.upgrade() else { return };
        let op = gtk::MountOperation::new(Some(&ctx.window));
        glib::spawn_future_local(async move {
            let name = m.name();
            let r = if m.can_eject() {
                m.eject_with_operation_future(gio::MountUnmountFlags::NONE, Some(&op)).await
            } else {
                m.unmount_with_operation_future(gio::MountUnmountFlags::NONE, Some(&op)).await
            };
            match r {
                Ok(()) => ctx.toast(&format!("«{name}» se puede retirar con seguridad")),
                Err(e) => ctx.toast(&format!("No se pudo expulsar «{name}»: {}", e.message())),
            }
        });
    }

    fn context_menu(self: &Rc<Self>, row: &gtk::ListBoxRow, kind: &Kind, x: f64, y: f64) {
        let Some(ctx) = self.ctx.upgrade() else { return };
        let mut items: Vec<(&str, Box<dyn Fn()>)> = vec![];
        let uri_of = |k: &Kind| match k {
            Kind::Place(u) | Kind::Bookmark(u) => Some(u.clone()),
            Kind::Mount(m) => Some(m.default_location().uri().to_string()),
            _ => None,
        };
        if let Some(u) = uri_of(kind) {
            let c = ctx.clone();
            let u2 = u.clone();
            items.push(("Abrir en una pestaña nueva", Box::new(move || c.open_tab(&u2))));
            let c = ctx.clone();
            let u2 = u.clone();
            items.push(("Abrir en una ventana nueva", Box::new(move || c.open_window(&u2))));
        }
        match kind {
            Kind::Bookmark(u) => {
                let c = ctx.clone();
                let u2 = u.clone();
                items.push((
                    "Renombrar marcador…",
                    Box::new(move || {
                        let cur = bookmarks::load()
                            .into_iter()
                            .find(|(x, _)| *x == u2)
                            .and_then(|(_, l)| l)
                            .unwrap_or_else(|| {
                                gio::File::for_uri(&u2)
                                    .basename()
                                    .map(|b| b.to_string_lossy().to_string())
                                    .unwrap_or_default()
                            });
                        let u3 = u2.clone();
                        crate::dialogs::ask_text(c.window.upcast_ref(), "Renombrar marcador", "", &cur, "Renombrar", false, move |t| {
                            bookmarks::rename(&u3, t.trim());
                        });
                    }),
                ));
                let u2 = u.clone();
                items.push(("Quitar de marcadores", Box::new(move || bookmarks::remove(&u2))));
            }
            Kind::Place(u) if u.starts_with("file:") && u != "file:///" => {
                let u2 = u.clone();
                let sb = Rc::downgrade(self);
                items.push((
                    "Añadir a marcadores",
                    Box::new(move || {
                        bookmarks::add(&u2, None);
                        if let Some(s) = sb.upgrade() {
                            s.schedule_rebuild();
                        }
                    }),
                ));
            }
            Kind::Trash => {
                let c = ctx.clone();
                items.push(("Vaciar la papelera", Box::new(move || ops::empty_trash(&c))));
            }
            Kind::Mount(m) => {
                let sb = Rc::downgrade(self);
                let m2 = m.clone();
                if m.can_eject() || m.can_unmount() {
                    items.push((
                        if m.can_eject() { "Expulsar" } else { "Desmontar" },
                        Box::new(move || {
                            if let Some(s) = sb.upgrade() {
                                s.unmount(m2.clone());
                            }
                        }),
                    ));
                }
                let u = m.default_location().uri().to_string();
                let sb = Rc::downgrade(self);
                items.push((
                    "Añadir a marcadores",
                    Box::new(move || {
                        bookmarks::add(&u, None);
                        if let Some(s) = sb.upgrade() {
                            s.schedule_rebuild();
                        }
                    }),
                ));
            }
            _ => {}
        }
        if items.is_empty() {
            return;
        }
        let pop = gtk::Popover::new();
        pop.set_has_arrow(false);
        pop.set_parent(row);
        pop.set_halign(gtk::Align::Start);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for (label, f) in items {
            let b = gtk::Button::with_label(label);
            b.add_css_class("flat");
            if let Some(l) = b.child().and_downcast::<gtk::Label>() {
                l.set_xalign(0.0);
            }
            let p = pop.clone();
            b.connect_clicked(move |_| {
                p.popdown();
                f();
            });
            bx.append(&b);
        }
        pop.set_child(Some(&bx));
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        pop.popup();
    }
}

/// Convierte la representación de un GIcon en un nombre de icono utilizable.
fn icon_name(s: &str) -> String {
    // GThemedIcon se serializa como ". GThemedIcon nombre1 nombre2 ..."
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() >= 3 && parts[1] == "GThemedIcon" {
        return parts[2].to_string();
    }
    "drive-harddisk-symbolic".into()
}
