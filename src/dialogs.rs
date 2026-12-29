use crate::fileops::Res;
use crate::util;
use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;

pub fn ask_text(
    parent: &gtk::Window,
    heading: &str,
    body: &str,
    initial: &str,
    ok: &str,
    select_stem: bool,
    cb: impl Fn(String) + 'static,
) {
    let d = adw::MessageDialog::new(Some(parent), Some(heading), if body.is_empty() { None } else { Some(body) });
    d.add_responses(&[("cancel", "Cancelar"), ("ok", ok)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    let entry = gtk::Entry::new();
    entry.set_text(initial);
    entry.set_activates_default(true);
    entry.set_width_chars(36);
    d.set_extra_child(Some(&entry));
    let e2 = entry.clone();
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            let t = e2.text().to_string();
            if !t.trim().is_empty() {
                cb(t);
            }
        }
    });
    d.present();
    entry.grab_focus();
    if select_stem {
        let n = util::split_ext(initial).0.chars().count() as i32;
        glib::idle_add_local_once(move || entry.select_region(0, n));
    }
}

pub fn confirm(
    parent: &gtk::Window,
    heading: &str,
    body: &str,
    ok: &str,
    destructive: bool,
    cb: impl Fn() + 'static,
) {
    let d = adw::MessageDialog::new(Some(parent), Some(heading), Some(body));
    d.add_responses(&[("cancel", "Cancelar"), ("ok", ok)]);
    d.set_response_appearance(
        "ok",
        if destructive {
            adw::ResponseAppearance::Destructive
        } else {
            adw::ResponseAppearance::Suggested
        },
    );
    d.set_default_response(Some("cancel"));
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            cb();
        }
    });
    d.present();
}

pub fn alert(parent: &gtk::Window, heading: &str, body: &str) {
    let d = adw::MessageDialog::new(Some(parent), Some(heading), Some(body));
    d.add_response("ok", "Aceptar");
    d.set_default_response(Some("ok"));
    d.present();
}

pub fn conflict(parent: &gtk::Window, src: &Path, dst: &Path, reply: mpsc::Sender<(Res, bool)>) {
    let name = dst
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let desc = |p: &Path| -> String {
        match std::fs::symlink_metadata(p) {
            Ok(m) => {
                let size = if m.is_dir() {
                    "Carpeta".to_string()
                } else {
                    util::format_size(m.len())
                };
                let date = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|d| glib::DateTime::from_unix_local(d.as_secs() as i64).ok())
                    .map(|d| util::human_date(&d))
                    .unwrap_or_default();
                format!("{size} · {date}")
            }
            Err(_) => String::new(),
        }
    };
    let body = format!(
        "En «{}» ya existe un elemento con el nombre «{}».\n\nExistente: {}\nNuevo: {}",
        dst.parent().map(|p| p.display().to_string()).unwrap_or_default(),
        name,
        desc(dst),
        desc(src)
    );
    let d = adw::MessageDialog::new(Some(parent), Some("¿Reemplazar el elemento?"), Some(&body));
    d.add_responses(&[
        ("cancel", "Cancelar"),
        ("skip", "Omitir"),
        ("both", "Conservar ambos"),
        ("replace", "Reemplazar"),
    ]);
    d.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
    d.set_default_response(Some("both"));
    d.set_close_response("cancel");
    let all = gtk::CheckButton::with_label("Aplicar a todos los conflictos");
    d.set_extra_child(Some(&all));
    d.connect_response(None, move |_, r| {
        let res = match r {
            "skip" => Res::Skip,
            "both" => Res::KeepBoth,
            "replace" => Res::Replace,
            _ => Res::Cancel,
        };
        let _ = reply.send((res, all.is_active()));
    });
    d.present();
}

/// Ventana de progreso de una operación de archivos.
pub struct Progress {
    win: gtk::Window,
    bar: gtk::ProgressBar,
    label: gtk::Label,
}

impl Progress {
    pub fn new(parent: &gtk::Window, title: &str, on_cancel: impl Fn() + 'static) -> Rc<Progress> {
        let win = gtk::Window::builder()
            .transient_for(parent)
            .modal(false)
            .resizable(false)
            .default_width(380)
            .title(title)
            .build();
        let b = gtk::Box::new(gtk::Orientation::Vertical, 10);
        b.set_margin_top(18);
        b.set_margin_bottom(18);
        b.set_margin_start(20);
        b.set_margin_end(20);
        let t = gtk::Label::new(Some(title));
        t.add_css_class("heading");
        t.set_halign(gtk::Align::Start);
        let label = gtk::Label::new(None);
        label.set_halign(gtk::Align::Start);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        label.add_css_class("dim-label");
        let bar = gtk::ProgressBar::new();
        bar.set_show_text(true);
        let cancel = gtk::Button::with_label("Cancelar");
        cancel.set_halign(gtk::Align::End);
        cancel.connect_clicked(move |_| on_cancel());
        b.append(&t);
        b.append(&label);
        b.append(&bar);
        b.append(&cancel);
        win.set_child(Some(&b));
        Rc::new(Progress { win, bar, label })
    }
    pub fn show(&self) {
        self.win.present();
    }
    pub fn update(&self, done: u64, total: u64, name: &str) {
        let f = (done as f64 / total.max(1) as f64).clamp(0.0, 1.0);
        self.bar.set_fraction(f);
        self.bar
            .set_text(Some(&format!("{} de {}", util::format_size(done), util::format_size(total))));
        if !name.is_empty() {
            self.label.set_text(name);
        }
    }
    /// Porcentaje 0–100; un valor mayor indica «sin dato» (barra que pulsa).
    pub fn set_percent(&self, pct: u32, name: &str) {
        if pct > 100 {
            self.bar.pulse();
            self.bar.set_text(None);
        } else {
            self.bar.set_fraction(pct as f64 / 100.0);
            self.bar.set_text(Some(&format!("{pct} %")));
        }
        if !name.is_empty() {
            self.label.set_text(name);
        }
    }
    pub fn close(&self) {
        self.win.destroy();
    }
}

thread_local! {
    pub static LAST_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
}
