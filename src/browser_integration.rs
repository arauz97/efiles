//! Integración con navegadores: host de mensajería nativa (lo arranca el navegador), instalación de
//! los manifiestos en los perfiles del usuario y la ventana que explica cómo cargar la extensión.
use crate::window::Ctx;
use adw::prelude::*;
use gtk::{gio, glib};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub const HOST_NAME: &str = "org.efiles.downloader";
pub const FIREFOX_ID: &str = "efiles-downloader@efiles.org";
/// Identificador fijo de la extensión de Chromium (deriva de la clave pública del manifiesto).
pub const CHROMIUM_ID: &str = "chmmedmjmlhhlihlbokmcmpglaaaddbd";

// ───────────────────────── host de mensajería nativa ─────────────────────────

fn read_msg(r: &mut impl Read) -> Option<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).ok()?;
    let n = u32::from_le_bytes(len) as usize;
    if n > 8 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn write_msg(w: &mut impl Write, v: &serde_json::Value) {
    let b = v.to_string().into_bytes();
    let _ = w.write_all(&(b.len() as u32).to_le_bytes());
    let _ = w.write_all(&b);
    let _ = w.flush();
}

/// Entrega una petición a Efiles: lanza `efiles --add-download-stdin` (que la reenvía a la
/// instancia abierta o arranca una nueva) y le pasa los datos por la entrada estándar, para que las
/// cookies no queden visibles en la lista de procesos.
pub fn hand_over(json: &str) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--add-download-stdin")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // Proceso aparte: no debe morir cuando el navegador cierre el host.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("No se pudo iniciar Efiles: {e}"))?;
    if let Some(mut si) = child.stdin.take() {
        si.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
    }
    // No se espera al hijo: puede ser la instancia principal de Efiles.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Modo `--native-host`: protocolo de mensajería nativa de los navegadores (longitud LE + JSON).
pub fn native_host() -> i32 {
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    while let Some(buf) = read_msg(&mut stdin) {
        let reply = match serde_json::from_slice::<serde_json::Value>(&buf) {
            Ok(v) if v.get("ping").is_some() => serde_json::json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}),
            Ok(v) => {
                let url = v.get("url").and_then(|u| u.as_str()).unwrap_or("").to_ascii_lowercase();
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    serde_json::json!({"ok": false, "error": "Solo se admiten enlaces http y https"})
                } else {
                    match hand_over(&v.to_string()) {
                        Ok(()) => serde_json::json!({"ok": true}),
                        Err(e) => serde_json::json!({"ok": false, "error": e}),
                    }
                }
            }
            Err(e) => serde_json::json!({"ok": false, "error": e.to_string()}),
        };
        write_msg(&mut stdout, &reply);
    }
    0
}

// ───────────────────────── instalación para el usuario ─────────────────────────

fn home() -> PathBuf {
    crate::util::home_dir()
}

/// Carpeta con las extensiones (`firefox/`, `chromium/`): la del paquete o la del código fuente.
pub fn extension_dir() -> PathBuf {
    for p in [PathBuf::from("/usr/share/efiles/extension"), PathBuf::from("/usr/local/share/efiles/extension")] {
        if p.join("chromium/manifest.json").exists() {
            return p;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent().and_then(|d| d.parent()).map(|d| d.join("share/efiles/extension")) {
            if p.join("chromium/manifest.json").exists() {
                return p;
            }
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("extension")
}

/// Script que el navegador ejecuta como host (arranca `efiles --native-host`).
fn host_script() -> Result<PathBuf, String> {
    let sys = PathBuf::from("/usr/lib/efiles/native-host");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if sys.exists() && exe.starts_with("/usr") {
        return Ok(sys);
    }
    let p = glib::user_data_dir().join("efiles").join("native-host");
    let body = format!("#!/bin/sh\nexec '{}' --native-host \"$@\"\n", exe.to_string_lossy().replace('\'', "'\\''"));
    crate::util::write_atomic(&p, body.as_bytes()).map_err(|e| e.to_string())?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    Ok(p)
}

struct Target {
    name: &'static str,
    /// Carpeta de perfil que debe existir para considerar el navegador instalado.
    profile: &'static str,
    /// Carpeta de manifiestos de mensajería nativa.
    hosts: &'static str,
    firefox: bool,
}

const TARGETS: &[Target] = &[
    Target { name: "Firefox", profile: ".mozilla", hosts: ".mozilla/native-messaging-hosts", firefox: true },
    Target { name: "LibreWolf", profile: ".librewolf", hosts: ".librewolf/native-messaging-hosts", firefox: true },
    Target { name: "Waterfox", profile: ".waterfox", hosts: ".waterfox/native-messaging-hosts", firefox: true },
    Target { name: "Google Chrome", profile: ".config/google-chrome", hosts: ".config/google-chrome/NativeMessagingHosts", firefox: false },
    Target { name: "Chromium", profile: ".config/chromium", hosts: ".config/chromium/NativeMessagingHosts", firefox: false },
    Target { name: "Brave", profile: ".config/BraveSoftware/Brave-Browser", hosts: ".config/BraveSoftware/Brave-Browser/NativeMessagingHosts", firefox: false },
    Target { name: "Microsoft Edge", profile: ".config/microsoft-edge", hosts: ".config/microsoft-edge/NativeMessagingHosts", firefox: false },
    Target { name: "Vivaldi", profile: ".config/vivaldi", hosts: ".config/vivaldi/NativeMessagingHosts", firefox: false },
    Target { name: "Opera", profile: ".config/opera", hosts: ".config/opera/NativeMessagingHosts", firefox: false },
];

pub fn manifest(path: &Path, firefox: bool) -> String {
    let mut v = serde_json::json!({
        "name": HOST_NAME,
        "description": "Efiles: gestor de descargas",
        "path": path.to_string_lossy(),
        "type": "stdio",
    });
    if firefox {
        v["allowed_extensions"] = serde_json::json!([FIREFOX_ID]);
    } else {
        v["allowed_origins"] = serde_json::json!([format!("chrome-extension://{CHROMIUM_ID}/")]);
    }
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

/// Navegadores detectados y si ya tienen el manifiesto del host.
pub fn detect() -> Vec<(&'static str, bool)> {
    TARGETS
        .iter()
        .filter(|t| home().join(t.profile).is_dir())
        .map(|t| (t.name, home().join(t.hosts).join(format!("{HOST_NAME}.json")).exists()))
        .collect()
}

/// Escribe el manifiesto del host para cada navegador detectado. Devuelve sus nombres.
pub fn install_user() -> Result<Vec<&'static str>, String> {
    let script = host_script()?;
    let mut done = vec![];
    for t in TARGETS {
        if !home().join(t.profile).is_dir() {
            continue;
        }
        let f = home().join(t.hosts).join(format!("{HOST_NAME}.json"));
        crate::util::write_atomic(&f, manifest(&script, t.firefox).as_bytes()).map_err(|e| format!("{}: {e}", t.name))?;
        done.push(t.name);
    }
    Ok(done)
}

// ───────────────────────── ventana ─────────────────────────

fn path_row(title: &str, subtitle: &str, path: &Path, ctx: &Rc<Ctx>) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(&crate::i18n::tr(title));
    row.set_subtitle(&crate::util::escape_markup(subtitle));
    let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
    copy.add_css_class("flat");
    copy.set_valign(gtk::Align::Center);
    copy.set_tooltip_text(Some(&crate::i18n::tr("Copiar la ruta")));
    let p = path.to_string_lossy().to_string();
    let c = ctx.clone();
    copy.connect_clicked(move |_| {
        if let Some(d) = gtk::gdk::Display::default() {
            d.clipboard().set_text(&p);
            c.toast("Ruta copiada");
        }
    });
    let open = gtk::Button::from_icon_name("folder-open-symbolic");
    open.add_css_class("flat");
    open.set_valign(gtk::Align::Center);
    open.set_tooltip_text(Some(&crate::i18n::tr("Mostrar en Efiles")));
    let uri = gio::File::for_path(path).uri().to_string();
    let c = ctx.clone();
    open.connect_clicked(move |_| c.open_tab(&uri));
    row.add_suffix(&copy);
    row.add_suffix(&open);
    row
}

pub fn dialog(ctx: &Rc<Ctx>) {
    let win = adw::PreferencesWindow::new();
    win.set_transient_for(Some(&ctx.window));
    win.set_modal(true);
    win.set_title(Some(&crate::i18n::tr("Integración con navegadores")));
    win.set_default_size(640, 720);
    win.set_search_enabled(false);
    let page = adw::PreferencesPage::new();

    let intro = adw::PreferencesGroup::new();
    intro.set_description(Some(&crate::i18n::tr(
        "Para que un navegador entregue sus descargas a Efiles hacen falta dos piezas: el «host» (se instala aquí, con un clic) y la extensión (se carga una vez en el navegador).",
    )));
    page.add(&intro);

    // 1. Host
    let g1 = adw::PreferencesGroup::new();
    g1.set_title(&crate::i18n::tr("1. Conectar los navegadores con Efiles"));
    let status = adw::ActionRow::new();
    status.set_title(&crate::i18n::tr("Navegadores detectados"));
    let refresh = {
        let status = status.clone();
        move || {
            let d = detect();
            if d.is_empty() {
                status.set_subtitle(&crate::i18n::tr("No se encontró ningún navegador compatible en tu carpeta personal"));
            } else {
                let t: Vec<String> = d
                    .iter()
                    .map(|(n, ok)| format!("{n} {}", if *ok { "✓" } else { "·" }))
                    .collect();
                status.set_subtitle(&t.join("   "));
            }
        }
    };
    refresh();
    g1.add(&status);
    let inst = adw::ActionRow::new();
    inst.set_title(&crate::i18n::tr("Instalar la conexión"));
    inst.set_subtitle(&crate::i18n::tr("Escribe un pequeño archivo en el perfil de cada navegador; no necesita permisos de administrador"));
    let b = gtk::Button::with_label(&crate::i18n::tr("Instalar"));
    b.add_css_class("suggested-action");
    b.set_valign(gtk::Align::Center);
    inst.add_suffix(&b);
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        match install_user() {
            Ok(v) if v.is_empty() => c.toast("No se encontró ningún navegador compatible"),
            Ok(v) => c.toast(&format!("{} {}", crate::i18n::tr("Conexión instalada en:"), v.join(", "))),
            Err(e) => crate::dialogs::alert(c.window.upcast_ref(), "No se pudo instalar la conexión", &e),
        }
        refresh();
    });
    g1.add(&inst);
    page.add(&g1);

    // 2. Extensión
    let ext = extension_dir();
    let g2 = adw::PreferencesGroup::new();
    g2.set_title(&crate::i18n::tr("2. Cargar la extensión en el navegador"));
    g2.set_description(Some(&crate::i18n::tr(
        "Las extensiones sin firmar solo se pueden cargar en modo desarrollador. Se hace una vez y queda guardada.",
    )));
    let ch = adw::ExpanderRow::new();
    ch.set_title(&crate::i18n::tr("Chrome, Chromium, Brave, Edge, Vivaldi, Opera"));
    ch.set_subtitle(&crate::i18n::tr("Abre la página de extensiones, activa el modo de desarrollador y carga la carpeta"));
    let steps = adw::ActionRow::new();
    steps.set_title(&crate::i18n::tr("Pasos"));
    steps.set_subtitle(&crate::i18n::tr(
        "1. Escribe chrome://extensions en la barra de direcciones\n2. Activa «Modo de desarrollador»\n3. Pulsa «Cargar descomprimida» y elige esta carpeta:",
    ));
    steps.set_subtitle_lines(0);
    ch.add_row(&steps);
    ch.add_row(&path_row("Carpeta de la extensión", &ext.join("chromium").to_string_lossy(), &ext.join("chromium"), ctx));
    g2.add(&ch);
    let ff = adw::ExpanderRow::new();
    ff.set_title(&crate::i18n::tr("Firefox y derivados"));
    ff.set_subtitle(&crate::i18n::tr("Temporal en cualquier versión; permanente en Developer Edition, Nightly o ESR"));
    let steps = adw::ActionRow::new();
    steps.set_title(&crate::i18n::tr("Pasos"));
    steps.set_subtitle(&crate::i18n::tr(
        "1. Escribe about:debugging#/runtime/this-firefox\n2. Pulsa «Cargar complemento temporal…» y elige el archivo manifest.json de esta carpeta (se descarga de nuevo cada vez que reinicias Firefox).\nPara dejarlo permanente: en Developer Edition, Nightly o ESR pon xpinstall.signatures.required en false (about:config) y abre el archivo .xpi; o fírmalo gratis como «no listado» en addons.mozilla.org.",
    ));
    steps.set_subtitle_lines(0);
    ff.add_row(&steps);
    ff.add_row(&path_row("Carpeta de la extensión", &ext.join("firefox").to_string_lossy(), &ext.join("firefox"), ctx));
    let xpi = ext.join("efiles-downloader.xpi");
    if xpi.exists() {
        ff.add_row(&path_row("Archivo .xpi", &xpi.to_string_lossy(), &xpi, ctx));
    }
    g2.add(&ff);
    page.add(&g2);

    let g3 = adw::PreferencesGroup::new();
    g3.set_title(&crate::i18n::tr("Limitaciones"));
    let lim = adw::ActionRow::new();
    lim.set_title(&crate::i18n::tr("Navegadores Snap y Flatpak"));
    lim.set_subtitle(&crate::i18n::tr(
        "Las versiones Snap o Flatpak de los navegadores están aisladas y normalmente no pueden hablar con programas del sistema. Usa la versión .deb o el tar.xz oficial del navegador.",
    ));
    lim.set_subtitle_lines(0);
    g3.add(&lim);
    let lim2 = adw::ActionRow::new();
    lim2.set_title(&crate::i18n::tr("Qué se envía a Efiles"));
    lim2.set_subtitle(&crate::i18n::tr(
        "La dirección de cada descarga, la página de origen y las cookies de ese sitio (para descargas que exigen haber iniciado sesión). Nada sale de tu equipo salvo la propia descarga. Las ventanas privadas no se envían.",
    ));
    lim2.set_subtitle_lines(0);
    g3.add(&lim2);
    page.add(&g3);
    win.add(&page);
    win.present();
}

#[cfg(test)]
pub fn frame(v: &serde_json::Value) -> Vec<u8> {
    let b = v.to_string().into_bytes();
    let mut out = (b.len() as u32).to_le_bytes().to_vec();
    out.extend(b);
    out
}

#[cfg(test)]
pub fn parse_frames(mut data: &[u8]) -> Vec<serde_json::Value> {
    let mut out = vec![];
    while let Some(b) = read_msg(&mut data) {
        out.push(serde_json::from_slice(&b).unwrap());
    }
    out
}
