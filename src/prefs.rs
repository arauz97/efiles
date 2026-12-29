use crate::compat::RowExt;
use crate::{config, window::Ctx};
use adw::prelude::*;
use gtk::glib;
use std::rc::Rc;

pub fn show(ctx: &Rc<Ctx>) {
    let cfg = config::get();
    let win = adw::PreferencesWindow::new();
    win.set_transient_for(Some(&ctx.window));
    win.set_modal(true);
    win.set_title(Some("Preferencias"));
    win.set_default_size(560, 640);
    win.set_search_enabled(false);

    let page = adw::PreferencesPage::new();
    page.set_title("General");
    page.set_icon_name(Some("preferences-system-symbolic"));

    // Comportamiento
    let g = adw::PreferencesGroup::new();
    g.set_title("Comportamiento");
    let single = crate::compat::switch_row();
    single.set_title("Abrir con un solo clic");
    single.set_subtitle("Si está desactivado, se abre con doble clic");
    single.set_active(cfg.single_click);
    let exec = adw::ComboRow::new();
    exec.set_title("Archivos ejecutables");
    exec.set_subtitle("Qué hacer al abrir un programa o script");
    exec.set_model(Some(&gtk::StringList::new(&["Preguntar", "Ejecutar", "Mostrar contenido"])));
    exec.set_selected(match cfg.exec_behavior.as_str() {
        "run" => 1,
        "view" => 2,
        _ => 0,
    });
    let first = crate::compat::switch_row();
    first.set_title("Carpetas antes que archivos");
    first.set_active(cfg.folders_first);
    g.add(&single);
    g.add(&exec);
    g.add(&first);
    page.add(&g);

    // Explorador predeterminado
    let g = adw::PreferencesGroup::new();
    g.set_title("Explorador de archivos predeterminado");
    let def_row = adw::ActionRow::new();
    def_row.set_title("Usar Efiles para abrir carpetas");
    let def_btn = gtk::Button::new();
    def_btn.set_valign(gtk::Align::Center);
    def_row.add_suffix(&def_btn);
    let refresh_default = {
        let (row, btn) = (def_row.clone(), def_btn.clone());
        Rc::new(move || {
            if crate::defaults::is_default() {
                row.set_subtitle("Efiles es el explorador predeterminado");
                btn.set_label("Restablecer");
                btn.remove_css_class("suggested-action");
            } else {
                let cur = crate::defaults::current_default_name().unwrap_or_else(|| "ninguno".into());
                row.set_subtitle(&format!("Ahora se usa: {cur}"));
                btn.set_label("Establecer");
                btn.add_css_class("suggested-action");
            }
        })
    };
    refresh_default();
    {
        let (win2, refresh) = (win.clone(), refresh_default.clone());
        def_btn.connect_clicked(move |_| {
            let res = if crate::defaults::is_default() {
                crate::defaults::reset_default().map(|_| "Se ha restablecido el explorador predeterminado del sistema")
            } else {
                crate::defaults::set_default().map(|_| "Efiles es ahora el explorador predeterminado")
            };
            let msg = match res {
                Ok(m) => m.to_string(),
                Err(e) => format!("No se pudo cambiar: {e}"),
            };
            win2.add_toast(adw::Toast::builder().title(crate::util::escape_markup(&msg)).build());
            refresh();
        });
    }
    g.add(&def_row);
    page.add(&g);

    // Selector de archivos del sistema
    let g = adw::PreferencesGroup::new();
    g.set_title("Selector de archivos del sistema");
    g.set_description(Some("Cuando un navegador u otra aplicación pida abrir o guardar un archivo, se mostrará Efiles."));
    let fc_row = crate::compat::switch_row();
    fc_row.set_title("Usar Efiles al abrir y guardar archivos");
    fc_row.set_subtitle("Se aplica a las aplicaciones que usan xdg-desktop-portal; ciérralas y ábrelas de nuevo");
    fc_row.set_active(crate::chooser::is_enabled());
    {
        let win2 = win.clone();
        fc_row.connect_active_notify(move |r| {
            let on = r.is_active();
            if on == crate::chooser::is_enabled() {
                return;
            }
            let res = if on { crate::chooser::enable() } else { crate::chooser::disable() };
            let msg = match res {
                Ok(()) if on => "Efiles es ahora el selector de archivos del sistema".to_string(),
                Ok(()) => "Se ha restablecido el selector de archivos del sistema".to_string(),
                Err(e) => format!("No se pudo cambiar: {e}"),
            };
            win2.add_toast(adw::Toast::builder().title(crate::util::escape_markup(&msg)).build());
        });
    }
    g.add(&fc_row);
    let test_row = adw::ActionRow::new();
    test_row.set_title("Probar el selector");
    test_row.set_subtitle("Abre el selector tal como lo verán las demás aplicaciones");
    let test_btn = gtk::Button::with_label("Probar");
    test_btn.set_valign(gtk::Align::Center);
    test_row.add_suffix(&test_btn);
    {
        let (win2, ctx) = (win.clone(), ctx.clone());
        test_btn.connect_clicked(move |_| {
            let Some(app) = ctx.window.application().and_downcast::<adw::Application>() else { return };
            let req = crate::chooser::parse(
                crate::chooser::Mode::Open,
                "Prueba del selector",
                &glib::VariantDict::new(None).end(),
            );
            let win3 = win2.clone();
            crate::chooser::show(
                &app,
                req,
                Box::new(move |out| {
                    let msg = match out {
                        Some(o) => format!("Seleccionado: {}", o.uris.join(", ")),
                        None => "Cancelado".to_string(),
                    };
                    win3.add_toast(adw::Toast::builder().title(crate::util::escape_markup(&msg)).build());
                }),
            );
        });
    }
    g.add(&test_row);
    page.add(&g);

    // Vista
    let g = adw::PreferencesGroup::new();
    g.set_title("Vista");
    let hidden = crate::compat::switch_row();
    hidden.set_title("Mostrar archivos ocultos");
    hidden.set_active(cfg.show_hidden);
    let exts = crate::compat::switch_row();
    exts.set_title("Mostrar extensiones de archivo");
    exts.set_active(cfg.show_ext);
    let thumbs = crate::compat::switch_row();
    thumbs.set_title("Mostrar miniaturas");
    thumbs.set_subtitle("Vistas previas de imágenes, vídeos y documentos");
    thumbs.set_active(cfg.thumbnails);
    let zoom = adw::ComboRow::new();
    zoom.set_title("Tamaño de iconos");
    zoom.set_model(Some(&gtk::StringList::new(&config::ZOOM_NAMES)));
    zoom.set_selected(cfg.zoom as u32);
    let view = adw::ComboRow::new();
    view.set_title("Vista predeterminada");
    view.set_model(Some(&gtk::StringList::new(&["Iconos", "Lista"])));
    view.set_selected(if cfg.grid_view { 0 } else { 1 });
    for r in [&hidden, &exts, &thumbs] {
        g.add(r);
    }
    g.add(&zoom);
    g.add(&view);
    page.add(&g);

    // Columnas
    let g = adw::PreferencesGroup::new();
    g.set_title("Columnas de la vista de lista");
    let mut col_rows = vec![];
    for (key, title, _) in crate::browser::COLUMNS.iter().skip(1) {
        let r = crate::compat::switch_row();
        r.set_title(title);
        r.set_active(cfg.columns.iter().any(|c| c == key));
        g.add(&r);
        col_rows.push((key.to_string(), r));
    }
    page.add(&g);
    let col_rows = Rc::new(col_rows);

    // Búsqueda
    let g = adw::PreferencesGroup::new();
    g.set_title("Búsqueda");
    let scope = adw::ComboRow::new();
    scope.set_title("Ámbito predeterminado");
    scope.set_model(Some(&gtk::StringList::new(&[
        "Esta carpeta y subcarpetas",
        "Solo esta carpeta",
        "Índice del sistema (LocalSearch)",
    ])));
    scope.set_selected(cfg.search_scope);
    g.add(&scope);
    page.add(&g);

    // Apariencia
    let g = adw::PreferencesGroup::new();
    g.set_title("Apariencia");
    let scheme = adw::ComboRow::new();
    scheme.set_title("Tema");
    scheme.set_model(Some(&gtk::StringList::new(&["Seguir al sistema", "Claro", "Oscuro"])));
    scheme.set_selected(match cfg.scheme.as_str() {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    });
    g.add(&scheme);
    let lang = adw::ComboRow::new();
    lang.set_title("Idioma");
    lang.set_subtitle("Se aplica al reiniciar Efiles");
    lang.set_model(Some(&gtk::StringList::new(&["Español", "English", "Automático"])));
    lang.set_selected(match cfg.lang.as_str() {
        "en" => 1,
        "auto" => 2,
        _ => 0,
    });
    g.add(&lang);
    page.add(&g);
    win.add(&page);
    lang.connect_selected_notify(|r| {
        let v = ["es", "en", "auto"][r.selected().min(2) as usize];
        config::update(|c| c.lang = v.into());
    });

    let apply = {
        let ctx = ctx.clone();
        let col_rows = col_rows.clone();
        let (single, exec, first, hidden, exts, thumbs, zoom, view, scope, scheme) = (
            single.clone(),
            exec.clone(),
            first.clone(),
            hidden.clone(),
            exts.clone(),
            thumbs.clone(),
            zoom.clone(),
            view.clone(),
            scope.clone(),
            scheme.clone(),
        );
        Rc::new(move || {
            let cols: Vec<String> = col_rows
                .iter()
                .filter(|(_, r)| r.is_active())
                .map(|(k, _)| k.clone())
                .collect();
            config::update(|c| {
                c.single_click = single.is_active();
                c.exec_behavior = ["ask", "run", "view"][exec.selected().min(2) as usize].into();
                c.folders_first = first.is_active();
                c.show_hidden = hidden.is_active();
                c.show_ext = exts.is_active();
                c.thumbnails = thumbs.is_active();
                c.zoom = zoom.selected() as usize;
                c.grid_view = view.selected() == 0;
                c.search_scope = scope.selected();
                c.scheme = ["system", "light", "dark"][scheme.selected().min(2) as usize].into();
                c.columns = cols;
            });
            ctx.apply_config();
        })
    };
    macro_rules! hook_switch {
        ($($w:ident),*) => { $( { let a = apply.clone(); $w.connect_active_notify(move |_| a()); } )* };
    }
    macro_rules! hook_combo {
        ($($w:ident),*) => { $( { let a = apply.clone(); $w.connect_selected_notify(move |_| a()); } )* };
    }
    hook_switch!(single, first, hidden, exts, thumbs);
    hook_combo!(exec, zoom, view, scope, scheme);
    for (_, r) in col_rows.iter() {
        let a = apply.clone();
        r.connect_active_notify(move |_| a());
    }
    win.present();
}
