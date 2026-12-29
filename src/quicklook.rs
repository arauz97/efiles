//! Vista rápida (barra espaciadora) y vista previa compartida con el panel de información.
use crate::{ops, util, window::Ctx};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static OPEN: RefCell<Option<glib::WeakRef<adw::Window>>> = const { RefCell::new(None) };
}

/// Imagen, miniatura o icono grande de un elemento.
pub fn paintable(info: &gio::FileInfo, size: i32) -> Option<gdk::Paintable> {
    let mime = info.content_type().map(|m| m.to_string()).unwrap_or_default();
    if !util::is_dir(info) {
        if let Some(path) = util::file_of(info).and_then(|f| f.path()) {
            if mime.starts_with("image/") && info.size() < 60_000_000 {
                if let Ok(pb) = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, size, size, true) {
                    return Some(gdk::Texture::for_pixbuf(&pb).upcast());
                }
            }
        }
        if let Some(tp) = info.attribute_byte_string("thumbnail::path").filter(|_| !info.boolean("thumbnail::failed")) {
            if let Ok(t) = gdk::Texture::from_filename(std::path::PathBuf::from(tp.to_string())) {
                return Some(t.upcast());
            }
        }
    } else if let Some(t) = util::folder_texture() {
        return Some(t.upcast());
    }
    let (icon, disp) = (info.icon()?, gdk::Display::default()?);
    Some(
        gtk::IconTheme::for_display(&disp)
            .lookup_by_gicon(&icon, size.min(256), 1, gtk::TextDirection::None, gtk::IconLookupFlags::empty())
            .upcast(),
    )
}

/// Resumen de propiedades en varias líneas.
pub fn summary(info: &gio::FileInfo) -> String {
    let mut l = vec![format!(
        "{} — {}",
        util::kind_description(info),
        if util::is_dir(info) { "--".to_string() } else { util::format_size(info.size().max(0) as u64) }
    )];
    if let Some(d) = util::info_time(info, "time::modified") {
        l.push(format!("Modificado: {}", util::human_date(&d)));
    }
    if let Some(d) = util::info_time(info, "time::created") {
        l.push(format!("Creado: {}", util::human_date(&d)));
    }
    if let Some(p) = util::file_of(info).and_then(|f| f.path()) {
        if let Some(parent) = p.parent() {
            l.push(format!("Ubicación: {}", parent.display()));
        }
        let mime = info.content_type().map(|m| m.to_string()).unwrap_or_default();
        if mime.starts_with("image/") {
            if let Some((_, w, h)) = gtk::gdk_pixbuf::Pixbuf::file_info(&p) {
                l.push(format!("Dimensiones: {w} × {h} px"));
            }
        }
    }
    l.join("\n")
}

fn text_preview(info: &gio::FileInfo) -> Option<String> {
    use std::io::Read;
    let mime = info.content_type()?.to_string();
    let textish = mime.starts_with("text/") || mime.contains("json") || mime.contains("xml") || mime.contains("javascript") || mime.contains("x-shellscript") || mime.contains("toml") || mime.contains("yaml");
    if !textish {
        return None;
    }
    let path = util::file_of(info)?.path()?;
    let mut buf = vec![0u8; 64 * 1024];
    let n = std::fs::File::open(path).ok()?.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(String::from_utf8_lossy(&buf).to_string())
}

/// Abre o cierra la vista rápida del primer elemento seleccionado.
pub fn toggle(ctx: &Rc<Ctx>) {
    let open = OPEN.with(|o| o.borrow().as_ref().and_then(|w| w.upgrade()));
    if let Some(w) = open {
        w.close();
        return;
    }
    let Some(b) = ctx.cur() else { return };
    let Some(info) = b.selected_infos().into_iter().next() else { return };
    let win = adw::Window::builder()
        .transient_for(&ctx.window)
        .title(info.display_name().as_str())
        .default_width(760)
        .default_height(560)
        .build();
    win.add_css_class("efiles");
    win.add_css_class("quicklook");
    let header = adw::HeaderBar::new();
    header.add_css_class("finder-header");
    header.set_title_widget(Some(&gtk::Label::new(Some(&info.display_name()))));
    let open_btn = gtk::Button::with_label("Abrir");
    {
        let (c, i, w) = (ctx.clone(), info.clone(), win.downgrade());
        open_btn.connect_clicked(move |_| {
            ops::open_info(&c, &i);
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
    }
    header.pack_end(&open_btn);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.set_margin_top(12);
    body.set_margin_bottom(12);
    body.set_margin_start(16);
    body.set_margin_end(16);
    if let Some(text) = text_preview(&info) {
        let tv = gtk::TextView::new();
        tv.set_editable(false);
        tv.set_monospace(true);
        tv.set_cursor_visible(false);
        tv.set_wrap_mode(gtk::WrapMode::WordChar);
        tv.buffer().set_text(&text);
        tv.set_left_margin(8);
        tv.set_top_margin(8);
        body.append(&gtk::ScrolledWindow::builder().child(&tv).vexpand(true).build());
    } else {
        let pic = gtk::Picture::new();
        pic.set_can_shrink(true);
        pic.set_content_fit(gtk::ContentFit::Contain);
        pic.set_vexpand(true);
        pic.set_paintable(paintable(&info, 1400).as_ref());
        body.append(&pic);
    }
    let meta = gtk::Label::new(Some(&summary(&info)));
    meta.add_css_class("dim-label");
    meta.set_justify(gtk::Justification::Center);
    meta.set_selectable(false);
    body.append(&meta);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&header);
    root.append(&body);
    win.set_content(Some(&root));
    let keys = gtk::EventControllerKey::new();
    let w = win.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if matches!(key, gdk::Key::space | gdk::Key::Escape) {
            if let Some(w) = w.upgrade() {
                w.close();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.add_controller(keys);
    OPEN.with(|o| *o.borrow_mut() = Some(win.downgrade()));
    win.present();
}
