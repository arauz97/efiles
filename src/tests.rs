use crate::download::State;
use std::time::Duration;
use crate::{archive, chooser, fileops, tags, util};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("efiles-test-{}-{}", std::process::id(), name));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn run_ops(src: Vec<PathBuf>, dst: &Path, mv: bool, reply: Option<(fileops::Res, bool)>) -> (Vec<(PathBuf, PathBuf)>, Option<String>, usize) {
    let (tx, rx) = async_channel::unbounded();
    let cancel = Arc::new(AtomicBool::new(false));
    let d = dst.to_path_buf();
    let h = std::thread::spawn(move || fileops::run(tx, cancel, src, d, mv));
    let mut conflicts = 0;
    let mut out = (vec![], None);
    while let Ok(m) = rx.recv_blocking() {
        match m {
            fileops::Msg::Conflict { reply: r, .. } => {
                conflicts += 1;
                r.send(reply.unwrap_or((fileops::Res::Cancel, false))).unwrap();
            }
            fileops::Msg::Finished { results, error } => {
                out = (results, error);
                break;
            }
            _ => {}
        }
    }
    h.join().unwrap();
    (out.0, out.1, conflicts)
}

#[test]
fn natural_sort() {
    let mut v = vec!["file10", "file2", "File1", "a", "B"];
    v.sort_by(|a, b| util::natural_cmp(a, b));
    assert_eq!(v, vec!["a", "B", "File1", "file2", "file10"]);
}

#[test]
fn ext_split() {
    assert_eq!(util::split_ext("a.tar.gz"), ("a", ".tar.gz"));
    assert_eq!(util::split_ext("foto.final.png"), ("foto.final", ".png"));
    assert_eq!(util::split_ext(".bashrc"), (".bashrc", ""));
    assert_eq!(util::split_ext("README"), ("README", ""));
}

#[test]
fn glob() {
    assert!(util::glob_match("*.png", "Foto.PNG"));
    assert!(util::glob_match("a?c*", "abcdef"));
    assert!(!util::glob_match("*.png", "foto.jpg"));
    assert!(util::glob_match("*", ""));
}

#[test]
fn copy_names() {
    let d = tmpdir("names");
    fs::write(d.join("a.txt"), "x").unwrap();
    let c = util::copy_name(&d, "a.txt");
    assert_eq!(c.file_name().unwrap(), "a (copia).txt");
    fs::write(&c, "x").unwrap();
    assert_eq!(util::copy_name(&d, "a.txt").file_name().unwrap(), "a (copia 2).txt");
    assert_eq!(util::fresh_name(&d, "a.txt").file_name().unwrap(), "a 2.txt");
}

#[test]
fn copy_and_move_tree() {
    let d = tmpdir("tree");
    let src = d.join("src");
    let dst = d.join("dst");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("sub/f.txt"), "hola").unwrap();
    fs::write(src.join("g.txt"), "adios").unwrap();
    std::os::unix::fs::symlink("g.txt", src.join("link")).unwrap();

    let (res, err, _) = run_ops(vec![src.clone()], &dst, false, None);
    assert!(err.is_none(), "{err:?}");
    assert_eq!(res.len(), 1);
    assert_eq!(fs::read_to_string(dst.join("src/sub/f.txt")).unwrap(), "hola");
    assert!(fs::symlink_metadata(dst.join("src/link")).unwrap().file_type().is_symlink());
    assert!(src.exists());

    // Mover: el origen desaparece.
    let dst2 = d.join("dst2");
    fs::create_dir_all(&dst2).unwrap();
    let (res, err, _) = run_ops(vec![src.clone()], &dst2, true, None);
    assert!(err.is_none());
    assert_eq!(res[0].1, dst2.join("src"));
    assert!(!src.exists());
    assert_eq!(fs::read_to_string(dst2.join("src/g.txt")).unwrap(), "adios");
}

#[test]
fn conflicts() {
    let d = tmpdir("conf");
    let dst = d.join("dst");
    fs::create_dir_all(&dst).unwrap();
    fs::write(d.join("a.txt"), "nuevo").unwrap();
    fs::write(dst.join("a.txt"), "viejo").unwrap();

    // Omitir
    let (res, _, n) = run_ops(vec![d.join("a.txt")], &dst, false, Some((fileops::Res::Skip, false)));
    assert_eq!(n, 1);
    assert!(res.is_empty());
    assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "viejo");

    // Conservar ambos
    let (res, _, _) = run_ops(vec![d.join("a.txt")], &dst, false, Some((fileops::Res::KeepBoth, false)));
    assert_eq!(res[0].1.file_name().unwrap(), "a (2).txt");
    assert_eq!(fs::read_to_string(dst.join("a (2).txt")).unwrap(), "nuevo");

    // Reemplazar
    let (_, _, _) = run_ops(vec![d.join("a.txt")], &dst, false, Some((fileops::Res::Replace, false)));
    assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "nuevo");

    // Cancelar no toca nada y no da error
    fs::write(dst.join("a.txt"), "viejo").unwrap();
    let (res, err, _) = run_ops(vec![d.join("a.txt")], &dst, false, Some((fileops::Res::Cancel, false)));
    assert!(res.is_empty() && err.is_none());
    assert_eq!(fs::read_to_string(dst.join("a.txt")).unwrap(), "viejo");
}

#[test]
fn duplicate_in_place() {
    let d = tmpdir("dup");
    fs::write(d.join("x.txt"), "1").unwrap();
    let (res, err, _) = run_ops(vec![d.join("x.txt")], &d, false, None);
    assert!(err.is_none());
    assert_eq!(res[0].1.file_name().unwrap(), "x (copia).txt");
}

#[test]
fn archives_roundtrip() {
    let d = tmpdir("arc");
    let src = d.join("proj");
    fs::create_dir_all(src.join("a/b")).unwrap();
    fs::write(src.join("a/b/c.txt"), "contenido").unwrap();
    fs::write(d.join("solo.txt"), "solo").unwrap();
    for fmt in archive::Format::ALL {
        let out = d.join(format!("out{}", fmt.ext()));
        archive::create(&[src.clone(), d.join("solo.txt")], &out, fmt).unwrap();
        let list = archive::list(&out).unwrap();
        assert!(list.iter().any(|e| e.name.contains("c.txt")), "{fmt:?} {list:?}");
        let dest = d.join(format!("x-{}", fmt.ext().trim_start_matches('.')));
        archive::extract(&out, &dest).unwrap();
        assert_eq!(fs::read_to_string(dest.join("proj/a/b/c.txt")).unwrap(), "contenido");
        assert_eq!(fs::read_to_string(dest.join("solo.txt")).unwrap(), "solo");
    }
}

#[test]
fn zip_slip_is_blocked() {
    use std::io::Write;
    let d = tmpdir("slip");
    let zp = d.join("evil.zip");
    let mut zw = zip::ZipWriter::new(fs::File::create(&zp).unwrap());
    zw.start_file("../escapado.txt", zip::write::SimpleFileOptions::default()).unwrap();
    zw.write_all(b"x").unwrap();
    zw.start_file("ok.txt", zip::write::SimpleFileOptions::default()).unwrap();
    zw.write_all(b"y").unwrap();
    zw.finish().unwrap();
    let dest = d.join("out");
    archive::extract(&zp, &dest).unwrap();
    assert!(!d.join("escapado.txt").exists());
    assert!(dest.join("ok.txt").exists());
}

#[test]
fn categories() {
    use util::Category::*;
    assert_eq!(util::category_of_name("a.PNG"), Images);
    assert_eq!(util::category_of_name("a.tar.gz"), Archives);
    assert_eq!(util::category_of_name("Makefile"), Other);
    assert!(util::is_archive_name("X.TAR.XZ"));
}

#[test]
fn validate_names() {
    assert!(util::validate_name("hola.txt").is_ok());
    assert!(util::validate_name("a&b <c>").is_ok());
    assert!(util::validate_name("").is_err());
    assert!(util::validate_name("   ").is_err());
    assert!(util::validate_name(".").is_err());
    assert!(util::validate_name("..").is_err());
    assert!(util::validate_name("a/b").is_err());
    assert!(util::validate_name("a\0b").is_err());
    assert!(util::validate_name(&"x".repeat(256)).is_err());
    assert!(util::validate_name(&"x".repeat(255)).is_ok());
}

#[test]
fn atomic_write() {
    let d = tmpdir("atomic");
    let f = d.join("sub").join("f.txt");
    util::write_atomic(&f, b"uno").unwrap();
    util::write_atomic(&f, b"dos").unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "dos");
    let leftovers = fs::read_dir(d.join("sub")).unwrap().count();
    assert_eq!(leftovers, 1, "no deben quedar temporales");
}

#[test]
fn special_files_are_skipped() {
    let d = tmpdir("fifo");
    let src = d.join("origen");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("normal.txt"), "x").unwrap();
    let c = std::ffi::CString::new(src.join("tuberia").to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
    let dst = d.join("destino");
    fs::create_dir_all(&dst).unwrap();
    let (_, err, _) = run_ops(vec![src.clone()], &dst, false, None);
    assert!(dst.join("origen/normal.txt").exists());
    assert!(!dst.join("origen/tuberia").exists());
    assert!(err.is_some(), "debe avisar de los archivos especiales omitidos");
}

#[test]
fn copy_continues_after_error() {
    let d = tmpdir("err");
    let dst = d.join("destino");
    fs::create_dir_all(&dst).unwrap();
    let ok = d.join("bueno.txt");
    fs::write(&ok, "x").unwrap();
    let missing = d.join("no_existe.txt");
    let (res, err, _) = run_ops(vec![missing, ok], &dst, false, None);
    assert!(dst.join("bueno.txt").exists(), "debe seguir con el resto");
    assert!(err.is_some());
    assert_eq!(res.len(), 1);
}

#[test]
fn chooser_filter_matches() {
    let f = chooser::Filter { name: "Imágenes".into(), rules: vec![(0, "*.PNG".into()), (1, "image/jpeg".into())] };
    assert!(f.matches("foto.png", ""));
    assert!(f.matches("FOTO.Png", ""));
    assert!(f.matches("sin-extension", "image/jpeg"));
    assert!(!f.matches("nota.txt", "text/plain"));
    assert!(!f.matches("nota.txt", ""));
}

#[test]
fn tags_roundtrip() {
    let d = tmpdir("tags");
    let a = d.join("a.txt");
    let b = d.join("b.txt");
    fs::write(&a, "x").unwrap();
    fs::write(&b, "y").unwrap();
    // Algunos sistemas de archivos (p. ej. tmpfs antiguos) no admiten xattr de usuario.
    if tags::set(&a, &["Rojo".into()]).is_err() {
        return;
    }
    assert_eq!(tags::get(&a), vec!["Rojo".to_string()]);
    // Alternar: a ya la tiene pero b no → se añade a todos.
    tags::toggle(&[a.clone(), b.clone()], "Rojo").unwrap();
    assert_eq!(tags::get(&b), vec!["Rojo".to_string()]);
    // Ahora todos la tienen → se quita de todos.
    tags::toggle(&[a.clone(), b.clone()], "Rojo").unwrap();
    assert!(tags::get(&a).is_empty() && tags::get(&b).is_empty());
    assert!(tags::color_of("rojo").is_some());
    assert!(tags::color_of("inexistente").is_none());
}

#[test]
fn base_name_handles_root() {
    assert_eq!(util::base_name(Path::new("/")), "/");
    assert_eq!(util::base_name(Path::new("/tmp/a.txt")), "a.txt");
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// Descomprime un modelo `.xz` de `tests/fixtures` (con el propio motor).
fn fixture_xz(d: &Path, name: &str) -> PathBuf {
    let dest = d.join(format!("fx-{name}"));
    archive::extract(&fixture(&format!("{name}.xz")), &dest).unwrap();
    dest.join(name)
}

#[test]
fn single_file_formats_roundtrip() {
    if !archive::have_engine() {
        return;
    }
    let d = tmpdir("single");
    fs::write(d.join("solo.txt"), "contenido único").unwrap();
    for fmt in archive::Format::SINGLE {
        let out = d.join(format!("solo{}", fmt.ext()));
        archive::create(&[d.join("solo.txt")], &out, fmt).unwrap();
        let dest = d.join(format!("s-{}", fmt.ext().trim_start_matches('.')));
        archive::extract(&out, &dest).unwrap();
        let files: Vec<_> = fs::read_dir(&dest).unwrap().flatten().collect();
        assert_eq!(files.len(), 1, "{fmt:?}");
        assert_eq!(fs::read_to_string(files[0].path()).unwrap(), "contenido único");
    }
    // Una carpeta no se puede comprimir con un formato de un solo archivo.
    fs::create_dir(d.join("carpeta")).unwrap();
    assert!(archive::create(&[d.join("carpeta")], &d.join("c.gz"), archive::Format::Gz).is_err());
    assert!(!d.join("c.gz").exists());
}

#[test]
fn read_only_formats_extract() {
    if !archive::have_engine() {
        return;
    }
    let d = tmpdir("ro");
    let cases: Vec<(&str, PathBuf, Vec<&str>)> = vec![
        ("iso", fixture_xz(&d, "muestra.iso"), vec!["saludo.txt", "carpeta/nota.txt"]),
        ("cab", fixture("muestra.cab"), vec!["saludo.txt", "nota.txt"]),
        ("rar", fixture("muestra.rar"), vec!["saludo.txt", "carpeta/nota.txt"]),
        ("vhd", fixture_xz(&d, "muestra.vhd"), vec!["saludo.txt", "carpeta/nota.txt"]),
        ("vhdx", fixture_xz(&d, "muestra.vhdx"), vec!["saludo.txt", "carpeta/nota.txt"]),
        ("dmg", fixture_xz(&d, "muestra.dmg"), vec!["saludo.txt", "carpeta/nota.txt"]),
        ("rpm", fixture("muestra.rpm"), vec!["usr/share/muestra/saludo.txt"]),
    ];
    for (name, file, expected) in cases {
        let list = archive::list(&file).unwrap_or_else(|e| panic!("{name}: {e}"));
        for x in &expected {
            assert!(list.iter().any(|e| e.name.ends_with(x)), "{name}: falta {x} en {list:?}");
        }
        let dest = d.join(format!("out-{name}"));
        archive::extract(&file, &dest).unwrap_or_else(|e| panic!("{name}: {e}"));
        for x in &expected {
            assert!(dest.join(x).is_file(), "{name}: no se extrajo {x}");
        }
        assert!(!fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".efiles-")), "{name}: quedó una carpeta temporal");
    }
    assert_eq!(fs::read_to_string(d.join("out-rpm/usr/share/muestra/saludo.txt")).unwrap().trim(), "hola desde el rpm");
}

#[test]
fn extract_never_overwrites() {
    if !archive::have_engine() {
        return;
    }
    let d = tmpdir("noover");
    fs::write(d.join("a.txt"), "nuevo").unwrap();
    let z = d.join("a.7z");
    archive::create(&[d.join("a.txt")], &z, archive::Format::SevenZ).unwrap();
    let dest = d.join("destino");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("a.txt"), "viejo").unwrap();
    archive::extract(&z, &dest).unwrap();
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "viejo");
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
}

#[test]
fn bad_archive_reports_error_and_cleans_up() {
    if !archive::have_engine() {
        return;
    }
    let d = tmpdir("bad");
    fs::write(d.join("falso.7z"), "esto no es un 7z").unwrap();
    let dest = d.join("salida");
    assert!(archive::extract(&d.join("falso.7z"), &dest).is_err());
    assert!(!dest.exists());
    assert!(fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".efiles-")));
}

#[test]
fn awkward_names_are_literal() {
    if !archive::have_engine() {
        return;
    }
    let d = tmpdir("names");
    for n in ["-guion.txt", "@lista.txt", "a*b.txt", "con espacio ñ.txt"] {
        fs::write(d.join(n), n).unwrap();
    }
    fs::write(d.join("ab.txt"), "otro").unwrap();
    let paths: Vec<PathBuf> = ["-guion.txt", "@lista.txt", "a*b.txt", "con espacio ñ.txt"].iter().map(|n| d.join(n)).collect();
    let z = d.join("raros.7z");
    archive::create(&paths, &z, archive::Format::SevenZ).unwrap();
    let dest = d.join("raros");
    archive::extract(&z, &dest).unwrap();
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 4);
    assert_eq!(fs::read_to_string(dest.join("a*b.txt")).unwrap(), "a*b.txt");
}

#[test]
fn listing_parser() {
    let t = "Path = d\\x\\f.txt\nSize = 5\nAttributes = A -rw-r--r--\n\nPath = carpeta\nFolder = +\nSize = \n\nPath = otra\nAttributes = D drwxr-xr-x\n";
    let v = archive::parse_listing(t);
    assert_eq!(v.len(), 3);
    assert_eq!(v[0].name, "d/x/f.txt");
    assert_eq!(v[0].size, 5);
    assert!(!v[0].is_dir && v[1].is_dir && v[2].is_dir);
}

#[test]
fn archive_view_cache() {
    let d = tmpdir("view");
    std::env::set_var("EFILES_CACHE_DIR", d.join("cache"));
    let src = d.join("proj");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("sub/x.txt"), "hola").unwrap();
    let zip = d.join("p.zip");
    archive::create(&[src], &zip, archive::Format::Zip).unwrap();
    let job = archive::Job::new();
    let root = archive::open_view(&zip, &job).unwrap();
    assert_eq!(fs::read_to_string(root.join("proj/sub/x.txt")).unwrap(), "hola");
    // segunda apertura reutiliza la caché
    assert_eq!(archive::open_view(&zip, &job).unwrap(), root);
    let (r, a) = archive::view_of(&root.join("proj/sub")).unwrap();
    assert_eq!(r, root);
    assert_eq!(a, fs::canonicalize(&zip).unwrap());
    assert!(archive::view_of(&d).is_none());
    archive::purge_cache(Some(std::time::Duration::from_secs(3600)));
    assert!(root.is_dir());
    archive::purge_cache(None);
    assert!(!root.exists());
}

#[test]
fn changelog_markup() {
    let h = util::changelog_html("## 1.0\n- a & <b>\n- c\n\n## 0.9\n- d\n");
    assert_eq!(h, "<p><em>Versión 1.0</em></p><ul><li>a &amp; &lt;b&gt;</li><li>c</li></ul><p><em>Versión 0.9</em></p><ul><li>d</li></ul>");
    let all = util::release_notes_html();
    assert!(!all.contains("Versión 0.8.4") && all.contains("Versión 0.8.3") && all.contains("Versión 0.1.0"));
    assert!(all.matches("<p><em>").count() == 14);
}

// ───────── gestor de descargas ─────────

mod dl {
    use super::*;
    use crate::download::{Mgr, Request, State};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    pub fn body(n: usize) -> Vec<u8> {
        (0..n).map(|i| ((i * 31 + i / 251) % 256) as u8).collect()
    }

    /// Servidor HTTP mínimo. Rutas: /f (con Range), /norange, /name (Content-Disposition),
    /// /redir (→ /f), /slow (Range, 256 KiB/s aprox.), /404.
    pub fn serve(data: Vec<u8>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let data = Arc::new(data);
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let data = data.clone();
                std::thread::spawn(move || handle(s, &data));
            }
        });
        format!("http://{addr}")
    }

    fn handle(mut s: std::net::TcpStream, data: &[u8]) {
        let mut buf = vec![];
        let mut b = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            if s.read(&mut b).unwrap_or(0) == 0 {
                return;
            }
            buf.push(b[0]);
        }
        let req = String::from_utf8_lossy(&buf).to_string();
        let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
        let range = req.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(|r| r.to_string()));
        let total = data.len();
        if path.starts_with("/hdr") {
            let b = req.clone().into_bytes();
            let h = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len());
            let _ = s.write_all(h.as_bytes());
            let _ = s.write_all(&b);
            return;
        }
        if path.starts_with("/404") {
            let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        if path.starts_with("/redir") {
            let _ = s.write_all(b"HTTP/1.1 302 Found\r\nLocation: /name\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        let ranged = !path.starts_with("/norange");
        let (mut a, mut z, mut code) = (0usize, total - 1, 200);
        if let (Some(r), true) = (range, ranged) {
            let (x, y) = r.split_once('-').unwrap();
            a = x.parse().unwrap();
            z = y.parse().unwrap_or(total - 1).min(total - 1);
            code = 206;
        }
        let mut h = format!(
            "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: \"abc\"\r\nConnection: close\r\n",
            z + 1 - a
        );
        if code == 206 {
            h += &format!("Content-Range: bytes {a}-{z}/{total}\r\n");
        }
        if path.starts_with("/name") {
            h += "Content-Disposition: attachment; filename=\"fallback.bin\"; filename*=UTF-8''informe%20%C3%B1.bin\r\n";
        }
        h += "\r\n";
        if s.write_all(h.as_bytes()).is_err() {
            return;
        }
        let slow = path.starts_with("/slow");
        for chunk in data[a..=z].chunks(16 * 1024) {
            if s.write_all(chunk).is_err() {
                return;
            }
            if slow {
                std::thread::sleep(Duration::from_millis(60));
            }
        }
    }

    pub fn mgr(d: &Path) -> Arc<Mgr> {
        Mgr::open(d.join("downloads.json"))
    }

    pub fn wait(m: &Arc<Mgr>, id: u64, st: State, secs: u64) -> crate::download::Item {
        let t = Instant::now();
        loop {
            let it = m.get(id).unwrap();
            if it.state == st {
                return it;
            }
            assert!(t.elapsed() < Duration::from_secs(secs), "esperaba {st:?}, estado {:?} ({})", it.state, it.error);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn req(url: String, dir: &Path) -> Request {
        Request { url, dir: dir.to_string_lossy().into(), ..Default::default() }
    }
}

#[test]
fn download_segments_and_names() {
    let d = tmpdir("dl1");
    let data = dl::body(9 * 1024 * 1024 + 123);
    let base = dl::serve(data.clone());
    let m = dl::mgr(&d);
    let out = d.join("out");
    // varias conexiones
    let id = m.add(dl::req(format!("{base}/f/archivo%20uno.bin"), &out)).unwrap();
    let it = dl::wait(&m, id, State::Done, 30);
    assert!(it.resumable && it.segs.len() > 1, "{:?}", it.segs);
    assert_eq!(it.name, "archivo uno.bin");
    assert_eq!(fs::read(it.path()).unwrap(), data);
    assert!(!out.join("archivo uno.bin.efdl").exists());
    // mismo nombre → no sobrescribe
    let id2 = m.add(dl::req(format!("{base}/f/archivo%20uno.bin"), &out)).unwrap();
    let it2 = dl::wait(&m, id2, State::Done, 30);
    assert_eq!(it2.name, "archivo uno (1).bin");
    // servidor sin rangos: una sola conexión
    let id3 = m.add(dl::req(format!("{base}/norange/x.bin"), &out)).unwrap();
    let it3 = dl::wait(&m, id3, State::Done, 30);
    assert!(!it3.resumable && it3.segs.len() == 1);
    assert_eq!(fs::read(it3.path()).unwrap(), data);
    // Content-Disposition y redirección
    let id4 = m.add(dl::req(format!("{base}/redir"), &out)).unwrap();
    let it4 = dl::wait(&m, id4, State::Done, 30);
    assert_eq!(it4.name, "informe ñ.bin");
    // nombre elegido por el usuario
    let mut r = dl::req(format!("{base}/name"), &out);
    r.name = "mio.dat".into();
    let it5 = dl::wait(&m, m.add(r).unwrap(), State::Done, 30);
    assert_eq!(it5.name, "mio.dat");
    // suma de verificación (mala)
    let mut r = dl::req(format!("{base}/f/c.bin"), &out);
    r.checksum = "sha256:00".repeat(1);
    let id6 = m.add(r).unwrap();
    let it6 = dl::wait(&m, id6, State::Error, 30);
    assert!(it6.error.contains("no reconocida") || it6.error.contains("no coincide"), "{}", it6.error);
    // 404
    let id7 = m.add(dl::req(format!("{base}/404"), &out)).unwrap();
    assert!(dl::wait(&m, id7, State::Error, 10).error.contains("404"));
    // esquemas no http
    assert!(m.add(dl::req("file:///etc/passwd".into(), &out)).is_err());
    assert!(m.add(dl::req("ftp://x/y".into(), &out)).is_err());
}

#[test]
fn download_pause_resume_cancel_persist() {
    let d = tmpdir("dl2");
    let data = dl::body(6 * 1024 * 1024);
    let base = dl::serve(data.clone());
    let out = d.join("out");
    let m = dl::mgr(&d);
    let id = m.add(dl::req(format!("{base}/slow/p.bin"), &out)).unwrap();
    // esperar a que avance, pausar
    let t = std::time::Instant::now();
    while m.get(id).map(|i| i.done()).unwrap_or(0) < 300_000 {
        assert!(t.elapsed().as_secs() < 20);
        std::thread::sleep(Duration::from_millis(50));
    }
    m.pause(id);
    let it = dl::wait(&m, id, State::Paused, 10);
    std::thread::sleep(Duration::from_millis(600));
    let paused = m.get(id).unwrap();
    assert!(paused.done() > 0 && paused.done() < data.len() as u64);
    assert_eq!(paused.done(), it.done().max(paused.done()));
    let at = paused.done();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(m.get(id).unwrap().done(), at, "en pausa no debe avanzar");
    // reabrir el gestor (como al reiniciar Efiles) y reanudar
    drop(m);
    std::thread::sleep(Duration::from_millis(100));
    let m = dl::mgr(&d);
    let again = m.get(id).unwrap();
    assert_eq!(again.state, State::Paused);
    assert_eq!(again.done(), at);
    m.resume(id);
    let fin = dl::wait(&m, id, State::Done, 60);
    assert_eq!(fs::read(fin.path()).unwrap(), data, "el archivo reanudado debe ser idéntico");
    // cancelar borra lo parcial
    let id2 = m.add(dl::req(format!("{base}/slow/q.bin"), &out)).unwrap();
    let t = std::time::Instant::now();
    while m.get(id2).map(|i| i.done()).unwrap_or(0) == 0 {
        assert!(t.elapsed().as_secs() < 20);
        std::thread::sleep(Duration::from_millis(50));
    }
    m.cancel(id2);
    dl::wait(&m, id2, State::Cancelled, 5);
    std::thread::sleep(Duration::from_millis(800));
    assert!(!out.join("q.bin.efdl").exists() && !out.join("q.bin").exists());
    // quitar de la lista
    m.remove(id2, false);
    assert!(m.get(id2).is_none());
    // límite de velocidad
    let mut r = dl::req(format!("{base}/f/lim.bin"), &out);
    r.limit_kbps = 2048;
    r.conns = 1;
    let t = std::time::Instant::now();
    dl::wait(&m, m.add(r).unwrap(), State::Done, 30);
    assert!(t.elapsed().as_secs_f64() > 2.0, "6 MiB a 2 MiB/s deben tardar ≥ 2 s ({:?})", t.elapsed());
}

/// El disco puede tardar segundos en escribir (descarga grande en marcha): la interfaz no debe esperar.
/// Aquí el archivo temporal de guardado es una tubería sin lector: cualquier escritura se bloquea para siempre.
#[test]
fn download_ui_calls_never_wait_for_disk() {
    let d = tmpdir("dl_block");
    let fifo = d.join(format!("downloads.tmp{}", std::process::id()));
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    let data = dl::body(64 * 1024);
    let base = dl::serve(data);
    let m = dl::mgr(&d);
    let out = d.join("out");
    let t = std::time::Instant::now();
    let id = m.add(dl::req(format!("{base}/f/a.bin"), &out)).unwrap();
    let mut r = dl::req(format!("{base}/slow/b.bin"), &out);
    r.paused = true;
    let id2 = m.add(r).unwrap();
    m.pause_all();
    m.resume(id2);
    m.set_limit(id2, 100);
    m.cancel(id2);
    m.remove(id2, true);
    m.clear_finished();
    m.set_settings(m.settings());
    assert!(t.elapsed() < Duration::from_secs(2), "la interfaz esperó al disco: {:?}", t.elapsed());
    let _ = id;
    // El gestor se deja sin soltar: al soltarlo intentaría guardar y se quedaría esperando a la tubería.
    std::mem::forget(m);
}

#[test]
fn download_names_and_checksums() {
    use crate::download::{disposition_name, sanitize_name, verify_checksum};
    assert_eq!(disposition_name("attachment; filename=\"a b.txt\"").as_deref(), Some("a b.txt"));
    assert_eq!(disposition_name("attachment; filename*=UTF-8''%E2%82%AC%20rates.txt").as_deref(), Some("€ rates.txt"));
    assert_eq!(disposition_name("attachment; filename=\"../../etc/passwd\"").as_deref(), Some("_.._etc_passwd"));
    assert_eq!(sanitize_name("../x"), "_x");
    assert_eq!(sanitize_name("..."), "");
    let d = tmpdir("sum");
    let f = d.join("h.txt");
    fs::write(&f, "hola\n").unwrap();
    assert!(verify_checksum(&f, "sha256:6a3e1a5f4eaf0b0b6e7bfc1b7c2c3f3f").is_err());
    let out = std::process::Command::new("sha256sum").arg(&f).output().unwrap();
    let h = String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap().to_string();
    assert!(verify_checksum(&f, &h).is_ok());
    assert!(verify_checksum(&f, &format!("SHA-256:{}", h.to_uppercase())).is_ok());
}

#[test]
fn download_sends_headers() {
    let d = tmpdir("dl3");
    let base = dl::serve(dl::body(10));
    let m = dl::mgr(&d);
    let mut r = dl::req(format!("{base}/hdr/h.txt"), &d.join("out"));
    r.referer = "http://origen.test/pagina".into();
    r.cookie = "sesion=abc123; otra=1".into();
    r.user_agent = "NavegadorPrueba/9".into();
    let it = dl::wait(&m, m.add(r).unwrap(), State::Done, 20);
    let txt = fs::read_to_string(it.path()).unwrap().to_ascii_lowercase();
    assert!(txt.contains("referer: http://origen.test/pagina"), "{txt}");
    assert!(txt.contains("cookie: sesion=abc123; otra=1"), "{txt}");
    assert!(txt.contains("user-agent: navegadorprueba/9"), "{txt}");
    // dirección con usuario y clave → autenticación básica, sin la clave en la dirección enviada
    let r = dl::req(base.replace("http://", "http://yo:clave@") + "/hdr/a.txt", &d.join("out"));
    let it = dl::wait(&m, m.add(r).unwrap(), State::Done, 20);
    let txt = fs::read_to_string(it.path()).unwrap().to_ascii_lowercase();
    assert!(txt.contains("authorization: basic ew86y2xhdmu="), "{txt}");
    assert!(!txt.contains("clave@"), "{txt}");
}

#[test]
fn native_host_manifests() {
    use crate::browser_integration::{frame, manifest, parse_frames, CHROMIUM_ID, FIREFOX_ID};
    let ff: serde_json::Value = serde_json::from_str(&manifest(Path::new("/usr/lib/efiles/native-host"), true)).unwrap();
    assert_eq!(ff["name"], "org.efiles.downloader");
    assert_eq!(ff["type"], "stdio");
    assert_eq!(ff["allowed_extensions"][0], FIREFOX_ID);
    let ch: serde_json::Value = serde_json::from_str(&manifest(Path::new("/x/native-host"), false)).unwrap();
    assert_eq!(ch["allowed_origins"][0], format!("chrome-extension://{CHROMIUM_ID}/"));
    assert_eq!(ch["path"], "/x/native-host");
    // el identificador fijo coincide con el de la plantilla instalada y con la extensión
    let tpl = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/data/native-host-chromium.json.in")).unwrap();
    assert!(tpl.contains(CHROMIUM_ID));
    let fx = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/extension/firefox/manifest.json")).unwrap();
    assert!(fx.contains(FIREFOX_ID));
    // tramas de mensajería nativa
    let mut data = frame(&serde_json::json!({"ping": 1}));
    data.extend(frame(&serde_json::json!({"url": "http://x/y"})));
    let v = parse_frames(&data);
    assert_eq!(v.len(), 2);
    assert_eq!(v[1]["url"], "http://x/y");
}

#[test]
fn download_url_validation() {
    use crate::download::validate_url;
    assert!(validate_url("http://a.com/x").is_ok());
    assert!(validate_url("HTTPS://user:pw@host:8080/p?q=1#f").is_ok());
    assert!(validate_url("esto no es un enlace").is_err());
    assert!(validate_url("ftp://a.com/x").is_err());
    assert!(validate_url("http://").is_err());
    assert!(validate_url("https:///ruta").is_err());
    assert!(validate_url("http://a.com/con espacio").is_err());
}
