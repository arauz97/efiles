//! Gestor de descargas: motor HTTP/HTTPS con varias conexiones por descarga, pausa y reanudación,
//! cola, límite de velocidad, reintentos y estado persistente.
//!
//! El motor no depende de GTK: la interfaz solo consulta `snapshot()` y llama a las operaciones
//! (`add`, `pause`, `resume`, `cancel`…). Cada descarga se escribe en `<nombre>.efdl` y se renombra al
//! terminar; el avance por segmentos se guarda en `downloads.json`, de modo que una descarga se puede
//! reanudar incluso después de cerrar Efiles.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Un segmento es un tramo [start, end] del archivo; `pos` es el siguiente byte por descargar.
/// `end == u64::MAX` significa «hasta el final de la transmisión» (tamaño desconocido).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Seg {
    pub start: u64,
    pub end: u64,
    pub pos: u64,
}

impl Seg {
    fn finished(&self) -> bool {
        self.end != u64::MAX && self.pos > self.end
    }
    fn got(&self) -> u64 {
        let top = if self.end == u64::MAX { self.pos } else { self.pos.min(self.end + 1) };
        top.saturating_sub(self.start)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum State {
    #[default]
    Queued,
    Active,
    Paused,
    Done,
    Error,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Item {
    pub id: u64,
    pub url: String,
    pub dir: String,
    /// Nombre final (vacío hasta conocerlo o si lo eligió el usuario antes de empezar).
    pub name: String,
    /// El nombre lo eligió el usuario (no se sustituye por el que indique el servidor).
    pub name_fixed: bool,
    pub state: State,
    pub total: Option<u64>,
    pub segs: Vec<Seg>,
    pub resumable: bool,
    pub conns: u32,
    pub limit_kbps: u32,
    pub referer: String,
    pub cookie: String,
    pub user_agent: String,
    pub checksum: String,
    pub etag: String,
    pub last_modified: String,
    pub error: String,
    pub added: u64,
    pub finished: u64,
    pub final_path: String,
    #[serde(skip)]
    pub speed: f64,
}

impl Item {
    pub fn done(&self) -> u64 {
        if self.state == State::Done {
            return self.total.unwrap_or_else(|| self.segs.iter().map(Seg::got).sum());
        }
        self.segs.iter().map(Seg::got).sum()
    }
    pub fn part_path(&self) -> PathBuf {
        Path::new(&self.dir).join(format!("{}.efdl", self.name))
    }
    pub fn path(&self) -> PathBuf {
        if !self.final_path.is_empty() {
            PathBuf::from(&self.final_path)
        } else {
            Path::new(&self.dir).join(&self.name)
        }
    }
    /// Segundos restantes estimados.
    pub fn eta(&self) -> Option<u64> {
        let t = self.total?;
        if self.speed < 1.0 {
            return None;
        }
        Some((t.saturating_sub(self.done()) as f64 / self.speed) as u64)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub dir: String,
    pub conns: u32,
    pub max_active: u32,
    pub limit_kbps: u32,
    pub notify: bool,
    /// Preguntar carpeta y opciones en cada descarga que llega desde un navegador.
    pub ask_location: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { dir: default_dir().to_string_lossy().into(), conns: 4, max_active: 3, limit_kbps: 0, notify: true, ask_location: false }
    }
}

/// Comprueba que la dirección sea http(s) con un servidor.
pub fn validate_url(url: &str) -> Result<(), String> {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix("http://").or_else(|| lower.strip_prefix("https://"));
    match rest {
        None => Err("Solo se admiten direcciones http:// y https://".into()),
        Some(r) if r.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").is_empty() => {
            Err("La dirección no tiene servidor".into())
        }
        Some(r) if r.contains(char::is_whitespace) => Err("La dirección contiene espacios".into()),
        Some(_) => Ok(()),
    }
}

pub fn default_dir() -> PathBuf {
    gtk::glib::user_special_dir(gtk::glib::UserDirectory::Downloads)
        .unwrap_or_else(|| crate::util::home_dir().join("Downloads"))
}

/// Petición de descarga nueva (desde la interfaz, la línea de órdenes o la extensión del navegador).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Request {
    pub url: String,
    pub dir: String,
    #[serde(alias = "filename")]
    pub name: String,
    #[serde(alias = "referrer")]
    pub referer: String,
    pub cookie: String,
    #[serde(alias = "userAgent")]
    pub user_agent: String,
    pub checksum: String,
    pub conns: u32,
    pub limit_kbps: u32,
    /// Añadir en pausa en vez de empezar.
    pub paused: bool,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Store {
    version: u32,
    next_id: u64,
    settings: Settings,
    items: Vec<Item>,
}

struct Ctl {
    /// 0 = en marcha, 1 = pausar, 2 = cancelar.
    stop: AtomicU8,
    bytes: AtomicU64,
    limit: AtomicU32,
    segs: Mutex<Vec<Seg>>,
    window: Mutex<(Instant, u64)>,
}

pub struct Mgr {
    items: Mutex<Vec<Item>>,
    ctls: Mutex<HashMap<u64, Arc<Ctl>>>,
    settings: Mutex<Settings>,
    next_id: AtomicU64,
    file: PathBuf,
    /// Aviso al hilo que guarda el estado en disco (la interfaz nunca escribe en disco).
    saver: Arc<Saver>,
    /// Evita que dos escrituras del mismo archivo se pisen.
    io: Mutex<()>,
}

struct Saver {
    dirty: Mutex<bool>,
    cv: Condvar,
}

impl Drop for Mgr {
    fn drop(&mut self) {
        self.save_now();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Borrar un archivo grande puede tardar segundos: se hace fuera del hilo de la interfaz.
fn remove_in_background(p: PathBuf) {
    if std::thread::Builder::new().name("efiles-dl-rm".into()).spawn({
        let p = p.clone();
        move || {
            let _ = fs::remove_file(p);
        }
    }).is_err() {
        let _ = fs::remove_file(p);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ───────────────────────── acceso global ─────────────────────────

static GLOBAL: OnceLock<Arc<Mgr>> = OnceLock::new();

/// ¿Hay descargas en curso? (falso si el gestor no se ha usado en este proceso).
pub fn busy_if_running() -> bool {
    GLOBAL.get().map(|m| m.busy()).unwrap_or(false)
}

/// Guarda el estado si el gestor ya estaba en uso (al cerrar la aplicación).
pub fn save_if_running() {
    if let Some(m) = GLOBAL.get() {
        m.save_now();
    }
}

pub fn mgr() -> &'static Arc<Mgr> {
    GLOBAL.get_or_init(|| {
        let file = std::env::var("EFILES_DOWNLOADS_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| gtk::glib::user_data_dir().join("efiles").join("downloads.json"));
        Mgr::open(file)
    })
}

// ───────────────────────── gestor ─────────────────────────

impl Mgr {
    pub fn open(file: PathBuf) -> Arc<Mgr> {
        let mut st: Store = fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let max_id = st.items.iter().map(|i| i.id).max().unwrap_or(0);
        for it in &mut st.items {
            // Lo que estaba en marcha al cerrar queda en pausa: no se reanuda sin que el usuario lo pida.
            if it.state == State::Active {
                it.state = State::Paused;
            }
        }
        let m = Arc::new(Mgr {
            items: Mutex::new(st.items),
            ctls: Mutex::new(HashMap::new()),
            settings: Mutex::new(st.settings),
            next_id: AtomicU64::new(st.next_id.max(max_id) + 1),
            file,
            saver: Arc::new(Saver { dirty: Mutex::new(false), cv: Condvar::new() }),
            io: Mutex::new(()),
        });
        // Hilo que guarda el estado: juntar varios avisos seguidos en una sola escritura.
        let (w, sv) = (Arc::downgrade(&m), m.saver.clone());
        std::thread::Builder::new()
            .name("efiles-dl-saver".into())
            .spawn(move || loop {
                {
                    let mut g = lock(&sv.dirty);
                    while !*g {
                        if w.strong_count() == 0 {
                            return;
                        }
                        g = sv.cv.wait_timeout(g, Duration::from_secs(2)).unwrap_or_else(|e| e.into_inner()).0;
                    }
                    *g = false;
                }
                std::thread::sleep(Duration::from_millis(150));
                match w.upgrade() {
                    Some(m) => m.save_now(),
                    None => return,
                }
            })
            .ok();
        let w = Arc::downgrade(&m);
        std::thread::Builder::new()
            .name("efiles-dl-ticker".into())
            .spawn(move || {
                let mut last: HashMap<u64, u64> = HashMap::new();
                let mut n = 0u32;
                // Se duerme sin tener el gestor agarrado: así se libera (y guarda) en cuanto nadie lo usa.
                loop {
                    std::thread::sleep(Duration::from_millis(1000));
                    let Some(m) = w.upgrade() else { break };
                    m.tick(&mut last);
                    n += 1;
                    if n >= 5 {
                        n = 0;
                        if !lock(&m.ctls).is_empty() {
                            m.save();
                        }
                    }
                }
            })
            .ok();
        m.kick();
        m
    }

    fn tick(&self, last: &mut HashMap<u64, u64>) {
        let ctls = lock(&self.ctls).clone();
        let mut items = lock(&self.items);
        for it in items.iter_mut() {
            match ctls.get(&it.id) {
                Some(c) if it.state == State::Active => {
                    let b = c.bytes.load(Relaxed);
                    let prev = last.insert(it.id, b).unwrap_or(b);
                    let inst = b.saturating_sub(prev) as f64;
                    it.speed = if it.speed < 1.0 { inst } else { it.speed * 0.5 + inst * 0.5 };
                }
                _ => {
                    it.speed = 0.0;
                    last.remove(&it.id);
                }
            }
        }
    }

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn set_settings(self: &Arc<Self>, s: Settings) {
        *lock(&self.settings) = Settings { conns: s.conns.clamp(1, 16), max_active: s.max_active.clamp(1, 16), ..s };
        self.save();
        self.kick();
    }

    /// Pide guardar el estado; la escritura la hace otro hilo (una escritura a disco puede tardar
    /// segundos con una descarga grande en marcha y no debe congelar las ventanas).
    pub fn save(&self) {
        *lock(&self.saver.dirty) = true;
        self.saver.cv.notify_one();
    }

    /// Guarda ahora mismo, en el hilo que llama (al cerrar la aplicación y en el hilo de guardado).
    pub fn save_now(&self) {
        let _io = lock(&self.io);
        let snap = self.snapshot();
        let st = Store { version: 1, next_id: self.next_id.load(Relaxed), settings: self.settings(), items: snap };
        if let Ok(b) = serde_json::to_vec_pretty(&st) {
            let _ = crate::util::write_atomic(&self.file, &b);
        }
    }

    /// Copia del estado actual (con el avance de las que están en marcha).
    pub fn snapshot(&self) -> Vec<Item> {
        let ctls = lock(&self.ctls).clone();
        let mut v = lock(&self.items).clone();
        for it in &mut v {
            if let Some(c) = ctls.get(&it.id) {
                if it.state == State::Active {
                    it.segs = lock(&c.segs).clone();
                }
            }
        }
        v
    }

    pub fn get(&self, id: u64) -> Option<Item> {
        self.snapshot().into_iter().find(|i| i.id == id)
    }

    fn with<R>(&self, id: u64, f: impl FnOnce(&mut Item) -> R) -> Option<R> {
        lock(&self.items).iter_mut().find(|i| i.id == id).map(f)
    }

    pub fn add(self: &Arc<Self>, r: Request) -> Result<u64, String> {
        let url = r.url.trim().to_string();
        validate_url(&url)?;
        let s = self.settings();
        let dir = if r.dir.trim().is_empty() { s.dir.clone() } else { r.dir.trim().to_string() };
        let name = sanitize_name(&r.name);
        let id = self.next_id.fetch_add(1, Relaxed);
        let it = Item {
            id,
            url,
            dir,
            name_fixed: !name.is_empty(),
            name,
            state: if r.paused { State::Paused } else { State::Queued },
            conns: if r.conns == 0 { s.conns } else { r.conns.clamp(1, 16) },
            limit_kbps: if r.limit_kbps == 0 { s.limit_kbps } else { r.limit_kbps },
            referer: r.referer,
            cookie: r.cookie,
            user_agent: r.user_agent,
            checksum: r.checksum.trim().to_string(),
            added: now(),
            ..Default::default()
        };
        lock(&self.items).push(it);
        self.save();
        self.kick();
        Ok(id)
    }

    pub fn pause(self: &Arc<Self>, id: u64) {
        let ctl = lock(&self.ctls).get(&id).cloned();
        self.with(id, |it| {
            if matches!(it.state, State::Active | State::Queued) {
                it.state = State::Paused;
            }
        });
        if let Some(c) = ctl {
            c.stop.store(1, Relaxed);
        }
        self.save();
        self.kick();
    }

    pub fn resume(self: &Arc<Self>, id: u64) {
        self.with(id, |it| {
            if matches!(it.state, State::Paused | State::Error | State::Cancelled) {
                if it.state == State::Cancelled || !it.resumable {
                    // Sin reanudación posible (o tras cancelar) se vuelve a empezar desde cero.
                    it.segs.clear();
                    it.total = None;
                }
                it.state = State::Queued;
                it.error.clear();
            }
        });
        self.save();
        self.kick();
    }

    pub fn pause_all(self: &Arc<Self>) {
        for it in self.snapshot() {
            if matches!(it.state, State::Active | State::Queued) {
                self.pause(it.id);
            }
        }
    }

    pub fn resume_all(self: &Arc<Self>) {
        for it in self.snapshot() {
            if it.state == State::Paused {
                self.resume(it.id);
            }
        }
    }

    pub fn cancel(self: &Arc<Self>, id: u64) {
        let ctl = lock(&self.ctls).get(&id).cloned();
        let part = self.with(id, |it| {
            if matches!(it.state, State::Done | State::Cancelled) {
                return None;
            }
            it.state = State::Cancelled;
            it.segs.clear();
            it.total = None;
            (!it.name.is_empty()).then(|| it.part_path())
        });
        if let Some(c) = ctl {
            c.stop.store(2, Relaxed);
        }
        if let Some(Some(p)) = part {
            remove_in_background(p);
        }
        self.save();
        self.kick();
    }

    /// Quita la descarga de la lista; con `delete_file` borra también el archivo (o su parte).
    pub fn remove(self: &Arc<Self>, id: u64, delete_file: bool) {
        let Some(it) = self.get(id) else { return };
        if matches!(it.state, State::Active | State::Queued | State::Paused) {
            self.cancel(id);
        }
        if delete_file {
            if it.state == State::Done {
                remove_in_background(it.path());
            } else if !it.name.is_empty() {
                remove_in_background(it.part_path());
            }
        }
        lock(&self.items).retain(|i| i.id != id);
        self.save();
    }

    pub fn clear_finished(self: &Arc<Self>) {
        lock(&self.items).retain(|i| !matches!(i.state, State::Done | State::Cancelled | State::Error));
        self.save();
    }

    pub fn set_limit(&self, id: u64, kbps: u32) {
        self.with(id, |it| it.limit_kbps = kbps);
        if let Some(c) = lock(&self.ctls).get(&id) {
            c.limit.store(kbps, Relaxed);
        }
        self.save();
    }

    /// Cambia opciones de una descarga que aún no ha empezado o está en pausa.
    pub fn edit(self: &Arc<Self>, id: u64, dir: Option<String>, name: Option<String>, conns: Option<u32>) {
        self.with(id, |it| {
            if it.state == State::Active || it.state == State::Done {
                return;
            }
            let started = !it.segs.is_empty() && it.segs.iter().any(|s| s.pos > s.start);
            if let Some(d) = dir.filter(|d| !d.trim().is_empty()) {
                if !started {
                    it.dir = d;
                } else if it.dir != d {
                    // Mover el archivo parcial a la carpeta nueva.
                    let old = it.part_path();
                    if fs::create_dir_all(&d).is_ok() && fs::rename(&old, Path::new(&d).join(format!("{}.efdl", it.name))).is_ok() {
                        it.dir = d;
                    }
                }
            }
            if let Some(n) = name.map(|n| sanitize_name(&n)).filter(|n| !n.is_empty()) {
                if !started {
                    it.name = n;
                    it.name_fixed = true;
                } else if n != it.name {
                    let old = it.part_path();
                    if fs::rename(&old, Path::new(&it.dir).join(format!("{n}.efdl"))).is_ok() {
                        it.name = n;
                        it.name_fixed = true;
                    }
                }
            }
            if let Some(c) = conns {
                // Con avance parcial se mantiene el reparto actual.
                if !started {
                    it.conns = c.clamp(1, 16);
                }
            }
        });
        self.save();
    }

    pub fn busy(&self) -> bool {
        lock(&self.items).iter().any(|i| matches!(i.state, State::Active | State::Queued))
    }

    /// Arranca las descargas en cola mientras haya hueco.
    fn kick(self: &Arc<Self>) {
        loop {
            let max = self.settings().max_active as usize;
            let mut ctls = lock(&self.ctls);
            if ctls.len() >= max {
                return;
            }
            let mut items = lock(&self.items);
            let Some(it) = items.iter_mut().find(|i| i.state == State::Queued && !ctls.contains_key(&i.id)) else {
                return;
            };
            it.state = State::Active;
            it.speed = 0.0;
            let ctl = Arc::new(Ctl {
                stop: AtomicU8::new(0),
                bytes: AtomicU64::new(0),
                limit: AtomicU32::new(it.limit_kbps),
                segs: Mutex::new(it.segs.clone()),
                window: Mutex::new((Instant::now(), 0)),
            });
            ctls.insert(it.id, ctl.clone());
            let id = it.id;
            drop(items);
            drop(ctls);
            let m = self.clone();
            let spawned = std::thread::Builder::new().name(format!("efiles-dl-{id}")).spawn(move || m.worker(id, ctl));
            if spawned.is_err() {
                lock(&self.ctls).remove(&id);
                self.with(id, |it| {
                    it.state = State::Error;
                    it.error = "No se pudo crear el hilo de descarga".into();
                });
            }
        }
    }

    fn worker(self: Arc<Self>, id: u64, ctl: Arc<Ctl>) {
        let res = self.run(id, &ctl);
        let segs = lock(&ctl.segs).clone();
        let mut remove_part: Option<PathBuf> = None;
        {
            let mut items = lock(&self.items);
            if let Some(it) = items.iter_mut().find(|i| i.id == id) {
                if it.state != State::Cancelled {
                    it.segs = segs;
                    match res {
                        Ok(Outcome::Done(path)) => {
                            it.state = State::Done;
                            it.final_path = path;
                            it.finished = now();
                            if it.total.is_none() {
                                it.total = Some(it.segs.iter().map(Seg::got).sum());
                            }
                        }
                        Ok(Outcome::Stopped) => {
                            if it.state == State::Active {
                                it.state = State::Paused;
                            }
                        }
                        Err(e) => {
                            it.error = e;
                            if it.state == State::Active {
                                it.state = State::Error;
                            }
                        }
                    }
                } else if !it.name.is_empty() {
                    remove_part = Some(it.part_path());
                }
            }
        }
        if let Some(p) = remove_part {
            let _ = fs::remove_file(p);
        }
        lock(&self.ctls).remove(&id);
        self.save();
        self.kick();
    }
}

enum Outcome {
    Done(String),
    Stopped,
}

type Reader = Box<dyn Read + Send + Sync + 'static>;

struct Net {
    agent: ureq::Agent,
    url: String,
    referer: String,
    cookie: String,
    ua: String,
    auth: Option<String>,
}

/// Respeta `NO_PROXY` y nunca usa proxy para direcciones locales.
fn use_proxy(url: &str) -> bool {
    let host = url
        .split("://")
        .nth(1)
        .and_then(|r| r.split(['/', '?', '#']).next())
        .map(|h| h.rsplit('@').next().unwrap_or(h))
        .map(|h| if h.starts_with('[') { h.split(']').next().unwrap_or(h).trim_start_matches('[') } else { h.split(':').next().unwrap_or(h) })
        .unwrap_or("")
        .to_ascii_lowercase();
    if host == "localhost" || host.starts_with("127.") || host == "::1" || host.ends_with(".localhost") {
        return false;
    }
    let no = std::env::var("NO_PROXY").or_else(|_| std::env::var("no_proxy")).unwrap_or_default();
    !no.split(',').map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase()).any(|e| {
        !e.is_empty() && (e == "*" || host == e || host.ends_with(&format!(".{e}")))
    })
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Separa `usuario:clave@` de la dirección (se envía como autenticación básica).
fn split_userinfo(url: &str) -> (String, Option<String>) {
    let Some(rest_at) = url.find("://").map(|i| i + 3) else { return (url.to_string(), None) };
    let rest = &url[rest_at..];
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let Some(at) = rest[..host_end].rfind('@') else { return (url.to_string(), None) };
    let cred = pct_decode(&rest[..at]);
    (format!("{}{}", &url[..rest_at], &rest[at + 1..]), Some(format!("Basic {}", base64(cred.as_bytes()))))
}

impl Net {
    fn new(it: &Item) -> Net {
        let (url, auth) = split_userinfo(&it.url);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(30))
            .redirects(10)
            .try_proxy_from_env(use_proxy(&url))
            .build();
        let ua = if it.user_agent.is_empty() { format!("Efiles/{}", env!("CARGO_PKG_VERSION")) } else { it.user_agent.clone() };
        Net { agent, url, referer: it.referer.clone(), cookie: it.cookie.clone(), ua, auth }
    }

    fn request(&self, range: Option<(u64, u64)>, if_range: &str) -> Result<ureq::Response, RetryErr> {
        let mut r = self.agent.get(&self.url).set("User-Agent", &self.ua).set("Accept", "*/*");
        if !self.referer.is_empty() {
            r = r.set("Referer", &self.referer);
        }
        if !self.cookie.is_empty() {
            r = r.set("Cookie", &self.cookie);
        }
        if let Some(a) = &self.auth {
            r = r.set("Authorization", a);
        }
        if let Some((a, b)) = range {
            let v = if b == u64::MAX { format!("bytes={a}-") } else { format!("bytes={a}-{b}") };
            r = r.set("Range", &v);
            if !if_range.is_empty() {
                r = r.set("If-Range", if_range);
            }
        }
        match r.call() {
            Ok(resp) => Ok(resp),
            Err(ureq::Error::Status(c, _)) if c == 408 || c == 425 || c == 429 || c >= 500 => {
                Err(RetryErr::Retry(format!("El servidor respondió {c}")))
            }
            Err(ureq::Error::Status(416, _)) => Err(RetryErr::Fatal("El archivo cambió en el servidor (416)".into())),
            Err(ureq::Error::Status(c, resp)) => Err(RetryErr::Fatal(format!("El servidor respondió {c} {}", resp.status_text()))),
            Err(ureq::Error::Transport(t)) => Err(RetryErr::Retry(t.to_string())),
        }
    }
}

enum RetryErr {
    Retry(String),
    Fatal(String),
}

struct Probe {
    reader: Reader,
    total: Option<u64>,
    resumable: bool,
    name: String,
    etag: String,
    last_modified: String,
}

fn header(r: &ureq::Response, n: &str) -> String {
    r.header(n).unwrap_or("").trim().to_string()
}

fn probe(net: &Net, wait: &dyn Fn() -> bool) -> Result<Probe, String> {
    let mut tries = 0;
    let resp = loop {
        match net.request(Some((0, u64::MAX)), "") {
            Ok(r) => break r,
            Err(RetryErr::Fatal(e)) => return Err(e),
            Err(RetryErr::Retry(e)) => {
                tries += 1;
                if tries > 4 || wait() {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(500 * tries));
            }
        }
    };
    let status = resp.status();
    let name = disposition_name(&header(&resp, "Content-Disposition"))
        .or_else(|| url_name(resp.get_url()))
        .or_else(|| url_name(&net.url))
        .unwrap_or_default();
    let (total, resumable) = if status == 206 {
        let cr = header(&resp, "Content-Range");
        let t = cr.rsplit('/').next().and_then(|s| s.trim().parse::<u64>().ok());
        (t, t.is_some())
    } else {
        (header(&resp, "Content-Length").parse::<u64>().ok(), false)
    };
    Ok(Probe {
        total,
        resumable,
        name,
        etag: header(&resp, "ETag"),
        last_modified: header(&resp, "Last-Modified"),
        reader: resp.into_reader(),
    })
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Nombre que indica `Content-Disposition` (admite `filename*=UTF-8''…` y `filename="…"`).
pub fn disposition_name(h: &str) -> Option<String> {
    let mut plain = None;
    for part in split_params(h) {
        let (k, v) = part.split_once('=')?;
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        if k == "filename*" {
            let v = v.trim_matches('"');
            let enc = v.splitn(3, '\'').nth(2).unwrap_or(v);
            let n = sanitize_name(&pct_decode(enc));
            if !n.is_empty() {
                return Some(n);
            }
        } else if k == "filename" {
            let v = v.trim_matches('"').replace("\\\"", "\"");
            let n = sanitize_name(&v);
            if !n.is_empty() {
                plain = Some(n);
            }
        }
    }
    plain
}

fn split_params(h: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut q = false;
    for c in h.chars() {
        match c {
            '"' => {
                q = !q;
                cur.push(c)
            }
            ';' if !q => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter().skip(1).filter(|p| p.contains('=')).collect()
}

fn url_name(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let after = path.find("://").map(|i| &path[i + 3..]).unwrap_or(path);
    let p = after.split_once('/').map(|x| x.1).unwrap_or("");
    let last = p.rsplit('/').next().unwrap_or("");
    let n = sanitize_name(&pct_decode(last));
    (!n.is_empty()).then_some(n)
}

/// Nombre de archivo seguro: sin separadores ni caracteres de control, sin punto inicial, ≤ 200 bytes.
pub fn sanitize_name(s: &str) -> String {
    let mut n: String = s.chars().map(|c| if c == '/' || c == '\\' || c == '\0' || c.is_control() { '_' } else { c }).collect();
    n = n.trim().trim_start_matches('.').trim().to_string();
    while n.len() > 200 {
        n.pop();
    }
    if n == ".." || n == "." {
        n.clear();
    }
    n
}

fn unique_name(dir: &Path, name: &str, taken: &[String]) -> String {
    let (stem, ext) = crate::util::split_ext(name);
    let mut i = 1;
    let mut cand = name.to_string();
    loop {
        let free = !dir.join(&cand).exists() && !dir.join(format!("{cand}.efdl")).exists() && !taken.contains(&cand);
        if free {
            return cand;
        }
        i += 1;
        cand = format!("{stem} ({}){ext}", i - 1);
    }
}

fn split_segments(total: u64, n: u32) -> Vec<Seg> {
    let n = (n as u64).clamp(1, 16).min((total / (2 << 20)).max(1));
    let size = total / n;
    (0..n)
        .map(|i| {
            let start = i * size;
            let end = if i == n - 1 { total - 1 } else { start + size - 1 };
            Seg { start, end, pos: start }
        })
        .collect()
}

struct Shared {
    ctl: Arc<Ctl>,
    file: fs::File,
    net: Net,
    resumable: bool,
    etag: String,
    last_modified: String,
}

impl Shared {
    fn stopped(&self) -> bool {
        self.ctl.stop.load(Relaxed) != 0
    }

    fn throttle(&self, n: usize) {
        let kbps = self.ctl.limit.load(Relaxed) as u64;
        if kbps == 0 {
            return;
        }
        let rate = (kbps * 1024) as f64;
        let sleep = {
            let mut w = lock(&self.ctl.window);
            w.1 += n as u64;
            let el = w.0.elapsed().as_secs_f64();
            let need = w.1 as f64 / rate;
            let s = if need > el { need - el } else { 0.0 };
            if el > 2.0 && s == 0.0 {
                *w = (Instant::now(), 0);
            }
            s
        };
        // Se duerme en trozos para poder pausar con rapidez.
        let mut left = sleep.min(5.0);
        while left > 0.0 && !self.stopped() {
            let d = left.min(0.1);
            std::thread::sleep(Duration::from_secs_f64(d));
            left -= d;
        }
    }

    fn seg(&self, idx: usize) -> Seg {
        lock(&self.ctl.segs)[idx]
    }

    fn open(&self, seg: Seg) -> Result<Reader, RetryErr> {
        if !self.resumable {
            return self.net.request(None, "").map(|r| r.into_reader());
        }
        let if_range = if !self.etag.is_empty() && !self.etag.starts_with("W/") {
            self.etag.as_str()
        } else {
            self.last_modified.as_str()
        };
        let resp = self.net.request(Some((seg.pos, seg.end)), if_range)?;
        if resp.status() != 206 {
            return Err(RetryErr::Fatal("El servidor dejó de admitir reanudar o el archivo cambió".into()));
        }
        let cr = header(&resp, "Content-Range");
        let start = cr.strip_prefix("bytes ").and_then(|s| s.split('-').next()).and_then(|s| s.trim().parse::<u64>().ok());
        if start != Some(seg.pos) {
            return Err(RetryErr::Fatal("Respuesta de rango inesperada".into()));
        }
        Ok(resp.into_reader())
    }

    /// Descarga un segmento. `Ok(())` si terminó o si se pidió parar.
    fn run_seg(&self, idx: usize, mut first: Option<Reader>) -> Result<(), String> {
        let mut buf = vec![0u8; 64 * 1024];
        let mut fails = 0u32;
        loop {
            if self.stopped() {
                return Ok(());
            }
            let seg = self.seg(idx);
            if seg.finished() {
                return Ok(());
            }
            let opened = match first.take() {
                Some(r) => Ok(r),
                None => self.open(seg),
            };
            let mut rd = match opened {
                Ok(r) => r,
                Err(RetryErr::Fatal(e)) => return Err(e),
                Err(RetryErr::Retry(e)) => {
                    fails += 1;
                    if fails > 6 {
                        return Err(e);
                    }
                    self.backoff(fails);
                    continue;
                }
            };
            let err: Option<String>;
            loop {
                if self.stopped() {
                    return Ok(());
                }
                let seg = self.seg(idx);
                let want = if seg.end == u64::MAX { buf.len() } else { ((seg.end + 1 - seg.pos) as usize).min(buf.len()) };
                if want == 0 {
                    return Ok(());
                }
                match rd.read(&mut buf[..want]) {
                    Ok(0) => {
                        if seg.end == u64::MAX {
                            // Fin de una transmisión de tamaño desconocido (vacía: start=1, end=0).
                            let mut s = lock(&self.ctl.segs);
                            s[idx] = if seg.pos == seg.start {
                                Seg { start: 1, end: 0, pos: 1 }
                            } else {
                                Seg { end: seg.pos - 1, ..seg }
                            };
                            return Ok(());
                        }
                        err = Some("La conexión se cerró antes de terminar".into());
                        break;
                    }
                    Ok(n) => {
                        if let Err(e) = self.file.write_all_at(&buf[..n], seg.pos) {
                            return Err(format!("No se pudo escribir en el disco: {e}"));
                        }
                        {
                            let mut s = lock(&self.ctl.segs);
                            s[idx].pos += n as u64;
                        }
                        self.ctl.bytes.fetch_add(n as u64, Relaxed);
                        fails = 0;
                        if self.seg(idx).finished() {
                            return Ok(());
                        }
                        self.throttle(n);
                    }
                    Err(e) => {
                        err = Some(e.to_string());
                        break;
                    }
                }
            }
            if let Some(e) = err {
                if !self.resumable {
                    // Sin reanudación, se reinicia la transmisión desde el principio.
                    let mut s = lock(&self.ctl.segs);
                    s[idx].pos = s[idx].start;
                }
                fails += 1;
                if fails > 6 {
                    return Err(e);
                }
                self.backoff(fails);
            }
        }
    }

    fn backoff(&self, fails: u32) {
        let mut ms = 500u64 << fails.min(5);
        while ms > 0 && !self.stopped() {
            let d = ms.min(100);
            std::thread::sleep(Duration::from_millis(d));
            ms -= d;
        }
    }
}

impl Mgr {
    fn run(self: &Arc<Self>, id: u64, ctl: &Arc<Ctl>) -> Result<Outcome, String> {
        let mut it = self.get(id).ok_or("Descarga desconocida")?;
        let net = Net::new(&it);
        let mut first: Option<Reader> = None;
        fs::create_dir_all(&it.dir).map_err(|e| format!("No se pudo crear la carpeta de destino: {e}"))?;

        if it.segs.is_empty() {
            let stop_ctl = ctl.clone();
            let p = probe(&net, &move || stop_ctl.stop.load(Relaxed) != 0)?;
            if ctl.stop.load(Relaxed) != 0 {
                return Ok(Outcome::Stopped);
            }
            let taken: Vec<String> = lock(&self.items).iter().filter(|i| i.id != id).map(|i| i.name.clone()).collect();
            if !it.name.is_empty() {
                // Resto de un intento anterior (por ejemplo, tras cancelar).
                let _ = fs::remove_file(it.part_path());
            }
            let want = if it.name_fixed {
                it.name.clone()
            } else if !p.name.is_empty() {
                p.name.clone()
            } else {
                "descarga".to_string()
            };
            let name = unique_name(Path::new(&it.dir), &want, &taken);
            let segs = match (p.resumable, p.total) {
                (true, Some(t)) if t > 0 => split_segments(t, it.conns),
                (_, Some(t)) if t > 0 => vec![Seg { start: 0, end: t - 1, pos: 0 }],
                _ => vec![Seg { start: 0, end: u64::MAX, pos: 0 }],
            };
            self.with(id, |x| {
                x.name = name.clone();
                x.total = p.total;
                x.resumable = p.resumable;
                x.etag = p.etag.clone();
                x.last_modified = p.last_modified.clone();
                x.segs = segs.clone();
            });
            *lock(&ctl.segs) = segs;
            it = self.get(id).ok_or("Descarga desconocida")?;
            first = Some(p.reader);
            let f = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(it.part_path())
                .map_err(|e| format!("No se pudo crear el archivo: {e}"))?;
            if let Some(t) = it.total {
                let _ = f.set_len(t);
            }
            self.save();
        } else if !it.part_path().exists() {
            // Falta el archivo parcial: no se puede continuar, se vuelve a empezar.
            self.with(id, |x| {
                x.segs.clear();
                x.total = None;
            });
            lock(&ctl.segs).clear();
            return self.run(id, ctl);
        }

        let file = fs::OpenOptions::new()
            .write(true)
            .open(it.part_path())
            .map_err(|e| format!("No se pudo abrir el archivo parcial: {e}"))?;
        let sh = Arc::new(Shared {
            ctl: ctl.clone(),
            file,
            net,
            resumable: it.resumable,
            etag: it.etag.clone(),
            last_modified: it.last_modified.clone(),
        });
        let nsegs = lock(&ctl.segs).len();
        let mut handles = vec![];
        let results: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
        for idx in 0..nsegs {
            if sh.seg(idx).finished() {
                continue;
            }
            let sh2 = sh.clone();
            let res2 = results.clone();
            // La primera conexión reutiliza la respuesta de la sonda (algunos enlaces son de un solo uso).
            let rd = if idx == 0 { first.take() } else { None };
            handles.push(std::thread::spawn(move || {
                if let Err(e) = sh2.run_seg(idx, rd) {
                    lock(&res2).push(e);
                    // Un fallo definitivo detiene las demás conexiones.
                    sh2.ctl.stop.compare_exchange(0, 3, Relaxed, Relaxed).ok();
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        let errs = lock(&results).clone();
        if let Some(e) = errs.first() {
            ctl.stop.store(1, Relaxed);
            return Err(e.clone());
        }
        let segs = lock(&ctl.segs).clone();
        if !segs.iter().all(Seg::finished) {
            return Ok(Outcome::Stopped);
        }
        // Terminada: fijar tamaño real y renombrar.
        let total: u64 = segs.iter().map(Seg::got).sum();
        if it.total.is_none() {
            let _ = sh.file.set_len(total);
        }
        let _ = sh.file.sync_all();
        let taken: Vec<String> = lock(&self.items).iter().filter(|i| i.id != id).map(|i| i.name.clone()).collect();
        let mut fin = Path::new(&it.dir).join(&it.name);
        if fin.exists() {
            let n = unique_name(Path::new(&it.dir), &it.name, &taken);
            fin = Path::new(&it.dir).join(n);
        }
        fs::rename(it.part_path(), &fin).map_err(|e| format!("No se pudo terminar el archivo: {e}"))?;
        if let Some(n) = fin.file_name() {
            self.with(id, |x| x.name = n.to_string_lossy().to_string());
        }
        if !it.checksum.is_empty() {
            verify_checksum(&fin, &it.checksum)?;
        }
        Ok(Outcome::Done(fin.to_string_lossy().to_string()))
    }
}

/// Comprueba la suma (MD5, SHA-1, SHA-256 o SHA-512, con o sin prefijo `algo:`) usando las
/// herramientas de coreutils.
pub fn verify_checksum(path: &Path, expected: &str) -> Result<(), String> {
    use md5::Digest as _;
    use std::io::Read;

    let e = expected.trim();
    let (algo, hex) = match e.split_once(':') {
        Some((a, h)) => (a.trim().to_ascii_lowercase().replace('-', ""), h.trim().to_ascii_lowercase()),
        None => (String::new(), e.to_ascii_lowercase()),
    };
    enum Kind {
        Md5,
        Sha1,
        Sha256,
        Sha512,
    }
    let kind = match (algo.as_str(), hex.len()) {
        ("md5", _) | ("", 32) => Kind::Md5,
        ("sha1", _) | ("", 40) => Kind::Sha1,
        ("sha256", _) | ("", 64) => Kind::Sha256,
        ("sha512", _) | ("", 128) => Kind::Sha512,
        _ => return Err("Suma de verificación no reconocida (usa MD5, SHA-1, SHA-256 o SHA-512)".into()),
    };
    let mut f = std::fs::File::open(path).map_err(|e| format!("No se pudo leer el archivo para verificar: {e}"))?;
    let mut buf = [0u8; 65536];
    let got = match kind {
        Kind::Md5 => {
            let mut h = md5::Md5::new();
            loop {
                let n = f.read(&mut buf).map_err(|e| format!("Error leyendo para verificar: {e}"))?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            format!("{:x}", h.finalize())
        }
        Kind::Sha1 => {
            let mut h = sha1::Sha1::new();
            loop {
                let n = f.read(&mut buf).map_err(|e| format!("Error leyendo para verificar: {e}"))?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            format!("{:x}", h.finalize())
        }
        Kind::Sha256 => {
            let mut h = sha2::Sha256::new();
            loop {
                let n = f.read(&mut buf).map_err(|e| format!("Error leyendo para verificar: {e}"))?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            format!("{:x}", h.finalize())
        }
        Kind::Sha512 => {
            let mut h = sha2::Sha512::new();
            loop {
                let n = f.read(&mut buf).map_err(|e| format!("Error leyendo para verificar: {e}"))?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            format!("{:x}", h.finalize())
        }
    };
    if got == hex {
        Ok(())
    } else {
        Err(format!("La suma de verificación no coincide (se obtuvo {got})"))
    }
}

// ───────────────────────── presentación ─────────────────────────

pub fn format_speed(bps: f64) -> String {
    format!("{}/s", crate::util::format_size(bps as u64))
}

pub fn format_eta(secs: u64) -> String {
    match secs {
        s if s >= 86400 => format!("{} d {} h", s / 86400, s % 86400 / 3600),
        s if s >= 3600 => format!("{} h {} min", s / 3600, s % 3600 / 60),
        s if s >= 60 => format!("{} min {} s", s / 60, s % 60),
        s => format!("{s} s"),
    }
}
