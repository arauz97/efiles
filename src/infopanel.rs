//! Panel de información (a la derecha): vista previa y propiedades de la selección.
use crate::{quicklook, tags, util};
use adw::prelude::*;
use gtk::gio;

pub struct InfoPanel {
    pub widget: gtk::Revealer,
    pic: gtk::Picture,
    name: gtk::Label,
    details: gtk::Label,
    tags: gtk::Label,
}

impl InfoPanel {
    pub fn new() -> InfoPanel {
        let pic = gtk::Picture::new();
        pic.set_can_shrink(true);
        pic.set_content_fit(gtk::ContentFit::Contain);
        pic.set_size_request(220, 170);
        let name = gtk::Label::new(None);
        name.add_css_class("title-4");
        name.set_wrap(true);
        name.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        name.set_justify(gtk::Justification::Center);
        name.set_max_width_chars(24);
        let details = gtk::Label::new(None);
        details.add_css_class("dim-label");
        details.set_wrap(true);
        details.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        details.set_xalign(0.0);
        details.set_max_width_chars(30);
        details.set_selectable(true);
        let tg = gtk::Label::new(None);
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 10);
        bx.add_css_class("info-panel");
        bx.set_margin_top(16);
        bx.set_margin_bottom(16);
        bx.set_margin_start(14);
        bx.set_margin_end(14);
        bx.set_size_request(250, -1);
        for w in [pic.upcast_ref::<gtk::Widget>(), name.upcast_ref(), tg.upcast_ref(), details.upcast_ref()] {
            bx.append(w);
        }
        let sc = gtk::ScrolledWindow::builder().child(&bx).hscrollbar_policy(gtk::PolicyType::Never).build();
        let frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        frame.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        frame.append(&sc);
        let widget = gtk::Revealer::new();
        widget.set_transition_type(gtk::RevealerTransitionType::SlideLeft);
        widget.set_child(Some(&frame));
        widget.set_reveal_child(false);
        InfoPanel { widget, pic, name, details, tags: tg }
    }

    pub fn visible(&self) -> bool {
        self.widget.reveals_child()
    }

    /// `folder` se usa cuando no hay selección.
    pub fn update(&self, infos: &[gio::FileInfo], folder: &str, count: u32) {
        match infos {
            [] => {
                self.pic.set_paintable(util::folder_texture().as_ref());
                self.name.set_text(folder);
                self.details.set_text(&format!("{count} elementos"));
                self.tags.set_text("");
            }
            [one] => {
                self.pic.set_paintable(quicklook::paintable(one, 400).as_ref());
                self.name.set_text(&one.display_name());
                self.details.set_text(&quicklook::summary(one));
                let t = util::file_of(one)
                    .and_then(|f| f.path())
                    .map(|p| tags::dots_markup(&p))
                    .unwrap_or_default();
                if t.is_empty() {
                    self.tags.set_text("");
                } else {
                    self.tags.set_markup(t.trim());
                }
            }
            many => {
                self.pic.set_paintable(None::<&gtk::gdk::Paintable>);
                let total: u64 = many.iter().filter(|i| !util::is_dir(i)).map(|i| i.size().max(0) as u64).sum();
                self.name.set_text(&format!("{} elementos", many.len()));
                self.details.set_text(&format!("Tamaño total: {}", util::format_size(total)));
                self.tags.set_text("");
            }
        }
    }
}
