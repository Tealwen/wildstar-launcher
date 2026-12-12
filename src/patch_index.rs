//! Remise des dates des fichiers de Patch.
//!
//! Patch\Patch.index (en-tête « KCAP ») liste les fichiers .index du client avec leur taille, leur SHA-1
//! et leur date de dernière écriture. Si un fichier listé diffère en taille, ou en date de plus de
//! 2 secondes, WildStar64.exe ouvre l'ancien patcher NCSOFT au lieu du jeu (« failed to connect to the
//! patch server »). Une extraction de zip change ces dates. Quand la taille et le SHA-1 correspondent à
//! la liste, la date est remise à celle de la liste ; rien d'autre n'est jamais modifié.

use sha1::{Digest, Sha1};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Default, serde::Serialize)]
pub struct Report {
    /// Fichiers dont la date a été remise.
    pub fixed: Vec<String>,
    /// Fichiers dont la date n'a pas pu être changée (accès refusé).
    pub denied: Vec<String>,
    /// Fichiers qui ne sont pas ceux que liste Patch.index (taille ou SHA-1 différents).
    pub mismatched: Vec<String>,
    /// Patch.index n'a pas été compris : les dates n'ont pas été vérifiées.
    pub unreadable: bool,
}

fn u32_at(d: &[u8], o: u64) -> Option<u64> {
    let o = usize::try_from(o).ok()?;
    Some(u32::from_le_bytes(d.get(o..o.checked_add(4)?)?.try_into().ok()?) as u64)
}

fn u64_at(d: &[u8], o: u64) -> Option<u64> {
    let o = usize::try_from(o).ok()?;
    Some(u64::from_le_bytes(d.get(o..o.checked_add(8)?)?.try_into().ok()?))
}

struct Entry {
    name: String,
    filetime: i64,
    size: u64,
    sha1: [u8; 20],
}

/// Lit la liste des fichiers du dossier racine de Patch.index.
fn parse(d: &[u8]) -> Option<Vec<Entry>> {
    if d.len() < 0x230 || &d[0..4] != b"KCAP" {
        return None;
    }
    let len = d.len() as u64;
    let table = u64_at(d, 0x218)?;
    let count = u64_at(d, 0x220)?;
    let aidx = u64_at(d, 0x228)?;
    if count > len / 16 || aidx >= count || table.checked_add(16 * count)? > len {
        return None;
    }
    let a = u64_at(d, table + 16 * aidx)?;
    if a.checked_add(16)? > len || d.get(a as usize..a as usize + 4)? != b"XDIA" {
        return None;
    }
    let root_block = u32_at(d, a + 12)?;
    if root_block >= count {
        return None;
    }
    let root = u64_at(d, table + 16 * root_block)?;
    let ndirs = u32_at(d, root)?;
    let nfiles = u32_at(d, root.checked_add(4)?)?;
    let ent = root.checked_add(8)?.checked_add(ndirs.checked_mul(8)?)?;
    let names = ent.checked_add(nfiles.checked_mul(56)?)?;
    if names > len {
        return None;
    }
    let mut out = Vec::new();
    for n in 0..nfiles {
        let o = ent + 56 * n;
        let name_off = u32_at(d, o)?;
        let filetime = u64_at(d, o + 8)? as i64;
        let size = u64_at(d, o + 16)?;
        let sha1: [u8; 20] = d.get((o + 32) as usize..(o + 52) as usize)?.try_into().ok()?;
        let start = names + name_off;
        if start >= len {
            continue;
        }
        let rest = &d[start as usize..];
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        let name = String::from_utf8_lossy(&rest[..end]).into_owned();
        out.push(Entry { name, filetime, size, sha1 });
    }
    Some(out)
}

/// Seul un NOM.index simple du dossier Patch est accepté : pas de chemin, pas de « .. ».
fn plain_index_name(name: &str) -> bool {
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    first_ok
        && name.ends_with(".index")
        && !name.contains("..")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// FILETIME Windows (intervalles de 100 ns depuis 1601) vers SystemTime.
fn filetime_to_system(ft: i64) -> Option<SystemTime> {
    const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
    let since_unix = ft.checked_sub(EPOCH_DIFF_100NS)?;
    if since_unix >= 0 {
        UNIX_EPOCH.checked_add(Duration::from_nanos(since_unix as u64 * 100))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_nanos(since_unix.unsigned_abs() * 100))
    }
}

fn sha1_file(path: &Path) -> std::io::Result<[u8; 20]> {
    let mut f = File::open(path)?;
    let mut h = Sha1::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let out = h.finalize();
    let mut a = [0u8; 20];
    a.copy_from_slice(&out[..]);
    Ok(a)
}

/// `install_dir` est le dossier du client (celui qui contient Patch et Client64).
pub fn repair(install_dir: &Path) -> Result<Report, String> {
    let patch = install_dir.join("Patch");
    let idx = patch.join("Patch.index");
    let d = fs::read(&idx).map_err(|_| {
        "Patch\\Patch.index est introuvable : le client est incomplet. Réinstallez-le, dossier Patch compris.".to_string()
    })?;
    let mut report = Report::default();
    let Some(entries) = parse(&d) else {
        report.unreadable = true;
        return Ok(report);
    };
    for e in entries {
        if !plain_index_name(&e.name) {
            continue;
        }
        let path = patch.join(&e.name);
        // Patch.index liste les fichiers de toutes les langues ; un client n'a que les siens.
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if !meta.is_file() {
            continue;
        }
        if meta.len() != e.size {
            report.mismatched.push(e.name);
            continue;
        }
        let Some(listed) = filetime_to_system(e.filetime) else { continue };
        if let Ok(have) = meta.modified() {
            let diff = match have.duration_since(listed) {
                Ok(d) => d,
                Err(err) => err.duration(),
            };
            if diff <= Duration::from_secs(2) {
                continue;
            }
        }
        match sha1_file(&path) {
            Ok(h) if h == e.sha1 => {}
            Ok(_) => {
                report.mismatched.push(e.name);
                continue;
            }
            Err(_) => {
                report.denied.push(e.name);
                continue;
            }
        }
        let set = OpenOptions::new().write(true).open(&path).and_then(|f| f.set_modified(listed));
        match set {
            Ok(()) => report.fixed.push(e.name),
            Err(_) => report.denied.push(e.name),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(plain_index_name("ClientData.index"));
        assert!(plain_index_name("Client64.index"));
        assert!(!plain_index_name("..\\x.index"));
        assert!(!plain_index_name("a/b.index"));
        assert!(!plain_index_name(".index"));
        assert!(!plain_index_name("ClientData.archive"));
    }

    #[test]
    fn filetime() {
        // 2018-09-18 00:00:00 UTC
        let ft = 131_817_024_000_000_000i64;
        let t = filetime_to_system(ft).unwrap();
        assert_eq!(t.duration_since(UNIX_EPOCH).unwrap().as_secs(), 1_537_228_800);
    }

    #[test]
    fn garbage_is_not_parsed() {
        assert!(parse(b"nope").is_none());
        let mut d = vec![0u8; 0x300];
        d[0..4].copy_from_slice(b"KCAP");
        assert!(parse(&d).is_none());
    }
}

#[cfg(test)]
mod real_client {
    /// Lecture seule : lit le Patch.index d'un client installé et compare la liste aux fichiers présents.
    #[test]
    #[ignore]
    fn parse_installed_client() {
        let dir = std::path::Path::new(r"C:\Program Files (x86)\NCSOFT\WildStar\Patch");
        let d = std::fs::read(dir.join("Patch.index")).expect("Patch.index");
        let entries = super::parse(&d).expect("Patch.index compris");
        assert!(!entries.is_empty());
        for e in &entries {
            let meta = std::fs::metadata(dir.join(&e.name));
            let listed = super::filetime_to_system(e.filetime).unwrap();
            println!(
                "{:<28} listé {:>12} o  présent {:?}  écart date {:?}",
                e.name,
                e.size,
                meta.as_ref().map(|m| m.len()).ok(),
                meta.ok().and_then(|m| m.modified().ok()).map(|t| match t.duration_since(listed) {
                    Ok(d) => d.as_secs() as i64,
                    Err(e) => -(e.duration().as_secs() as i64),
                })
            );
        }
    }
}
