//! Ventana de propiedades: información, permisos y metadatos de imagen.
use crate::compat::RowExt;
use crate::{util, window::Ctx};
use adw::prelude::*;
use gtk::{gio, glib};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

const NOCANCEL: Option<&gio::Cancellable> = None;

fn row(title: &str, value: &str) -> adw::ActionRow {
    let r = adw::ActionRow::new();
    r.set_title(&util::escape_markup(title));
    r.set_subtitle(&util::escape_markup(value));
    r.add_css_class("property");
    r
}

fn date(d: Option<glib::DateTime>) -> String {
    d.and_then(|d| d.to_local().ok())
        .and_then(|d| d.format("%A %-d %B %Y, %H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "—".into())
}

fn count_tree(p: &Path, size: &AtomicU64, items: &AtomicU64, cancel: &AtomicBool) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(m) = std::fs::symlink_metadata(p) else { return };
    if m.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                items.fetch_add(1, Ordering::Relaxed);
                count_tree(&e.path(), size, items, cancel);
            }
        }
    } else {
        size.fetch_add(m.len(), Ordering::Relaxed);
    }
}

fn image_info(path: &Path) -> Vec<(String, String)> {
    let mut out = vec![];
    if let Some((fmt, w, h)) = gtk::gdk_pixbuf::Pixbuf::file_info(path) {
        out.push(("Dimensiones".to_string(), format!("{w} × {h} píxeles")));
        if let Some(n) = fmt.description() {
            out.push(("Formato".to_string(), n.to_string()));
        }
    }
    if let Ok(f) = std::fs::File::open(path) {
        let mut br = std::io::BufReader::new(f);
        if let Ok(ex) = exif::Reader::new().read_from_container(&mut br) {
            let tags = [
                (exif::Tag::Make, "Fabricante"),
                (exif::Tag::Model, "Cámara"),
                (exif::Tag::LensModel, "Objetivo"),
                (exif::Tag::DateTimeOriginal, "Fecha de captura"),
                (exif::Tag::ExposureTime, "Exposición"),
                (exif::Tag::FNumber, "Apertura"),
                (exif::Tag::PhotographicSensitivity, "ISO"),
                (exif::Tag::FocalLength, "Distancia focal"),
                (exif::Tag::Software, "Software"),
            ];
            for (t, label) in tags {
                if let Some(f) = ex.get_field(t, exif::In::PRIMARY) {
                    let v = f.display_value().with_unit(&ex).to_string();
                    out.push((label.to_string(), v.trim_matches('"').to_string()));
                }
            }
        }
    }
    out
}

pub fn show(ctx: &Rc<Ctx>, files: Vec<gio::File>) {
    if files.is_empty() {
        return;
    }
    let win = adw::Window::builder()
        .transient_for(&ctx.window)
        .default_width(460)
        .default_height(640)
        .modal(false)
        .build();
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let c = cancel.clone();
        win.connect_close_request(move |_| {
            c.store(true, Ordering::Relaxed);
            glib::Propagation::Proceed
        });
    }
    let tv = crate::compat::ToolbarView::new();
    let hb = adw::HeaderBar::new();
    tv.add_top_bar(&hb);
    let page = adw::PreferencesPage::new();
    tv.set_content(Some(&page));
    win.set_content(Some(&tv.root));

    let infos: Vec<gio::FileInfo> = files
        .iter()
        .filter_map(|f| f.query_info(util::ATTRS, gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, NOCANCEL).ok())
        .collect();
    if infos.is_empty() {
        return;
    }

    // Cabecera con icono y nombre.
    let head = adw::PreferencesGroup::new();
    let hbx = gtk::Box::new(gtk::Orientation::Vertical, 6);
    hbx.set_halign(gtk::Align::Center);
    let img = gtk::Image::new();
    img.set_pixel_size(84);
    img.add_css_class("prop-icon");
    let name_label = gtk::Label::new(None);
    name_label.add_css_class("title-2");
    name_label.set_wrap(true);
    name_label.set_selectable(true);
    name_label.set_justify(gtk::Justification::Center);
    hbx.append(&img);
    hbx.append(&name_label);
    head.add(&hbx);
    page.add(&head);

    let info_group = adw::PreferencesGroup::new();
    page.add(&info_group);

    let size_row = row("Tamaño", "Calculando…");
    let single = infos.len() == 1;

    if single {
        let info = &infos[0];
        let file = &files[0];
        let is_dir = info.file_type() == gio::FileType::Directory;
        name_label.set_text(&info.display_name());
        if is_dir {
            if let Some(t) = util::folder_texture() {
                img.set_paintable(Some(&t));
            }
        } else if let Some(icon) = info.icon() {
            img.set_from_gicon(&icon);
        }
        win.set_title(Some(&format!("Propiedades de «{}»", info.display_name())));
        info_group.add(&row("Tipo", &util::kind_description(info)));
        if let Some(ct) = info.content_type() {
            info_group.add(&row("Tipo MIME", &ct));
        }
        info_group.add(&size_row);
        if info.is_symlink() {
            if let Some(t) = info.symlink_target() {
                info_group.add(&row("Enlace a", &t.to_string_lossy()));
            }
        }
        let loc = file
            .parent()
            .map(|p| p.parse_name().to_string())
            .unwrap_or_else(|| "/".into());
        info_group.add(&row("Ubicación", &loc));
        info_group.add(&row("Modificado", &date(info.modification_date_time())));
        info_group.add(&row("Último acceso", &date(util::info_time(info, "time::access"))));
        info_group.add(&row("Creado", &date(util::info_time(info, "time::created"))));
        if let (Some(u), Some(g)) = (info.attribute_string("owner::user"), info.attribute_string("owner::group")) {
            info_group.add(&row("Propietario", &format!("{u} ({g})")));
        }

        // Imagen.
        if let Some(path) = file.path() {
            if !is_dir && info.content_type().map(|c| c.starts_with("image/")).unwrap_or(false) {
                let meta = image_info(&path);
                if !meta.is_empty() {
                    let g = adw::PreferencesGroup::new();
                    g.set_title("Imagen");
                    for (k, v) in meta {
                        g.add(&row(&k, &v));
                    }
                    page.add(&g);
                }
            }
            if let Some(p) = file.path() {
                perms_group(ctx, &page, &p, is_dir);
            }
            // Información aportada por extensiones.
            let infos = crate::ext::loaded().infos;
            if !infos.is_empty() && !is_dir {
                let g = adw::PreferencesGroup::new();
                g.set_title("Extensiones");
                for e in infos {
                    let r = row(&e.name, "…");
                    g.add(&r);
                    let p2 = path.clone();
                    let exec = e.exec.clone();
                    glib::spawn_future_local(async move {
                        let out = gio::spawn_blocking(move || crate::ext::run_info(&exec, &p2))
                            .await
                            .unwrap_or_default();
                        r.set_subtitle(&util::escape_markup(if out.is_empty() { "—" } else { &out }));
                    });
                }
                page.add(&g);
            }
            // Tamaño.
            if is_dir {
                spawn_size(vec![path], &size_row, &cancel, true);
            } else {
                size_row.set_subtitle(&format!(
                    "{} ({} bytes)",
                    util::format_size(info.size().max(0) as u64),
                    info.size()
                ));
            }
        } else {
            size_row.set_subtitle(&util::format_size(info.size().max(0) as u64));
        }

        // Aplicación predeterminada.
        if !is_dir {
            if let Some(ct) = info.content_type() {
                if let Some(app) = gio::AppInfo::default_for_type(&ct, false) {
                    let g = adw::PreferencesGroup::new();
                    let r = adw::ActionRow::new();
                    r.set_title("Abrir con");
                    r.set_subtitle(&app.name());
                    let b = gtk::Button::with_label("Cambiar…");
                    b.set_valign(gtk::Align::Center);
                    let ctx2 = ctx.clone();
                    let f2 = file.clone();
                    b.connect_clicked(move |_| crate::ops::open_with_dialog(&ctx2, f2.clone(), true));
                    r.add_suffix(&b);
                    g.add(&r);
                    page.add(&g);
                }
            }
        }
    } else {
        img.set_icon_name(Some("edit-copy-symbolic"));
        name_label.set_text(&format!("{} elementos", infos.len()));
        win.set_title(Some("Propiedades"));
        let nfolders = infos.iter().filter(|i| util::is_dir(i)).count();
        info_group.add(&row(
            "Contenido",
            &format!("{} archivos, {} carpetas", infos.len() - nfolders, nfolders),
        ));
        info_group.add(&size_row);
        let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
        spawn_size(paths, &size_row, &cancel, false);
        if let Some(p) = files[0].parent() {
            info_group.add(&row("Ubicación", &p.parse_name()));
        }
    }
    win.present();
}

fn spawn_size(paths: Vec<PathBuf>, row: &adw::ActionRow, cancel: &Arc<AtomicBool>, show_items: bool) {
    let size = Arc::new(AtomicU64::new(0));
    let items = Arc::new(AtomicU64::new(0));
    let done = Arc::new(AtomicBool::new(false));
    {
        let (s, i, d, c) = (size.clone(), items.clone(), done.clone(), cancel.clone());
        std::thread::spawn(move || {
            for p in &paths {
                count_tree(p, &s, &i, &c);
            }
            d.store(true, Ordering::Relaxed);
        });
    }
    let row = row.clone();
    let cancel = cancel.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
        let fin = done.load(Ordering::Relaxed);
        let mut text = util::format_size(size.load(Ordering::Relaxed));
        if show_items {
            text.push_str(&format!(" · {} elementos", items.load(Ordering::Relaxed)));
        }
        if !fin {
            text.push_str(" …");
        }
        row.set_subtitle(&text);
        if fin || cancel.load(Ordering::Relaxed) {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// Aplica `new` a las carpetas; a los archivos les da los mismos bits de lectura/escritura
/// y conserva su bit de ejecución actual (solo donde haya lectura).
fn chmod_recursive(p: &Path, new: u32) {
    if let Ok(m) = std::fs::symlink_metadata(p) {
        if m.file_type().is_symlink() {
            return;
        }
        if m.is_dir() {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(new));
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    chmod_recursive(&e.path(), new);
                }
            }
        } else {
            let cur = m.permissions().mode();
            let rw = new & 0o666;
            let exec = (cur & 0o111) & ((new >> 2) & 0o111);
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(rw | exec));
        }
    }
}

fn perms_group(ctx: &Rc<Ctx>, page: &adw::PreferencesPage, path: &Path, is_dir: bool) {
    let Ok(meta) = std::fs::metadata(path) else { return };
    let mode = meta.permissions().mode() & 0o7777;
    let owned = unsafe { libc::geteuid() } == std::os::unix::fs::MetadataExt::uid(&meta) || unsafe { libc::geteuid() } == 0;
    let g = adw::PreferencesGroup::new();
    g.set_title("Permisos");
    if !owned {
        g.set_description(Some("Solo el propietario puede cambiar los permisos."));
    }
    let labels: [(&str, u32); 3] = [("Propietario", 6), ("Grupo", 3), ("Otros", 0)];
    let mut combos: Vec<(gtk::DropDown, u32)> = vec![];
    let opts_dir = ["Sin acceso", "Solo lectura", "Lectura y escritura"];
    for (label, shift) in labels {
        let r = adw::ActionRow::new();
        r.set_title(label);
        let bits = (mode >> shift) & 7;
        let sel: u32 = match bits & 6 {
            6 => 2,
            4 => 1,
            _ => 0,
        };
        let items: &[&str] = &opts_dir;
        let dd = gtk::DropDown::from_strings(items);
        dd.set_selected(sel);
        dd.set_valign(gtk::Align::Center);
        dd.set_sensitive(owned);
        r.add_suffix(&dd);
        g.add(&r);
        combos.push((dd, shift));
    }
    let exec = crate::compat::switch_row();
    exec.set_title("Permitir ejecutar como programa");
    exec.set_active(mode & 0o100 != 0);
    exec.set_sensitive(owned);
    if !is_dir {
        g.add(&exec);
    }
    let rec = crate::compat::switch_row();
    rec.set_title("Aplicar a los elementos contenidos");
    rec.set_sensitive(owned);
    if is_dir {
        g.add(&rec);
    }
    let octal = adw::ActionRow::new();
    octal.set_title("Modo octal");
    octal.set_subtitle(&format!("{mode:04o}"));
    g.add(&octal);

    let apply = gtk::Button::with_label("Aplicar permisos");
    apply.add_css_class("suggested-action");
    apply.set_halign(gtk::Align::End);
    apply.set_margin_top(8);
    apply.set_sensitive(owned);
    let p = path.to_path_buf();
    let ctx2 = ctx.clone();
    let octal2 = octal.clone();
    apply.connect_clicked(move |_| {
        let mut new = mode & !0o777;
        for (dd, shift) in &combos {
            let bits = match dd.selected() {
                2 => 6,
                1 => 4,
                _ => 0,
            };
            new |= bits << shift;
        }
        if is_dir || exec.is_active() {
            // Las carpetas necesitan «x» donde haya lectura; en archivos, solo si se permite ejecutar.
            for shift in [6u32, 3, 0] {
                if (new >> shift) & 4 != 0 {
                    new |= 1 << shift;
                }
            }
        }
        let res = if is_dir && rec.is_active() {
            chmod_recursive(&p, new);
            Ok(())
        } else {
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(new))
        };
        match res {
            Ok(()) => {
                octal2.set_subtitle(&format!("{new:04o}"));
                ctx2.toast("Permisos actualizados");
                ctx2.reload_all();
            }
            Err(e) => ctx2.toast(&format!("No se pudieron cambiar los permisos: {e}")),
        }
    });
    page.add(&g);
    let bg = adw::PreferencesGroup::new();
    bg.add(&apply);
    page.add(&bg);
}
