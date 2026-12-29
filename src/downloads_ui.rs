//! Interfaz del gestor de descargas: la pestaña «Descargas», el diálogo de nueva descarga, las
//! opciones avanzadas de cada una, los ajustes y los avisos de descarga terminada.
use crate::compat::RowExt;
use crate::download::{self, Item, Request, State};
use crate::util;
use crate::window::Ctx;
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

// ───────────────────────── avisos globales ─────────────────────────

thread_local! {
    static SEEN: RefCell<HashMap<u64, State>> = RefCell::new(HashMap::new());
    static NEW_DIALOG: RefCell<Option<glib::WeakRef<adw::Window>>> = const { RefCell::new(None) };
    static STARTED: Cell<bool> = const { Cell::new(false) };
    static HOLD: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
}

/// Resumen para el botón de la barra: (descargas activas o en cola, velocidad total).
pub fn summary() -> (usize, f64) {
    let s = download::mgr().snapshot();
    let n = s.iter().filter(|i| matches!(i.state, State::Active | State::Queued)).count();
    (n, s.iter().filter(|i| i.state == State::Active).map(|i| i.speed).sum())
}

/// Arranca (una sola vez por proceso) el vigilante que avisa cuando una descarga termina o falla.
pub fn start_watcher(app: &adw::Application) {
    if STARTED.with(|s| s.replace(true)) {
        return;
    }
    // Las que ya estaban terminadas al arrancar no se anuncian.
    SEEN.with(|m| {
        for i in download::mgr().snapshot() {
            m.borrow_mut().insert(i.id, i.state);
        }
    });
    let app = app.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(800), move || {
        // Mientras haya descargas en marcha, Efiles no se cierra al cerrar la última ventana.
        let busy = download::mgr().busy();
        HOLD.with(|h| {
            let mut h = h.borrow_mut();
            if busy && h.is_none() {
                *h = Some(app.hold());
            } else if !busy && h.is_some() {
                *h = None;
            }
        });
        let notify = download::mgr().settings().notify;
        for it in download::mgr().snapshot() {
            let prev = SEEN.with(|m| m.borrow_mut().insert(it.id, it.state));
            let Some(prev) = prev else { continue };
            if prev == it.state || !matches!(prev, State::Active | State::Queued) {
                continue;
            }
            let (title, body) = match it.state {
                State::Done => (crate::i18n::tr("Descarga completada"), it.name.clone()),
                State::Error => (crate::i18n::tr("Error en la descarga"), format!("{} — {}", it.name, crate::i18n::tr(&it.error))),
                _ => continue,
            };
            if notify {
                let n = gio::Notification::new(&title);
                n.set_body(Some(&body));
                n.set_icon(&gio::ThemedIcon::new(if it.state == State::Done { "folder-download-symbolic" } else { "dialog-error-symbolic" }));
                app.send_notification(Some(&format!("efiles-dl-{}", it.id)), &n);
            }
            if let Some(c) = crate::window::Ctx::any() {
                c.toast(&format!("{title}: {}", it.name));
            }
        }
        glib::ControlFlow::Continue
    });
}

// ───────────────────────── formato ─────────────────────────

fn status_text(it: &Item) -> String {
    use crate::i18n::tr;
    let done = it.done();
    match it.state {
        State::Queued => tr("En cola"),
        State::Active => {
            if it.segs.is_empty() || (done == 0 && it.speed < 1.0) {
                return tr("Conectando…");
            }
            let mut s = match it.total {
                Some(t) if t > 0 => format!(
                    "{} {} {} ({}%)",
                    util::format_size(done),
                    tr("de"),
                    util::format_size(t),
                    (done as f64 * 100.0 / t as f64) as u64
                ),
                _ => util::format_size(done),
            };
            if it.speed >= 1.0 {
                s += &format!(" — {}", download::format_speed(it.speed));
            }
            if let Some(e) = it.eta() {
                s += &format!(" — {} {}", download::format_eta(e), tr("restantes"));
            }
            if it.segs.len() > 1 {
                s += &format!(" — {} {}", it.segs.iter().filter(|g| g.end == u64::MAX || g.pos <= g.end).count().max(1), tr("conexiones"));
            }
            if it.limit_kbps > 0 {
                s += &format!(" — {} {} KiB/s", tr("límite"), it.limit_kbps);
            }
            s
        }
        State::Paused => {
            let mut s = tr("En pausa");
            if done > 0 {
                s += &format!(" — {}", util::format_size(done));
                if let Some(t) = it.total {
                    s += &format!(" {} {}", tr("de"), util::format_size(t));
                }
            }
            if !it.resumable && done > 0 {
                s += &format!(" ({})", tr("el servidor no permite reanudar: empezará de nuevo"));
            }
            s
        }
        State::Done => {
            let mut s = format!("{} — {}", tr("Completada"), util::format_size(it.total.unwrap_or(done)));
            if it.finished > 0 {
                if let Ok(dt) = glib::DateTime::from_unix_local(it.finished as i64) {
                    s += &format!(" — {}", util::human_date(&dt));
                }
            }
            s
        }
        State::Error => format!("{}: {}", tr("Error"), tr(&it.error)),
        State::Cancelled => tr("Cancelada"),
    }
}

fn display_name(it: &Item) -> String {
    if !it.name.is_empty() {
        it.name.clone()
    } else {
        let u = it.url.split(['?', '#']).next().unwrap_or("");
        let n = u.rsplit('/').next().unwrap_or("");
        if n.is_empty() || n.contains("://") { it.url.clone() } else { n.to_string() }
    }
}

fn icon_for(it: &Item) -> gio::Icon {
    let (ct, _) = gio::content_type_guess(Some(&it.name), &[]);
    gio::content_type_get_icon(&ct)
}

// ───────────────────────── pestaña ─────────────────────────

struct RowW {
    row: gtk::ListBoxRow,
    icon: gtk::Image,
    name: gtk::Label,
    status: gtk::Label,
    bar: gtk::ProgressBar,
    main: gtk::Button,
    side: gtk::Button,
    last_state: Cell<Option<State>>,
}

struct Panel {
    ctx: std::rc::Weak<Ctx>,
    list: gtk::ListBox,
    stack: gtk::Stack,
    summary: gtk::Label,
    rows: RefCell<HashMap<u64, RowW>>,
}

pub fn panel(ctx: &Rc<Ctx>) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("downloads-panel");
    root.set_vexpand(true);
    root.set_hexpand(true);

    // Barra de herramientas
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.add_css_class("downloads-toolbar");
    let new_btn = gtk::Button::with_label("Nueva descarga");
    new_btn.add_css_class("suggested-action");
    let pause_all = gtk::Button::from_icon_name("media-playback-pause-symbolic");
    pause_all.set_tooltip_text(Some("Pausar todo"));
    let resume_all = gtk::Button::from_icon_name("media-playback-start-symbolic");
    resume_all.set_tooltip_text(Some("Reanudar todo"));
    let clear = gtk::Button::from_icon_name("edit-clear-all-symbolic");
    clear.set_tooltip_text(Some("Quitar de la lista las terminadas"));
    let summary = gtk::Label::new(None);
    summary.add_css_class("dim-label");
    summary.set_hexpand(true);
    summary.set_halign(gtk::Align::End);
    let settings = gtk::Button::from_icon_name("emblem-system-symbolic");
    settings.set_tooltip_text(Some("Ajustes del gestor de descargas"));
    for b in [&pause_all, &resume_all, &clear, &settings] {
        b.add_css_class("flat");
    }
    bar.append(&new_btn);
    bar.append(&pause_all);
    bar.append(&resume_all);
    bar.append(&clear);
    bar.append(&summary);
    bar.append(&settings);
    root.append(&bar);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("downloads-list");
    list.set_sort_func(|a, b| {
        let ida: u64 = a.widget_name().parse().unwrap_or(0);
        let idb: u64 = b.widget_name().parse().unwrap_or(0);
        idb.cmp(&ida).into()
    });
    let sw = gtk::ScrolledWindow::new();
    sw.set_vexpand(true);
    sw.set_child(Some(&list));
    let empty = adw::StatusPage::new();
    empty.set_icon_name(Some("folder-download-symbolic"));
    empty.set_title("Sin descargas");
    empty.set_description(Some(
        "Las descargas de tus navegadores aparecerán aquí cuando instales la extensión (Acción ▸ Integración con navegadores). También puedes pulsar «Nueva descarga» y pegar un enlace.",
    ));
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&sw, Some("list"));
    stack.set_vexpand(true);
    root.append(&stack);
    crate::i18n::translate_tree(root.upcast_ref());

    let p = Rc::new(Panel {
        ctx: Rc::downgrade(ctx),
        list,
        stack,
        summary,
        rows: RefCell::new(HashMap::new()),
    });

    new_btn.connect_clicked({
        let w = Rc::downgrade(ctx);
        move |_| {
            if let Some(c) = w.upgrade() {
                new_download_dialog(&c, "");
            }
        }
    });
    pause_all.connect_clicked(|_| download::mgr().pause_all());
    resume_all.connect_clicked(|_| download::mgr().resume_all());
    clear.connect_clicked(|_| download::mgr().clear_finished());
    settings.connect_clicked({
        let w = Rc::downgrade(ctx);
        move |_| {
            if let Some(c) = w.upgrade() {
                settings_dialog(&c);
            }
        }
    });

    p.sync();
    let wroot = root.downgrade();
    glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
        // Se detiene cuando la pestaña se cierra (el panel vive mientras viva este temporizador).
        match wroot.upgrade() {
            Some(r) if r.root().is_some() || r.parent().is_some() => {
                p.sync();
                glib::ControlFlow::Continue
            }
            _ => glib::ControlFlow::Break,
        }
    });
    root.upcast()
}

impl Panel {
    fn sync(self: &Rc<Self>) {
        let items = download::mgr().snapshot();
        let ids: HashSet<u64> = items.iter().map(|i| i.id).collect();
        let mut list_changed = false;
        // Quitar las que ya no existen.
        let gone: Vec<u64> = self.rows.borrow().keys().filter(|k| !ids.contains(k)).cloned().collect();
        for id in gone {
            if let Some(r) = self.rows.borrow_mut().remove(&id) {
                self.list.remove(&r.row);
                list_changed = true;
            }
        }
        for it in &items {
            if !self.rows.borrow().contains_key(&it.id) {
                let r = self.make_row(it);
                self.list.append(&r.row);
                self.rows.borrow_mut().insert(it.id, r);
                list_changed = true;
            }
            if let Some(r) = self.rows.borrow().get(&it.id) {
                Self::update_row(r, it);
            }
        }
        if list_changed {
            self.list.invalidate_sort();
        }
        self.stack.set_visible_child_name(if items.is_empty() { "empty" } else { "list" });
        let (n, speed) = summary();
        let txt = if n == 0 {
            String::new()
        } else {
            format!("{n} {} — {}", crate::i18n::tr(if n == 1 { "activa" } else { "activas" }), download::format_speed(speed))
        };
        self.summary.set_text(&txt);
    }

    fn make_row(self: &Rc<Self>, it: &Item) -> RowW {
        let row = gtk::ListBoxRow::new();
        row.set_widget_name(&it.id.to_string());
        row.set_activatable(false);
        row.add_css_class("download-row");
        let h = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        h.set_margin_top(10);
        h.set_margin_bottom(10);
        h.set_margin_start(14);
        h.set_margin_end(10);
        let icon = gtk::Image::from_gicon(&icon_for(it));
        icon.set_pixel_size(32);
        let v = gtk::Box::new(gtk::Orientation::Vertical, 3);
        v.set_hexpand(true);
        v.set_valign(gtk::Align::Center);
        let name = gtk::Label::new(None);
        name.set_xalign(0.0);
        name.add_css_class("heading");
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let bar = gtk::ProgressBar::new();
        bar.add_css_class("download-bar");
        let status = gtk::Label::new(None);
        status.set_xalign(0.0);
        status.add_css_class("caption");
        status.add_css_class("dim-label");
        status.set_ellipsize(gtk::pango::EllipsizeMode::End);
        v.append(&name);
        v.append(&bar);
        v.append(&status);
        let main = gtk::Button::new();
        main.add_css_class("flat");
        main.add_css_class("circular");
        main.set_valign(gtk::Align::Center);
        let side = gtk::Button::new();
        side.add_css_class("flat");
        side.add_css_class("circular");
        side.set_valign(gtk::Align::Center);
        let more = gtk::Button::from_icon_name("view-more-symbolic");
        more.add_css_class("flat");
        more.add_css_class("circular");
        more.set_valign(gtk::Align::Center);
        more.set_tooltip_text(Some(&crate::i18n::tr("Más opciones")));
        h.append(&icon);
        h.append(&v);
        h.append(&main);
        h.append(&side);
        h.append(&more);
        row.set_child(Some(&h));

        let id = it.id;
        let w = self.ctx.clone();
        main.connect_clicked(move |_| {
            let m = download::mgr();
            let Some(it) = m.get(id) else { return };
            match it.state {
                State::Active | State::Queued => m.pause(id),
                State::Paused | State::Error | State::Cancelled => m.resume(id),
                State::Done => {
                    if let Some(c) = w.upgrade() {
                        reveal(&c, &it);
                    }
                }
            }
        });
        let w = self.ctx.clone();
        side.connect_clicked(move |_| {
            let m = download::mgr();
            let Some(it) = m.get(id) else { return };
            if it.state == State::Done {
                if let Some(c) = w.upgrade() {
                    open_file(&c, &it);
                }
            } else {
                m.cancel(id);
            }
        });
        let w = self.ctx.clone();
        more.connect_clicked(move |b| {
            if let Some(c) = w.upgrade() {
                item_menu(&c, id, b);
            }
        });
        RowW { row, icon, name, status, bar, main, side, last_state: Cell::new(None) }
    }

    fn update_row(r: &RowW, it: &Item) {
        // Solo se toca el widget si el texto cambió (evita repintados inútiles cada medio segundo).
        let (n, st) = (display_name(it), status_text(it));
        if r.name.text() != n {
            r.name.set_text(&n);
            r.name.set_tooltip_text(Some(&it.url));
        }
        if r.status.text() != st {
            r.status.set_text(&st);
        }
        if r.last_state.get() != Some(it.state) {
            r.last_state.set(Some(it.state));
            r.status.remove_css_class("error");
            if it.state == State::Error {
                r.status.add_css_class("error");
            }
            r.icon.set_from_gicon(&icon_for(it));
            let (mi, mt) = match it.state {
                State::Active | State::Queued => ("media-playback-pause-symbolic", "Pausar"),
                State::Paused => ("media-playback-start-symbolic", "Reanudar"),
                State::Error | State::Cancelled => ("view-refresh-symbolic", "Reintentar"),
                State::Done => ("folder-symbolic", "Mostrar en la carpeta"),
            };
            r.main.set_icon_name(mi);
            r.main.set_tooltip_text(Some(&crate::i18n::tr(mt)));
            let (si, st, vis) = match it.state {
                State::Done => ("text-x-generic-symbolic", "Abrir", true),
                State::Cancelled | State::Error => ("process-stop-symbolic", "Cancelar", false),
                _ => ("process-stop-symbolic", "Cancelar", true),
            };
            r.side.set_icon_name(si);
            r.side.set_tooltip_text(Some(&crate::i18n::tr(st)));
            r.side.set_visible(vis);
            r.bar.set_visible(matches!(it.state, State::Active | State::Queued | State::Paused));
        }
        match (it.state, it.total) {
            (State::Active, None) if it.done() == 0 || it.total.is_none() => r.bar.pulse(),
            (_, Some(t)) if t > 0 => r.bar.set_fraction((it.done() as f64 / t as f64).clamp(0.0, 1.0)),
            (State::Active, _) => r.bar.pulse(),
            _ => r.bar.set_fraction(0.0),
        }
    }
}

fn reveal(ctx: &Rc<Ctx>, it: &Item) {
    let p = it.path();
    let Some(dir) = p.parent() else { return };
    let uri = gio::File::for_path(dir).uri().to_string();
    ctx.open_tab(&uri);
    if let (Some(b), Some(n)) = (ctx.cur(), p.file_name()) {
        b.select_after_load(&n.to_string_lossy());
    }
}

fn open_file(ctx: &Rc<Ctx>, it: &Item) {
    let f = gio::File::for_path(it.path());
    if !f.query_exists(gio::Cancellable::NONE) {
        ctx.toast("El archivo ya no existe");
        return;
    }
    let lc = gtk::gdk::Display::default().map(|d| d.app_launch_context());
    if let Err(e) = gio::AppInfo::launch_default_for_uri(f.uri().as_str(), lc.as_ref()) {
        ctx.toast(&format!("No se pudo abrir: {}", e.message()));
    }
}

fn item_menu(ctx: &Rc<Ctx>, id: u64, anchor: &gtk::Button) {
    let Some(it) = download::mgr().get(id) else { return };
    let pop = gtk::Popover::new();
    pop.set_parent(anchor);
    pop.add_css_class("menu");
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bx.set_margin_top(4);
    bx.set_margin_bottom(4);
    let entry = |label: &str, f: Box<dyn Fn()>| {
        let b = gtk::Button::with_label(&crate::i18n::tr(label));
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
    };
    let c = ctx.clone();
    entry("Opciones avanzadas…", Box::new(move || options_dialog(&c, id)));
    let url = it.url.clone();
    let c = ctx.clone();
    entry(
        "Copiar enlace",
        Box::new(move || {
            if let Some(d) = gtk::gdk::Display::default() {
                d.clipboard().set_text(&url);
                c.toast("Enlace copiado");
            }
        }),
    );
    if it.state == State::Done {
        let c = ctx.clone();
        let it2 = it.clone();
        entry("Mostrar en la carpeta", Box::new(move || reveal(&c, &it2)));
    }
    entry("Quitar de la lista", Box::new(move || download::mgr().remove(id, false)));
    if it.state == State::Done {
        let c = ctx.clone();
        entry(
            "Quitar y borrar el archivo",
            Box::new(move || {
                let c2 = c.clone();
                crate::dialogs::confirm(
                    c.window.upcast_ref(),
                    "¿Borrar el archivo descargado?",
                    "Se eliminará del disco de forma permanente.",
                    "Borrar",
                    true,
                    move || {
                        download::mgr().remove(id, true);
                        c2.toast("Archivo borrado");
                    },
                );
            }),
        );
    }
    pop.set_child(Some(&bx));
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    pop.popup();
}

// ───────────────────────── formularios ─────────────────────────

struct Form {
    page: adw::PreferencesPage,
    urls: gtk::TextView,
    dir: Rc<RefCell<String>>,
    name: adw::EntryRow,
    conns: gtk::SpinButton,
    limit: gtk::SpinButton,
    referer: adw::EntryRow,
    cookie: adw::EntryRow,
    ua: adw::EntryRow,
    checksum: adw::EntryRow,
    paused: gtk::Switch,
    /// Mensaje de error dentro del propio diálogo (un aviso en la ventana principal quedaría oculto).
    msg: gtk::Label,
}

fn entry_row(title: &str) -> adw::EntryRow {
    let r = adw::EntryRow::new();
    r.set_title(&crate::i18n::tr(title));
    r
}

fn spin(row_title: &str, subtitle: &str, min: f64, max: f64, val: f64) -> (adw::ActionRow, gtk::SpinButton) {
    let row = adw::ActionRow::new();
    row.set_title(&crate::i18n::tr(row_title));
    if !subtitle.is_empty() {
        row.set_subtitle(&crate::i18n::tr(subtitle));
    }
    let sp = gtk::SpinButton::with_range(min, max, 1.0);
    sp.set_value(val);
    sp.set_valign(gtk::Align::Center);
    sp.set_numeric(true);
    row.add_suffix(&sp);
    (row, sp)
}

fn folder_row(ctx: &Rc<Ctx>, initial: &str) -> (adw::ActionRow, Rc<RefCell<String>>) {
    let dir = Rc::new(RefCell::new(initial.to_string()));
    let row = adw::ActionRow::new();
    row.set_title(&crate::i18n::tr("Guardar en"));
    row.set_subtitle(&util::escape_markup(initial));
    let b = gtk::Button::with_label(&crate::i18n::tr("Elegir…"));
    b.set_valign(gtk::Align::Center);
    row.add_suffix(&b);
    let (r2, d2, c2) = (row.clone(), dir.clone(), ctx.clone());
    b.connect_clicked(move |btn| {
        let (r3, d3) = (r2.clone(), d2.clone());
        let parent = btn.root().and_downcast::<gtk::Window>().unwrap_or_else(|| c2.window.clone().upcast());
        let init = Some(std::path::PathBuf::from(d3.borrow().as_str())).filter(|p| p.is_dir());
        crate::ops::choose_folder_in_dir(&parent, "Carpeta de descarga", init, move |p| {
            let s = p.to_string_lossy().to_string();
            r3.set_subtitle(&util::escape_markup(&s));
            *d3.borrow_mut() = s;
        });
    });
    (row, dir)
}

impl Form {
    fn error(&self, text: &str) {
        self.msg.set_text(&crate::i18n::tr(text));
        self.msg.set_visible(true);
    }

    fn has_urls(&self) -> bool {
        let b = self.urls.buffer();
        !b.text(&b.start_iter(), &b.end_iter(), false).trim().is_empty()
    }

    fn new(ctx: &Rc<Ctx>, it: Option<&Item>, pre: Option<&Request>) -> Form {
        let s = download::mgr().settings();
        let page = adw::PreferencesPage::new();

        let g = adw::PreferencesGroup::new();
        let urls = gtk::TextView::new();
        urls.set_wrap_mode(gtk::WrapMode::WordChar);
        urls.set_top_margin(8);
        urls.set_bottom_margin(8);
        urls.set_left_margin(10);
        urls.set_right_margin(10);
        let sw = gtk::ScrolledWindow::new();
        sw.set_min_content_height(it.map(|_| 44).unwrap_or(90));
        sw.set_child(Some(&urls));
        sw.add_css_class("card");
        let lbl = gtk::Label::new(Some(&crate::i18n::tr(if it.is_some() { "Enlace" } else { "Enlaces (uno por línea)" })));
        lbl.set_xalign(0.0);
        lbl.add_css_class("heading");
        lbl.set_margin_bottom(6);
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bx.append(&lbl);
        bx.append(&sw);
        let msg = gtk::Label::new(None);
        msg.set_xalign(0.0);
        msg.set_wrap(true);
        msg.add_css_class("error");
        msg.set_margin_top(8);
        msg.set_visible(false);
        bx.append(&msg);
        g.add(&bx);
        page.add(&g);

        let g = adw::PreferencesGroup::new();
        let start_dir = it
            .map(|i| i.dir.clone())
            .or_else(|| pre.filter(|r| !r.dir.is_empty()).map(|r| r.dir.clone()))
            .unwrap_or(s.dir.clone());
        let (frow, dir) = folder_row(ctx, &start_dir);
        g.add(&frow);
        let name = entry_row("Nombre del archivo (opcional)");
        g.add(&name);
        page.add(&g);

        let exp = adw::ExpanderRow::new();
        exp.set_title(&crate::i18n::tr("Opciones avanzadas"));
        exp.set_subtitle(&crate::i18n::tr("Conexiones, límite de velocidad, cabeceras y suma de verificación"));
        let (crow, conns) = spin("Conexiones simultáneas", "Más conexiones aceleran servidores que lo permiten", 1.0, 16.0, it.map(|i| i.conns).unwrap_or(s.conns) as f64);
        let (lrow, limit) = spin("Límite de velocidad (KiB/s)", "0 = sin límite", 0.0, 1_000_000.0, it.map(|i| i.limit_kbps).unwrap_or(s.limit_kbps) as f64);
        exp.add_row(&crow);
        exp.add_row(&lrow);
        let referer = entry_row("Página de origen (Referer)");
        let cookie = entry_row("Cookies");
        let ua = entry_row("Agente de usuario (User-Agent)");
        let checksum = entry_row("Suma de verificación (MD5, SHA-1, SHA-256 o SHA-512)");
        for r in [&referer, &cookie, &ua, &checksum] {
            exp.add_row(r);
        }
        let prow = adw::ActionRow::new();
        prow.set_title(&crate::i18n::tr("Añadir en pausa"));
        let paused = gtk::Switch::new();
        paused.set_valign(gtk::Align::Center);
        prow.add_suffix(&paused);
        prow.set_activatable_widget(Some(&paused));
        if it.is_none() {
            exp.add_row(&prow);
        }
        let g = adw::PreferencesGroup::new();
        g.add(&exp);
        page.add(&g);

        if let Some(r) = pre {
            urls.buffer().set_text(&r.url);
            name.set_text(&r.name);
            referer.set_text(&r.referer);
            cookie.set_text(&r.cookie);
            ua.set_text(&r.user_agent);
            checksum.set_text(&r.checksum);
        }
        if let Some(i) = it {
            urls.buffer().set_text(&i.url);
            urls.set_editable(false);
            name.set_text(&i.name);
            referer.set_text(&i.referer);
            cookie.set_text(&i.cookie);
            ua.set_text(&i.user_agent);
            checksum.set_text(&i.checksum);
            let locked = matches!(i.state, State::Active | State::Done);
            frow.set_sensitive(!locked);
            name.set_sensitive(!locked);
            conns.set_sensitive(!locked && i.segs.iter().all(|g| g.pos <= g.start));
            for r in [&referer, &cookie, &ua, &checksum] {
                r.set_sensitive(false);
            }
            exp.set_expanded(true);
        }
        Form { page, urls, dir, name, conns, limit, referer, cookie, ua, checksum, paused, msg }
    }

    fn requests(&self) -> Vec<Request> {
        let b = self.urls.buffer();
        let text = b.text(&b.start_iter(), &b.end_iter(), false).to_string();
        let urls: Vec<String> = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        let single = urls.len() == 1;
        urls.into_iter()
            .map(|u| Request {
                url: u,
                dir: self.dir.borrow().clone(),
                name: if single { self.name.text().to_string() } else { String::new() },
                referer: self.referer.text().to_string(),
                cookie: self.cookie.text().to_string(),
                user_agent: self.ua.text().to_string(),
                checksum: self.checksum.text().to_string(),
                conns: self.conns.value() as u32,
                limit_kbps: self.limit.value() as u32,
                paused: self.paused.is_active(),
            })
            .collect()
    }
}

fn form_window(ctx: &Rc<Ctx>, title: &str, ok: &str, form: &Form, on_ok: impl Fn() -> bool + 'static) -> adw::Window {
    let win = adw::Window::new();
    win.set_transient_for(Some(&ctx.window));
    win.set_destroy_with_parent(true);
    win.set_title(Some(&crate::i18n::tr(title)));
    win.set_default_size(560, 640);
    let tv = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let hb = adw::HeaderBar::new();
    hb.set_show_end_title_buttons(false);
    hb.set_show_start_title_buttons(false);
    let cancel = gtk::Button::with_label(&crate::i18n::tr("Cancelar"));
    let okb = gtk::Button::with_label(&crate::i18n::tr(ok));
    okb.add_css_class("suggested-action");
    hb.pack_start(&cancel);
    hb.pack_end(&okb);
    tv.append(&hb);
    form.page.set_vexpand(true);
    tv.append(&form.page);
    win.set_content(Some(&tv));
    // «Descargar» solo se activa cuando hay un enlace; al escribir se borra el mensaje de error.
    okb.set_sensitive(form.has_urls());
    let (okb2, msg2) = (okb.clone(), form.msg.clone());
    let urls2 = form.urls.clone();
    form.urls.buffer().connect_changed(move |b| {
        let has = !b.text(&b.start_iter(), &b.end_iter(), false).trim().is_empty();
        okb2.set_sensitive(has);
        msg2.set_visible(false);
        let _ = &urls2;
    });
    let w = win.clone();
    cancel.connect_clicked(move |_| w.close());
    let w = win.clone();
    let okb3 = okb.clone();
    okb.connect_clicked(move |_| {
        okb3.set_sensitive(false);
        if on_ok() {
            w.set_visible(false);
            w.close();
        } else {
            okb3.set_sensitive(true);
        }
    });
    let w = win.clone();
    let key = gtk::EventControllerKey::new();
    key.connect_key_pressed(move |_, k, _, _| {
        if k == gtk::gdk::Key::Escape {
            w.close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    win.add_controller(key);
    win
}

/// Diálogo «Nueva descarga». `url` rellena el campo si no está vacío (o se toma del portapapeles).
pub fn new_download_dialog(ctx: &Rc<Ctx>, url: &str) {
    new_download_dialog_with(ctx, url, None)
}

pub fn new_download_dialog_with(ctx: &Rc<Ctx>, url: &str, pre: Option<&Request>) {
    // Un solo diálogo «Nueva descarga» manual a la vez (antes de construir widgets o leer portapapeles).
    if pre.is_none() {
        if let Some(w) = NEW_DIALOG.with(|d| d.borrow().as_ref().and_then(|w| w.upgrade())) {
            if w.is_visible() {
                w.present();
                return;
            }
        }
    }
    let form = Rc::new(Form::new(ctx, None, pre));
    let clip_cancel = gio::Cancellable::new();
    if pre.is_some() {
        // Ya viene con enlace.
    } else if !url.is_empty() {
        form.urls.buffer().set_text(url);
    } else if let Some(d) = gtk::gdk::Display::default() {
        // Si el portapapeles trae un enlace, se propone (cancelable si se cierra la ventana).
        let f2 = Rc::downgrade(&form);
        d.clipboard().read_text_async(Some(&clip_cancel), move |r| {
            let Some(f2) = f2.upgrade() else { return };
            if let Ok(Some(t)) = r {
                let t = t.trim().to_string();
                let l = t.to_ascii_lowercase();
                if (l.starts_with("http://") || l.starts_with("https://")) && !t.contains('\n') {
                    let b = f2.urls.buffer();
                    if b.char_count() == 0 {
                        b.set_text(&t);
                    }
                }
            }
        });
    }
    let (f2, c2) = (form.clone(), ctx.clone());
    let win = form_window(ctx, "Nueva descarga", "Descargar", &form, move || {
        let reqs = f2.requests();
        if reqs.is_empty() {
            f2.error("Escribe o pega un enlace");
            return false;
        }
        // Se validan todos antes de añadir ninguno (si no, un reintento duplicaría los buenos).
        for r in &reqs {
            if let Err(e) = download::validate_url(&r.url) {
                f2.error(&format!("{e}: {}", r.url));
                return false;
            }
        }
        let n = reqs.len();
        for r in reqs {
            if let Err(e) = download::mgr().add(r) {
                f2.error(&e);
                return false;
            }
        }
        // La pestaña se muestra cuando el diálogo ya se ha cerrado.
        let c3 = c2.clone();
        glib::idle_add_local_once(move || {
            c3.open_downloads();
            if n > 1 {
                c3.toast(&format!("{n} descargas añadidas"));
            }
        });
        true
    });
    let is_manual = pre.is_none();
    if is_manual {
        NEW_DIALOG.with(|d| *d.borrow_mut() = Some(win.downgrade()));
    }
    win.connect_close_request(move |_| {
        clip_cancel.cancel();
        if is_manual {
            NEW_DIALOG.with(|d| *d.borrow_mut() = None);
        }
        glib::Propagation::Proceed
    });
    win.present();
    form.urls.grab_focus();
}

/// Opciones avanzadas de una descarga existente.
pub fn options_dialog(ctx: &Rc<Ctx>, id: u64) {
    let Some(it) = download::mgr().get(id) else { return };
    let form = Rc::new(Form::new(ctx, Some(&it), None));
    let f2 = form.clone();
    let win = form_window(ctx, "Opciones de la descarga", "Aplicar", &form, move || {
        let m = download::mgr();
        let Some(cur) = m.get(id) else { return true };
        let r = f2.requests().into_iter().next();
        if let Some(r) = r {
            if !matches!(cur.state, State::Active | State::Done) {
                m.edit(
                    id,
                    Some(r.dir.clone()),
                    Some(r.name.clone()).filter(|n| !n.trim().is_empty() && *n != cur.name),
                    Some(r.conns),
                );
            }
            m.set_limit(id, r.limit_kbps);
        }
        true
    });
    win.present();
}

// ───────────────────────── ajustes ─────────────────────────

pub fn settings_dialog(ctx: &Rc<Ctx>) {
    let s = download::mgr().settings();
    let win = adw::PreferencesWindow::new();
    win.set_transient_for(Some(&ctx.window));
    win.set_modal(true);
    win.set_title(Some(&crate::i18n::tr("Ajustes de descargas")));
    win.set_default_size(520, 560);
    win.set_search_enabled(false);
    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::new();
    g.set_title(&crate::i18n::tr("Valores predeterminados"));
    let (frow, dir) = folder_row(ctx, &s.dir);
    g.add(&frow);
    let (crow, conns) = spin("Conexiones por descarga", "", 1.0, 16.0, s.conns as f64);
    let (arow, active) = spin("Descargas simultáneas", "Las demás esperan en cola", 1.0, 16.0, s.max_active as f64);
    let (lrow, limit) = spin("Límite de velocidad por descarga (KiB/s)", "0 = sin límite", 0.0, 1_000_000.0, s.limit_kbps as f64);
    let nrow = crate::compat::switch_row();
    nrow.set_title(&crate::i18n::tr("Avisar al terminar"));
    nrow.set_subtitle(&crate::i18n::tr("Notificación de escritorio cuando se complete o falle una descarga"));
    nrow.set_active(s.notify);
    let askrow = crate::compat::switch_row();
    askrow.set_title(&crate::i18n::tr("Preguntar dónde guardar las descargas del navegador"));
    askrow.set_subtitle(&crate::i18n::tr("Muestra la carpeta y las opciones antes de empezar cada descarga que llega de un navegador"));
    askrow.set_active(s.ask_location);
    for r in [&crow, &arow, &lrow, &nrow, &askrow] {
        g.add(r);
    }
    page.add(&g);
    let g2 = adw::PreferencesGroup::new();
    g2.set_title(&crate::i18n::tr("Navegadores"));
    let brow = adw::ActionRow::new();
    brow.set_title(&crate::i18n::tr("Integración con navegadores"));
    brow.set_subtitle(&crate::i18n::tr("Instala la extensión para que Firefox, Chrome, Chromium, Brave, Edge… envíen sus descargas a Efiles"));
    brow.set_activatable(true);
    brow.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let c2 = ctx.clone();
    brow.connect_activated(move |_| crate::browser_integration::dialog(&c2));
    g2.add(&brow);
    page.add(&g2);
    win.add(&page);
    let (d2, c3, a3, l3, n3, k3) = (dir.clone(), conns.clone(), active.clone(), limit.clone(), nrow.clone(), askrow.clone());
    win.connect_close_request(move |_| {
        let m = download::mgr();
        let mut cur = m.settings();
        cur.dir = d2.borrow().clone();
        cur.conns = c3.value() as u32;
        cur.max_active = a3.value() as u32;
        cur.limit_kbps = l3.value() as u32;
        cur.notify = n3.is_active();
        cur.ask_location = k3.is_active();
        m.set_settings(cur);
        glib::Propagation::Proceed
    });
    win.present();
}

/// Petición recibida de fuera (extensión del navegador o línea de órdenes): se añade y se muestra
/// la pestaña de descargas, o se pregunta primero si así lo ha elegido el usuario.
pub fn handle_request(app: &adw::Application, json: &str) {
    let req: Request = match serde_json::from_str(json) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Petición de descarga no válida: {e}");
            return;
        }
    };
    let ctx = crate::window::Ctx::any().unwrap_or_else(|| {
        let home = gio::File::for_path(util::home_dir()).uri().to_string();
        crate::window::Ctx::new(app, &home)
    });
    ctx.open_downloads();
    ctx.window.present();
    if download::mgr().settings().ask_location {
        new_download_dialog_with(&ctx, &req.url.clone(), Some(&req));
        return;
    }
    if let Err(e) = download::mgr().add(req) {
        crate::dialogs::alert(ctx.window.upcast_ref(), "No se pudo añadir la descarga", &e);
    }
}
