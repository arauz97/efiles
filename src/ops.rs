//! Operaciones de archivos con interfaz: copiar, mover, papelera, deshacer, comprimir, abrir…
use crate::{archive, config, dialogs, fileops, util, window::Ctx};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const NOCANCEL: Option<&gio::Cancellable> = None;

// ───────────────────────── Deshacer / Rehacer ─────────────────────────

#[derive(Clone, Debug)]
pub enum Op {
    Move(Vec<(PathBuf, PathBuf)>),
    Trash(Vec<PathBuf>),
    Restore(Vec<PathBuf>),
}

#[derive(Default)]
pub struct UndoStack {
    pub undo: Vec<Op>,
    pub redo: Vec<Op>,
}

impl UndoStack {
    /// Registra la operación inversa (la que hay que aplicar para deshacer).
    pub fn record(&mut self, inverse: Op) {
        self.undo.push(inverse);
        self.redo.clear();
        if self.undo.len() > 60 {
            self.undo.remove(0);
        }
    }
}

impl Op {
    pub fn inverse(&self) -> Op {
        match self {
            Op::Move(v) => Op::Move(v.iter().map(|(a, b)| (b.clone(), a.clone())).collect()),
            Op::Trash(v) => Op::Restore(v.clone()),
            Op::Restore(v) => Op::Trash(v.clone()),
        }
    }

    pub fn apply(&self) -> Result<(), String> {
        match self {
            Op::Move(pairs) => {
                for (a, b) in pairs {
                    if let Some(p) = b.parent() {
                        let _ = std::fs::create_dir_all(p);
                    }
                    gio::File::for_path(a)
                        .move_(
                            &gio::File::for_path(b),
                            gio::FileCopyFlags::NONE,
                            NOCANCEL,
                            None,
                        )
                        .map_err(|e| e.message().to_string())?;
                }
                Ok(())
            }
            Op::Trash(paths) => {
                for p in paths {
                    gio::File::for_path(p)
                        .trash(NOCANCEL)
                        .map_err(|e| e.message().to_string())?;
                }
                Ok(())
            }
            Op::Restore(paths) => {
                for p in paths {
                    restore_path(p)?;
                }
                Ok(())
            }
        }
    }
}

/// Restaura leyendo directamente la papelera personal (estándar freedesktop), sin depender de GVfs.
fn restore_from_home_trash(orig: &Path) -> Option<()> {
    let base = glib::user_data_dir().join("Trash");
    let mut best: Option<(String, String)> = None;
    for e in std::fs::read_dir(base.join("info")).ok()?.flatten() {
        let p = e.path();
        let Some(stem) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".trashinfo")) else {
            continue;
        };
        let text = std::fs::read_to_string(&p).ok()?;
        let mut path = None;
        let mut date = String::new();
        for l in text.lines() {
            if let Some(v) = l.strip_prefix("Path=") {
                path = glib::uri_unescape_string(v, None::<&str>).map(|s| s.to_string());
            } else if let Some(v) = l.strip_prefix("DeletionDate=") {
                date = v.to_string();
            }
        }
        if path.as_deref().map(Path::new) == Some(orig) && best.as_ref().map(|(d, _)| &date > d).unwrap_or(true) {
            best = Some((date, stem.to_string()));
        }
    }
    let (_, name) = best?;
    if let Some(p) = orig.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    if orig.exists() {
        return None;
    }
    std::fs::rename(base.join("files").join(&name), orig).ok()?;
    let _ = std::fs::remove_file(base.join("info").join(format!("{name}.trashinfo")));
    Some(())
}

fn restore_path(orig: &Path) -> Result<(), String> {
    match restore_path_gio(orig) {
        Ok(()) => Ok(()),
        Err(e) => restore_from_home_trash(orig).ok_or(e),
    }
}

fn restore_path_gio(orig: &Path) -> Result<(), String> {
    let trash = gio::File::for_uri("trash:///");
    let en = trash
        .enumerate_children(
            "standard::name,trash::orig-path,trash::deletion-date",
            gio::FileQueryInfoFlags::NONE,
            NOCANCEL,
        )
        .map_err(|e| e.message().to_string())?;
    let mut best: Option<(String, String)> = None;
    for info in en.flatten() {
        // Según el backend, el atributo es cadena o cadena de bytes.
        let op = info
            .attribute_as_string("trash::orig-path")
            .map(|s| s.to_string())
            .unwrap_or_default();
        if Path::new(&op) == orig {
            let date = info
                .attribute_string("trash::deletion-date")
                .map(|s| s.to_string())
                .unwrap_or_default();
            if best.as_ref().map(|(d, _)| &date > d).unwrap_or(true) {
                best = Some((date, info.name().to_string_lossy().to_string()));
            }
        }
    }
    let Some((_, name)) = best else {
        return Err("No se encontró el elemento en la papelera".into());
    };
    if let Some(p) = orig.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    trash
        .child(name)
        .move_(&gio::File::for_path(orig), gio::FileCopyFlags::NONE, NOCANCEL, None)
        .map_err(|e| e.message().to_string())
}

pub fn undo(ctx: &Rc<Ctx>) {
    let op = ctx.undo.borrow_mut().undo.pop();
    let Some(op) = op else {
        ctx.toast("No hay nada que deshacer");
        return;
    };
    match op.apply() {
        Ok(()) => {
            ctx.undo.borrow_mut().redo.push(op.inverse());
            ctx.toast("Operación deshecha");
        }
        Err(e) => ctx.toast(&format!("No se pudo deshacer: {e}")),
    }
    ctx.reload_all();
}

pub fn redo(ctx: &Rc<Ctx>) {
    let op = ctx.undo.borrow_mut().redo.pop();
    let Some(op) = op else {
        ctx.toast("No hay nada que rehacer");
        return;
    };
    match op.apply() {
        Ok(()) => {
            ctx.undo.borrow_mut().undo.push(op.inverse());
            ctx.toast("Operación rehecha");
        }
        Err(e) => ctx.toast(&format!("No se pudo rehacer: {e}")),
    }
    ctx.reload_all();
}

// ───────────────────────── Portapapeles ─────────────────────────

pub struct Clip {
    pub uris: Vec<String>,
    pub cut: bool,
}

pub fn copy_to_clipboard(ctx: &Rc<Ctx>, files: Vec<gio::File>, cut: bool) {
    if files.is_empty() {
        return;
    }
    let list = gdk::FileList::from_array(&files);
    let provider = gdk::ContentProvider::for_value(&list.to_value());
    let _ = ctx.window.clipboard().set_content(Some(&provider));
    *ctx.clip.borrow_mut() = Clip {
        uris: files.iter().map(|f| f.uri().to_string()).collect(),
        cut,
    };
    let n = files.len();
    ctx.toast(&format!(
        "{} {} elemento{}",
        if cut { "Cortado:" } else { "Copiado:" },
        n,
        if n == 1 { "" } else { "s" }
    ));
}

pub fn paste(ctx: &Rc<Ctx>) {
    let Some(b) = ctx.cur() else { return };
    let Some(dest) = b.writable_dir() else {
        ctx.toast("No se puede pegar en esta ubicación");
        return;
    };
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let clip = ctx.window.clipboard();
        match clip
            .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
            .await
        {
            Ok(v) => {
                if let Ok(list) = v.get::<gdk::FileList>() {
                    let files = list.files();
                    let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
                    let cut = {
                        let c = ctx.clip.borrow();
                        c.cut && c.uris == uris
                    };
                    let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
                    if paths.is_empty() {
                        ctx.toast("No hay nada que pegar");
                        return;
                    }
                    transfer(&ctx, paths, dest, cut);
                    if cut {
                        ctx.clip.borrow_mut().uris.clear();
                        let _ = ctx.window.clipboard().set_content(None::<&gdk::ContentProvider>);
                    }
                } else {
                    ctx.toast("No hay nada que pegar");
                }
            }
            Err(_) => ctx.toast("No hay nada que pegar"),
        }
    });
}

// ───────────────────────── Copiar / mover ─────────────────────────

pub fn drop_files(ctx: &Rc<Ctx>, files: Vec<gio::File>, dest: PathBuf, force_copy: bool) {
    let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
    if paths.is_empty() {
        return;
    }
    let same_dir = paths.iter().all(|p| p.parent() == Some(dest.as_path()));
    if same_dir && !force_copy {
        return;
    }
    let same_dev = util::dev_of(&paths[0]) == util::dev_of(&dest);
    transfer(ctx, paths, dest, !force_copy && same_dev);
}

pub fn transfer(ctx: &Rc<Ctx>, sources: Vec<PathBuf>, dest: PathBuf, mv: bool) {
    if !dest.is_dir() {
        ctx.toast("La carpeta de destino no existe");
        return;
    }
    for s in &sources {
        if s.is_dir() && dest.starts_with(s) {
            ctx.toast("No se puede copiar o mover una carpeta dentro de sí misma");
            return;
        }
    }
    let title = if mv { "Moviendo elementos…" } else { "Copiando elementos…" };
    let (tx, rx) = async_channel::unbounded::<fileops::Msg>();
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let cancel = cancel.clone();
        std::thread::spawn(move || fileops::run(tx, cancel, sources, dest, mv));
    }
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let start = Instant::now();
        let mut progress: Option<Rc<dialogs::Progress>> = None;
        let c2 = cancel.clone();
        while let Ok(msg) = rx.recv().await {
            match msg {
                fileops::Msg::Progress { done, total, name } => {
                    if progress.is_none() && start.elapsed() > Duration::from_millis(600) {
                        let c3 = c2.clone();
                        let p = dialogs::Progress::new(ctx.window.upcast_ref(), title, move || {
                            c3.store(true, Ordering::Relaxed)
                        });
                        p.show();
                        progress = Some(p);
                    }
                    if let Some(p) = &progress {
                        p.update(done, total, &name);
                    }
                }
                fileops::Msg::Conflict { src, dst, reply } => {
                    dialogs::conflict(ctx.window.upcast_ref(), &src, &dst, reply);
                }
                fileops::Msg::Finished { results, error } => {
                    if let Some(p) = progress.take() {
                        p.close();
                    }
                    let results: Vec<(PathBuf, PathBuf)> = results.into_iter().filter(|(a, b)| a != b).collect();
                    if !results.is_empty() {
                        let n = results.len();
                        if mv {
                            ctx.undo.borrow_mut().record(Op::Move(
                                results.iter().map(|(a, b)| (b.clone(), a.clone())).collect(),
                            ));
                        } else {
                            ctx.undo
                                .borrow_mut()
                                .record(Op::Trash(results.iter().map(|(_, b)| b.clone()).collect()));
                        }
                        let verb = if mv { "Movido" } else { "Copiado" };
                        ctx.toast_undo(&format!(
                            "{verb}: {n} elemento{}",
                            if n == 1 { "" } else { "s" }
                        ));
                    }
                    if let Some(e) = error {
                        dialogs::alert(ctx.window.upcast_ref(), "No se pudo completar la operación", &e);
                    }
                    ctx.reload_all();
                    break;
                }
            }
        }
    });
}

pub fn duplicate(ctx: &Rc<Ctx>, files: Vec<gio::File>) {
    // Se agrupan por carpeta contenedora para copiar cada grupo a su carpeta.
    let mut groups: Vec<(PathBuf, Vec<PathBuf>)> = vec![];
    for f in files {
        if let (Some(p), Some(parent)) = (f.path(), f.parent().and_then(|p| p.path())) {
            if let Some(g) = groups.iter_mut().find(|(d, _)| *d == parent) {
                g.1.push(p);
            } else {
                groups.push((parent, vec![p]));
            }
        }
    }
    for (dir, paths) in groups {
        transfer(ctx, paths, dir, false);
    }
}

// ───────────────────────── Papelera y borrado ─────────────────────────

pub fn trash(ctx: &Rc<Ctx>, files: Vec<gio::File>) {
    if files.is_empty() {
        return;
    }
    let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let u2 = uris.clone();
        let res = gio::spawn_blocking(move || {
            let mut ok = vec![];
            let mut fail = vec![];
            for u in u2 {
                let f = gio::File::for_uri(&u);
                match f.trash(NOCANCEL) {
                    Ok(()) => ok.push(u),
                    Err(e) => fail.push((u, e.matches(gio::IOErrorEnum::NotSupported), e.message().to_string())),
                }
            }
            (ok, fail)
        })
        .await;
        let Ok((ok, fail)) = res else { return };
        if !ok.is_empty() {
            let paths: Vec<PathBuf> = ok
                .iter()
                .filter_map(|u| gio::File::for_uri(u).path())
                .collect();
            if !paths.is_empty() {
                ctx.undo.borrow_mut().record(Op::Restore(paths));
            }
            ctx.toast_undo(&format!(
                "{} elemento{} enviado{} a la papelera",
                ok.len(),
                if ok.len() == 1 { "" } else { "s" },
                if ok.len() == 1 { "" } else { "s" }
            ));
        }
        if !fail.is_empty() {
            if fail.iter().all(|f| f.1) {
                let ctx2 = ctx.clone();
                let files: Vec<gio::File> = fail.iter().map(|f| gio::File::for_uri(&f.0)).collect();
                dialogs::confirm(
                    ctx.window.upcast_ref(),
                    "¿Eliminar permanentemente?",
                    "Estos elementos no se pueden enviar a la papelera en su ubicación. ¿Quieres eliminarlos de forma permanente? Esta acción no se puede deshacer.",
                    "Eliminar",
                    true,
                    move || delete_now(&ctx2, files.clone()),
                );
            } else {
                ctx.toast(&format!("No se pudo mover a la papelera: {}", fail[0].2));
            }
        }
        ctx.reload_all();
    });
}

fn gio_delete_recursive(f: &gio::File) -> Result<(), glib::Error> {
    if let Some(p) = f.path() {
        if f.uri_scheme().as_deref() == Some("file") {
            return fileops::remove_any(&p)
                .map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &e.to_string()));
        }
    }
    let ft = f.query_file_type(gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, NOCANCEL);
    if ft == gio::FileType::Directory {
        for info in f.enumerate_children(
            "standard::name",
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            NOCANCEL,
        )? {
            let info = info?;
            gio_delete_recursive(&f.child(info.name()))?;
        }
    }
    f.delete(NOCANCEL)
}

/// Pide confirmación y elimina de forma permanente.
pub fn delete_permanently(ctx: &Rc<Ctx>, files: Vec<gio::File>) {
    if files.is_empty() {
        return;
    }
    let n = files.len();
    let ctx2 = ctx.clone();
    let body = if n == 1 {
        format!(
            "«{}» se eliminará de forma permanente. Esta acción no se puede deshacer.",
            files[0].basename().map(|b| b.to_string_lossy().to_string()).unwrap_or_default()
        )
    } else {
        format!("{n} elementos se eliminarán de forma permanente. Esta acción no se puede deshacer.")
    };
    dialogs::confirm(
        ctx.window.upcast_ref(),
        "¿Eliminar permanentemente?",
        &body,
        "Eliminar",
        true,
        move || delete_now(&ctx2, files.clone()),
    );
}

fn delete_now(ctx: &Rc<Ctx>, files: Vec<gio::File>) {
    let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let res = gio::spawn_blocking(move || {
            let mut errs = vec![];
            let mut n = 0;
            for u in uris {
                match gio_delete_recursive(&gio::File::for_uri(&u)) {
                    Ok(()) => n += 1,
                    Err(e) => errs.push(e.message().to_string()),
                }
            }
            (n, errs)
        })
        .await;
        if let Ok((n, errs)) = res {
            if n > 0 {
                ctx.toast(&format!(
                    "{n} elemento{} eliminado{} permanentemente",
                    if n == 1 { "" } else { "s" },
                    if n == 1 { "" } else { "s" }
                ));
            }
            if let Some(e) = errs.first() {
                dialogs::alert(ctx.window.upcast_ref(), "No se pudo eliminar", e);
            }
        }
        ctx.reload_all();
    });
}

pub fn empty_trash(ctx: &Rc<Ctx>) {
    let ctx2 = ctx.clone();
    dialogs::confirm(
        ctx.window.upcast_ref(),
        "¿Vaciar la papelera?",
        "Todos los elementos de la papelera se eliminarán de forma permanente.",
        "Vaciar papelera",
        true,
        move || {
            let ctx = ctx2.clone();
            glib::spawn_future_local(async move {
                let res = gio::spawn_blocking(move || {
                    let trash = gio::File::for_uri("trash:///");
                    let mut errs = 0;
                    if let Ok(en) = trash.enumerate_children(
                        "standard::name",
                        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                        NOCANCEL,
                    ) {
                        for info in en.flatten() {
                            if gio_delete_recursive(&trash.child(info.name())).is_err() {
                                errs += 1;
                            }
                        }
                    }
                    errs
                })
                .await;
                match res {
                    Ok(0) => ctx.toast("Papelera vaciada"),
                    _ => ctx.toast("No se pudieron eliminar algunos elementos"),
                }
                ctx.reload_all();
            });
        },
    );
}

pub fn restore(ctx: &Rc<Ctx>, files: Vec<gio::File>) {
    let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let res = gio::spawn_blocking(move || {
            let mut ok = 0;
            let mut err = None;
            for u in uris {
                let f = gio::File::for_uri(&u);
                let r = f
                    .query_info("trash::orig-path", gio::FileQueryInfoFlags::NONE, NOCANCEL)
                    .map_err(|e| e.message().to_string())
                    .and_then(|i| {
                        i.attribute_as_string("trash::orig-path")
                            .map(|s| PathBuf::from(s.to_string()))
                            .ok_or_else(|| "Ubicación original desconocida".to_string())
                    })
                    .and_then(|orig| {
                        if let Some(p) = orig.parent() {
                            let _ = std::fs::create_dir_all(p);
                        }
                        f.move_(&gio::File::for_path(&orig), gio::FileCopyFlags::NONE, NOCANCEL, None)
                            .map_err(|e| e.message().to_string())
                    });
                match r {
                    Ok(()) => ok += 1,
                    Err(e) => err = Some(e),
                }
            }
            (ok, err)
        })
        .await;
        if let Ok((ok, err)) = res {
            if ok > 0 {
                ctx.toast(&format!("{ok} elemento{} restaurado{}", if ok == 1 { "" } else { "s" }, if ok == 1 { "" } else { "s" }));
            }
            if let Some(e) = err {
                ctx.toast(&format!("No se pudo restaurar: {e}"));
            }
        }
        ctx.reload_all();
    });
}

// ───────────────────────── Crear y renombrar ─────────────────────────

pub fn rename(ctx: &Rc<Ctx>, file: gio::File) {
    let Some(old_name) = file.basename().map(|b| b.to_string_lossy().to_string()) else {
        return;
    };
    let ctx2 = ctx.clone();
    let initial = old_name.clone();
    dialogs::ask_text(
        ctx.window.upcast_ref(),
        "Renombrar",
        "",
        &initial,
        "Renombrar",
        true,
        move |new| {
            let new = new.trim().to_string();
            if new == old_name {
                return;
            }
            if let Err(m) = util::validate_name(&new) {
                ctx2.toast(m);
                return;
            }
            let old_path = file.path();
            match file.set_display_name(&new, NOCANCEL) {
                Ok(nf) => {
                    if let (Some(o), Some(n)) = (old_path, nf.path()) {
                        ctx2.undo.borrow_mut().record(Op::Move(vec![(n, o)]));
                    }
                    if let Some(b) = ctx2.cur() {
                        b.select_after_load(&new);
                    }
                    ctx2.reload_all();
                }
                Err(e) => dialogs::alert(ctx2.window.upcast_ref(), "No se pudo renombrar", e.message()),
            }
        },
    );
}

pub fn new_folder(ctx: &Rc<Ctx>, dir: PathBuf) {
    let initial = util::fresh_name(&dir, "Carpeta sin título")
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let ctx2 = ctx.clone();
    dialogs::ask_text(
        ctx.window.upcast_ref(),
        "Nueva carpeta",
        "",
        &initial,
        "Crear",
        false,
        move |name| {
            if let Err(m) = util::validate_name(&name) {
                ctx2.toast(m);
                return;
            }
            let p = dir.join(name.trim());
            match std::fs::create_dir(&p) {
                Ok(()) => {
                    ctx2.undo.borrow_mut().record(Op::Trash(vec![p.clone()]));
                    if let Some(b) = ctx2.cur() {
                        b.select_after_load(name.trim());
                    }
                    ctx2.reload_all();
                }
                Err(e) => dialogs::alert(ctx2.window.upcast_ref(), "No se pudo crear la carpeta", &e.to_string()),
            }
        },
    );
}

pub fn new_from_template(ctx: &Rc<Ctx>, dir: PathBuf, template: Option<PathBuf>) {
    let default_name = match &template {
        Some(t) => util::base_name(t),
        None => "Documento sin título.txt".to_string(),
    };
    let initial = util::fresh_name(&dir, &default_name)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let ctx2 = ctx.clone();
    dialogs::ask_text(
        ctx.window.upcast_ref(),
        "Nuevo documento",
        "",
        &initial,
        "Crear",
        true,
        move |name| {
            if let Err(m) = util::validate_name(&name) {
                ctx2.toast(m);
                return;
            }
            let p = dir.join(name.trim());
            let r = match &template {
                Some(t) => std::fs::copy(t, &p).map(|_| ()),
                None => std::fs::File::create_new(&p).map(|_| ()),
            };
            match r {
                Ok(()) => {
                    ctx2.undo.borrow_mut().record(Op::Trash(vec![p.clone()]));
                    if let Some(b) = ctx2.cur() {
                        b.select_after_load(name.trim());
                    }
                    ctx2.reload_all();
                }
                Err(e) => dialogs::alert(ctx2.window.upcast_ref(), "No se pudo crear el documento", &e.to_string()),
            }
        },
    );
}

pub fn choose_folder(ctx: &Rc<Ctx>, title: &str, cb: impl Fn(PathBuf) + 'static) {
    choose_folder_in(ctx.window.upcast_ref(), title, cb)
}

/// Selector de carpeta en proceso con diseño Finder cuyo padre es `parent` (evita el bloqueo modal
/// y los bucles reentrantes de `FileChooserNative` / `xdg-desktop-portal`).
pub fn choose_folder_in(parent: &gtk::Window, title: &str, cb: impl Fn(PathBuf) + 'static) {
    choose_folder_in_dir(parent, title, None, cb);
}

pub fn choose_folder_in_dir(
    parent: &gtk::Window,
    title: &str,
    initial: Option<PathBuf>,
    cb: impl Fn(PathBuf) + 'static,
) {
    crate::chooser::pick_folder(parent, title, initial, cb);
}

pub fn move_copy_to(ctx: &Rc<Ctx>, files: Vec<gio::File>, mv: bool) {
    let ctx2 = ctx.clone();
    choose_folder(
        ctx,
        if mv { "Mover a…" } else { "Copiar a…" },
        move |dest| {
            let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
            transfer(&ctx2, paths, dest, mv);
        },
    );
}

// ───────────────────────── Compresión ─────────────────────────

pub fn compress(ctx: &Rc<Ctx>, files: Vec<gio::File>) {
    let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
    let Some(first) = paths.first() else { return };
    let Some(dir) = first.parent().map(|p| p.to_path_buf()) else {
        return;
    };
    let base = if paths.len() == 1 {
        util::base_name(first)
    } else {
        "Archivo".to_string()
    };
    let d = adw::MessageDialog::new(
        Some(&ctx.window),
        Some("Comprimir"),
        Some(&format!(
            "{} elemento{} se comprimirá{}.",
            paths.len(),
            if paths.len() == 1 { "" } else { "s" },
            if paths.len() == 1 { "" } else { "n" }
        )),
    );
    d.add_responses(&[("cancel", "Cancelar"), ("ok", "Comprimir")]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let entry = gtk::Entry::new();
    entry.set_text(&base);
    entry.set_activates_default(true);
    let single_file = paths.len() == 1 && paths[0].is_file();
    let formats = archive::Format::offered(single_file);
    let labels: Vec<&str> = formats.iter().map(|f| f.label()).collect();
    let dd = gtk::DropDown::from_strings(&labels);
    let levels: Vec<&str> = archive::Level::ALL.iter().map(|l| l.label()).collect();
    let lvl = gtk::DropDown::from_strings(&levels);
    lvl.set_selected(1);
    b.append(&entry);
    b.append(&dd);
    b.append(&lvl);
    d.set_extra_child(Some(&b));
    let ctx2 = ctx.clone();
    d.connect_response(None, move |_, r| {
        if r != "ok" {
            return;
        }
        let Some(&fmt) = formats.get(dd.selected() as usize) else { return };
        let level = archive::Level::ALL[(lvl.selected() as usize).min(2)];
        let name = entry.text().to_string();
        if let Err(m) = util::validate_name(&name) {
            ctx2.toast(m);
            return;
        }
        let out = util::fresh_name(&dir, &format!("{}{}", name.trim(), fmt.ext()));
        let paths = paths.clone();
        let out2 = out.clone();
        let out3 = out.clone();
        let ctx3 = ctx2.clone();
        archive_job(
            &ctx2,
            "Comprimiendo…",
            &util::base_name(&out),
            move |job| archive::create_with(&paths, &out2, fmt, level, job),
            move |r| match r {
                Ok(()) => {
                    ctx3.toast(&format!("Archivo creado: {}", util::base_name(&out3)));
                    if let Some(b) = ctx3.cur() {
                        b.select_after_load(&util::base_name(&out3));
                    }
                    ctx3.reload_all();
                }
                Err(e) => dialogs::alert(ctx3.window.upcast_ref(), "No se pudo comprimir", &e),
            },
        );
    });
    d.present();
}

/// Ejecuta un trabajo de compresión/extracción en otro hilo, con barra de progreso (si tarda) y botón de cancelar.
fn archive_job<W, D>(ctx: &Rc<Ctx>, title: &str, label: &str, work: W, done: D)
where
    W: FnOnce(&archive::Job) -> Result<(), String> + Send + 'static,
    D: FnOnce(Result<(), String>) + 'static,
{
    let job = archive::Job::new();
    let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
    {
        let j = job.clone();
        std::thread::spawn(move || {
            let _ = tx.send_blocking(work(&j));
        });
    }
    let parent: gtk::Window = ctx.window.clone().upcast();
    let (title, label) = (crate::i18n::tr(title), label.to_string());
    let started = std::time::Instant::now();
    let progress: Rc<std::cell::RefCell<Option<Rc<dialogs::Progress>>>> = Rc::new(std::cell::RefCell::new(None));
    let done = std::cell::RefCell::new(Some(done));
    let ctx = ctx.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
        let finish = |r: Result<(), String>| {
            if let Some(p) = progress.borrow_mut().take() {
                p.close();
            }
            match r {
                Err(e) if e == archive::CANCELLED => ctx.toast("Operación cancelada"),
                r => {
                    if let Some(d) = done.borrow_mut().take() {
                        d(r);
                    }
                }
            }
            glib::ControlFlow::Break
        };
        match rx.try_recv() {
            Ok(r) => finish(r),
            Err(async_channel::TryRecvError::Closed) => finish(Err("La operación se interrumpió".into())),
            Err(async_channel::TryRecvError::Empty) => {
                if progress.borrow().is_none() && started.elapsed() > std::time::Duration::from_millis(700) {
                    let j = job.clone();
                    let p = dialogs::Progress::new(&parent, &title, move || j.cancel.store(true, std::sync::atomic::Ordering::Relaxed));
                    p.show();
                    *progress.borrow_mut() = Some(p);
                }
                if let Some(p) = progress.borrow().as_ref() {
                    p.set_percent(job.percent.load(std::sync::atomic::Ordering::Relaxed), &label);
                }
                glib::ControlFlow::Continue
            }
        }
    });
}

/// «Entra» en un archivo comprimido: lo extrae una vez a la caché y lo muestra como una carpeta.
pub fn open_archive(ctx: &Rc<Ctx>, archive_path: PathBuf) {
    let name = util::base_name(&archive_path);
    let a = archive_path.clone();
    let ctx2 = ctx.clone();
    archive_job(
        ctx,
        "Abriendo…",
        &name,
        move |job| archive::open_view(&a, job).map(|_| ()),
        move |r| match r {
            Ok(()) => {
                let root = archive::view_dir(&archive_path);
                ctx2.navigate(gio::File::for_path(root).uri().as_str());
            }
            Err(e) => dialogs::alert(ctx2.window.upcast_ref(), "No se pudo abrir el archivo comprimido", &e),
        },
    );
}

pub fn extract(ctx: &Rc<Ctx>, archive_path: PathBuf, dest: Option<PathBuf>) {
    let name = util::base_name(&archive_path);
    let parent = archive_path.parent().unwrap_or(Path::new("/")).to_path_buf();
    let dest = dest.unwrap_or_else(|| util::fresh_name(&parent, util::split_ext(&name).0));
    ctx.toast(&format!("Extrayendo «{name}»…"));
    let (a, d) = (archive_path.clone(), dest.clone());
    let ctx2 = ctx.clone();
    archive_job(
        ctx,
        "Extrayendo…",
        &name,
        move |job| archive::extract_with(&a, &d, job),
        move |r| match r {
            Ok(()) => {
                let t = adw::Toast::new(&util::escape_markup(&format!("Extraído en «{}»", dest.display())));
                t.set_button_label(Some("Mostrar"));
                t.set_action_name(Some("win.goto"));
                t.set_action_target_value(Some(&gio::File::for_path(&dest).uri().to_string().to_variant()));
                ctx2.toasts.add_toast(t);
                ctx2.reload_all();
            }
            Err(e) => dialogs::alert(ctx2.window.upcast_ref(), "No se pudo extraer", &e),
        },
    );
}

// ───────────────────────── Abrir ─────────────────────────

fn launch_ctx() -> Option<gdk::AppLaunchContext> {
    gdk::Display::default().map(|d| d.app_launch_context())
}

pub fn is_program(info: &gio::FileInfo) -> bool {
    if util::is_dir(info) {
        return false;
    }
    let mode = info.attribute_uint32("unix::mode");
    if mode & 0o111 == 0 {
        return false;
    }
    let ct = info.content_type().map(|c| c.to_string()).unwrap_or_default();
    matches!(
        ct.as_str(),
        "application/x-executable"
            | "application/x-pie-executable"
            | "application/x-sharedlib"
            | "application/x-shellscript"
            | "application/vnd.appimage"
            | "application/x-desktop"
    ) || ct.starts_with("text/x-")
        || ct.contains("script")
}

pub fn open_info(ctx: &Rc<Ctx>, info: &gio::FileInfo) {
    let Some(file) = util::file_of(info) else { return };
    let name = info.display_name().to_string();
    if util::is_dir(info) {
        ctx.navigate(file.uri().as_str());
        return;
    }
    if util::is_archive_name(&name) && file.path().is_some() {
        if let Some(p) = file.path() {
            open_archive(ctx, p);
            return;
        }
    }
    if is_program(info) {
        if let Some(path) = file.path() {
            match config::get().exec_behavior.as_str() {
                "run" => {
                    run_program(ctx, &path, false);
                    return;
                }
                "view" => {}
                _ => {
                    ask_run(ctx, path, file);
                    return;
                }
            }
        }
    }
    open_file(ctx, &file);
}

fn ask_run(ctx: &Rc<Ctx>, path: PathBuf, file: gio::File) {
    let name = util::base_name(&path);
    let d = adw::MessageDialog::new(
        Some(&ctx.window),
        Some(&format!("¿Qué hacer con «{name}»?")),
        Some("Es un archivo ejecutable. Puedes ejecutarlo o mostrar su contenido."),
    );
    d.add_responses(&[
        ("cancel", "Cancelar"),
        ("view", "Mostrar"),
        ("term", "Ejecutar en terminal"),
        ("run", "Ejecutar"),
    ]);
    d.set_response_appearance("run", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("run"));
    d.set_close_response("cancel");
    let ctx2 = ctx.clone();
    d.connect_response(None, move |_, r| match r {
        "run" => run_program(&ctx2, &path, false),
        "term" => run_program(&ctx2, &path, true),
        "view" => open_file(&ctx2, &file),
        _ => {}
    });
    d.present();
}

fn run_program(ctx: &Rc<Ctx>, path: &Path, terminal: bool) {
    let dir = path.parent().unwrap_or(Path::new("/"));
    let ok = if terminal {
        util::spawn_in_terminal(dir, &util::shell_quote(&path.to_string_lossy()))
    } else {
        std::process::Command::new(path).current_dir(dir).spawn().is_ok()
    };
    if !ok {
        ctx.toast("No se pudo ejecutar el archivo");
    }
}

pub fn open_file(ctx: &Rc<Ctx>, file: &gio::File) {
    let uri = file.uri().to_string();
    let ctx = ctx.clone();
    let file = file.clone();
    glib::spawn_future_local(async move {
        let lc = launch_ctx();
        if gio::AppInfo::launch_default_for_uri_future(&uri, lc.as_ref())
            .await
            .is_err()
        {
            let ctx2 = ctx.clone();
            let t = adw::Toast::new("No hay ninguna aplicación para abrir este archivo");
            t.set_button_label(Some("Elegir…"));
            ctx.toasts.add_toast(t.clone());
            t.connect_button_clicked(move |_| open_with_dialog(&ctx2, file.clone(), false));
        }
    });
}

pub fn open_with_app(ctx: &Rc<Ctx>, file: &gio::File, app: &gio::AppInfo) {
    let lc = launch_ctx();
    if let Err(e) = app.launch(std::slice::from_ref(file), lc.as_ref()) {
        ctx.toast(&format!("No se pudo abrir: {}", e.message()));
    }
}

pub fn open_with_dialog(ctx: &Rc<Ctx>, file: gio::File, set_default: bool) {
    let dlg = gtk::AppChooserDialog::new(Some(&ctx.window), gtk::DialogFlags::MODAL, &file);
    if set_default {
        dlg.set_heading("Elige la aplicación predeterminada para este tipo de archivo");
    }
    let ctx2 = ctx.clone();
    dlg.connect_response(move |d, r| {
        if r == gtk::ResponseType::Ok {
            if let Some(app) = d.app_info() {
                if set_default {
                    let ct = file
                        .query_info("standard::content-type", gio::FileQueryInfoFlags::NONE, NOCANCEL)
                        .ok()
                        .and_then(|i| i.content_type());
                    if let Some(ct) = ct {
                        match app.set_as_default_for_type(&ct) {
                            Ok(()) => ctx2.toast(&format!("«{}» es ahora la aplicación predeterminada", app.name())),
                            Err(e) => ctx2.toast(&format!("No se pudo cambiar: {}", e.message())),
                        }
                    }
                } else {
                    open_with_app(&ctx2, &file, &app);
                }
            }
        }
        d.destroy();
    });
    dlg.present();
}

pub fn open_terminal(ctx: &Rc<Ctx>, dir: &Path) {
    if !util::spawn_terminal(dir) {
        ctx.toast("No se encontró ninguna terminal instalada");
    }
}

// ───────────────────────── Scripts y extensiones ─────────────────────────

pub fn run_command(
    ctx: &Rc<Ctx>,
    program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    label: String,
) {
    let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
    std::thread::spawn(move || {
        let out = std::process::Command::new(&program)
            .args(&args)
            .current_dir(&cwd)
            .envs(env)
            .output();
        let r = match out {
            Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
            Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            Err(e) => Err(e.to_string()),
        };
        let _ = tx.send_blocking(r);
    });
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        match rx.recv().await {
            Ok(Ok(_)) => ctx.toast(&format!("«{label}» terminado")),
            Ok(Err(e)) => {
                let e = if e.is_empty() { "El comando terminó con error".to_string() } else { e };
                dialogs::alert(ctx.window.upcast_ref(), &format!("Error en «{label}»"), &e);
            }
            Err(_) => {}
        }
        ctx.reload_all();
    });
}
