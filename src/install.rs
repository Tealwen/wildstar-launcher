//! Téléchargement (plusieurs connexions, reprise, contrôle SHA-1) et extraction du client.
//!
//! Le zip est découpé en morceaux de 32 Mio téléchargés en parallèle (requêtes HTTP Range) et écrits à leur
//! place dans `<zip>.part`, créé d'emblée à sa taille finale. L'avancement de chaque morceau est enregistré
//! dans `<zip>.part.state` : une reprise repart de l'octet où chaque morceau s'était arrêté. Le SHA-1 publié
//! par Internet Archive est contrôlé à la fin, avant de renommer le fichier en `<zip>`.

use crate::config::{CLIENT_SOURCES, CLIENT_ZIP_SHA1, CLIENT_ZIP_SIZE, INSTALL_MARKER};
use futures_util::StreamExt;
use serde::Serialize;
use sha1::{Digest, Sha1};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CANCELLED: &str = "Annulé.";
/// Taille d'un morceau téléchargé par une connexion.
const CHUNK: u64 = 32 << 20;
/// Échecs d'affilée tolérés sur une connexion avant d'abandonner.
const MAX_FAILURES: u32 = 10;

#[derive(Clone, Debug, Serialize)]
pub struct Progress {
    /// download, verify, extract ou repair.
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
    /// Octets par seconde (moyenne glissante), 0 si inconnu.
    pub rate: f64,
    pub message: String,
}

/// Limite les événements de progression à quelques-uns par seconde et calcule le débit.
struct Meter {
    last_emit: Instant,
    window: Vec<(Instant, u64)>,
}

impl Meter {
    fn new() -> Self {
        Self { last_emit: Instant::now() - Duration::from_secs(1), window: Vec::new() }
    }

    /// Renvoie le débit si un événement doit partir maintenant.
    fn tick(&mut self, done: u64, force: bool) -> Option<f64> {
        let now = Instant::now();
        if !force && now.duration_since(self.last_emit) < Duration::from_millis(200) {
            return None;
        }
        self.last_emit = now;
        self.window.push((now, done));
        self.window.retain(|(t, _)| now.duration_since(*t) <= Duration::from_secs(5));
        let (t0, d0) = self.window[0];
        let dt = now.duration_since(t0).as_secs_f64();
        Some(if dt > 0.5 { done.saturating_sub(d0) as f64 / dt } else { 0.0 })
    }
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

pub fn part_path(zip: &Path) -> PathBuf {
    with_suffix(zip, ".part")
}

fn state_path(zip: &Path) -> PathBuf {
    with_suffix(zip, ".part.state")
}

fn chunk_count() -> usize {
    CLIENT_ZIP_SIZE.div_ceil(CHUNK) as usize
}

fn chunk_len(i: usize) -> u64 {
    let start = i as u64 * CHUNK;
    CHUNK.min(CLIENT_ZIP_SIZE - start)
}

/// Avancement enregistré : octets reçus depuis le début de chaque morceau.
fn load_state(zip: &Path) -> Option<Vec<u64>> {
    let s = fs::read_to_string(state_path(zip)).ok()?;
    let mut lines = s.lines();
    if lines.next()? != format!("v1 {CLIENT_ZIP_SIZE} {CHUNK}") {
        return None;
    }
    let v: Vec<u64> = lines.next()?.split(',').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    (v.len() == chunk_count() && v.iter().enumerate().all(|(i, &n)| n <= chunk_len(i))).then_some(v)
}

fn save_state(zip: &Path, progress: &[u64]) -> std::io::Result<()> {
    let body = progress.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let tmp = with_suffix(&state_path(zip), ".tmp");
    fs::write(&tmp, format!("v1 {CLIENT_ZIP_SIZE} {CHUNK}\n{body}\n"))?;
    fs::rename(&tmp, state_path(zip))
}

/// Avancement d'un `.part` laissé par la première version du launcher (téléchargement d'un seul tenant).
fn state_from_sequential(len: u64) -> Vec<u64> {
    (0..chunk_count()).map(|i| len.saturating_sub(i as u64 * CHUNK).min(chunk_len(i))).collect()
}

/// Octets déjà téléchargés (pour l'affichage).
pub fn downloaded_bytes(zip: &Path) -> u64 {
    if fs::metadata(zip).is_ok_and(|m| m.len() == CLIENT_ZIP_SIZE) {
        return CLIENT_ZIP_SIZE;
    }
    if let Some(v) = load_state(zip) {
        return v.iter().sum();
    }
    fs::metadata(part_path(zip)).map(|m| m.len().min(CLIENT_ZIP_SIZE)).unwrap_or(0)
}

#[cfg(windows)]
fn write_all_at(f: &File, mut buf: &[u8], mut off: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = f.seek_write(buf, off)?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        off += n as u64;
    }
    Ok(())
}

#[cfg(unix)]
fn write_all_at(f: &File, buf: &[u8], off: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(f, buf, off)
}

fn sha1_of(path: &Path, cancel: &AtomicBool, report: &(dyn Fn(Progress) + Sync)) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha1::new();
    let mut buf = vec![0u8; 4 << 20];
    let mut done = 0u64;
    let mut meter = Meter::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        done += n as u64;
        if let Some(rate) = meter.tick(done, false) {
            report(Progress { phase: "verify", done, total: CLIENT_ZIP_SIZE, rate, message: "Contrôle de l'empreinte SHA-1".into() });
        }
    }
    Ok(hex::encode(&h.finalize()[..]))
}

/// Ce que partagent les connexions.
struct Shared {
    client: reqwest::Client,
    file: File,
    progress: Vec<AtomicU64>,
    queue: Mutex<VecDeque<usize>>,
    cancel: Arc<AtomicBool>,
    /// Erreur qui a arrêté le téléchargement.
    fatal: Mutex<Option<String>>,
    last_error: Mutex<Option<(Instant, String)>>,
    alive: AtomicUsize,
    /// Indice dans CLIENT_SOURCES de la source utilisée. Ne fait qu'avancer (vers la suivante en secours).
    source: AtomicUsize,
}

impl Shared {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || self.fatal.lock().unwrap().is_some()
    }

    /// Passe à la source suivante si `from` est toujours la source courante et qu'il en reste une.
    fn fall_back(&self, from: usize) -> bool {
        from + 1 < CLIENT_SOURCES.len()
            && self.source.compare_exchange(from, from + 1, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }
}

/// Échecs d'affilée sur une connexion avant de passer à la source suivante.
const FAILURES_BEFORE_FALLBACK: u32 = 3;

/// Télécharge la suite du morceau `i` depuis la source `src`. Ok(()) aussi quand l'annulation l'interrompt.
async fn fetch_chunk(sh: &Shared, i: usize, src: usize) -> Result<(), String> {
    let start = i as u64 * CHUNK;
    let len = chunk_len(i);
    let mut have = sh.progress[i].load(Ordering::SeqCst);
    if have >= len {
        return Ok(());
    }
    let resp = sh
        .client
        .get(CLIENT_SOURCES[src].1)
        .header(reqwest::header::RANGE, format!("bytes={}-{}", start + have, start + len - 1))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(format!("HTTP {}", resp.status()));
    }
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::with_capacity(1 << 20);
    let flush = |buf: &mut Vec<u8>, have: &mut u64| -> Result<(), String> {
        if buf.is_empty() {
            return Ok(());
        }
        write_all_at(&sh.file, buf, start + *have).map_err(|e| format!("Écriture impossible : {e}"))?;
        *have += buf.len() as u64;
        // Compté seulement une fois écrit : l'état enregistré ne dépasse jamais les données présentes.
        sh.progress[i].store(*have, Ordering::SeqCst);
        buf.clear();
        Ok(())
    };
    while let Some(piece) = stream.next().await {
        if sh.stopped() {
            break;
        }
        let piece = piece.map_err(|e| {
            let _ = flush(&mut buf, &mut have);
            e.to_string()
        })?;
        let room = (len - have - buf.len() as u64) as usize;
        buf.extend_from_slice(&piece[..piece.len().min(room)]);
        if buf.len() >= 1 << 20 {
            flush(&mut buf, &mut have)?;
        }
        if have + buf.len() as u64 >= len {
            break;
        }
    }
    flush(&mut buf, &mut have)?;
    if have < len && !sh.stopped() {
        return Err("flux interrompu".into());
    }
    Ok(())
}

async fn worker(sh: Arc<Shared>) {
    let mut failures = 0u32;
    loop {
        if sh.stopped() {
            break;
        }
        let Some(i) = sh.queue.lock().unwrap().pop_front() else { break };
        let src = sh.source.load(Ordering::SeqCst);
        match fetch_chunk(&sh, i, src).await {
            Ok(()) => failures = 0,
            Err(e) => {
                sh.queue.lock().unwrap().push_back(i);
                failures += 1;
                *sh.last_error.lock().unwrap() = Some((Instant::now(), e.clone()));
                // La source ne répond plus : on passe à la suivante (aussi pour les autres connexions).
                if failures >= FAILURES_BEFORE_FALLBACK && (sh.fall_back(src) || sh.source.load(Ordering::SeqCst) != src) {
                    failures = 0;
                    continue;
                }
                if failures > MAX_FAILURES {
                    sh.fatal.lock().unwrap().get_or_insert(format!(
                        "Le téléchargement échoue sans cesse ({e}). Relancez-le plus tard : il reprendra où il s'est arrêté."
                    ));
                    break;
                }
                let wait = Instant::now() + Duration::from_secs(2u64.pow(failures.min(5)));
                while Instant::now() < wait && !sh.stopped() {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    }
    sh.alive.fetch_sub(1, Ordering::SeqCst);
}

fn persist(zip: &Path, sh: &Shared) {
    // Relevé d'abord, puis écriture disque, puis état : l'état ne promet que des octets déjà sur le disque.
    let snap: Vec<u64> = sh.progress.iter().map(|p| p.load(Ordering::SeqCst)).collect();
    let _ = sh.file.sync_data();
    let _ = save_state(zip, &snap);
}

/// Télécharge le zip du client dans `zip` avec `connections` connexions simultanées, en reprenant là où un
/// essai précédent s'est arrêté. Le fichier n'est renommé en `zip` qu'une fois son SHA-1 vérifié.
pub async fn download(
    zip: &Path,
    connections: usize,
    cancel: Arc<AtomicBool>,
    report: Arc<dyn Fn(Progress) + Send + Sync>,
) -> Result<(), String> {
    if fs::metadata(zip).is_ok_and(|m| m.len() == CLIENT_ZIP_SIZE) {
        return Ok(());
    }
    if let Some(dir) = zip.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Impossible de créer {} : {e}", dir.display()))?;
    }
    let part = part_path(zip);
    let existing = fs::metadata(&part).map(|m| m.len()).ok();
    let progress = match (load_state(zip), existing) {
        (Some(v), Some(len)) if len == CLIENT_ZIP_SIZE => v,
        (None, Some(len)) if len <= CLIENT_ZIP_SIZE => state_from_sequential(len),
        _ => vec![0; chunk_count()],
    };
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&part)
        .map_err(|e| format!("Impossible d'écrire {} : {e}", part.display()))?;
    if existing != Some(CLIENT_ZIP_SIZE) {
        file.set_len(CLIENT_ZIP_SIZE).map_err(|e| format!("Impossible de réserver la place du zip : {e}"))?;
    }
    save_state(zip, &progress).map_err(|e| e.to_string())?;

    let queue: VecDeque<usize> = (0..chunk_count()).filter(|&i| progress[i] < chunk_len(i)).collect();
    let workers = connections.clamp(1, 16).min(queue.len().max(1));
    let client = reqwest::Client::builder()
        .user_agent(concat!("WildStarLauncher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let sh = Arc::new(Shared {
        client,
        file,
        progress: progress.into_iter().map(AtomicU64::new).collect(),
        queue: Mutex::new(queue),
        cancel: cancel.clone(),
        fatal: Mutex::new(None),
        last_error: Mutex::new(None),
        alive: AtomicUsize::new(workers),
        source: AtomicUsize::new(0),
    });
    let handles: Vec<_> = (0..workers).map(|_| tauri::async_runtime::spawn(worker(sh.clone()))).collect();

    let mut meter = Meter::new();
    let mut last_persist = Instant::now();
    while sh.alive.load(Ordering::SeqCst) > 0 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let done: u64 = sh.progress.iter().map(|p| p.load(Ordering::Relaxed)).sum();
        if let Some(rate) = meter.tick(done, false) {
            let recent_error = sh.last_error.lock().unwrap().as_ref().filter(|(t, _)| t.elapsed() < Duration::from_secs(8)).map(|(_, e)| e.clone());
            let message = match recent_error {
                Some(e) => format!("Connexion perdue ({e}), nouvel essai…"),
                None => format!(
                    "Téléchargement depuis {} ({workers} connexions)",
                    CLIENT_SOURCES[sh.source.load(Ordering::Relaxed)].0
                ),
            };
            report(Progress { phase: "download", done, total: CLIENT_ZIP_SIZE, rate, message });
        }
        if last_persist.elapsed() >= Duration::from_secs(2) {
            persist(zip, &sh);
            last_persist = Instant::now();
        }
    }
    for h in handles {
        let _ = h.await;
    }
    persist(zip, &sh);

    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED.into());
    }
    if let Some(e) = sh.fatal.lock().unwrap().take() {
        return Err(e);
    }
    let done: u64 = sh.progress.iter().map(|p| p.load(Ordering::SeqCst)).sum();
    if done != CLIENT_ZIP_SIZE {
        return Err("Le téléchargement s'est arrêté avant la fin. Relancez-le : il reprendra où il s'est arrêté.".into());
    }
    drop(sh);

    let (p, c, r) = (part.clone(), cancel.clone(), report.clone());
    let got = tokio::task::spawn_blocking(move || sha1_of(&p, &c, &*r)).await.map_err(|e| e.to_string())??;
    if got != CLIENT_ZIP_SHA1 {
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(state_path(zip));
        return Err("Le fichier téléchargé est corrompu (SHA-1 différent de celui d'Internet Archive). Il a été supprimé : relancez l'installation.".into());
    }
    fs::rename(&part, zip).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(state_path(zip));
    Ok(())
}

/// Taille totale une fois extrait.
pub fn extracted_size(zip: &Path) -> Result<u64, String> {
    let f = File::open(zip).map_err(|e| e.to_string())?;
    let mut a = zip::ZipArchive::new(BufReader::new(f)).map_err(|e| format!("Zip illisible : {e}"))?;
    let mut total = 0u64;
    for i in 0..a.len() {
        total += a.by_index_raw(i).map_err(|e| e.to_string())?.size();
    }
    Ok(total)
}

/// Extrait le zip dans `dest`. Le CRC de chaque fichier est contrôlé par la bibliothèque zip.
pub fn extract(zip: &Path, dest: &Path, cancel: &AtomicBool, report: &(dyn Fn(Progress) + Sync)) -> Result<(), String> {
    let f = File::open(zip).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(BufReader::with_capacity(1 << 20, f)).map_err(|e| format!("Zip illisible : {e}"))?;
    let total = extracted_size(zip)?;
    let _ = fs::remove_file(dest.join(INSTALL_MARKER));
    let mut done = 0u64;
    let mut meter = Meter::new();
    let mut buf = vec![0u8; 4 << 20];
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        // enclosed_name refuse les chemins absolus et les « .. ».
        let Some(rel) = entry.enclosed_name() else { continue };
        let out_path = dest.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
            continue;
        }
        if !entry.is_file() {
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Impossible de créer {} : {e}", parent.display()))?;
        }
        let name = rel.display().to_string();
        let out = File::create(&out_path).map_err(|e| format!("Impossible d'écrire {} : {e}", out_path.display()))?;
        let mut out = BufWriter::with_capacity(1 << 20, out);
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(out);
                let _ = fs::remove_file(&out_path);
                return Err(CANCELLED.into());
            }
            let n = entry.read(&mut buf).map_err(|e| format!("{name} : {e}"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| format!("Écriture de {name} impossible : {e}"))?;
            done += n as u64;
            if let Some(rate) = meter.tick(done, false) {
                report(Progress { phase: "extract", done, total, rate, message: format!("Extraction : {name}") });
            }
        }
        out.flush().map_err(|e| e.to_string())?;
    }
    fs::write(dest.join(INSTALL_MARKER), crate::config::CLIENT_BUILD).map_err(|e| e.to_string())?;
    report(Progress { phase: "extract", done: total, total, rate: 0.0, message: "Extraction terminée".into() });
    Ok(())
}

#[cfg(test)]
mod network {
    use super::*;

    /// Réseau réel : télécharge quelques secondes, annule, reprend, et vérifie que l'avancement progresse.
    #[test]
    #[ignore]
    fn download_cancel_resume() {
        let dir = std::env::temp_dir().join("wildstar-launcher-dltest");
        let _ = fs::remove_dir_all(&dir);
        let zip = dir.join("test.zip");
        let report: Arc<dyn Fn(Progress) + Send + Sync> = Arc::new(|p: Progress| {
            if p.rate > 0.0 {
                println!("{} {:>11}/{} {:.1} Mo/s {}", p.phase, p.done, p.total, p.rate / 1e6, p.message)
            }
        });
        let mut done = Vec::new();
        for _ in 0..2 {
            let cancel = Arc::new(AtomicBool::new(false));
            let c = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(10));
                c.store(true, Ordering::SeqCst);
            });
            let r = tauri::async_runtime::block_on(download(&zip, 8, cancel, report.clone()));
            assert_eq!(r, Err(CANCELLED.to_string()));
            done.push(downloaded_bytes(&zip));
        }
        println!("avancement : {done:?}");
        assert!(done[0] > 0 && done[1] > done[0]);
        // Les octets annoncés comme reçus sont bien ceux du serveur : comparaison du début du fichier.
        let mut head = vec![0u8; 4];
        File::open(part_path(&zip)).unwrap().read_exact(&mut head).unwrap();
        assert_eq!(&head, b"PK\x03\x04");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequential_part_maps_to_chunks() {
        let v = state_from_sequential(CHUNK + 5);
        assert_eq!(v[0], CHUNK);
        assert_eq!(v[1], 5);
        assert_eq!(v[2], 0);
        assert_eq!(v.iter().sum::<u64>(), CHUNK + 5);
        assert_eq!((0..chunk_count()).map(chunk_len).sum::<u64>(), CLIENT_ZIP_SIZE);
    }
}

#[cfg(test)]
#[cfg(windows)] // le zip de test est créé par PowerShell
mod extraction {
    use super::*;

    #[test]
    fn extracts_tree_and_writes_marker() {
        let base = std::env::temp_dir().join("wildstar-launcher-extest");
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src");
        fs::create_dir_all(src.join("Patch")).unwrap();
        fs::create_dir_all(src.join("Client64")).unwrap();
        fs::write(src.join("Patch").join("Patch.index"), vec![7u8; 300_000]).unwrap();
        fs::write(src.join("Client64").join("WildStar64.exe"), b"exe").unwrap();
        let zip = base.join("t.zip");
        let ok = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &format!("Compress-Archive -Path '{}\\*' -DestinationPath '{}'", src.display(), zip.display())])
            .status()
            .unwrap();
        assert!(ok.success());
        let dest = base.join("out");
        let cancel = AtomicBool::new(false);
        extract(&zip, &dest, &cancel, &|_p: Progress| {}).unwrap();
        assert_eq!(fs::read(dest.join("Patch").join("Patch.index")).unwrap(), vec![7u8; 300_000]);
        assert_eq!(fs::read(dest.join("Client64").join("WildStar64.exe")).unwrap(), b"exe");
        assert!(dest.join(crate::config::INSTALL_MARKER).is_file());
        let _ = fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod full_install {
    use super::*;

    /// Réseau réel, 17 Go + 17 Go sur le disque : téléchargement complet, SHA-1, extraction, dates de Patch.
    #[test]
    #[ignore]
    fn download_extract_repair() {
        let dir = std::env::temp_dir().join("wildstar-launcher-fulltest");
        let _ = fs::remove_dir_all(&dir);
        let zip = dir.join(crate::config::CLIENT_ZIP);
        let t0 = Instant::now();
        let last = Mutex::new(Instant::now());
        let report: Arc<dyn Fn(Progress) + Send + Sync> = Arc::new(move |p: Progress| {
            let mut l = last.lock().unwrap();
            if l.elapsed() > Duration::from_secs(15) {
                *l = Instant::now();
                println!("t={:>4}s {:<8} {:>6.0}/{:.0} Mo {:.0} Mo/s", t0.elapsed().as_secs(), p.phase, p.done as f64 / 1e6, p.total as f64 / 1e6, p.rate / 1e6);
            }
        });
        let cancel = Arc::new(AtomicBool::new(false));
        tauri::async_runtime::block_on(download(&zip, 8, cancel.clone(), report.clone())).unwrap();
        println!("téléchargé et SHA-1 vérifié en {} s", t0.elapsed().as_secs());
        extract(&zip, &dir, &cancel, &*report).unwrap();
        println!("extrait en {} s", t0.elapsed().as_secs());
        let rep = crate::patch_index::repair(&dir).unwrap();
        println!("dates remises : {:?}, refusées : {:?}, différents : {:?}, illisible : {}", rep.fixed, rep.denied, rep.mismatched, rep.unreadable);
        assert!(rep.denied.is_empty() && rep.mismatched.is_empty() && !rep.unreadable);
        assert!(dir.join("Client64").join("WildStar64.exe").is_file());
        let _ = fs::remove_dir_all(&dir);
    }
}
