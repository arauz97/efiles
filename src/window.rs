//! Ventana principal: cabecera, barra lateral, pestañas, acciones y atajos.
use crate::browser::{Browser, COLUMNS};
use crate::{batchrename, bookmarks, config, dialogs, ext, ops, prefs, properties, sidebar::Sidebar, util};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

thread_local! {
    static WINDOWS: RefCell<Vec<Rc<Ctx>>> = const { RefCell::new(Vec::new()) };
}

pub struct Ctx {
    pub app: adw::Application,
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
    pub undo: RefCell<ops::UndoStack>,
    pub clip: RefCell<ops::Clip>,
    pub open_with: RefCell<Vec<gio::AppInfo>>,
    tabs: adw::TabView,
    browsers: RefCell<Vec<Rc<Browser>>>,
    sidebar: RefCell<Option<Rc<Sidebar>>>,
    sidebar_box: gtk::Box,
    flap: adw::Flap,
    top_search: gtk::SearchEntry,
    lights_main: gtk::Box,
    toggle_main: gtk::Button,
    back_btn: gtk::Button,
    fwd_btn: gtk::Button,
    title_stack: gtk::Stack,
    title_icon: gtk::Image,
    title_label: gtk::Label,
    loc_entry: gtk::Entry,
    syncing: Cell<bool>,
    last_hidden: Cell<bool>,
    info: crate::infopanel::InfoPanel,
    dl_btn: gtk::Button,
    dl_label: gtk::Label,
    downloads: RefCell<Option<gtk::Widget>>,
}

fn mi_str(label: &str, action: &str, target: &str) -> gio::MenuItem {
    let it = gio::MenuItem::new(Some(label), None);
    it.set_action_and_target_value(Some(action), Some(&target.to_variant()));
    it
}

fn uri_title(uri: &str) -> String {
    if uri.starts_with("recent:") {
        return "Recientes".into();
    }
    if uri.starts_with("trash:") {
        return "Papelera".into();
    }
    if uri.starts_with("network:") {
        return "Red".into();
    }
    let f = gio::File::for_uri(uri);
    if f.path().as_deref() == Some(util::home_dir().as_path()) {
        return glib::user_name().to_string_lossy().to_string();
    }
    match f.basename() {
        Some(n) if f.parent().is_some() => n.to_string_lossy().to_string(),
        _ => "Equipo".into(),
    }
}

impl Ctx {
    pub fn new(app: &adw::Application, uri: &str) -> Rc<Ctx> {
        let cfg = config::get();

        let toasts = adw::ToastOverlay::new();
        let tabs = adw::TabView::new();
        tabs.set_vexpand(true);
        let tabbar = adw::TabBar::builder().view(&tabs).autohide(true).build();
        tabbar.add_css_class("finder-tabs");

        // Cabecera principal (estilo Finder: navegación y título a la izquierda, búsqueda a la derecha).
        let main_header = adw::HeaderBar::new();
        main_header.add_css_class("finder-header");
        main_header.set_show_start_title_buttons(false);
        main_header.set_show_end_title_buttons(false);
        main_header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));

        let lights_main = traffic_lights();
        let toggle_main = gtk::Button::from_icon_name("sidebar-show-symbolic");
        toggle_main.add_css_class("flat");
        toggle_main.set_action_name(Some("win.toggle-sidebar"));
        toggle_main.set_tooltip_text(Some("Mostrar la barra lateral (F9)"));
        let left_box = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        left_box.append(&lights_main);
        left_box.append(&toggle_main);
        main_header.pack_start(&left_box);

        let back_btn = gtk::Button::from_icon_name("go-previous-symbolic");
        back_btn.set_action_name(Some("win.back"));
        back_btn.set_tooltip_text(Some("Atrás (clic derecho: historial)"));
        let fwd_btn = gtk::Button::from_icon_name("go-next-symbolic");
        fwd_btn.set_action_name(Some("win.forward"));
        fwd_btn.set_tooltip_text(Some("Adelante"));
        let nav = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        nav.add_css_class("nav-buttons");
        nav.append(&back_btn);
        nav.append(&fwd_btn);
        main_header.pack_start(&nav);

        // Título (a la izquierda, tras los botones de navegación) o campo de ubicación.
        let title_icon = gtk::Image::from_icon_name("folder-symbolic");
        let title_label = gtk::Label::new(None);
        title_label.add_css_class("finder-title");
        title_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        title_label.set_max_width_chars(28);
        let tb = gtk::Box::new(gtk::Orientation::Horizontal, 7);
        tb.append(&title_icon);
        tb.append(&title_label);
        let title_btn = gtk::Button::new();
        title_btn.add_css_class("flat");
        title_btn.add_css_class("title-button");
        title_btn.set_child(Some(&tb));
        title_btn.set_action_name(Some("win.location"));
        title_btn.set_tooltip_text(Some("Ir a la carpeta… (Ctrl+L)"));
        let loc_entry = gtk::Entry::new();
        loc_entry.set_width_chars(40);
        loc_entry.set_placeholder_text(Some("Ruta o dirección (sftp://, smb://, …)"));
        let title_stack = gtk::Stack::new();
        title_stack.set_hhomogeneous(false);
        title_stack.set_vhomogeneous(false);
        title_stack.add_named(&title_btn, Some("title"));
        title_stack.add_named(&loc_entry, Some("entry"));
        main_header.pack_start(&title_stack);

        // Derecha: vistas, ordenar/agrupar, acciones y buscador.
        let top_search = gtk::SearchEntry::new();
        top_search.set_placeholder_text(Some("Buscar"));
        top_search.set_width_chars(16);
        top_search.add_css_class("finder-search");
        main_header.pack_end(&top_search);

        let menu_btn = |icon: &str, tip: &str, menu: &gio::Menu| {
            let b = gtk::MenuButton::new();
            let bx = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            bx.append(&gtk::Image::from_icon_name(icon));
            let arrow = gtk::Image::from_icon_name("pan-down-symbolic");
            arrow.add_css_class("menu-arrow");
            bx.append(&arrow);
            b.set_child(Some(&bx));
            b.set_menu_model(Some(&crate::i18n::menu(menu.upcast_ref())));
            b.set_tooltip_text(Some(tip));
            b.add_css_class("flat");
            b.add_css_class("finder-menu");
            b
        };
        main_header.pack_end(&menu_btn("view-more-symbolic", "Acción", &main_menu()));
        main_header.pack_end(&menu_btn("view-sort-ascending-symbolic", "Ordenar, agrupar y mostrar", &view_menu()));

        let vgrid = gtk::ToggleButton::new();
        vgrid.set_icon_name("view-grid-symbolic");
        vgrid.set_action_name(Some("win.view"));
        vgrid.set_action_target_value(Some(&"grid".to_variant()));
        vgrid.set_tooltip_text(Some("Como iconos (Ctrl+1)"));
        let vlist = gtk::ToggleButton::new();
        vlist.set_icon_name("view-list-symbolic");
        vlist.set_action_name(Some("win.view"));
        vlist.set_action_target_value(Some(&"list".to_variant()));
        vlist.set_tooltip_text(Some("Como lista (Ctrl+2)"));
        let vcols = gtk::ToggleButton::new();
        vcols.set_icon_name("view-dual-symbolic");
        vcols.set_action_name(Some("win.view"));
        vcols.set_action_target_value(Some(&"columns".to_variant()));
        vcols.set_tooltip_text(Some("Como columnas (Ctrl+3)"));
        let vgal = gtk::ToggleButton::new();
        vgal.set_icon_name("view-paged-symbolic");
        vgal.set_action_name(Some("win.view"));
        vgal.set_action_target_value(Some(&"gallery".to_variant()));
        vgal.set_tooltip_text(Some("Como galería (Ctrl+4)"));
        let vbox = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        vbox.add_css_class("segmented");
        vbox.append(&vgrid);
        vbox.append(&vlist);
        vbox.append(&vcols);
        vbox.append(&vgal);
        main_header.pack_end(&vbox);

        // Botón del gestor de descargas (con contador de las activas).
        let dl_btn = gtk::Button::new();
        dl_btn.add_css_class("flat");
        dl_btn.set_action_name(Some("win.downloads"));
        dl_btn.set_tooltip_text(Some("Descargas (Ctrl+J)"));
        let dl_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        dl_box.append(&gtk::Image::from_icon_name("folder-download-symbolic"));
        let dl_label = gtk::Label::new(None);
        dl_label.add_css_class("download-count");
        dl_label.set_visible(false);
        dl_box.append(&dl_label);
        dl_btn.set_child(Some(&dl_box));
        main_header.pack_end(&dl_btn);

        let main_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        main_box.set_size_request(430, -1);
        main_box.append(&main_header);
        main_box.append(&tabbar);
        toasts.set_child(Some(&tabs));
        toasts.set_vexpand(true);
        let info = crate::infopanel::InfoPanel::new();
        let mid = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        mid.set_vexpand(true);
        toasts.set_hexpand(true);
        mid.append(&toasts);
        mid.append(&info.widget);
        main_box.append(&mid);

        // Barra lateral: semáforo + botón de plegado arriba, lista debajo.
        let sidebar_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar_box.add_css_class("sidebar-pane");
        sidebar_box.set_size_request(230, -1);
        let sb_header = gtk::WindowHandle::new();
        sb_header.add_css_class("sidebar-header");
        let sb_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        sb_row.set_valign(gtk::Align::Center);
        sb_row.set_margin_start(14);
        sb_row.set_margin_end(8);
        sb_row.append(&traffic_lights());
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        sb_row.append(&spacer);
        let side_toggle = gtk::Button::from_icon_name("sidebar-show-symbolic");
        side_toggle.add_css_class("flat");
        side_toggle.set_action_name(Some("win.toggle-sidebar"));
        side_toggle.set_tooltip_text(Some("Ocultar la barra lateral (F9)"));
        sb_row.append(&side_toggle);
        sb_header.set_child(Some(&sb_row));
        sidebar_box.append(&sb_header);

        let flap = adw::Flap::new();
        flap.set_flap(Some(&sidebar_box));
        flap.set_content(Some(&main_box));
        flap.set_flap_position(gtk::PackType::Start);
        flap.set_fold_policy(adw::FlapFoldPolicy::Auto);
        flap.set_transition_type(adw::FlapTransitionType::Over);
        flap.set_modal(true);
        flap.set_swipe_to_open(false);
        flap.set_swipe_to_close(false);
        flap.set_reveal_flap(cfg.sidebar_visible);

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(cfg.win_w)
            .default_height(cfg.win_h)
            .maximized(cfg.maximized)
            .title("Efiles")
            .icon_name("org.efiles.Efiles")
            .content(&flap)
            .build();
        window.add_css_class("efiles");
        window.set_size_request(440, 380);

        let ctx = Rc::new(Ctx {
            app: app.clone(),
            window,
            toasts,
            undo: RefCell::new(ops::UndoStack::default()),
            clip: RefCell::new(ops::Clip { uris: vec![], cut: false }),
            open_with: RefCell::new(vec![]),
            tabs,
            browsers: RefCell::new(vec![]),
            sidebar: RefCell::new(None),
            sidebar_box,
            flap,
            top_search,
            lights_main,
            toggle_main,
            back_btn,
            fwd_btn,
            title_stack,
            title_icon,
            title_label,
            loc_entry,
            syncing: Cell::new(false),
            last_hidden: Cell::new(cfg.show_hidden),
            info,
            dl_btn,
            dl_label,
            downloads: RefCell::new(None),
        });

        let sb = Sidebar::new(&ctx);
        sb.widget.set_vexpand(true);
        ctx.sidebar_box.append(&sb.widget);
        *ctx.sidebar.borrow_mut() = Some(sb);

        ctx.setup_actions();
        ctx.watch_downloads();
        crate::downloads_ui::start_watcher(app);
        ctx.setup_signals();
        ctx.sync_menu_states();
        ctx.open_tab(uri);
        ctx.offer_default();

        WINDOWS.with(|w| w.borrow_mut().push(ctx.clone()));
        ctx.window.present();
        ctx
    }

    // ───────── utilidades ─────────

    /// Cualquier ventana abierta (para avisos que no dependen de una en concreto).
    pub fn any() -> Option<Rc<Ctx>> {
        WINDOWS.with(|w| w.borrow().last().cloned())
    }

    /// Muestra (o crea) la pestaña del gestor de descargas.
    pub fn open_downloads(self: &Rc<Self>) {
        if let Some(w) = self.downloads.borrow().as_ref() {
            let p = self.tabs.page(w);
            self.tabs.set_selected_page(&p);
            return;
        }
        let w = crate::downloads_ui::panel(self);
        let page = self.tabs.append(&w);
        page.set_title(&crate::i18n::tr("Descargas"));
        page.set_icon(Some(&gio::ThemedIcon::new("folder-download-symbolic")));
        *self.downloads.borrow_mut() = Some(w);
        self.tabs.set_selected_page(&page);
        self.refresh_chrome();
    }

    fn downloads_selected(&self) -> bool {
        match (self.tabs.selected_page(), self.downloads.borrow().as_ref()) {
            (Some(p), Some(w)) => &p.child() == w,
            _ => false,
        }
    }

    /// Actualiza el contador del botón de descargas.
    fn watch_downloads(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(700), move || {
            let Some(c) = w.upgrade() else { return glib::ControlFlow::Break };
            let (n, speed) = crate::downloads_ui::summary();
            c.dl_label.set_visible(n > 0);
            c.dl_label.set_text(&n.to_string());
            if n > 0 {
                c.dl_btn.add_css_class("downloading");
                c.dl_btn.set_tooltip_text(Some(&format!("{} {} — {}", n, crate::i18n::tr("descargas activas"), crate::download::format_speed(speed))));
            } else {
                c.dl_btn.remove_css_class("downloading");
                c.dl_btn.set_tooltip_text(Some(&crate::i18n::tr("Descargas (Ctrl+J)")));
            }
            glib::ControlFlow::Continue
        });
    }

    pub fn cur(&self) -> Option<Rc<Browser>> {
        let page = self.tabs.selected_page()?;
        let child = page.child();
        self.browsers
            .borrow()
            .iter()
            .find(|b| b.root.upcast_ref::<gtk::Widget>() == &child)
            .cloned()
    }

    pub fn toast(&self, msg: &str) {
        self.toasts.add_toast(adw::Toast::builder().title(util::escape_markup(&crate::i18n::tr(msg))).timeout(3).build());
    }

    /// La primera vez, propone usar Efiles como explorador de archivos predeterminado.
    fn offer_default(self: &Rc<Self>) {
        if config::get().asked_default
            || crate::defaults::is_default()
            || gio::DesktopAppInfo::new(crate::defaults::DESKTOP_ID).is_none()
        {
            return;
        }
        config::update(|c| c.asked_default = true);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || {
            if let Some(c) = w.upgrade() {
                c.toasts.add_toast(
                    adw::Toast::builder()
                        .title("¿Usar Efiles como explorador de archivos predeterminado?")
                        .button_label("Establecer")
                        .action_name("win.set-default")
                        .timeout(12)
                        .build(),
                );
            }
        });
    }

    pub fn toast_undo(&self, msg: &str) {
        self.update_sensitivity();
        self.toasts.add_toast(
            adw::Toast::builder()
                .title(util::escape_markup(msg))
                .timeout(5)
                .button_label("Deshacer")
                .action_name("win.undo")
                .build(),
        );
    }

    /// El semáforo y el botón de plegado de la cabecera solo se ven cuando la barra lateral está oculta.
    pub fn update_lights(&self) {
        let covered = self.flap.reveals_flap() && !self.flap.is_folded();
        self.lights_main.set_visible(!covered);
        self.toggle_main.set_visible(!covered);
    }

    pub fn top_search_entry(&self) -> gtk::SearchEntry {
        self.top_search.clone()
    }

    /// Da el foco al buscador de la barra superior.
    pub fn focus_search(&self) {
        self.top_search.grab_focus();
    }

    pub fn navigate(&self, uri: &str) {
        if self.flap.is_folded() && self.flap.reveals_flap() {
            self.flap.set_reveal_flap(false);
        }
        if let Some(b) = self.cur() {
            b.navigate(uri, true);
        }
    }

    /// Devuelve el foco a la vista de archivos (tras usar la barra lateral, por ejemplo).
    pub fn focus_view(&self) {
        if let Some(b) = self.cur() {
            b.focus_view();
        }
    }

    pub fn open_tab(self: &Rc<Self>, uri: &str) {
        let b = Browser::new(self, uri);
        self.browsers.borrow_mut().push(b.clone());
        let page = self.tabs.append(&b.root);
        *b.page.borrow_mut() = Some(page.clone());
        self.tabs.set_selected_page(&page);
        self.refresh_chrome();
    }

    pub fn open_window(self: &Rc<Self>, uri: &str) {
        Ctx::new(&self.app, uri);
    }

    pub fn reload_all(&self) {
        let list: Vec<_> = self.browsers.borrow().clone();
        for b in list {
            b.reload();
        }
        // Tras cada operación cambia la pila de deshacer/rehacer: se refrescan las acciones.
        self.update_sensitivity();
    }

    fn editing(&self) -> bool {
        self.focus_widget().map(|w| w.is::<gtk::Editable>()).unwrap_or(false)
    }

    fn focus_widget(&self) -> Option<gtk::Widget> {
        gtk::prelude::GtkWindowExt::focus(&self.window)
    }

    fn set_enabled(&self, name: &str, on: bool) {
        if let Some(a) = self.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
            a.set_enabled(on);
        }
    }

    fn set_state(&self, name: &str, v: glib::Variant) {
        if let Some(a) = self.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
            a.set_state(&v);
        }
    }

    pub fn update_sensitivity(&self) {
        let Some(b) = self.cur() else {
            // En la pestaña de descargas no hay archivos sobre los que actuar.
            for a in [
                "back", "forward", "up", "new-folder", "paste", "copy", "cut", "delete", "trash", "rename", "duplicate",
                "compress", "copy-to", "move-to", "batch-rename", "open", "properties", "quicklook", "select-all",
                "empty-trash", "restore", "tag", "tag-clear",
            ] {
                self.set_enabled(a, false);
            }
            return;
        };
        let nsel = b.selection.selection().size();
        let ed = self.editing();
        let trash = b.is_trash();
        let writable = b.writable_dir().is_some();
        // Dentro de un archivo comprimido solo se puede leer, copiar y abrir.
        let ro = b.archive_ctx().is_some();
        let sel = nsel > 0 && !ed;
        let real_sel = sel && !trash;
        let edit_sel = real_sel && !ro;
        self.set_enabled("open", real_sel);
        self.set_enabled("cut", edit_sel || ed);
        self.set_enabled("copy", real_sel || ed);
        self.set_enabled("paste", (writable && !ed) || ed);
        self.set_enabled("duplicate", edit_sel);
        self.set_enabled("rename", edit_sel);
        self.set_enabled("batch-rename", edit_sel);
        self.set_enabled("move-to", edit_sel);
        self.set_enabled("copy-to", real_sel);
        self.set_enabled("compress", edit_sel);
        self.set_enabled("trash", edit_sel);
        self.set_enabled("delete", sel && !ro);
        self.set_enabled("restore", sel && trash);
        self.set_enabled("properties", !ed);
        self.set_enabled("quicklook", sel);
        for a in ["tag", "tag-clear"] {
            self.set_enabled(a, edit_sel);
        }
        if self.info.visible() {
            let infos = b.selected_infos();
            self.info.update(&infos, &uri_title(&b.uri()), b.selection.n_items());
        }
        self.set_enabled("select-all", !ed);
        self.set_enabled("undo", !ed && !self.undo.borrow().undo.is_empty());
        self.set_enabled("redo", !ed && !self.undo.borrow().redo.is_empty());
        self.set_enabled("new-folder", writable);
        self.set_enabled("up", !b.is_virtual());
        self.set_enabled("back", b.can_back());
        self.set_enabled("forward", b.can_forward());
        self.set_enabled("empty-trash", trash && util::trash_has_items());
    }

    pub fn refresh_chrome(self: &Rc<Self>) {
        let list: Vec<_> = self.browsers.borrow().clone();
        for b in &list {
            if let Some(p) = b.page.borrow().as_ref() {
                let (icon, title) = b.title();
                p.set_title(&title);
                p.set_icon(Some(&gio::ThemedIcon::new(icon)));
            }
        }
        if self.downloads_selected() {
            let t = crate::i18n::tr("Descargas");
            self.title_icon.set_icon_name(Some("folder-download-symbolic"));
            self.title_label.set_text(&t);
            self.window.set_title(Some(&format!("{t} — Efiles")));
            if let Some(sb) = self.sidebar.borrow().as_ref() {
                sb.select_uri("");
            }
        }
        if let Some(b) = self.cur() {
            let (icon, title) = b.title();
            self.title_icon.set_icon_name(Some(icon));
            self.title_label.set_text(&title);
            self.window.set_title(Some(&format!("{title} — Efiles")));
            b.update_pathbar();
            if let Some(sb) = self.sidebar.borrow().as_ref() {
                if b.is_searching() {
                    sb.select_uri("");
                } else {
                    sb.select_uri(&b.uri());
                }
            }
            self.syncing.set(true);
            let q = if b.search_visible() { b.search_entry.text().to_string() } else { String::new() };
            if self.top_search.text() != q {
                self.top_search.set_text(&q);
            }
            self.syncing.set(false);
        }
        self.update_sensitivity();
    }

    pub fn sync_menu_states(&self) {
        let c = config::get();
        self.set_state("view", config::view_name(&c).to_variant());
        self.set_state("sort", c.sort_key.to_variant());
        self.set_state("sort-order", (if c.sort_asc { "asc" } else { "desc" }).to_variant());
        self.set_state("group", c.group_by.to_variant());
        self.set_state("folders-first", c.folders_first.to_variant());
        self.set_state("show-hidden", c.show_hidden.to_variant());
        self.set_state("show-ext", c.show_ext.to_variant());
        self.set_state("thumbnails", c.thumbnails.to_variant());
        for (key, _, _) in COLUMNS.iter().skip(1) {
            self.set_state(&format!("col-{key}"), c.columns.iter().any(|k| k == key).to_variant());
        }
        self.set_enabled("zoom-in", c.zoom + 1 < config::ZOOMS.len());
        self.set_enabled("zoom-out", c.zoom > 0);
    }

    pub fn apply_config(self: &Rc<Self>) {
        let c = config::get();
        match c.scheme.as_str() {
            "light" => adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceLight),
            "dark" => adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark),
            _ => adw::StyleManager::default().set_color_scheme(adw::ColorScheme::Default),
        }
        let list: Vec<_> = self.browsers.borrow().clone();
        for b in &list {
            b.apply_config();
        }
        if self.last_hidden.replace(c.show_hidden) != c.show_hidden {
            self.reload_all();
        }
        self.sync_menu_states();
    }

    // ───────── ubicación manual ─────────

    fn show_location(self: &Rc<Self>) {
        let Some(b) = self.cur() else { return };
        let f = b.dir_file();
        let text = match f.path() {
            Some(p) if !b.is_virtual() => p.display().to_string(),
            _ => b.uri(),
        };
        self.loc_entry.set_text(&text);
        self.title_stack.set_visible_child_name("entry");
        self.loc_entry.grab_focus();
        self.loc_entry.select_region(0, -1);
    }

    fn hide_location(&self) {
        self.title_stack.set_visible_child_name("title");
    }

    fn go_location(self: &Rc<Self>, text: &str) {
        let Some(b) = self.cur() else { return };
        let t = text.trim();
        if t.is_empty() {
            return;
        }
        let file = if t == "~" || t.starts_with("~/") {
            gio::File::for_path(util::home_dir().join(t.trim_start_matches('~').trim_start_matches('/')))
        } else if t.contains("://") {
            gio::File::for_uri(t)
        } else if t.starts_with('/') {
            gio::File::for_path(t)
        } else {
            b.dir_file().resolve_relative_path(t)
        };
        let is_local = file.uri_scheme().as_deref() == Some("file");
        if is_local {
            match file.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
                gio::FileType::Directory => b.navigate(file.uri().as_str(), true),
                gio::FileType::Unknown => {
                    self.toast(&format!("La ubicación «{t}» no existe"));
                    return;
                }
                _ => {
                    if let Some(parent) = file.parent() {
                        if let Some(n) = file.basename() {
                            b.select_after_load(&n.to_string_lossy());
                        }
                        b.navigate(parent.uri().as_str(), true);
                    }
                }
            }
        } else {
            b.navigate(file.uri().as_str(), true);
        }
        self.hide_location();
    }

    pub fn connect_server_dialog(self: &Rc<Self>) {
        let d = adw::MessageDialog::new(
            Some(&self.window),
            Some("Conectar con servidor"),
            Some("Escribe la dirección del servidor.\n\nEjemplos:\n  sftp://usuario@servidor/carpeta\n  smb://servidor/recurso\n  ftp://servidor\n  davs://servidor/ruta"),
        );
        d.add_responses(&[("cancel", "Cancelar"), ("ok", "Conectar")]);
        d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("ok"));
        d.set_close_response("cancel");
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some("protocolo://servidor/ruta"));
        entry.set_activates_default(true);
        let mark = gtk::CheckButton::with_label("Guardar como marcador");
        bx.append(&entry);
        bx.append(&mark);
        d.set_extra_child(Some(&bx));
        let ctx = self.clone();
        let entry2 = entry.clone();
        d.connect_response(None, move |_, r| {
            if r != "ok" {
                return;
            }
            let t = entry2.text().trim().to_string();
            if !t.contains("://") {
                ctx.toast("Incluye el protocolo: sftp://, smb://, ftp://, davs://…");
                return;
            }
            if mark.is_active() {
                bookmarks::add(&gio::File::for_uri(&t).uri(), None);
            }
            ctx.navigate(&t);
        });
        d.present();
        entry.grab_focus();
    }

    fn history_menu(self: &Rc<Self>, anchor: &gtk::Button) {
        let Some(b) = self.cur() else { return };
        let hist = b.history();
        if hist.len() < 2 {
            return;
        }
        let cur = b.history_index();
        let pop = gtk::Popover::new();
        pop.set_parent(anchor);
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let start = hist.len().saturating_sub(20);
        for i in (start..hist.len()).rev() {
            let btn = gtk::Button::with_label(&uri_title(&hist[i]));
            btn.add_css_class("flat");
            if let Some(l) = btn.child().and_downcast::<gtk::Label>() {
                l.set_xalign(0.0);
                if i == cur {
                    l.add_css_class("heading");
                }
            }
            let (p, b2) = (pop.clone(), b.clone());
            btn.connect_clicked(move |_| {
                p.popdown();
                b2.go_history(i);
            });
            bx.append(&btn);
        }
        let sc = gtk::ScrolledWindow::builder()
            .child(&bx)
            .max_content_height(360)
            .propagate_natural_height(true)
            .build();
        pop.set_child(Some(&sc));
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        pop.popup();
    }

    // ───────── señales ─────────

    fn setup_signals(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.tabs.connect_selected_page_notify(move |_| {
            if let Some(c) = w.upgrade() {
                c.refresh_chrome();
            }
        });
        let w = Rc::downgrade(self);
        self.tabs.connect_page_detached(move |_, page, _| {
            if let Some(c) = w.upgrade() {
                let child = page.child();
                c.browsers
                    .borrow_mut()
                    .retain(|b| b.root.upcast_ref::<gtk::Widget>() != &child);
                if c.downloads.borrow().as_ref() == Some(&child) {
                    *c.downloads.borrow_mut() = None;
                }
            }
        });
        let w = Rc::downgrade(self);
        self.tabs.connect_n_pages_notify(move |t| {
            if t.n_pages() == 0 {
                if let Some(c) = w.upgrade() {
                    c.window.close();
                }
            }
        });
        let w = Rc::downgrade(self);
        self.window.connect_close_request(move |win| {
            if let Some(c) = w.upgrade() {
                let maxd = win.is_maximized();
                let (ww, wh) = (win.width(), win.height());
                config::update(|cfg| {
                    cfg.maximized = maxd;
                    if !maxd && ww >= 360 && wh >= 300 {
                        cfg.win_w = ww;
                        cfg.win_h = wh;
                    }
                });
                WINDOWS.with(|ws| ws.borrow_mut().retain(|x| !Rc::ptr_eq(x, &c)));
            }
            glib::Propagation::Proceed
        });
        let w = Rc::downgrade(self);
        self.window.connect_notify_local(Some("focus-widget"), move |_, _| {
            if let Some(c) = w.upgrade() {
                c.update_sensitivity();
            }
        });
        let w = Rc::downgrade(self);
        self.flap.connect_reveal_flap_notify(move |f| {
            if let Some(c) = w.upgrade() {
                c.update_lights();
                if !f.is_folded() {
                    config::update(|cfg| cfg.sidebar_visible = f.reveals_flap());
                }
            }
        });
        let w = Rc::downgrade(self);
        self.flap.connect_folded_notify(move |f| {
            if let Some(c) = w.upgrade() {
                // Ventana estrecha: la barra lateral pasa a ser un panel que se superpone.
                f.set_reveal_flap(!f.is_folded() && config::get().sidebar_visible);
                c.update_lights();
            }
        });
        self.update_lights();

        // Campo de ubicación.
        let w = Rc::downgrade(self);
        self.loc_entry.connect_activate(move |e| {
            if let Some(c) = w.upgrade() {
                c.go_location(&e.text());
            }
        });
        let fc = gtk::EventControllerFocus::new();
        let w = Rc::downgrade(self);
        fc.connect_leave(move |_| {
            if let Some(c) = w.upgrade() {
                c.hide_location();
            }
        });
        self.loc_entry.add_controller(fc);
        let kc = gtk::EventControllerKey::new();
        let w = Rc::downgrade(self);
        kc.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                if let Some(c) = w.upgrade() {
                    c.hide_location();
                    if let Some(b) = c.cur() {
                        b.root.grab_focus();
                    }
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.loc_entry.add_controller(kc);

        // Buscador de la barra superior: reenvía el texto a la búsqueda de la pestaña activa.
        let w = Rc::downgrade(self);
        self.top_search.connect_search_changed(move |e| {
            let Some(c) = w.upgrade() else { return };
            if c.syncing.get() {
                return;
            }
            let Some(b) = c.cur() else { return };
            let q = e.text().to_string();
            if q.is_empty() {
                if b.search_visible() && b.search_entry.text().is_empty() {
                    return;
                }
                if b.search_visible() {
                    b.search_entry.set_text("");
                }
            } else {
                if !b.search_visible() {
                    b.open_search_bar();
                }
                if b.search_entry.text() != q {
                    b.search_entry.set_text(&q);
                }
            }
        });
        let w = Rc::downgrade(self);
        self.top_search.connect_stop_search(move |_| {
            if let Some(c) = w.upgrade() {
                if let Some(b) = c.cur() {
                    b.hide_search();
                    c.refresh_chrome();
                }
            }
        });
        let w = Rc::downgrade(self);
        self.top_search.connect_activate(move |_| {
            if let Some(c) = w.upgrade() {
                if let Some(b) = c.cur() {
                    b.focus_view();
                }
            }
        });

        // Historial con clic derecho.
        for btn in [&self.back_btn, &self.fwd_btn] {
            let g = gtk::GestureClick::new();
            g.set_button(3);
            let w = Rc::downgrade(self);
            let anchor = btn.clone();
            g.connect_pressed(move |_, _, _, _| {
                if let Some(c) = w.upgrade() {
                    c.history_menu(&anchor);
                }
            });
            btn.add_controller(g);
        }

        // Escape cierra la búsqueda.
        let kc = gtk::EventControllerKey::new();
        let w = Rc::downgrade(self);
        kc.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                if let Some(c) = w.upgrade() {
                    if let Some(b) = c.cur() {
                        if b.search_visible() {
                            b.hide_search();
                            return glib::Propagation::Stop;
                        }
                    }
                }
            }
            glib::Propagation::Proceed
        });
        self.window.add_controller(kc);

        // Ratón: botones laterales atrás/adelante.
        let g = gtk::GestureClick::new();
        g.set_button(0);
        let w = Rc::downgrade(self);
        g.connect_pressed(move |gesture, _, _, _| {
            let Some(c) = w.upgrade() else { return };
            match gesture.current_button() {
                8 => {
                    if let Some(b) = c.cur() {
                        b.back();
                    }
                }
                9 => {
                    if let Some(b) = c.cur() {
                        b.forward();
                    }
                }
                _ => {}
            }
        });
        self.window.add_controller(g);
    }

    // ───────── acciones ─────────

    fn action(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Ctx>) + 'static) {
        let a = gio::SimpleAction::new(name, None);
        let w = Rc::downgrade(self);
        a.connect_activate(move |_, _| {
            if let Some(c) = w.upgrade() {
                f(&c);
            }
        });
        self.window.add_action(&a);
    }

    fn action_str(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Ctx>, String) + 'static) {
        let a = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        let w = Rc::downgrade(self);
        a.connect_activate(move |_, p| {
            if let (Some(c), Some(s)) = (w.upgrade(), p.and_then(|p| p.get::<String>())) {
                f(&c, s);
            }
        });
        self.window.add_action(&a);
    }

    fn action_int(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Ctx>, i32) + 'static) {
        let a = gio::SimpleAction::new(name, Some(glib::VariantTy::INT32));
        let w = Rc::downgrade(self);
        a.connect_activate(move |_, p| {
            if let (Some(c), Some(i)) = (w.upgrade(), p.and_then(|p| p.get::<i32>())) {
                f(&c, i);
            }
        });
        self.window.add_action(&a);
    }

    fn toggle(self: &Rc<Self>, name: &str, init: bool, f: impl Fn(&Rc<Ctx>, bool) + 'static) {
        let a = gio::SimpleAction::new_stateful(name, None, &init.to_variant());
        let w = Rc::downgrade(self);
        a.connect_activate(move |a, _| {
            let cur = a.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            a.change_state(&(!cur).to_variant());
        });
        a.connect_change_state(move |a, v| {
            let Some(v) = v.and_then(|v| v.get::<bool>()) else { return };
            a.set_state(&v.to_variant());
            if let Some(c) = w.upgrade() {
                f(&c, v);
            }
        });
        self.window.add_action(&a);
    }

    fn radio(self: &Rc<Self>, name: &str, init: &str, f: impl Fn(&Rc<Ctx>, String) + 'static) {
        let a = gio::SimpleAction::new_stateful(name, Some(glib::VariantTy::STRING), &init.to_variant());
        let w = Rc::downgrade(self);
        a.connect_activate(|a, p| {
            if let Some(p) = p {
                a.change_state(p);
            }
        });
        a.connect_change_state(move |a, v| {
            let Some(v) = v.and_then(|v| v.get::<String>()) else { return };
            a.set_state(&v.to_variant());
            if let Some(c) = w.upgrade() {
                f(&c, v);
            }
        });
        self.window.add_action(&a);
    }

    fn sel_paths(&self) -> Vec<std::path::PathBuf> {
        self.sel_files().iter().filter_map(|f| f.path()).collect()
    }

    fn sel_files(&self) -> Vec<gio::File> {
        self.cur().map(|b| b.selected_files()).unwrap_or_default()
    }

    fn setup_actions(self: &Rc<Self>) {
        let cfg = config::get();

        // Abrir
        self.action("open", |c| {
            if let Some(b) = c.cur() {
                b.open_selected();
            }
        });
        self.action_int("open-with", |c, i| {
            let files = c.sel_files();
            let app = c.open_with.borrow().get(i as usize).cloned();
            if let Some(app) = app {
                let lc = gdk::Display::default().map(|d| d.app_launch_context());
                if let Err(e) = app.launch(&files, lc.as_ref()) {
                    c.toast(&format!("No se pudo abrir: {}", e.message()));
                }
            }
        });
        self.action("open-with-dialog", |c| {
            if let Some(f) = c.sel_files().into_iter().next() {
                ops::open_with_dialog(c, f, false);
            }
        });
        self.action("set-default-app", |c| {
            if let Some(f) = c.sel_files().into_iter().next() {
                ops::open_with_dialog(c, f, true);
            }
        });
        self.action("open-new-tab", |c| {
            for f in c.sel_files() {
                c.open_tab(f.uri().as_str());
            }
        });
        self.action("open-new-window", |c| {
            for f in c.sel_files() {
                c.open_window(f.uri().as_str());
            }
        });
        self.action("terminal", |c| {
            let dir = c
                .sel_files()
                .first()
                .and_then(|f| f.path())
                .filter(|p| p.is_dir())
                .or_else(|| c.cur().and_then(|b| b.writable_dir()));
            match dir {
                Some(d) => ops::open_terminal(c, &d),
                None => c.toast("No hay una carpeta local donde abrir la terminal"),
            }
        });
        self.action("show-containing", |c| {
            if let Some(b) = c.cur() {
                b.show_in_containing_folder();
            }
        });

        // Portapapeles
        self.action("copy", |c| {
            if c.editing() {
                if let Some(w) = c.focus_widget() {
                    let _ = w.activate_action("clipboard.copy", None);
                }
                return;
            }
            ops::copy_to_clipboard(c, c.sel_files(), false);
        });
        self.action("cut", |c| {
            if c.editing() {
                if let Some(w) = c.focus_widget() {
                    let _ = w.activate_action("clipboard.cut", None);
                }
                return;
            }
            ops::copy_to_clipboard(c, c.sel_files(), true);
        });
        self.action("paste", |c| {
            if c.editing() {
                if let Some(w) = c.focus_widget() {
                    let _ = w.activate_action("clipboard.paste", None);
                }
                return;
            }
            ops::paste(c);
        });
        self.action("duplicate", |c| ops::duplicate(c, c.sel_files()));

        // Organizar
        self.action("rename", |c| {
            let files = c.sel_files();
            if files.len() > 1 {
                batchrename::show(c, files);
            } else if let Some(f) = files.into_iter().next() {
                ops::rename(c, f);
            }
        });
        self.action("batch-rename", |c| batchrename::show(c, c.sel_files()));
        self.action("quicklook", crate::quicklook::toggle);
        self.toggle("toggle-info", false, |c, v| {
            c.info.widget.set_reveal_child(v);
            c.update_sensitivity();
        });
        self.action_str("tag", |c, name| {
            let paths = c.sel_paths();
            if let Err(e) = crate::tags::toggle(&paths, &name) {
                c.toast(&format!("No se pudo etiquetar: {e}"));
            }
            c.reload_all();
        });
        self.action("tag-clear", |c| {
            for p in c.sel_paths() {
                let _ = crate::tags::set(&p, &[]);
            }
            c.reload_all();
        });
        self.action("move-to", |c| ops::move_copy_to(c, c.sel_files(), true));
        self.action("copy-to", |c| ops::move_copy_to(c, c.sel_files(), false));
        self.action("trash", |c| ops::trash(c, c.sel_files()));
        self.action("delete", |c| ops::delete_permanently(c, c.sel_files()));
        self.action("restore", |c| ops::restore(c, c.sel_files()));
        self.action("empty-trash", ops::empty_trash);
        self.action("undo", ops::undo);
        self.action("redo", ops::redo);

        // Crear
        self.action("new-folder", |c| {
            if let Some(d) = c.cur().and_then(|b| b.writable_dir()) {
                ops::new_folder(c, d);
            } else {
                c.toast("No se puede crear una carpeta aquí");
            }
        });
        self.action_str("new-doc", |c, t| {
            if let Some(d) = c.cur().and_then(|b| b.writable_dir()) {
                ops::new_from_template(c, d, if t.is_empty() { None } else { Some(PathBuf::from(t)) });
            } else {
                c.toast("No se puede crear un documento aquí");
            }
        });

        // Comprimir
        self.action("compress", |c| ops::compress(c, c.sel_files()));
        self.action("extract-here", |c| {
            if let Some(p) = c.sel_files().first().and_then(|f| f.path()) {
                ops::extract(c, p, None);
            }
        });
        self.action("extract-to", |c| {
            if let Some(p) = c.sel_files().first().and_then(|f| f.path()) {
                let c2 = c.clone();
                ops::choose_folder(c, "Extraer en…", move |dest| ops::extract(&c2, p.clone(), Some(dest)));
            }
        });

        // Marcadores
        self.action("bookmark-selected", |c| {
            for f in c.sel_files() {
                bookmarks::add(f.uri().as_str(), None);
            }
            c.toast("Añadido a marcadores");
        });
        self.action("bookmark-add", |c| {
            if let Some(b) = c.cur() {
                bookmarks::add(&b.uri(), None);
                c.toast("Carpeta añadida a marcadores");
            }
        });

        // Scripts y extensiones
        self.action_str("script", |c, path| {
            let Some(b) = c.cur() else { return };
            let files = b.selected_files();
            let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
            let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
            let cwd = b.writable_dir().unwrap_or_else(util::home_dir);
            let env = vec![
                (
                    "NAUTILUS_SCRIPT_SELECTED_FILE_PATHS".to_string(),
                    paths.iter().map(|p| format!("{}\n", p.display())).collect::<String>(),
                ),
                (
                    "NAUTILUS_SCRIPT_SELECTED_URIS".to_string(),
                    uris.iter().map(|u| format!("{u}\n")).collect::<String>(),
                ),
                ("NAUTILUS_SCRIPT_CURRENT_URI".to_string(), b.uri()),
                ("EFILES_SELECTED_FILE_PATHS".to_string(), paths.iter().map(|p| format!("{}\n", p.display())).collect::<String>()),
                ("EFILES_SELECTED_URIS".to_string(), uris.iter().map(|u| format!("{u}\n")).collect::<String>()),
                ("EFILES_CURRENT_URI".to_string(), b.uri()),
            ];
            let args: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
            let label = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            ops::run_command(c, PathBuf::from(path), args, cwd, env, label);
        });
        self.action("set-default", |c| match crate::defaults::set_default() {
            Ok(()) => c.toast("Efiles es ahora el explorador predeterminado"),
            Err(e) => c.toast(&format!("No se pudo establecer: {e}")),
        });
        self.action_int("ext-action", |c, i| {
            let loaded = ext::loaded();
            let Some(e) = loaded.actions.get(i as usize) else { return };
            let Some(b) = c.cur() else { return };
            let files = b.selected_files();
            let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
            let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
            let cwd = b.writable_dir().unwrap_or_else(util::home_dir);
            let cmd = ext::expand(&e.exec, &paths, &cwd, &uris);
            ops::run_command(c, PathBuf::from("sh"), vec!["-c".into(), cmd], cwd, vec![], e.name.clone());
        });

        // Selección
        self.action("select-all", |c| {
            if c.editing() {
                if let Some(e) = c.focus_widget().and_then(|w| w.dynamic_cast::<gtk::Editable>().ok()) {
                    e.select_region(0, -1);
                }
                return;
            }
            if let Some(b) = c.cur() {
                b.select_all();
            }
        });
        self.action("invert-selection", |c| {
            if let Some(b) = c.cur() {
                b.invert_selection();
            }
        });
        self.action("select-pattern", |c| {
            let c2 = c.clone();
            dialogs::ask_text(
                c.window.upcast_ref(),
                "Seleccionar elementos por patrón",
                "Usa comodines: * (cualquier texto) y ? (un carácter). Ejemplo: *.png",
                "*",
                "Seleccionar",
                false,
                move |p| {
                    if let Some(b) = c2.cur() {
                        b.select_matching(p.trim());
                    }
                },
            );
        });
        self.action("properties", |c| {
            let mut files = c.sel_files();
            if files.is_empty() {
                if let Some(b) = c.cur() {
                    if !b.is_virtual() {
                        files.push(b.dir_file());
                    }
                }
            }
            properties::show(c, files);
        });

        // Navegación
        self.action("back", |c| {
            if let Some(b) = c.cur() {
                b.back();
            }
        });
        self.action("forward", |c| {
            if let Some(b) = c.cur() {
                b.forward();
            }
        });
        self.action("up", |c| {
            if let Some(b) = c.cur() {
                b.go_up();
            }
        });
        self.action("home", |c| c.navigate(gio::File::for_path(util::home_dir()).uri().as_str()));
        self.action("reload", |c| c.reload_all());
        self.action("location", |c| c.show_location());
        self.action_str("goto", |c, uri| c.navigate(&uri));
        // Como en Finder, Ctrl+F lleva el foco al campo de búsqueda (Esc lo cierra).
        self.action("search", |c| {
            if let Some(b) = c.cur() {
                b.show_search(None);
            }
        });
        self.action("connect-server", |c| c.connect_server_dialog());

        // Pestañas y ventanas
        self.action("new-tab", |c| {
            let uri = c
                .cur()
                .map(|b| b.uri())
                .unwrap_or_else(|| gio::File::for_path(util::home_dir()).uri().to_string());
            c.open_tab(&uri);
        });
        self.action("close-tab", |c| {
            if let Some(p) = c.tabs.selected_page() {
                c.tabs.close_page(&p);
            }
        });
        self.action("new-window", |c| {
            let uri = c
                .cur()
                .map(|b| b.uri())
                .unwrap_or_else(|| gio::File::for_path(util::home_dir()).uri().to_string());
            c.open_window(&uri);
        });
        self.action("next-tab", |c| {
            c.tabs.select_next_page();
        });
        self.action("prev-tab", |c| {
            c.tabs.select_previous_page();
        });
        self.action("toggle-sidebar", |c| c.flap.set_reveal_flap(!c.flap.reveals_flap()));

        // Vista
        self.radio("view", config::view_name(&cfg), |c, v| {
            config::update(|x| match v.as_str() {
                "grid" => {
                    x.grid_view = true;
                    x.view_ext.clear();
                }
                "list" => {
                    x.grid_view = false;
                    x.view_ext.clear();
                }
                other => x.view_ext = other.to_string(),
            });
            c.apply_config();
        });
        self.action("zoom-in", |c| {
            config::update(|x| x.zoom = (x.zoom + 1).min(config::ZOOMS.len() - 1));
            c.apply_config();
        });
        self.action("zoom-out", |c| {
            config::update(|x| x.zoom = x.zoom.saturating_sub(1));
            c.apply_config();
        });
        self.action("zoom-reset", |c| {
            config::update(|x| x.zoom = 2);
            c.apply_config();
        });
        self.radio("sort", &cfg.sort_key, |c, v| {
            config::update(|x| x.sort_key = v.clone());
            c.apply_config();
            for b in c.browsers.borrow().iter() {
                b.sync_sort_indicator();
            }
        });
        self.radio("sort-order", if cfg.sort_asc { "asc" } else { "desc" }, |c, v| {
            config::update(|x| x.sort_asc = v == "asc");
            c.apply_config();
            for b in c.browsers.borrow().iter() {
                b.sync_sort_indicator();
            }
        });
        self.radio("group", &cfg.group_by, |c, v| {
            config::update(|x| x.group_by = v.clone());
            c.apply_config();
        });
        self.toggle("folders-first", cfg.folders_first, |c, v| {
            config::update(|x| x.folders_first = v);
            c.apply_config();
        });
        self.toggle("show-hidden", cfg.show_hidden, |c, v| {
            config::update(|x| x.show_hidden = v);
            c.apply_config();
        });
        self.toggle("show-ext", cfg.show_ext, |c, v| {
            config::update(|x| x.show_ext = v);
            c.apply_config();
        });
        self.toggle("thumbnails", cfg.thumbnails, |c, v| {
            config::update(|x| x.thumbnails = v);
            c.apply_config();
        });
        for (key, _, _) in COLUMNS.iter().skip(1) {
            let key = key.to_string();
            let on = cfg.columns.contains(&key);
            self.toggle(&format!("col-{key}"), on, move |c, v| {
                config::update(|x| {
                    x.columns.retain(|k| *k != key);
                    if v {
                        x.columns.push(key.clone());
                    }
                });
                c.apply_config();
            });
        }

        // Aplicación
        self.action("preferences", prefs::show);
        self.action("downloads", |c| c.open_downloads());
        self.action("new-download", |c| {
            c.open_downloads();
            crate::downloads_ui::new_download_dialog(c, "");
        });
        self.action("browser-integration", crate::browser_integration::dialog);
        self.action("shortcuts", shortcuts_window);
        self.action("about", |c| {
            let a = adw::AboutWindow::builder()
                .transient_for(&c.window)
                .application_name("Efiles")
                .application_icon("org.efiles.Efiles")
                .developer_name("Efiles")
                .version(env!("CARGO_PKG_VERSION"))
                .comments("Efiles es un explorador de archivos para Linux escrito en Rust, con diseño inspirado en macOS.")
                .license_type(gtk::License::Gpl30)
                .release_notes_version(env!("CARGO_PKG_VERSION"))
                .release_notes(util::release_notes_html())
                .build();
            a.present();
        });
    }
}

fn view_menu() -> gio::Menu {
    let m = gio::Menu::new();
    let s = gio::Menu::new();
    s.append_item(&mi_str("Como iconos", "win.view", "grid"));
    s.append_item(&mi_str("Como lista", "win.view", "list"));
    s.append_item(&mi_str("Como columnas", "win.view", "columns"));
    s.append_item(&mi_str("Como galería", "win.view", "gallery"));
    m.append_section(None, &s);

    let s = gio::Menu::new();
    s.append(Some("Iconos más grandes"), Some("win.zoom-in"));
    s.append(Some("Iconos más pequeños"), Some("win.zoom-out"));
    s.append(Some("Tamaño predeterminado"), Some("win.zoom-reset"));
    m.append_section(None, &s);

    let s = gio::Menu::new();
    for (k, l) in [
        ("name", "Nombre"),
        ("modified", "Fecha de modificación"),
        ("accessed", "Fecha de acceso"),
        ("created", "Fecha de creación"),
        ("size", "Tamaño"),
        ("kind", "Tipo"),
    ] {
        s.append_item(&mi_str(l, "win.sort", k));
    }
    m.append_section(Some("Ordenar por"), &s);

    let s = gio::Menu::new();
    s.append_item(&mi_str("Ascendente", "win.sort-order", "asc"));
    s.append_item(&mi_str("Descendente", "win.sort-order", "desc"));
    s.append(Some("Carpetas primero"), Some("win.folders-first"));
    m.append_section(None, &s);

    let s = gio::Menu::new();
    s.append_item(&mi_str("Ninguno", "win.group", "none"));
    s.append_item(&mi_str("Tipo", "win.group", "type"));
    s.append_item(&mi_str("Fecha de modificación", "win.group", "date"));
    m.append_section(Some("Agrupar por"), &s);

    let s = gio::Menu::new();
    let cols = gio::Menu::new();
    for (key, title, _) in COLUMNS.iter().skip(1) {
        cols.append(Some(title), Some(&format!("win.col-{key}")));
    }
    s.append_submenu(Some("Columnas de la lista"), &cols);
    s.append(Some("Mostrar panel de información"), Some("win.toggle-info"));
    s.append(Some("Mostrar archivos ocultos"), Some("win.show-hidden"));
    s.append(Some("Mostrar extensiones"), Some("win.show-ext"));
    s.append(Some("Mostrar miniaturas"), Some("win.thumbnails"));
    m.append_section(None, &s);
    m
}

/// Submenú «Etiquetas» con los siete colores.
pub fn tags_menu() -> gio::Menu {
    let m = gio::Menu::new();
    for (name, _) in crate::tags::TAGS {
        m.append_item(&mi_str(name, "win.tag", name));
    }
    m.append(Some("Quitar etiquetas"), Some("win.tag-clear"));
    m
}

fn main_menu() -> gio::Menu {
    let m = gio::Menu::new();
    let s = gio::Menu::new();
    s.append(Some("Nueva ventana"), Some("win.new-window"));
    s.append(Some("Nueva pestaña"), Some("win.new-tab"));
    s.append(Some("Nueva carpeta"), Some("win.new-folder"));
    s.append(Some("Conectar con servidor…"), Some("win.connect-server"));
    m.append_section(None, &s);
    let s = gio::Menu::new();
    s.append(Some("Gestor de descargas"), Some("win.downloads"));
    s.append(Some("Nueva descarga…"), Some("win.new-download"));
    s.append(Some("Integración con navegadores…"), Some("win.browser-integration"));
    m.append_section(None, &s);
    let s = gio::Menu::new();
    s.append(Some("Deshacer"), Some("win.undo"));
    s.append(Some("Rehacer"), Some("win.redo"));
    s.append(Some("Seleccionar todo"), Some("win.select-all"));
    s.append(Some("Invertir selección"), Some("win.invert-selection"));
    s.append(Some("Seleccionar por patrón…"), Some("win.select-pattern"));
    m.append_section(None, &s);
    let s = gio::Menu::new();
    s.append(Some("Propiedades de la carpeta"), Some("win.properties"));
    s.append(Some("Abrir terminal aquí"), Some("win.terminal"));
    s.append(Some("Vaciar la papelera"), Some("win.empty-trash"));
    m.append_section(None, &s);
    let s = gio::Menu::new();
    s.append(Some("Preferencias"), Some("win.preferences"));
    s.append(Some("Atajos de teclado"), Some("win.shortcuts"));
    s.append(Some("Acerca de Efiles"), Some("win.about"));
    m.append_section(None, &s);
    m
}

pub fn setup_accels(app: &adw::Application) {
    let table: &[(&str, &[&str])] = &[
        ("win.new-window", &["<Ctrl>N"]),
        ("win.new-tab", &["<Ctrl>T"]),
        ("win.downloads", &["<Ctrl>J"]),
        ("win.close-tab", &["<Ctrl>W"]),
        ("win.location", &["<Ctrl>L"]),
        ("win.search", &["<Ctrl>F"]),
        ("win.show-hidden", &["<Ctrl>H"]),
        ("win.select-all", &["<Ctrl>A"]),
        ("win.invert-selection", &["<Ctrl><Shift>A"]),
        ("win.copy", &["<Ctrl>C"]),
        ("win.cut", &["<Ctrl>X"]),
        ("win.paste", &["<Ctrl>V"]),
        ("win.undo", &["<Ctrl>Z"]),
        ("win.redo", &["<Ctrl><Shift>Z", "<Ctrl>Y"]),
        ("win.new-folder", &["<Ctrl><Shift>N"]),
        ("win.rename", &["F2"]),
        ("win.trash", &["Delete", "KP_Delete"]),
        ("win.delete", &["<Shift>Delete", "<Shift>KP_Delete"]),
        ("win.back", &["<Alt>Left"]),
        ("win.forward", &["<Alt>Right"]),
        ("win.up", &["<Alt>Up"]),
        ("win.home", &["<Alt>Home"]),
        ("win.view('grid')", &["<Ctrl>1"]),
        ("win.view('list')", &["<Ctrl>2"]),
        ("win.quicklook", &["space"]),
        ("win.toggle-info", &["<Ctrl><Alt>I"]),
        ("win.view('columns')", &["<Ctrl>3"]),
        ("win.view('gallery')", &["<Ctrl>4"]),
        ("win.select-pattern", &["<Ctrl>S"]),
        ("win.properties", &["<Alt>Return", "<Ctrl>I"]),
        ("win.zoom-in", &["<Ctrl>plus", "<Ctrl>equal", "<Ctrl>KP_Add"]),
        ("win.zoom-out", &["<Ctrl>minus", "<Ctrl>KP_Subtract"]),
        ("win.zoom-reset", &["<Ctrl>0"]),
        ("win.reload", &["F5", "<Ctrl>R"]),
        ("win.preferences", &["<Ctrl>comma"]),
        ("win.shortcuts", &["<Ctrl>question"]),
        ("win.next-tab", &["<Ctrl>Page_Down"]),
        ("win.prev-tab", &["<Ctrl>Page_Up"]),
        ("win.toggle-sidebar", &["F9"]),
        ("win.open-new-tab", &["<Ctrl><Shift>Return"]),
        ("app.quit", &["<Ctrl>Q"]),
    ];
    for (action, keys) in table {
        app.set_accels_for_action(action, keys);
    }
}

fn shortcuts_window(ctx: &Rc<Ctx>) {
    let win = adw::Window::builder()
        .transient_for(&ctx.window)
        .modal(true)
        .default_width(480)
        .default_height(640)
        .title("Atajos de teclado")
        .build();
    let tv = crate::compat::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    let page = adw::PreferencesPage::new();
    let groups: &[(&str, &[(&str, &str)])] = &[
        (
            "Ventanas y pestañas",
            &[
                ("Ctrl + N", "Nueva ventana"),
                ("Ctrl + T", "Nueva pestaña"),
                ("Ctrl + W", "Cerrar pestaña o ventana"),
                ("Ctrl + Re Pág / Av Pág", "Cambiar de pestaña"),
                ("F9", "Mostrar u ocultar la barra lateral"),
                ("Ctrl + Q", "Salir"),
            ],
        ),
        (
            "Navegación",
            &[
                ("Ctrl + L", "Introducir una ubicación"),
                ("Alt + ←", "Volver"),
                ("Alt + →", "Avanzar"),
                ("Alt + ↑", "Subir un nivel"),
                ("Alt + Inicio", "Carpeta personal"),
                ("Ctrl + Mayús + Intro", "Abrir la carpeta en una pestaña nueva"),
                ("F5 / Ctrl + R", "Actualizar"),
            ],
        ),
        (
            "Archivos",
            &[
                ("Ctrl + C / X / V", "Copiar / Cortar / Pegar"),
                ("Ctrl + Z", "Deshacer"),
                ("Ctrl + Mayús + Z", "Rehacer"),
                ("Ctrl + Mayús + N", "Crear carpeta"),
                ("F2", "Renombrar"),
                ("Supr", "Enviar a la papelera"),
                ("Mayús + Supr", "Eliminar permanentemente"),
                ("Alt + Intro / Ctrl + I", "Propiedades"),
            ],
        ),
        (
            "Selección y búsqueda",
            &[
                ("Ctrl + A", "Seleccionar todo"),
                ("Ctrl + Mayús + A", "Invertir selección"),
                ("Ctrl + S", "Seleccionar elementos por patrón"),
                ("Ctrl + F", "Buscar (Esc para cerrar)"),
                ("Arrastrar en un espacio vacío", "Seleccionar con un rectángulo"),
                ("Clic en un espacio vacío", "Quitar la selección"),
            ],
        ),
        (
            "Vista",
            &[
                ("Ctrl + 1", "Vista de iconos"),
                ("Ctrl + 2", "Vista de lista"),
                ("Ctrl + 3", "Vista en columnas"),
                ("Ctrl + 4", "Vista de galería"),
                ("Espacio", "Vista rápida"),
                ("Ctrl + Alt + I", "Panel de información"),
                ("Ctrl + H", "Mostrar archivos ocultos"),
                ("Ctrl + + / − / 0", "Ampliar / reducir / restablecer iconos"),
                ("Ctrl + ,", "Preferencias"),
                ("Ctrl + ?", "Atajos de teclado"),
            ],
        ),
    ];
    for (title, items) in groups {
        let g = adw::PreferencesGroup::new();
        g.set_title(title);
        for (k, d) in items.iter() {
            let r = adw::ActionRow::new();
            r.set_title(d);
            let l = gtk::Label::new(Some(k));
            l.add_css_class("dim-label");
            r.add_suffix(&l);
            g.add(&r);
        }
        page.add(&g);
    }
    tv.set_content(Some(&page));
    win.set_content(Some(&tv.root));
    win.present();
}

/// Botones de ventana estilo macOS. Son cajas de tamaño fijo (no botones de GTK) para que ningún
/// tema pueda estirarlos; el símbolo aparece al pasar el ratón por el grupo.
pub(crate) fn traffic_lights() -> gtk::Box {
    let group = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    group.add_css_class("traffic-lights");
    group.set_valign(gtk::Align::Center);
    group.set_halign(gtk::Align::Start);
    group.set_hexpand(false);
    group.set_vexpand(false);
    let defs = [
        ("close", "window-close-symbolic", "Cerrar"),
        ("minimize", "window-minimize-symbolic", "Minimizar"),
        ("maximize", "window-maximize-symbolic", "Maximizar o restaurar"),
    ];
    for (name, icon, tip) in defs {
        let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dot.add_css_class("traffic");
        dot.add_css_class(name);
        dot.set_size_request(12, 12);
        dot.set_halign(gtk::Align::Center);
        dot.set_valign(gtk::Align::Center);
        dot.set_hexpand(false);
        dot.set_vexpand(false);
        dot.set_overflow(gtk::Overflow::Hidden);
        dot.set_tooltip_text(Some(tip));
        let img = gtk::Image::from_icon_name(icon);
        img.set_pixel_size(8);
        img.set_hexpand(true);
        img.set_vexpand(true);
        img.set_halign(gtk::Align::Center);
        img.set_valign(gtk::Align::Center);
        dot.append(&img);
        let click = gtk::GestureClick::new();
        click.set_button(1);
        click.connect_pressed(|g, _, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
        });
        let d = dot.downgrade();
        click.connect_released(move |_, _, _, _| {
            let Some(dot) = d.upgrade() else { return };
            let Some(win) = dot.root().and_downcast::<gtk::Window>() else { return };
            match name {
                "close" => win.close(),
                "minimize" => win.minimize(),
                _ => {
                    if win.is_maximized() {
                        win.unmaximize()
                    } else {
                        win.maximize()
                    }
                }
            }
        });
        dot.add_controller(click);
        group.append(&dot);
    }
    let motion = gtk::EventControllerMotion::new();
    let g1 = group.downgrade();
    motion.connect_enter(move |_, _, _| {
        if let Some(g) = g1.upgrade() {
            g.add_css_class("hover");
        }
    });
    let g2 = group.downgrade();
    motion.connect_leave(move |_| {
        if let Some(g) = g2.upgrade() {
            g.remove_css_class("hover");
        }
    });
    group.add_controller(motion);
    group
}
