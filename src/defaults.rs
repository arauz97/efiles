//! Gestor de archivos predeterminado: asociación MIME, servicio D-Bus `org.freedesktop.FileManager1`
//! (lo usan navegadores y otras apps para «Mostrar en la carpeta») y migración desde «explorador».
use crate::{util, window};
use gtk::prelude::*;
use gtk::{gio, glib};

pub const DESKTOP_ID: &str = "org.efiles.Efiles.desktop";
const OLD_DESKTOP_ID: &str = "org.explorador.Explorador.desktop";
const DIR_MIME: &str = "inode/directory";
const FM1_NAME: &str = "org.freedesktop.FileManager1";

/// Nombre de la aplicación que abre las carpetas ahora mismo.
pub fn current_default_name() -> Option<String> {
    gio::AppInfo::default_for_type(DIR_MIME, false).map(|a| a.display_name().to_string())
}

pub fn is_default() -> bool {
    gio::AppInfo::default_for_type(DIR_MIME, false)
        .and_then(|a| a.id().map(|i| i.to_string()))
        .map(|id| id == DESKTOP_ID)
        .unwrap_or(false)
}

fn service_file() -> std::path::PathBuf {
    glib::user_data_dir().join("dbus-1/services/org.freedesktop.FileManager1.service")
}

/// Marca Efiles como explorador predeterminado (carpetas y «Mostrar en la carpeta»).
pub fn set_default() -> Result<(), String> {
    let app = gio::DesktopAppInfo::new(DESKTOP_ID)
        .ok_or("Efiles no está instalado como aplicación (falta su archivo .desktop). Instala el paquete o ejecuta «make install».")?;
    app.set_as_default_for_type(DIR_MIME).map_err(|e| e.message().to_string())?;
    // Para que las apps que piden FileManager1 por D-Bus nos encuentren aunque no estemos abiertos.
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let svc = format!(
        "[D-BUS Service]\nName={FM1_NAME}\nExec={} --dbus-service\n",
        exe.display()
    );
    util::write_atomic(&service_file(), svc.as_bytes()).map_err(|e| e.to_string())
}

/// Devuelve la asociación al valor del sistema y retira el servicio D-Bus de usuario.
pub fn reset_default() -> Result<(), String> {
    gio::AppInfo::reset_type_associations(DIR_MIME);
    match std::fs::remove_file(service_file()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Migra datos de la versión anterior (llamada «explorador») y corrige la asociación de carpetas.
pub fn migrate_legacy() {
    for base in [glib::user_config_dir(), glib::user_data_dir()] {
        let (old, new) = (base.join("explorador"), base.join("efiles"));
        if old.exists() && !new.exists() {
            let _ = std::fs::rename(&old, &new);
        }
    }
    let mime = glib::user_config_dir().join("mimeapps.list");
    if let Ok(text) = std::fs::read_to_string(&mime) {
        if text.contains(OLD_DESKTOP_ID) {
            let _ = util::write_atomic(&mime, text.replace(OLD_DESKTOP_ID, DESKTOP_ID).as_bytes());
        }
    }
}

// ───────────────────────── org.freedesktop.FileManager1 ─────────────────────────

const FM1_XML: &str = r#"<node>
  <interface name="org.freedesktop.FileManager1">
    <method name="ShowFolders"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
    <method name="ShowItems"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
    <method name="ShowItemProperties"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
  </interface>
</node>"#;

/// Abre carpetas (`select == false`) o muestra elementos dentro de su carpeta (`select == true`).
fn show(app: &adw::Application, uris: &[String], select: bool) {
    for u in uris {
        let f = gio::File::for_uri(u);
        if select {
            if let Some(p) = f.parent() {
                let ctx = window::Ctx::new(app, p.uri().as_str());
                if let (Some(b), Some(n)) = (ctx.cur(), f.basename()) {
                    b.select_after_load(&n.to_string_lossy());
                }
                continue;
            }
        }
        window::Ctx::new(app, f.uri().as_str());
    }
}

/// Publica el servicio FileManager1. Solo se llama si Efiles es el explorador predeterminado.
pub fn own_file_manager_name(app: &adw::Application) {
    let Ok(node) = gio::DBusNodeInfo::for_xml(FM1_XML) else { return };
    let Some(iface) = node.lookup_interface(FM1_NAME) else { return };
    let app = app.clone();
    let id = gio::bus_own_name(
        gio::BusType::Session,
        FM1_NAME,
        gio::BusNameOwnerFlags::ALLOW_REPLACEMENT,
        move |conn, _| {
            let app = app.clone();
            let _ = conn
                .register_object("/org/freedesktop/FileManager1", &iface)
                .method_call(move |_, _, _, _, method, params, inv| {
                    let uris: Vec<String> = params.child_value(0).get().unwrap_or_default();
                    match method {
                        "ShowFolders" => show(&app, &uris, false),
                        "ShowItems" | "ShowItemProperties" => show(&app, &uris, true),
                        _ => {}
                    }
                    app.release_service_hold();
                    inv.return_value(None);
                })
                .build();
        },
        |_, _| {},
        |_, _| {},
    );
    // El propietario del nombre vive tanto como la aplicación.
    let _ = id;
}

/// Modo «servicio»: arrancado por D-Bus sin ventana; se cierra solo si nadie lo usa.
pub trait ServiceHold {
    fn start_service_hold(&self);
    fn release_service_hold(&self);
}

thread_local! {
    static HELD: std::cell::RefCell<Option<gio::ApplicationHoldGuard>> = const { std::cell::RefCell::new(None) };
}

impl ServiceHold for adw::Application {
    fn start_service_hold(&self) {
        HELD.with(|h| *h.borrow_mut() = Some(self.hold()));
        let app = self.clone();
        glib::timeout_add_seconds_local_once(20, move || app.release_service_hold());
    }
    fn release_service_hold(&self) {
        HELD.with(|h| h.borrow_mut().take());
    }
}
