#![allow(clippy::type_complexity)]
mod archive;
mod batchrename;
mod bookmarks;
mod columns;
mod i18n;
mod infopanel;
mod quicklook;
mod tags;
mod browser;
mod compat;
mod config;
mod chooser;
mod defaults;
mod dialogs;
mod download;
mod downloads_ui;
mod browser_integration;
mod ext;
mod fileops;
mod ops;
mod prefs;
mod properties;
mod sidebar;
mod util;
mod viewmodel;
mod window;
#[cfg(test)]
mod tests;

use adw::prelude::*;
use defaults::ServiceHold;
use gtk::{gdk, gio, glib};

const APP_ID: &str = "org.efiles.Efiles";

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(include_str!("style.css"));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        // Iconos: permite ejecutar desde el árbol del código sin instalar.
        let theme = gtk::IconTheme::for_display(&display);
        if let Ok(exe) = std::env::current_exe() {
            for up in 0..4 {
                let mut p = exe.clone();
                for _ in 0..=up {
                    p.pop();
                }
                let cand = p.join("data");
                if cand.join("org.efiles.Efiles.svg").exists() {
                    // Se crea una estructura hicolor temporal para el icono de la aplicación.
                    let tmp = glib::user_cache_dir().join("efiles").join("icons");
                    let dst = tmp.join("hicolor/scalable/apps");
                    if std::fs::create_dir_all(&dst).is_ok() {
                        let _ = std::fs::copy(
                            cand.join("org.efiles.Efiles.svg"),
                            dst.join("org.efiles.Efiles.svg"),
                        );
                        theme.add_search_path(&tmp);
                    }
                    break;
                }
            }
        }
    }
}

/// Guarda los fallos (panics) en ~/.cache/efiles/crash.log para poder diagnosticarlos.
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let dir = glib::user_cache_dir().join("efiles");
        let _ = std::fs::create_dir_all(&dir);
        let when = glib::DateTime::now_local()
            .ok()
            .and_then(|d| d.format("%Y-%m-%d %H:%M:%S").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let bt = std::backtrace::Backtrace::force_capture();
        let entry = format!(
            "[{when}] efiles {} — {info}\n{bt}\n\n",
            env!("CARGO_PKG_VERSION")
        );
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
            let _ = f.write_all(entry.as_bytes());
        }
        default(info);
    }));
}

static PORTAL_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DOWNLOAD_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SERVICE_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Petición de descarga que llegó por la línea de órdenes o desde la extensión del navegador.
fn cli_download_request(args: &mut Vec<String>) -> Option<String> {
    use std::io::Read;
    if let Some(i) = args.iter().position(|a| a == "--add-download-stdin") {
        args.remove(i);
        let mut s = String::new();
        let _ = std::io::stdin().read_to_string(&mut s);
        return Some(s);
    }
    if let Some(i) = args.iter().position(|a| a == "--download") {
        args.remove(i);
        let mut v = serde_json::json!({});
        let mut urls = vec![];
        while i < args.len() {
            let a = args.remove(i);
            let key = match a.as_str() {
                "--dir" | "-d" => "dir",
                "--name" | "-o" => "name",
                "--referer" => "referer",
                "--cookie" => "cookie",
                "--user-agent" => "user_agent",
                "--checksum" => "checksum",
                "--connections" | "-c" => "conns",
                "--limit" => "limit_kbps",
                "--paused" => {
                    v["paused"] = true.into();
                    continue;
                }
                _ => {
                    urls.push(a);
                    continue;
                }
            };
            if i < args.len() {
                let val = args.remove(i);
                v[key] = match key {
                    "conns" | "limit_kbps" => val.parse::<u64>().unwrap_or(0).into(),
                    _ => val.into(),
                };
            }
        }
        // Varias direcciones: una petición por cada una.
        let list: Vec<String> = urls
            .into_iter()
            .map(|u| {
                let mut r = v.clone();
                r["url"] = u.into();
                r.to_string()
            })
            .collect();
        return Some(list.join("\n"));
    }
    None
}

/// Versión de este proceso (se puede forzar con `EFILES_VERSION_OVERRIDE` para probar).
fn my_version() -> String {
    std::env::var("EFILES_VERSION_OVERRIDE").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string())
}

/// ¿Está el programa en ejecución en un archivo que ya fue reemplazado (actualización del paquete)?
fn binary_replaced() -> bool {
    std::fs::read_link("/proc/self/exe").map(|p| p.to_string_lossy().ends_with(" (deleted)")).unwrap_or(false)
}

fn idle(app: &adw::Application) -> bool {
    app.windows().is_empty() && !download::busy_if_running()
}

fn main() -> glib::ExitCode {
    if std::env::args().any(|a| a == "--native-host") {
        std::process::exit(browser_integration::native_host());
    }
    install_panic_hook();
    defaults::migrate_legacy();
    let mut args: Vec<String> = std::env::args().collect();
    let download_req = cli_download_request(&mut args);
    for flag in ["--dbus-service", "--portal-backend"] {
        if let Some(i) = args.iter().position(|a| a == flag) {
            args.remove(i);
            SERVICE_MODE.store(true, std::sync::atomic::Ordering::Relaxed);
            if flag == "--portal-backend" {
                PORTAL_MODE.store(true, std::sync::atomic::Ordering::Relaxed);
                // Antes de iniciar GTK (ver `chooser::own_backend_name`).
                chooser::own_backend_name(true);
                // El portal arranca el backend durante su propio inicio y espera a que responda a
                // D-Bus; si aquí iniciáramos GTK ya, ambos se esperarían. Por eso no se crea la
                // aplicación hasta que llega una petición real (o se agota el tiempo y se sale).
                if !chooser::wait_for_request(90) {
                    return glib::ExitCode::SUCCESS;
                }
            }
        }
    }
    // Opciones de línea de órdenes para configurar el selector de archivos sin abrir la interfaz.
    for (flag, enable) in [("--portal-enable", true), ("--portal-disable", false)] {
        if args.iter().any(|a| a == flag) {
            let r = if enable { chooser::enable() } else { chooser::disable() };
            match r {
                Ok(()) => println!(
                    "{}",
                    if enable {
                        "Efiles es ahora el selector de archivos del sistema. Cierra y abre las aplicaciones (o la sesión) para que lo usen."
                    } else {
                        "Se ha restablecido el selector de archivos del sistema."
                    }
                ),
                Err(e) => {
                    eprintln!("No se pudo cambiar: {e}");
                    return glib::ExitCode::FAILURE;
                }
            }
            return glib::ExitCode::SUCCESS;
        }
    }
    // El backend del portal es un proceso propio: si compartiera instancia con una ventana normal de
    // Efiles ya abierta, la petición se perdería y se abriría el explorador en su lugar.
    let mut flags = gio::ApplicationFlags::HANDLES_OPEN;
    if PORTAL_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        flags |= gio::ApplicationFlags::NON_UNIQUE;
    }
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();
    glib::set_application_name("Efiles");
    glib::set_prgname(Some("efiles"));

    i18n::init(&config::get().lang);
    i18n::watch(&app);
    app.connect_startup(|app| {
        load_css();
        // Contenido temporal de archivos comprimidos explorados en sesiones anteriores.
        std::thread::spawn(|| archive::purge_cache(Some(std::time::Duration::from_secs(24 * 3600))));
        window::setup_accels(app);
        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| a.quit());
        app.add_action(&quit);
        if defaults::is_default() {
            defaults::own_file_manager_name(app);
        }
        if PORTAL_MODE.load(std::sync::atomic::Ordering::Relaxed) || chooser::is_enabled() {
            chooser::own_backend_name(false);
        }
        chooser::set_app(app);
        // Descargas que llegan de otro proceso (extensión del navegador, `efiles --download`).
        let dl = gio::SimpleAction::new("download", Some(glib::VariantTy::STRING));
        let a = app.clone();
        dl.connect_activate(move |_, v| {
            if let Some(s) = v.and_then(|v| v.get::<String>()) {
                for line in s.lines().filter(|l| !l.trim().is_empty()) {
                    downloads_ui::handle_request(&a, line);
                }
            }
        });
        app.add_action(&dl);
        // Un Efiles más nuevo avisa a esta instancia (que quizá lleva días en segundo plano como servicio):
        // si es de otra versión y no tiene nada abierto, se cierra para que arranque la nueva.
        let cv = gio::SimpleAction::new("check-version", Some(glib::VariantTy::STRING));
        let a = app.clone();
        cv.connect_activate(move |_, v| {
            let theirs = v.and_then(|v| v.get::<String>()).unwrap_or_default();
            if theirs != my_version() && idle(&a) {
                a.quit();
            }
        });
        app.add_action(&cv);
        // Tras actualizar el paquete, el proceso viejo sigue ejecutando el código antiguo.
        if !PORTAL_MODE.load(std::sync::atomic::Ordering::Relaxed) {
            let a = app.clone();
            let warned = std::cell::Cell::new(false);
            let period = std::env::var("EFILES_STALE_CHECK_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(10u32);
            glib::timeout_add_seconds_local(period, move || {
                if binary_replaced() {
                    if idle(&a) {
                        a.quit();
                    } else if !warned.replace(true) {
                        if let Some(c) = window::Ctx::any() {
                            c.toast("Efiles se actualizó: ciérralo y ábrelo de nuevo para usar la nueva versión");
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        }
        let c = config::get();
        match c.scheme.as_str() {
            "light" => adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceLight),
            "dark" => adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark),
            _ => {}
        }
    });
    app.connect_shutdown(|_| {
        // El selector de archivos (proceso aparte) no debe borrar lo que usa la ventana principal.
        if !PORTAL_MODE.load(std::sync::atomic::Ordering::Relaxed) {
            download::save_if_running();
            archive::purge_cache(None);
        }
    });
    app.connect_activate(|app| {
        if SERVICE_MODE.swap(false, std::sync::atomic::Ordering::Relaxed) {
            app.start_service_hold();
            return;
        }
        if DOWNLOAD_ONLY.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let home = gio::File::for_path(util::home_dir()).uri().to_string();
        window::Ctx::new(app, &home);
    });
    app.connect_open(|app, files, _| {
        for f in files {
            let is_dir = f.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
                == gio::FileType::Directory;
            if is_dir {
                window::Ctx::new(app, f.uri().as_str());
            } else if let Some(p) = f.parent() {
                let ctx = window::Ctx::new(app, p.uri().as_str());
                if let (Some(b), Some(n)) = (ctx.cur(), f.basename()) {
                    b.select_after_load(&n.to_string_lossy());
                }
            }
        }
    });
    if let Some(req) = download_req {
        // Si ya hay un Efiles abierto se le reenvía la petición y este proceso termina; si no,
        // esta instancia pasa a ser la principal y la atiende al arrancar.
        if app.register(gio::Cancellable::NONE).is_ok() {
            let payload = req.to_variant();
            if app.is_remote() && std::env::var_os("EFILES_RETRIED").is_none() {
                // Primero se comprueba que la instancia abierta sea de esta versión (ver más abajo).
                app.activate_action("check-version", Some(&my_version().to_variant()));
                if let Some(c) = app.dbus_connection() {
                    let _ = c.flush_sync(gio::Cancellable::NONE);
                }
                std::thread::sleep(std::time::Duration::from_millis(900));
                if let Ok(exe) = std::env::current_exe() {
                    use std::io::Write;
                    let child = std::process::Command::new(exe)
                        .arg("--add-download-stdin")
                        .env("EFILES_RETRIED", "1")
                        .stdin(std::process::Stdio::piped())
                        .spawn();
                    if let Ok(mut ch) = child {
                        if let Some(mut si) = ch.stdin.take() {
                            let _ = si.write_all(req.as_bytes());
                        }
                        // No se espera: el hijo puede convertirse en la instancia principal.
                        return glib::ExitCode::SUCCESS;
                    }
                }
            }
            if app.is_remote() {
                app.activate_action("download", Some(&payload));
                if let Some(c) = app.dbus_connection() {
                    let _ = c.flush_sync(gio::Cancellable::NONE);
                }
                return glib::ExitCode::SUCCESS;
            }
            DOWNLOAD_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
            app.activate_action("download", Some(&payload));
        }
    }
    // Si ya hay un Efiles abierto de otra versión y está inactivo, se le pide que se cierre y se
    // arranca de nuevo (una sola vez) para no heredar el código antiguo.
    if !SERVICE_MODE.load(std::sync::atomic::Ordering::Relaxed)
        && std::env::var_os("EFILES_RETRIED").is_none()
        && app.register(gio::Cancellable::NONE).is_ok()
        && app.is_remote()
    {
        app.activate_action("check-version", Some(&my_version().to_variant()));
        if let Some(c) = app.dbus_connection() {
            let _ = c.flush_sync(gio::Cancellable::NONE);
        }
        std::thread::sleep(std::time::Duration::from_millis(900));
        use std::os::unix::process::CommandExt;
        if let Ok(exe) = std::env::current_exe() {
            let err = std::process::Command::new(exe).args(&args[1..]).env("EFILES_RETRIED", "1").exec();
            eprintln!("No se pudo reiniciar: {err}");
        }
    }
    app.run_with_args(&args)
}

// La biblioteca estándar de Rust enlaza «pidfd_spawnp» y «pidfd_getpid» (glibc 2.39) como símbolos
// débiles, pero el enlazador anota igualmente la versión GLIBC_2.39 y el binario no arrancaría en
// Debian 12 (glibc 2.36) ni en Ubuntu 22.04. Al definirlos aquí se evita esa dependencia; nunca se llaman
// porque Efiles no crea procesos con descriptor pidfd.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod glibc_compat {
    use std::ffi::{c_char, c_int, c_void};
    #[no_mangle]
    pub extern "C" fn pidfd_spawnp(
        _pidfd: *mut c_int,
        _file: *const c_char,
        _fa: *const c_void,
        _attr: *const c_void,
        _argv: *const *mut c_char,
        _envp: *const *mut c_char,
    ) -> c_int {
        38 // ENOSYS
    }
    #[no_mangle]
    pub extern "C" fn pidfd_getpid(_pidfd: c_int) -> c_int {
        -1
    }
}
