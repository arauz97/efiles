//! Motor de copia/movimiento en un hilo aparte con progreso y gestión de conflictos.
use crate::util;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Res {
    Replace,
    Skip,
    KeepBoth,
    Cancel,
}

pub enum Msg {
    Progress {
        done: u64,
        total: u64,
        name: String,
    },
    Conflict {
        src: PathBuf,
        dst: PathBuf,
        reply: mpsc::Sender<(Res, bool)>,
    },
    Finished {
        results: Vec<(PathBuf, PathBuf)>,
        error: Option<String>,
    },
}

fn interrupted() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelado")
}

pub fn tree_size(p: &Path) -> u64 {
    let Ok(m) = fs::symlink_metadata(p) else {
        return 0;
    };
    if m.is_dir() {
        fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| tree_size(&e.path())).sum())
            .unwrap_or(0)
    } else {
        m.len()
    }
}

pub fn remove_any(p: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(p)?;
    if m.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

struct Worker {
    tx: async_channel::Sender<Msg>,
    cancel: Arc<AtomicBool>,
    total: u64,
    done: u64,
    all: Option<Res>,
    last: Instant,
    errors: Vec<String>,
    skipped_special: usize,
}

impl Worker {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(interrupted())
        } else {
            Ok(())
        }
    }

    fn progress(&mut self, n: u64, name: &str, force: bool) {
        self.done += n;
        if force || self.last.elapsed() > Duration::from_millis(80) {
            self.last = Instant::now();
            let _ = self.tx.send_blocking(Msg::Progress {
                done: self.done,
                total: self.total,
                name: name.to_string(),
            });
        }
    }

    fn ask(&mut self, src: &Path, dst: &Path) -> io::Result<Res> {
        if let Some(r) = self.all {
            return Ok(r);
        }
        let (rtx, rrx) = mpsc::channel();
        self.tx
            .send_blocking(Msg::Conflict {
                src: src.to_path_buf(),
                dst: dst.to_path_buf(),
                reply: rtx,
            })
            .map_err(|_| interrupted())?;
        let (r, all) = rrx.recv().map_err(|_| interrupted())?;
        if all {
            self.all = Some(r);
        }
        if r == Res::Cancel {
            self.cancel.store(true, Ordering::Relaxed);
        }
        Ok(r)
    }

    fn copy_file(&mut self, src: &Path, dst: &Path) -> io::Result<()> {
        let r = self.copy_file_inner(src, dst);
        if r.is_err() {
            // No dejar copias a medias (cancelación, disco lleno, error de lectura…).
            let _ = fs::remove_file(dst);
        }
        r
    }

    fn copy_file_inner(&mut self, src: &Path, dst: &Path) -> io::Result<()> {
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut r = fs::File::open(src)?;
        let meta = r.metadata()?;
        let mut w = fs::File::create(dst)?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            self.check()?;
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
            self.progress(n as u64, &name, false);
        }
        let _ = fs::set_permissions(dst, meta.permissions());
        if let Ok(m) = meta.modified() {
            let _ = w.set_modified(m);
        }
        Ok(())
    }

    fn copy_any(&mut self, src: &Path, dst: &Path) -> io::Result<Option<PathBuf>> {
        self.check()?;
        let sm = fs::symlink_metadata(src)?;
        let mut dst = dst.to_path_buf();
        if dst.symlink_metadata().is_ok() {
            let dm = fs::symlink_metadata(&dst)?;
            if src == dst {
                // Duplicar en la misma carpeta.
                let parent = dst.parent().unwrap_or(Path::new("/")).to_path_buf();
                let name = util::base_name(&dst);
                dst = util::copy_name(&parent, &name);
            } else if sm.is_dir() && dm.is_dir() {
                // Se fusionan las carpetas.
            } else {
                match self.ask(src, &dst)? {
                    Res::Skip => {
                        self.progress(tree_size(src), "", true);
                        return Ok(None);
                    }
                    Res::Cancel => return Err(interrupted()),
                    Res::KeepBoth => {
                        let parent = dst.parent().unwrap_or(Path::new("/")).to_path_buf();
                        let name = util::base_name(&dst);
                        dst = util::numbered_name(&parent, &name);
                    }
                    Res::Replace => remove_any(&dst)?,
                }
            }
        }
        if sm.file_type().is_symlink() {
            let target = fs::read_link(src)?;
            std::os::unix::fs::symlink(target, &dst)?;
        } else if sm.is_dir() {
            fs::create_dir_all(&dst)?;
            for e in fs::read_dir(src)? {
                let e = match e {
                    Ok(e) => e,
                    Err(err) => {
                        self.errors.push(format!("{}: {err}", src.display()));
                        continue;
                    }
                };
                let d = dst.join(e.file_name());
                if let Err(err) = self.copy_any(&e.path(), &d) {
                    if err.kind() == io::ErrorKind::Interrupted {
                        return Err(err);
                    }
                    self.errors.push(format!("{}: {err}", e.path().display()));
                }
            }
            let _ = fs::set_permissions(&dst, sm.permissions());
        } else if sm.is_file() {
            self.copy_file(src, &dst)?;
        } else {
            // Tuberías, sockets y dispositivos: copiarlos bloquearía la operación.
            self.skipped_special += 1;
            return Ok(None);
        }
        Ok(Some(dst))
    }

    fn move_any(&mut self, src: &Path, dst: &Path, hint: u64) -> io::Result<Option<PathBuf>> {
        self.check()?;
        let mut dst = dst.to_path_buf();
        if src == dst {
            return Ok(Some(dst));
        }
        if dst.symlink_metadata().is_ok() {
            let sm = fs::symlink_metadata(src)?;
            let dm = fs::symlink_metadata(&dst)?;
            if sm.is_dir() && dm.is_dir() {
                for e in fs::read_dir(src)? {
                    let e = e?;
                    if let Err(err) = self.move_any(&e.path(), &dst.join(e.file_name()), 0) {
                        if err.kind() == io::ErrorKind::Interrupted {
                            return Err(err);
                        }
                        self.errors.push(format!("{}: {err}", e.path().display()));
                    }
                }
                let _ = fs::remove_dir(src);
                self.progress(hint, "", true);
                return Ok(Some(dst));
            }
            match self.ask(src, &dst)? {
                Res::Skip => {
                    self.progress(hint, "", true);
                    return Ok(None);
                }
                Res::Cancel => return Err(interrupted()),
                Res::KeepBoth => {
                    let parent = dst.parent().unwrap_or(Path::new("/")).to_path_buf();
                    let name = util::base_name(&dst);
                    dst = util::numbered_name(&parent, &name);
                }
                Res::Replace => remove_any(&dst)?,
            }
        }
        match fs::rename(src, &dst) {
            Ok(()) => {
                let name = dst
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.progress(hint, &name, true);
                Ok(Some(dst))
            }
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                let r = self.copy_any(src, &dst)?;
                if r.is_some() {
                    remove_any(src)?;
                }
                Ok(r)
            }
            Err(e) => Err(e),
        }
    }
}

pub fn run(
    tx: async_channel::Sender<Msg>,
    cancel: Arc<AtomicBool>,
    sources: Vec<PathBuf>,
    dest: PathBuf,
    mv: bool,
) {
    let sizes: Vec<u64> = sources.iter().map(|p| tree_size(p)).collect();
    let mut w = Worker {
        tx: tx.clone(),
        cancel,
        total: sizes.iter().sum::<u64>().max(1),
        done: 0,
        all: None,
        last: Instant::now(),
        errors: vec![],
        skipped_special: 0,
    };
    let mut results = vec![];
    for (i, s) in sources.iter().enumerate() {
        let Some(name) = s.file_name() else { continue };
        let target = dest.join(name);
        let r = if mv {
            w.move_any(s, &target, sizes[i])
        } else {
            w.copy_any(s, &target)
        };
        match r {
            Ok(Some(d)) => results.push((s.clone(), d)),
            Ok(None) => {}
            Err(e) => {
                if e.kind() == io::ErrorKind::Interrupted {
                    break;
                }
                w.errors.push(format!("{}: {}", name.to_string_lossy(), e));
            }
        }
    }
    let mut lines: Vec<String> = w.errors.iter().take(6).cloned().collect();
    if w.errors.len() > 6 {
        lines.push(format!("… y {} errores más", w.errors.len() - 6));
    }
    if w.skipped_special > 0 {
        lines.push(format!(
            "Se omitieron {} elementos especiales (tuberías, sockets o dispositivos).",
            w.skipped_special
        ));
    }
    let error = if lines.is_empty() { None } else { Some(lines.join("\n")) };
    let _ = tx.send_blocking(Msg::Finished { results, error });
}
