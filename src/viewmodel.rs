//! Modelo intermedio entre el almacén de archivos y las vistas.
//! Sin agrupar es transparente. Al agrupar intercala filas de encabezado de sección
//! (y, en la cuadrícula, celdas de relleno para que cada encabezado ocupe su propia fila).
//! Las filas «falsas» son `FileInfo` con el atributo `efiles::fake`.
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use std::cell::{Cell, RefCell};

pub const FAKE_ATTR: &str = "efiles::fake";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// Puntero del objeto real.
    Item(usize),
    Header(u8, String),
    Pad(u32),
}

mod imp {
    use super::*;
    use gio::subclass::prelude::ListModelImpl;

    #[derive(Default)]
    pub struct ViewModel {
        pub store: RefCell<Option<gio::ListStore>>,
        pub keys: RefCell<Vec<Key>>,
        pub objs: RefCell<Vec<glib::Object>>,
        pub grouped: Cell<bool>,
        pub cols: Cell<u32>,
        pub labeler: RefCell<Option<Box<dyn Fn(&gio::FileInfo) -> (u8, String)>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ViewModel {
        const NAME: &'static str = "EfilesViewModel";
        type Type = super::ViewModel;
        type Interfaces = (gio::ListModel,);
    }

    impl ObjectImpl for ViewModel {}

    impl ListModelImpl for ViewModel {
        fn item_type(&self) -> glib::Type {
            gio::FileInfo::static_type()
        }
        fn n_items(&self) -> u32 {
            if self.grouped.get() {
                self.objs.borrow().len() as u32
            } else {
                self.store.borrow().as_ref().map(|s| s.n_items()).unwrap_or(0)
            }
        }
        fn item(&self, pos: u32) -> Option<glib::Object> {
            if self.grouped.get() {
                self.objs.borrow().get(pos as usize).cloned()
            } else {
                self.store.borrow().as_ref().and_then(|s| s.item(pos))
            }
        }
    }
}

glib::wrapper! {
    pub struct ViewModel(ObjectSubclass<imp::ViewModel>) @implements gio::ListModel;
}

pub fn fake_info(kind: &str) -> gio::FileInfo {
    let i = gio::FileInfo::new();
    i.set_attribute_string(FAKE_ATTR, kind);
    i.set_name("");
    i
}

/// `Some("header:…")` / `Some("pad")` si la fila no es un archivo real.
pub fn fake_kind(info: &gio::FileInfo) -> Option<String> {
    if info.has_attribute(FAKE_ATTR) {
        info.attribute_string(FAKE_ATTR).map(|s| s.to_string())
    } else {
        None
    }
}

pub fn header_label(info: &gio::FileInfo) -> Option<String> {
    fake_kind(info).and_then(|k| k.strip_prefix("header:").map(|s| s.to_string()))
}

impl ViewModel {
    pub fn new(store: &gio::ListStore) -> Self {
        let m: Self = glib::Object::new();
        let imp = m.imp();
        *imp.store.borrow_mut() = Some(store.clone());
        imp.cols.set(1);
        let weak = m.downgrade();
        store.connect_items_changed(move |_, pos, removed, added| {
            let Some(m) = weak.upgrade() else { return };
            if m.imp().grouped.get() {
                m.rebuild();
            } else {
                m.items_changed(pos, removed, added);
            }
        });
        m
    }

    /// `labeler` devuelve (clave de grupo, etiqueta) de un archivo; `None` desactiva la agrupación.
    pub fn set_grouping(&self, labeler: Option<Box<dyn Fn(&gio::FileInfo) -> (u8, String)>>, cols: u32) {
        let imp = self.imp();
        let old_n = self.n_items();
        let on = labeler.is_some();
        *imp.labeler.borrow_mut() = labeler;
        imp.cols.set(cols.max(1));
        if !on {
            imp.grouped.set(false);
            imp.keys.borrow_mut().clear();
            imp.objs.borrow_mut().clear();
            let new_n = self.n_items();
            if old_n != 0 || new_n != 0 {
                self.items_changed(0, old_n, new_n);
            }
            return;
        }
        if !imp.grouped.get() {
            // Pasa de transparente a agrupado: la lista visible cambia por completo.
            imp.grouped.set(true);
            self.compute();
            let new_n = self.n_items();
            self.items_changed(0, old_n, new_n);
        } else {
            self.rebuild();
        }
    }

    pub fn set_cols(&self, cols: u32) {
        let imp = self.imp();
        if imp.cols.get() != cols.max(1) {
            imp.cols.set(cols.max(1));
            if imp.grouped.get() {
                self.rebuild();
            }
        }
    }

    pub fn cols(&self) -> u32 {
        self.imp().cols.get()
    }

    pub fn is_grouped(&self) -> bool {
        self.imp().grouped.get()
    }

    /// Calcula filas y claves a partir del almacén.
    fn compute(&self) {
        let imp = self.imp();
        let store = imp.store.borrow().clone();
        let Some(store) = store else { return };
        let labeler = imp.labeler.borrow();
        let Some(labeler) = labeler.as_ref() else { return };
        let cols = imp.cols.get().max(1);
        let mut keys: Vec<Key> = vec![];
        let mut objs: Vec<glib::Object> = vec![];
        let mut cur: Option<u8> = None;
        let mut pad_id = 0u32;
        let mut hdr_objs: Vec<(u8, String, glib::Object)> = vec![];
        {
            // Reutiliza los objetos de encabezado anteriores para no recrear widgets sin motivo.
            let ok = imp.keys.borrow();
            let oo = imp.objs.borrow();
            for (k, o) in ok.iter().zip(oo.iter()) {
                if let Key::Header(g, l) = k {
                    hdr_objs.push((*g, l.clone(), o.clone()));
                }
            }
        }
        for i in 0..store.n_items() {
            let Some(obj) = store.item(i) else { continue };
            let Some(info) = obj.downcast_ref::<gio::FileInfo>() else { continue };
            let (g, label) = labeler(info);
            if cur != Some(g) {
                cur = Some(g);
                while !(keys.len() as u32).is_multiple_of(cols) {
                    keys.push(Key::Pad(pad_id));
                    objs.push(fake_info("pad").upcast());
                    pad_id += 1;
                }
                keys.push(Key::Header(g, label.clone()));
                let ho = hdr_objs
                    .iter()
                    .find(|(hg, hl, _)| *hg == g && *hl == label)
                    .map(|(_, _, o)| o.clone())
                    .unwrap_or_else(|| fake_info(&format!("header:{label}")).upcast());
                objs.push(ho);
                for _ in 1..cols {
                    keys.push(Key::Pad(pad_id));
                    objs.push(fake_info("pad").upcast());
                    pad_id += 1;
                }
            }
            keys.push(Key::Item(obj.as_ptr() as usize));
            objs.push(obj);
        }
        *imp.keys.borrow_mut() = keys;
        *imp.objs.borrow_mut() = objs;
    }

    /// Recalcula y avisa solo del tramo que ha cambiado (conserva scroll y selección).
    fn rebuild(&self) {
        let imp = self.imp();
        let old: Vec<Key> = imp.keys.borrow().clone();
        self.compute();
        let new = imp.keys.borrow();
        let mut pre = 0usize;
        while pre < old.len() && pre < new.len() && old[pre] == new[pre] {
            pre += 1;
        }
        let mut suf = 0usize;
        while suf < old.len() - pre && suf < new.len() - pre && old[old.len() - 1 - suf] == new[new.len() - 1 - suf] {
            suf += 1;
        }
        let removed = (old.len() - pre - suf) as u32;
        let added = (new.len() - pre - suf) as u32;
        drop(new);
        if removed > 0 || added > 0 {
            self.items_changed(pre as u32, removed, added);
        }
    }

    /// Posiciones de las filas falsas (encabezados y relleno).
    pub fn fake_positions(&self) -> Vec<u32> {
        let imp = self.imp();
        if !imp.grouped.get() {
            return vec![];
        }
        imp.keys
            .borrow()
            .iter()
            .enumerate()
            .filter(|(_, k)| !matches!(k, Key::Item(_)))
            .map(|(i, _)| i as u32)
            .collect()
    }

    pub fn is_fake(&self, pos: u32) -> bool {
        let imp = self.imp();
        imp.grouped.get() && !matches!(imp.keys.borrow().get(pos as usize), Some(Key::Item(_)))
    }
}
