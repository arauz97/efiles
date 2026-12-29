//! Traducción en tiempo de ejecución (español → inglés), de mejor esfuerzo.
//!
//! La interfaz está escrita en español. Cuando el idioma es inglés, se traduce el texto de los
//! widgets, menús y avisos con el diccionario `en.tsv`. Lo que no esté en el diccionario se
//! muestra en español.
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

thread_local! {
    static ENGLISH: Cell<bool> = const { Cell::new(false) };
    static DICT: RefCell<HashMap<&'static str, &'static str>> = RefCell::new(HashMap::new());
}

const EN: &str = include_str!("en.tsv");

/// `lang`: "es", "en" o "auto" (según `LANG`).
pub fn init(lang: &str) {
    let english = match lang {
        "en" => true,
        "auto" => {
            let l = std::env::var("LC_ALL").or_else(|_| std::env::var("LC_MESSAGES")).or_else(|_| std::env::var("LANG")).unwrap_or_default();
            l.starts_with("en") || l == "C" || l == "POSIX"
        }
        _ => false,
    };
    ENGLISH.with(|e| e.set(english));
    if english {
        DICT.with(|d| {
            let mut d = d.borrow_mut();
            for l in EN.lines() {
                if let Some((es, en)) = l.split_once('\t') {
                    if l.contains("\\n") {
                        // Textos de varias líneas: «\n» escrito en el archivo.
                        let leak = |s: &str| -> &'static str { Box::leak(s.replace("\\n", "\n").into_boxed_str()) };
                        d.insert(leak(es), leak(en));
                    } else {
                        d.insert(es, en);
                    }
                }
            }
        });
    }
}

pub fn is_english() -> bool {
    ENGLISH.with(|e| e.get())
}

/// Traduce un texto de la interfaz (o lo devuelve igual si no hay traducción).
pub fn tr(s: &str) -> String {
    if !is_english() || s.is_empty() {
        return s.to_string();
    }
    if let Some(t) = DICT.with(|d| d.borrow().get(s).copied()) {
        return t.to_string();
    }
    // Textos con números ya formateados («3 elementos», «Hoy, 10:30»…).
    if !s.bytes().any(|b| b.is_ascii_digit()) {
        return s.to_string();
    }
    let mut o = s.to_string();
    for (a, b) in [
        (" elementos", " items"),
        (" elemento", " item"),
        (" seleccionados", " selected"),
        (" seleccionado", " selected"),
        (" disponibles", " available"),
        (" libres", " free"),
        (" de ", " of "),
        ("Hoy, ", "Today, "),
        ("Ayer, ", "Yesterday, "),
        (" archivos", " files"),
        (" archivo", " file"),
        (" carpetas", " folders"),
        (" carpeta", " folder"),
        (" píxeles", " pixels"),
    ] {
        o = o.replace(a, b);
    }
    o
}

const PROPS: [&str; 7] = ["title", "subtitle", "tooltip-text", "placeholder-text", "heading", "body", "label"];

fn translate_props(o: &glib::Object) {
    for p in PROPS {
        let Some(spec) = o.find_property(p) else { continue };
        if spec.value_type() != String::static_type() || !spec.flags().contains(glib::ParamFlags::READWRITE) {
            continue;
        }
        let cur: Option<String> = o.property(p);
        if let Some(cur) = cur {
            let t = tr(&cur);
            if t != cur {
                o.set_property(p, t);
            }
        }
    }
}

fn translate_strings(model: Option<gio::ListModel>) {
    let Some(m) = model.and_then(|m| m.downcast::<gtk::StringList>().ok()) else { return };
    let n = m.n_items();
    let items: Vec<String> = (0..n).filter_map(|i| m.string(i)).map(|s| tr(&s)).collect();
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    m.splice(0, n, &refs);
}

/// Recorre el árbol de widgets traduciendo textos, descripciones y listas desplegables.
pub fn translate_tree(w: &gtk::Widget) {
    if !is_english() {
        return;
    }
    translate_props(w.upcast_ref());
    if let Some(r) = w.downcast_ref::<adw::ComboRow>() {
        let sel = r.selected();
        translate_strings(r.model());
        r.set_selected(sel);
    } else if let Some(d) = w.downcast_ref::<gtk::DropDown>() {
        let sel = d.selected();
        translate_strings(d.model());
        d.set_selected(sel);
    }
    if let Some(b) = w.downcast_ref::<gtk::MenuButton>() {
        if let Some(p) = b.popover() {
            translate_tree(p.upcast_ref());
        }
    }
    if let Some(p) = w.downcast_ref::<gtk::Popover>() {
        if let Some(c) = p.child() {
            translate_tree(&c);
        }
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        translate_tree(&ch);
        c = ch.next_sibling();
    }
}

/// Copia un menú traduciendo sus etiquetas.
pub fn menu(m: &gio::MenuModel) -> gio::MenuModel {
    if !is_english() {
        return m.clone();
    }
    let out = gio::Menu::new();
    for i in 0..m.n_items() {
        let item = gio::MenuItem::new(None, None);
        let attrs = m.iterate_item_attributes(i);
        while let Some((name, value)) = attrs.next() {
            if name == "label" {
                if let Some(s) = value.str() {
                    item.set_attribute_value("label", Some(&tr(s).to_variant()));
                    continue;
                }
            }
            item.set_attribute_value(&name, Some(&value));
        }
        let links = m.iterate_item_links(i);
        while let Some((name, target)) = links.next() {
            item.set_link(&name, Some(&menu(&target)));
        }
        out.append_item(&item);
    }
    out.upcast()
}

/// Traduce las ventanas (y sus diálogos) al abrirse.
pub fn watch(app: &adw::Application) {
    if !is_english() {
        return;
    }
    app.connect_window_added(|_, win| {
        let w = win.clone();
        win.connect_map(move |_| translate_tree(w.upcast_ref()));
        let w = win.clone();
        glib::idle_add_local_once(move || translate_tree(w.upcast_ref()));
    });
}
