//! Cliente de prueba del portal: pide un selector de archivos a xdg-desktop-portal y muestra la respuesta.
//!   cargo run --example portal_client -- open [carpeta]
//!   cargo run --example portal_client -- save [carpeta] [nombre]
//!   cargo run --example portal_client -- folder [carpeta]
use gtk::prelude::*;
use gtk::{gio, glib};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mode = a.get(1).map(String::as_str).unwrap_or("open").to_string();
    let folder = a.get(2).cloned().unwrap_or_else(|| "/tmp".into());
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).expect("bus");
    let ml = glib::MainLoop::new(None, false);
    let m2 = ml.clone();
    let _sub = conn.signal_subscribe(
        None,
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        None,
        None,
        gio::DBusSignalFlags::NONE,
        move |_, _, path, _, _, params| {
            println!("RESPUESTA {path} {}", params.print(false));
            m2.quit();
        },
    );
    let opts = glib::VariantDict::new(None);
    let mut folder_b = folder.clone().into_bytes();
    folder_b.push(0);
    opts.insert("current_folder", folder_b);
    let method = match mode.as_str() {
        "save" => {
            opts.insert("current_name", a.get(3).cloned().unwrap_or_else(|| "nuevo.txt".into()));
            "SaveFile"
        }
        "folder" => {
            opts.insert("directory", true);
            "OpenFile"
        }
        _ => {
            opts.insert("multiple", true);
            let filters: Vec<(String, Vec<(u32, String)>)> = vec![
                ("Imágenes".into(), vec![(0, "*.png".into()), (0, "*.jpg".into())]),
                ("Texto".into(), vec![(1, "text/plain".into()), (0, "*.md".into())]),
            ];
            opts.insert("filters", filters);
            let choices: Vec<(String, String, Vec<(String, String)>, String)> = vec![
                ("enc".into(), "Codificación".into(), vec![("u8".into(), "UTF-8".into()), ("l1".into(), "Latin-1".into())], "l1".into()),
                ("ro".into(), "Solo lectura".into(), vec![], "true".into()),
            ];
            opts.insert("choices", choices);
            "OpenFile"
        }
    };
    let params = glib::Variant::tuple_from_iter(["".to_variant(), format!("Prueba: {mode}").to_variant(), opts.end()]);
    let r = conn.call_sync(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser",
        method,
        Some(&params),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    );
    match r {
        Ok(v) => println!("PETICION {}", v.print(false)),
        Err(e) => {
            eprintln!("ERROR {e}");
            return;
        }
    }
    let m3 = ml.clone();
    glib::timeout_add_seconds_local_once(60, move || m3.quit());
    ml.run();
}
