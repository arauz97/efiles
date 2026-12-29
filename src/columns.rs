//! Vista de columnas (como Finder): cada carpeta seleccionada abre una columna a su derecha
//! y, al elegir un archivo, la última columna muestra su vista previa e información.
use crate::browser::Browser;
use crate::{config, ops, properties, util};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

const ATTRS: &str = "standard::name,standard::display-name,standard::type,standard::icon,standard::is-hidden,\
standard::is-backup,standard::content-type,standard::size,standard::target-uri,standard::symlink-target,\
time::modified,time::created,access::can-read,thumbnail::path,thumbnail::failed";

pub struct Columns {
    pub widget: gtk::ScrolledWindow,
    holder: gtk::Box,
    browser: Weak<Browser>,
    cols: RefCell<Vec<gtk::Widget>>,
    root_uri: RefCell<String>,
    suppress: Cell<bool>,
}

fn is_dir(i: &gio::FileInfo) -> bool {
    util::is_dir(i)
}

impl Columns {
    pub fn new(b: &Rc<Browser>) -> Rc<Columns> {
        let holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        holder.add_css_class("columns-holder");
        let widget = gtk::ScrolledWindow::builder()
            .child(&holder)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .vexpand(true)
            .build();
        Rc::new(Columns {
            widget,
            holder,
            browser: Rc::downgrade(b),
            cols: RefCell::new(vec![]),
            root_uri: RefCell::new(String::new()),
            suppress: Cell::new(false),
        })
    }

    /// Reconstruye las columnas partiendo de la carpeta indicada.
    pub fn set_root(self: &Rc<Self>, uri: &str) {
        if *self.root_uri.borrow() == uri && !self.cols.borrow().is_empty() {
            return;
        }
        *self.root_uri.borrow_mut() = uri.to_string();
        self.truncate(0);
        self.add_dir(&gio::File::for_uri(uri));
    }

    fn truncate(&self, keep: usize) {
        let mut cols = self.cols.borrow_mut();
        while cols.len() > keep {
            if let Some(w) = cols.pop() {
                self.holder.remove(&w);
            }
        }
    }

    fn scroll_end(&self) {
        let adj = self.widget.hadjustment();
        glib::idle_add_local_once(move || adj.set_value(adj.upper() - adj.page_size()));
    }

    fn add_dir(self: &Rc<Self>, dir: &gio::File) {
        let dl = gtk::DirectoryList::new(Some(ATTRS), Some(dir));
        dl.set_monitored(true);
        let filter = gtk::CustomFilter::new(|o| {
            let Some(i) = o.downcast_ref::<gio::FileInfo>() else { return false };
            config::get().show_hidden || !(i.is_hidden() || i.is_backup())
        });
        let fm = gtk::FilterListModel::new(Some(dl), Some(filter));
        let sorter = gtk::CustomSorter::new(|a, b| {
            let (Some(a), Some(b)) = (a.downcast_ref::<gio::FileInfo>(), b.downcast_ref::<gio::FileInfo>()) else {
                return gtk::Ordering::Equal;
            };
            let (da, db) = (is_dir(a), is_dir(b));
            if da != db {
                return if da { gtk::Ordering::Smaller } else { gtk::Ordering::Larger };
            }
            util::natural_cmp(&a.display_name().to_lowercase(), &b.display_name().to_lowercase()).into()
        });
        let sm = gtk::SortListModel::new(Some(fm), Some(sorter));
        let sel = gtk::SingleSelection::new(Some(sm));
        sel.set_autoselect(false);
        sel.set_can_unselect(true);

        let factory = gtk::SignalListItemFactory::new();
        let me = Rc::downgrade(self);
        factory.connect_setup(move |_, obj| {
            let Some(li) = obj.downcast_ref::<gtk::ListItem>() else { return };
            let bx = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            bx.add_css_class("name-cell");
            let img = gtk::Image::new();
            img.set_pixel_size(20);
            let l = gtk::Label::new(None);
            l.set_xalign(0.0);
            l.set_hexpand(true);
            l.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            let chev = gtk::Image::from_icon_name("go-next-symbolic");
            chev.add_css_class("dim-label");
            bx.append(&img);
            bx.append(&l);
            bx.append(&chev);
            li.set_child(Some(&bx));
            // Menú contextual.
            let g = gtk::GestureClick::new();
            g.set_button(3);
            let (me, wli) = (me.clone(), li.downgrade());
            g.connect_pressed(move |gesture, _, x, y| {
                let (Some(c), Some(li)) = (me.upgrade(), wli.upgrade()) else { return };
                let Some(info) = li.item().and_downcast::<gio::FileInfo>() else { return };
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if let Some(w) = gesture.widget() {
                    c.context_menu(&w, &info, x, y);
                }
            });
            bx.add_controller(g);
        });
        factory.connect_bind(|_, obj| {
            let Some(li) = obj.downcast_ref::<gtk::ListItem>() else { return };
            let Some(info) = li.item().and_downcast::<gio::FileInfo>() else { return };
            let Some(bx) = li.child().and_downcast::<gtk::Box>() else { return };
            let (Some(img), Some(chev)) = (bx.first_child().and_downcast::<gtk::Image>(), bx.last_child()) else {
                return;
            };
            match info.icon() {
                Some(ic) if !is_dir(&info) => img.set_from_gicon(&ic),
                _ => match util::folder_texture() {
                    Some(t) if is_dir(&info) => img.set_paintable(Some(&t)),
                    _ => img.set_icon_name(Some("folder")),
                },
            }
            if let Some(l) = img.next_sibling().and_downcast::<gtk::Label>() {
                l.set_text(&crate::browser::display_label(&info));
            }
            chev.set_visible(is_dir(&info));
        });

        let view = gtk::ListView::new(Some(sel.clone()), Some(factory));
        view.add_css_class("column-list");
        let me = Rc::downgrade(self);
        view.connect_activate(move |v, pos| {
            let (Some(c), Some(m)) = (me.upgrade(), v.model()) else { return };
            if let Some(info) = m.item(pos).and_downcast::<gio::FileInfo>() {
                c.activate(&info);
            }
        });
        let scroller = gtk::ScrolledWindow::builder()
            .child(&view)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        scroller.set_size_request(230, -1);
        scroller.add_css_class("column-pane");

        let index = self.cols.borrow().len();
        let me = Rc::downgrade(self);
        sel.connect_selection_changed(move |s, _, _| {
            let Some(c) = me.upgrade() else { return };
            if c.suppress.get() {
                return;
            }
            c.truncate(index + 1);
            if let Some(info) = s.selected_item().and_downcast::<gio::FileInfo>() {
                c.on_select(&info);
            }
        });
        let pane = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        pane.set_vexpand(true);
        pane.append(&scroller);
        pane.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        self.holder.append(&pane);
        self.cols.borrow_mut().push(pane.upcast());
        self.scroll_end();
    }

    fn on_select(self: &Rc<Self>, info: &gio::FileInfo) {
        let Some(f) = Self::real_file(info) else { return };
        if is_dir(info) {
            self.add_dir(&f);
        } else {
            self.add_preview(info, &f);
        }
    }

    fn real_file(info: &gio::FileInfo) -> Option<gio::File> {
        info.attribute_string("standard::target-uri")
            .map(|u| gio::File::for_uri(&u))
            .or_else(|| util::file_of(info))
    }

    fn activate(self: &Rc<Self>, info: &gio::FileInfo) {
        let Some(b) = self.browser.upgrade() else { return };
        let Some(ctx) = b.ctx.upgrade() else { return };
        if is_dir(info) {
            if let Some(f) = Self::real_file(info) {
                b.navigate(f.uri().as_str(), true);
            }
        } else {
            ops::open_info(&ctx, info);
        }
    }

    fn context_menu(self: &Rc<Self>, w: &gtk::Widget, info: &gio::FileInfo, x: f64, y: f64) {
        let Some(b) = self.browser.upgrade() else { return };
        let Some(ctx) = b.ctx.upgrade() else { return };
        let Some(f) = Self::real_file(info) else { return };
        let pop = gtk::Popover::new();
        pop.set_parent(w);
        pop.set_has_arrow(false);
        pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let add = |label: &str, f: Box<dyn Fn()>| {
            let btn = gtk::Button::with_label(label);
            btn.add_css_class("flat");
            if let Some(l) = btn.child().and_downcast::<gtk::Label>() {
                l.set_xalign(0.0);
            }
            let p = pop.clone();
            btn.connect_clicked(move |_| {
                p.popdown();
                f();
            });
            col.append(&btn);
        };
        {
            let (me, info) = (Rc::downgrade(self), info.clone());
            add("Abrir", Box::new(move || {
                if let Some(c) = me.upgrade() {
                    c.activate(&info);
                }
            }));
        }
        if is_dir(info) {
            let (c, u) = (ctx.clone(), f.uri().to_string());
            add("Abrir en una pestaña nueva", Box::new(move || c.open_tab(&u)));
        }
        {
            let (c, f2) = (ctx.clone(), f.clone());
            add("Copiar", Box::new(move || ops::copy_to_clipboard(&c, vec![f2.clone()], false)));
        }
        if !b.is_trash() {
            let (c, f2) = (ctx.clone(), f.clone());
            add("Mover a la papelera", Box::new(move || ops::trash(&c, vec![f2.clone()])));
        }
        {
            let (c, f2) = (ctx.clone(), f.clone());
            add("Propiedades", Box::new(move || properties::show(&c, vec![f2.clone()])));
        }
        pop.set_child(Some(&col));
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        pop.popup();
    }

    fn add_preview(self: &Rc<Self>, info: &gio::FileInfo, f: &gio::File) {
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
        bx.add_css_class("column-preview");
        bx.set_size_request(300, -1);
        bx.set_margin_top(16);
        bx.set_margin_bottom(16);
        bx.set_margin_start(16);
        bx.set_margin_end(16);
        let mime = info.content_type().map(|m| m.to_string()).unwrap_or_default();
        let path: Option<PathBuf> = f.path();
        let pic = gtk::Picture::new();
        pic.set_can_shrink(true);
        pic.set_content_fit(gtk::ContentFit::Contain);
        pic.set_size_request(260, 200);
        let mut have_pic = false;
        if let Some(p) = &path {
            if mime.starts_with("image/") && info.size() < 40_000_000 {
                if let Ok(pb) = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(p, 300, 300, true) {
                    pic.set_paintable(Some(&gtk::gdk::Texture::for_pixbuf(&pb)));
                    have_pic = true;
                }
            }
            if !have_pic {
                if let Some(tp) = info.attribute_byte_string("thumbnail::path").filter(|_| !info.boolean("thumbnail::failed")) {
                    if let Ok(t) = gtk::gdk::Texture::from_filename(PathBuf::from(tp.to_string())) {
                        pic.set_paintable(Some(&t));
                        have_pic = true;
                    }
                }
            }
        }
        if have_pic {
            bx.append(&pic);
        } else {
            let img = gtk::Image::new();
            img.set_pixel_size(112);
            if let Some(ic) = info.icon() {
                img.set_from_gicon(&ic);
            }
            bx.append(&img);
        }
        let name = gtk::Label::new(Some(&info.display_name()));
        name.add_css_class("title-4");
        name.set_wrap(true);
        name.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        name.set_justify(gtk::Justification::Center);
        name.set_max_width_chars(28);
        bx.append(&name);
        let mut lines = vec![format!("{} — {}", util::kind_description(info), util::format_size(info.size().max(0) as u64))];
        if let Some(d) = util::info_time(info, "time::modified") {
            lines.push(format!("Modificado: {}", util::human_date(&d)));
        }
        if let Some(d) = util::info_time(info, "time::created") {
            lines.push(format!("Creado: {}", util::human_date(&d)));
        }
        let meta = gtk::Label::new(Some(&lines.join("\n")));
        meta.add_css_class("dim-label");
        meta.set_justify(gtk::Justification::Center);
        bx.append(&meta);
        let open = gtk::Button::with_label("Abrir");
        open.add_css_class("suggested-action");
        open.set_halign(gtk::Align::Center);
        {
            let (me, info) = (Rc::downgrade(self), info.clone());
            open.connect_clicked(move |_| {
                if let Some(c) = me.upgrade() {
                    c.activate(&info);
                }
            });
        }
        bx.append(&open);
        self.holder.append(&bx);
        self.cols.borrow_mut().push(bx.upcast());
        self.scroll_end();
    }
}
