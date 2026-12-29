//! Renombrado en lote: plantilla, numeración, sustitución, mayúsculas y normalización.
use crate::compat::RowExt;
use crate::{ops, util, window::Ctx};
use adw::prelude::*;
use gtk::{gio, glib};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

fn strip_accents(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            'Á' | 'À' | 'Ä' | 'Â' | 'Ã' | 'Å' => 'A',
            'É' | 'È' | 'Ë' | 'Ê' => 'E',
            'Í' | 'Ì' | 'Ï' | 'Î' => 'I',
            'Ó' | 'Ò' | 'Ö' | 'Ô' | 'Õ' => 'O',
            'Ú' | 'Ù' | 'Ü' | 'Û' => 'U',
            'Ñ' => 'N',
            'Ç' => 'C',
            o => o,
        })
        .collect()
}

struct Settings {
    template: String,
    find: String,
    replace: String,
    case: u32,
    normalize: bool,
    start: u32,
    digits: usize,
}

fn compute(name: &str, idx: u32, s: &Settings, date: &str) -> String {
    let (stem, ext) = util::split_ext(name);
    let n = format!("{:0width$}", s.start + idx, width = s.digits);
    let tpl = if s.template.is_empty() { "{nombre}".to_string() } else { s.template.clone() };
    let mut stem_new = tpl
        .replace("{nombre}", stem)
        .replace("{n}", &n)
        .replace("{fecha}", date);
    if !s.find.is_empty() {
        stem_new = stem_new.replace(&s.find, &s.replace);
    }
    stem_new = match s.case {
        1 => stem_new.to_lowercase(),
        2 => stem_new.to_uppercase(),
        3 => {
            let mut out = String::new();
            let mut up = true;
            for c in stem_new.chars() {
                if up {
                    out.extend(c.to_uppercase());
                } else {
                    out.extend(c.to_lowercase());
                }
                up = c.is_whitespace() || c == '_' || c == '-';
            }
            out
        }
        _ => stem_new,
    };
    let mut ext_new = ext.to_string();
    if s.normalize {
        stem_new = strip_accents(&stem_new)
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '_' })
            .collect::<String>();
        while stem_new.contains("__") {
            stem_new = stem_new.replace("__", "_");
        }
        stem_new = stem_new.trim_matches('_').to_lowercase();
        ext_new = ext_new.to_lowercase();
    }
    format!("{stem_new}{ext_new}")
}

pub fn show(ctx: &Rc<Ctx>, files: Vec<gio::File>) {
    let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
    if paths.is_empty() {
        return;
    }
    let names: Vec<String> = paths
        .iter()
        .map(|p| util::base_name(p))
        .collect();
    let date = glib::DateTime::now_local()
        .ok()
        .and_then(|d| d.format("%Y-%m-%d").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();

    let win = adw::Window::builder()
        .transient_for(&ctx.window)
        .modal(true)
        .default_width(560)
        .default_height(640)
        .title("Renombrar en lote")
        .build();
    let tv = crate::compat::ToolbarView::new();
    let hb = adw::HeaderBar::new();
    hb.set_show_end_title_buttons(false);
    hb.set_show_start_title_buttons(false);
    let cancel = gtk::Button::with_label("Cancelar");
    let apply = gtk::Button::with_label("Renombrar");
    apply.add_css_class("suggested-action");
    hb.pack_start(&cancel);
    hb.pack_end(&apply);
    tv.add_top_bar(&hb);

    let page = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::new();
    g.set_title("Reglas");
    g.set_description(Some("En la plantilla puedes usar {nombre}, {n} (número) y {fecha}."));
    let template = adw::EntryRow::new();
    template.set_title("Plantilla");
    template.set_text("{nombre}");
    let find = adw::EntryRow::new();
    find.set_title("Buscar texto");
    let replace = adw::EntryRow::new();
    replace.set_title("Reemplazar por");
    let start = crate::compat::spin_row(0.0, 99999.0, 1.0);
    start.set_title("Numeración: empezar en");
    start.set_value(1.0);
    let digits = crate::compat::spin_row(1.0, 8.0, 1.0);
    digits.set_title("Numeración: dígitos");
    digits.set_value(2.0);
    let case = adw::ComboRow::new();
    case.set_title("Mayúsculas y minúsculas");
    case.set_model(Some(&gtk::StringList::new(&[
        "Sin cambios",
        "minúsculas",
        "MAYÚSCULAS",
        "Tipo Título",
    ])));
    let normalize = crate::compat::switch_row();
    normalize.set_title("Normalizar nombres");
    normalize.set_subtitle("Quita acentos y símbolos, sustituye espacios por «_» y pasa a minúsculas");
    for r in [&template, &find, &replace] {
        g.add(r);
    }
    g.add(&start);
    g.add(&digits);
    g.add(&case);
    g.add(&normalize);
    page.add(&g);

    let pg = adw::PreferencesGroup::new();
    pg.set_title("Vista previa");
    let preview = gtk::ListBox::new();
    preview.add_css_class("boxed-list");
    preview.set_selection_mode(gtk::SelectionMode::None);
    pg.add(&preview);
    page.add(&pg);
    tv.set_content(Some(&page));
    win.set_content(Some(&tv.root));

    let results: Rc<std::cell::RefCell<Vec<String>>> = Rc::new(std::cell::RefCell::new(vec![]));
    let update = {
        let (template, find, replace, start, digits, case, normalize) = (
            template.clone(),
            find.clone(),
            replace.clone(),
            start.clone(),
            digits.clone(),
            case.clone(),
            normalize.clone(),
        );
        let names = names.clone();
        let preview = preview.clone();
        let apply = apply.clone();
        let results = results.clone();
        let paths = paths.clone();
        Rc::new(move || {
            let s = Settings {
                template: template.text().to_string(),
                find: find.text().to_string(),
                replace: replace.text().to_string(),
                case: case.selected(),
                normalize: normalize.is_active(),
                start: start.value() as u32,
                digits: digits.value() as usize,
            };
            let new: Vec<String> = names
                .iter()
                .enumerate()
                .map(|(i, n)| compute(n, i as u32, &s, &date))
                .collect();
            while let Some(c) = preview.first_child() {
                preview.remove(&c);
            }
            // Detecta duplicados y conflictos con archivos que no forman parte del lote.
            let mut seen = HashSet::new();
            let batch: HashSet<&String> = names.iter().collect();
            let mut ok = true;
            for (i, n) in new.iter().enumerate() {
                let dup = !seen.insert(n.clone());
                let clash = !batch.contains(n)
                    && paths[i].parent().map(|d| d.join(n).symlink_metadata().is_ok()).unwrap_or(false);
                let bad = dup || clash || n.is_empty() || n.contains('/');
                if bad {
                    ok = false;
                }
                let r = adw::ActionRow::new();
                r.set_title(&util::escape_markup(n));
                r.set_subtitle(&util::escape_markup(&names[i]));
                if bad {
                    r.add_css_class("error");
                    r.add_suffix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
                    r.set_tooltip_text(Some("Este nombre está repetido o ya existe"));
                }
                preview.append(&r);
            }
            let changed = new.iter().zip(names.iter()).any(|(a, b)| a != b);
            apply.set_sensitive(ok && changed);
            *results.borrow_mut() = new;
        })
    };
    {
        let u = update.clone();
        template.connect_changed(move |_| u());
        let u = update.clone();
        find.connect_changed(move |_| u());
        let u = update.clone();
        replace.connect_changed(move |_| u());
        let u = update.clone();
        start.connect_value_notify(move |_| u());
        let u = update.clone();
        digits.connect_value_notify(move |_| u());
        let u = update.clone();
        case.connect_selected_notify(move |_| u());
        let u = update.clone();
        normalize.connect_active_notify(move |_| u());
    }
    update();

    {
        let w = win.clone();
        cancel.connect_clicked(move |_| w.close());
    }
    {
        let w = win.clone();
        let ctx = ctx.clone();
        let results = results.clone();
        let paths = paths.clone();
        apply.connect_clicked(move |_| {
            let new = results.borrow().clone();
            // Dos fases: primero a nombres temporales para evitar colisiones internas.
            let mut done: Vec<(PathBuf, PathBuf)> = vec![];
            let mut temps: Vec<(PathBuf, PathBuf, PathBuf)> = vec![];
            let mut err: Option<String> = None;
            for (i, p) in paths.iter().enumerate() {
                let Some(dir) = p.parent() else {
                    continue;
                };
                let target = dir.join(&new[i]);
                if &target == p {
                    continue;
                }
                let tmp = dir.join(format!(".efiles-tmp-{}-{}", std::process::id(), i));
                match std::fs::rename(p, &tmp) {
                    Ok(()) => temps.push((p.clone(), tmp, target)),
                    Err(e) => {
                        err = Some(format!("{}: {e}", p.display()));
                        break;
                    }
                }
            }
            for (orig, tmp, target) in temps {
                if err.is_some() {
                    let _ = std::fs::rename(&tmp, &orig);
                    continue;
                }
                match std::fs::rename(&tmp, &target) {
                    Ok(()) => done.push((target, orig)),
                    Err(e) => {
                        err = Some(format!("{}: {e}", target.display()));
                        let _ = std::fs::rename(&tmp, &orig);
                    }
                }
            }
            if !done.is_empty() {
                let n = done.len();
                ctx.undo.borrow_mut().record(ops::Op::Move(done));
                ctx.toast_undo(&format!("{n} elemento{} renombrado{}", if n == 1 { "" } else { "s" }, if n == 1 { "" } else { "s" }));
            }
            if let Some(e) = err {
                crate::dialogs::alert(ctx.window.upcast_ref(), "No se pudo renombrar todo", &e);
            }
            ctx.reload_all();
            w.close();
        });
    }
    win.present();
}
