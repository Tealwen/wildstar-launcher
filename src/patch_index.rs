//! Remise des dates des fichiers du client.
//!
//! Le client tient des listes de ses propres fichiers (en-tête « KCAP ») avec leur taille, leur SHA-1 et
//! leur date de dernière écriture : Patch\Patch.index (les .index de Patch), Patch\Client64.index et
//! Patch\Client.index (les fichiers de Client64 et Client). Si un fichier de Patch.index diffère en
//! taille, ou en date de plus de 2 secondes, WildStar64.exe ouvre l'ancien patcher NCSOFT au lieu du jeu
//! (« failed to connect to the patch server »). Une extraction de zip ou une copie change ces dates.
//! Quand la taille et le SHA-1 correspondent à la liste, la date est remise à celle de la liste ; rien
//! d'autre n'est jamais modifié.

use sha1::{Digest, Sha1};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Une liste du client : le fichier .index (dans Patch) et le dossier dont il décrit les fichiers.
pub struct List {
    pub index: &'static str,
    pub folder: &'static str,
    /// Ne traiter que les fichiers .index (Patch.index liste aussi ClientData.archive, 15 Go).
    only_index_files: bool,
}

pub const PATCH: List = List { index: "Patch.index", folder: "Patch", only_index_files: true };
pub const CLIENT64: List = List { index: "Client64.index", folder: "Client64", only_index_files: false };
pub const CLIENT: List = List { index: "Client.index", folder: "Client", only_index_files: false };

#[derive(Debug, Default, serde::Serialize)]
pub struct Report {
    /// Fichiers déjà à la bonne date.
    pub ok: usize,
    /// Fichiers dont la date a été remise.
    pub fixed: Vec<String>,
    /// Fichiers à la mauvaise date, mais laissés tels quels (vérification seule).
    pub stale: Vec<String>,
    /// Fichiers dont la date n'a pas pu être changée (accès refusé).
    pub denied: Vec<String>,
    /// Fichiers qui ne sont pas ceux que liste l'index (taille ou SHA-1 différents).
    pub mismatched: Vec<String>,
    /// L'index n'a pas été compris : les dates n'ont pas été vérifiées.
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
    /// Chemin relatif au dossier de la liste, avec `\` entre les sous-dossiers.
    name: String,
    filetime: i64,
    size: u64,
    sha1: [u8; 20],
}

fn name_at(d: &[u8], names: u64, off: u64) -> Option<String> {
    let start = usize::try_from(names.checked_add(off)?).ok()?;
    let rest = d.get(start..)?;
    if rest.is_empty() {
        return None;
    }
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// Lit toute une liste du client, sous-dossiers compris.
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
    let mut out = Vec::new();
    // (bloc du dossier, préfixe de chemin)
    let mut stack = vec![(u32_at(d, a + 12)?, String::new())];
    let mut visited = 0;
    while let Some((block, prefix)) = stack.pop() {
        visited += 1;
        if visited > 10_000 || block >= count {
            return None;
        }
        let root = u64_at(d, table + 16 * block)?;
        let ndirs = u32_at(d, root)?;
        let nfiles = u32_at(d, root.checked_add(4)?)?;
        let ent = root.checked_add(8)?.checked_add(ndirs.checked_mul(8)?)?;
        let names = ent.checked_add(nfiles.checked_mul(56)?)?;
        if names > len {
            return None;
        }
        for n in 0..nfiles {
            let o = ent + 56 * n;
            let filetime = u64_at(d, o + 8)? as i64;
            let size = u64_at(d, o + 16)?;
            let sha1: [u8; 20] = d.get((o + 32) as usize..(o + 52) as usize)?.try_into().ok()?;
            let Some(name) = name_at(d, names, u32_at(d, o)?) else { continue };
            out.push(Entry { name: format!("{prefix}{name}"), filetime, size, sha1 });
        }
        for j in 0..ndirs {
            let q = root + 8 + 8 * j;
            let Some(name) = name_at(d, names, u32_at(d, q)?) else { continue };
            stack.push((u32_at(d, q + 4)?, format!("{prefix}{name}\\")));
        }
    }
    Some(out)
}

/// Un nom de fichier ou de dossier simple : lettres, chiffres, `_ - . ( )` et espace, sans « . » au début.
fn plain_part(part: &str) -> bool {
    let first_ok = part.chars().next().is_some_and(|c| c != '.' && c != ' ');
    first_ok && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ' ' | '(' | ')'))
}

/// Chemin sûr à l'intérieur de `dir`, ou None si le nom de la liste n'est pas un chemin simple.
fn safe_path(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut p = dir.to_path_buf();
    for part in name.split('\\') {
        if !plain_part(part) {
            return None;
        }
        p.push(part);
    }
    Some(p)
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

/// Remet les dates des fichiers de Patch avant le lancement. `install_dir` contient Patch et Client64.
pub fn repair(install_dir: &Path) -> Result<Report, String> {
    check(install_dir, &PATCH, true)
}

/// Compare les fichiers d'un dossier du client à sa liste ; avec `fix`, remet les dates fausses.
/// Erreur si la liste est absente.
pub fn check(install_dir: &Path, list: &List, fix: bool) -> Result<Report, String> {
    let idx = install_dir.join("Patch").join(list.index);
    let d = fs::read(&idx).map_err(|_| {
        format!("Patch\\{} est introuvable : le client est incomplet. Réinstallez-le, dossier Patch compris.", list.index)
    })?;
    let mut report = Report::default();
    let Some(entries) = parse(&d) else {
        report.unreadable = true;
        return Ok(report);
    };
    let dir = install_dir.join(list.folder);
    let mut seen = std::collections::HashSet::new();
    for e in entries {
        if list.only_index_files && !e.name.to_ascii_lowercase().ends_with(".index") {
            continue;
        }
        let Some(mut path) = safe_path(&dir, &e.name) else { continue };
        // Certains fichiers de langue sont rangés dans un sous-dossier locales.
        if !path.is_file() {
            match safe_path(&dir.join("locales"), &e.name) {
                Some(alt) if alt.is_file() => path = alt,
                // Une liste couvre toutes les langues ; un client n'a que les siennes.
                _ => continue,
            }
        }
        if !seen.insert(path.to_string_lossy().to_lowercase()) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if !meta.is_file() {
            continue;
        }
        let shown = format!("{}\\{}", list.folder, e.name);
        if meta.len() != e.size {
            report.mismatched.push(shown);
            continue;
        }
        let Some(listed) = filetime_to_system(e.filetime) else { continue };
        if let Ok(have) = meta.modified() {
            let diff = match have.duration_since(listed) {
                Ok(d) => d,
                Err(err) => err.duration(),
            };
            if diff <= Duration::from_secs(2) {
                report.ok += 1;
                continue;
            }
        }
        match sha1_file(&path) {
            Ok(h) if h == e.sha1 => {}
            Ok(_) => {
                report.mismatched.push(shown);
                continue;
            }
            Err(_) => {
                report.denied.push(shown);
                continue;
            }
        }
        if !fix {
            report.stale.push(shown);
            continue;
        }
        let set = OpenOptions::new().write(true).open(&path).and_then(|f| f.set_modified(listed));
        match set {
            Ok(()) => report.fixed.push(shown),
            Err(_) => report.denied.push(shown),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let d = Path::new("C:\\WS\\Client64");
        assert!(safe_path(d, "WildStar64.exe").is_some());
        assert!(safe_path(d, "locales\\en-US.pak").is_some());
        assert!(safe_path(d, "Patch (1).index").is_some());
        assert!(safe_path(d, "..\\x.index").is_none());
        assert!(safe_path(d, "a\\..\\b").is_none());
        assert!(safe_path(d, "a/b.index").is_none());
        assert!(safe_path(d, "C:\\x").is_none());
        assert!(safe_path(d, ".hidden").is_none());
        assert!(safe_path(d, "").is_none());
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

    /// Une liste avec un sous-dossier, construite à la main : racine { a.txt, sub { b.txt } }.
    #[test]
    fn walks_sub_folders() {
        let mut d = vec![0u8; 0x230];
        d[0..4].copy_from_slice(b"KCAP");
        // Blocs : 0 = AIDX, 1 = racine, 2 = sub. Table à 0x400.
        let table = 0x400u64;
        let (aidx, root, sub) = (0x300u64, 0x500u64, 0x600u64);
        d.resize(0x700, 0);
        d[0x218..0x220].copy_from_slice(&table.to_le_bytes());
        d[0x220..0x228].copy_from_slice(&3u64.to_le_bytes());
        d[0x228..0x230].copy_from_slice(&0u64.to_le_bytes());
        for (i, off) in [aidx, root, sub].iter().enumerate() {
            let o = (table + 16 * i as u64) as usize;
            d[o..o + 8].copy_from_slice(&off.to_le_bytes());
        }
        d[aidx as usize..aidx as usize + 4].copy_from_slice(b"XDIA");
        d[aidx as usize + 12..aidx as usize + 16].copy_from_slice(&1u32.to_le_bytes());
        // Racine : 1 dossier, 1 fichier. Noms : "sub\0a.txt\0".
        let r = root as usize;
        d[r..r + 4].copy_from_slice(&1u32.to_le_bytes());
        d[r + 4..r + 8].copy_from_slice(&1u32.to_le_bytes());
        d[r + 8..r + 12].copy_from_slice(&0u32.to_le_bytes()); // nom du dossier : offset 0
        d[r + 12..r + 16].copy_from_slice(&2u32.to_le_bytes()); // bloc du dossier
        let f = r + 16;
        d[f..f + 4].copy_from_slice(&4u32.to_le_bytes()); // nom : offset 4
        d[f + 16..f + 24].copy_from_slice(&7u64.to_le_bytes());
        let names = f + 56;
        d[names..names + 10].copy_from_slice(b"sub\0a.txt\0");
        // sub : 0 dossier, 1 fichier "b.txt".
        let s = sub as usize;
        d[s + 4..s + 8].copy_from_slice(&1u32.to_le_bytes());
        let f = s + 8;
        d[f + 16..f + 24].copy_from_slice(&9u64.to_le_bytes());
        d[f + 56..f + 62].copy_from_slice(b"b.txt\0");

        let mut got: Vec<(String, u64)> = parse(&d).unwrap().into_iter().map(|e| (e.name, e.size)).collect();
        got.sort();
        assert_eq!(got, vec![("a.txt".into(), 7), ("sub\\b.txt".into(), 9)]);
    }
}

#[cfg(test)]
mod real_client {
    use super::*;

    /// Lecture seule : compare les trois listes du client installé aux fichiers présents, sans rien changer.
    #[test]
    #[ignore]
    fn check_installed_client() {
        let dir = std::env::var_os("WILDSTAR_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)\NCSOFT\WildStar"));
        for list in [&PATCH, &CLIENT64, &CLIENT] {
            match check(&dir, list, false) {
                Ok(r) => println!(
                    "{:<15} ok {:>4}  dates fausses {:>3}  différents {:>3}  refusés {:>2}  illisible {}\n    différents : {:?}\n    dates : {:?}",
                    list.index, r.ok, r.stale.len(), r.mismatched.len(), r.denied.len(), r.unreadable, r.mismatched, r.stale
                ),
                Err(e) => println!("{:<15} {e}", list.index),
            }
        }
    }
}
