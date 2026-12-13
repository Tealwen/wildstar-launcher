//! Onglet Add-ons : les add-ons du jeu dans `%APPDATA%\NCSOFT\WildStar\Addons`.
//!
//! - Liste : chaque dossier qui contient un `toc.xml` est un add-on (nom, auteur et description lus dans le toc).
//! - Désactiver : le dossier est déplacé dans `AddonsDisabled`, à côté de `Addons` ; le jeu ne le charge plus.
//!   Réactiver le remet dans `Addons`. Les réglages sauvegardés de l'add-on (`AddonSaveData`) ne bougent pas.
//! - Installer : depuis un zip choisi par le joueur, ou depuis CurseForge via le relais du serveur Phynaria
//!   (`server/curseforge.php`), qui garde la clé de l'API. Le zip CurseForge est téléchargé sur forgecdn.net et
//!   contrôlé (taille, SHA-1). Un zip peut contenir plusieurs add-ons : chaque dossier à `toc.xml` le moins profond.

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Relais CurseForge (voir `server/curseforge.php`).
pub const CURSEFORGE_RELAY: &str = "https://launcher.phynaria.fr:8443/PhynariaLauncherV2/api/curseforge.php";
/// Origine connue de chaque add-on installé par le launcher, dans le dossier de l'add-on.
const META: &str = ".wildstar-launcher.json";
const MAX_ZIP: u64 = 200 * 1024 * 1024;

pub fn settings_dir() -> Result<PathBuf, String> {
    crate::fieldkit::wildstar_settings_dir().ok_or_else(|| "Les add-ons ne sont gérés que sous Windows pour l'instant.".to_string())
}

pub fn enabled_root(settings: &Path) -> PathBuf {
    settings.join("Addons")
}

pub fn disabled_root(settings: &Path) -> PathBuf {
    settings.join("AddonsDisabled")
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Origin {
    pub curseforge_id: u64,
    pub file_id: u64,
    pub file_name: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Addon {
    /// Nom du dossier : l'identifiant de l'add-on pour le launcher.
    pub folder: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub enabled: bool,
    pub origin: Option<Origin>,
    /// Le Bezgelor Field Kit, géré par son réglage.
    pub field_kit: bool,
}

/// Lit un attribut XML simple (`Nom="valeur"`) dans la balise `<Addon …>` d'un toc.xml.
fn toc_attr(toc: &str, attr: &str) -> Option<String> {
    let start = toc.find("<Addon")?;
    let tag = &toc[start..start + toc[start..].find('>')?];
    let mut rest = tag;
    while let Some(pos) = rest.find(attr) {
        let before = rest[..pos].chars().last();
        let after = rest[pos + attr.len()..].trim_start();
        if before.is_some_and(char::is_whitespace) && after.starts_with('=') {
            let value = after[1..].trim_start();
            let quote = value.chars().next()?;
            if quote == '"' || quote == '\'' {
                let end = value[1..].find(quote)?;
                return Some(unescape(&value[1..1 + end]));
            }
        }
        rest = &rest[pos + attr.len()..];
    }
    None
}

fn unescape(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

fn read_addon(dir: &Path, enabled: bool) -> Option<Addon> {
    let toc = fs::read(dir.join("toc.xml")).ok()?;
    let toc = String::from_utf8_lossy(&toc);
    let folder = dir.file_name()?.to_string_lossy().into_owned();
    let origin = fs::read(dir.join(META)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    Some(Addon {
        name: toc_attr(&toc, "Name").filter(|n| !n.is_empty()).unwrap_or_else(|| folder.clone()),
        author: toc_attr(&toc, "Author").unwrap_or_default(),
        description: toc_attr(&toc, "Description").unwrap_or_default(),
        field_kit: folder.eq_ignore_ascii_case(crate::fieldkit::ADDON),
        folder,
        enabled,
        origin,
    })
}

pub fn list_in(settings: &Path) -> Vec<Addon> {
    let mut out = Vec::new();
    for (root, enabled) in [(enabled_root(settings), true), (disabled_root(settings), false)] {
        let Ok(entries) = fs::read_dir(&root) else { continue };
        for e in entries.flatten() {
            if e.path().is_dir()
                && let Some(a) = read_addon(&e.path(), enabled)
            {
                out.push(a);
            }
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Un nom de dossier d'add-on sûr : pas de chemin, pas de caractère interdit sous Windows.
fn check_folder(folder: &str) -> Result<(), String> {
    let bad = folder.is_empty()
        || folder == "."
        || folder == ".."
        || folder.ends_with('.')
        || folder.chars().any(|c| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control());
    if bad { Err(format!("Nom d'add-on invalide : {folder}")) } else { Ok(()) }
}

/// Où se trouve l'add-on `folder` : (dossier, activé).
fn locate(settings: &Path, folder: &str) -> Result<(PathBuf, bool), String> {
    check_folder(folder)?;
    for (root, enabled) in [(enabled_root(settings), true), (disabled_root(settings), false)] {
        let p = root.join(folder);
        if p.join("toc.xml").is_file() {
            return Ok((p, enabled));
        }
    }
    Err(format!("Add-on introuvable : {folder}"))
}

pub fn set_enabled_in(settings: &Path, folder: &str, enabled: bool) -> Result<(), String> {
    let (from, is_enabled) = locate(settings, folder)?;
    if is_enabled == enabled {
        return Ok(());
    }
    let root = if enabled { enabled_root(settings) } else { disabled_root(settings) };
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let to = root.join(folder);
    if to.exists() {
        fs::remove_dir_all(&to).map_err(|e| e.to_string())?;
    }
    fs::rename(&from, &to).map_err(|e| format!("Impossible de déplacer {folder} (le jeu est-il ouvert ?) : {e}"))
}

pub fn remove_in(settings: &Path, folder: &str) -> Result<(), String> {
    let (dir, _) = locate(settings, folder)?;
    fs::remove_dir_all(&dir).map_err(|e| format!("Impossible de supprimer {folder} (le jeu est-il ouvert ?) : {e}"))
}

/// Les add-ons d'un zip : pour chaque `toc.xml` le moins profond de sa branche, (dossier dans le zip, nom du dossier
/// à créer). Un `toc.xml` à la racine du zip prend le nom `fallback`.
pub fn addon_roots(zip_bytes: &[u8], fallback: &str) -> Result<Vec<(PathBuf, String)>, String> {
    let mut a = zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| format!("Zip illisible : {e}"))?;
    let mut dirs: Vec<PathBuf> = Vec::new();
    for i in 0..a.len() {
        let e = a.by_index_raw(i).map_err(|e| e.to_string())?;
        if let Some(p) = e.enclosed_name()
            && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("toc.xml"))
        {
            dirs.push(p.parent().map(Path::to_path_buf).unwrap_or_default());
        }
    }
    dirs.sort_by_key(|d| d.components().count());
    let mut roots: Vec<PathBuf> = Vec::new();
    for d in dirs {
        if !roots.iter().any(|r| d.starts_with(r)) {
            roots.push(d);
        }
    }
    if roots.is_empty() {
        return Err("Ce zip ne contient aucun add-on WildStar (pas de toc.xml).".into());
    }
    roots
        .into_iter()
        .map(|r| {
            let name = r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| fallback.to_string());
            check_folder(&name)?;
            Ok((r, name))
        })
        .collect()
}

/// Copie le contenu du dossier `root` du zip dans `dest`.
pub fn extract_tree(zip_bytes: &[u8], root: &Path, dest: &Path) -> Result<(), String> {
    let mut a = zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| format!("Zip illisible : {e}"))?;
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for i in 0..a.len() {
        let mut e = a.by_index(i).map_err(|e| e.to_string())?;
        let Some(p) = e.enclosed_name() else { continue };
        let Ok(rel) = p.strip_prefix(root) else { continue };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(rel);
        if e.is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else if e.is_file() {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut buf = Vec::with_capacity(e.size() as usize);
            e.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            fs::write(&out, buf).map_err(|e| format!("Écriture de {} impossible : {e}", out.display()))?;
        }
    }
    Ok(())
}

/// Met le dossier `staging`, déjà prêt, à la place de l'add-on `folder` (activé, ou désactivé s'il l'était).
pub fn replace_with(settings: &Path, folder: &str, staging: &Path) -> Result<(), String> {
    let enabled = locate(settings, folder).map(|(_, e)| e).unwrap_or(true);
    let root = if enabled { enabled_root(settings) } else { disabled_root(settings) };
    let dest = root.join(folder);
    if dest.exists() {
        fs::remove_dir_all(&dest).map_err(|e| format!("Impossible de remplacer {folder} (le jeu est-il ouvert ?) : {e}"))?;
    }
    // Une copie de l'autre côté (activé/désactivé) ferait doublon.
    let other = if enabled { disabled_root(settings) } else { enabled_root(settings) }.join(folder);
    let _ = fs::remove_dir_all(other);
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    fs::rename(staging, &dest).map_err(|e| format!("Impossible d'installer {folder} : {e}"))
}

/// Installe tous les add-ons du zip. Renvoie les noms de dossier installés.
pub fn install_zip_in(settings: &Path, zip_bytes: &[u8], fallback: &str, origin: Option<&Origin>) -> Result<Vec<String>, String> {
    let roots = addon_roots(zip_bytes, fallback)?;
    let staging_root = settings.join("AddonsDownload");
    let _ = fs::remove_dir_all(&staging_root);
    let mut done = Vec::new();
    for (root, folder) in roots {
        let staging = staging_root.join(&folder);
        extract_tree(zip_bytes, &root, &staging)?;
        if let Some(o) = origin {
            fs::write(staging.join(META), serde_json::to_vec_pretty(o).unwrap()).map_err(|e| e.to_string())?;
        }
        replace_with(settings, &folder, &staging)?;
        done.push(folder);
    }
    let _ = fs::remove_dir_all(&staging_root);
    Ok(done)
}

fn zip_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Addon".into())
}

pub fn install_file(zip: &Path) -> Result<Vec<String>, String> {
    let settings = settings_dir()?;
    let len = fs::metadata(zip).map_err(|e| e.to_string())?.len();
    if len > MAX_ZIP {
        return Err("Ce zip est trop gros pour un add-on.".into());
    }
    let bytes = fs::read(zip).map_err(|e| format!("Lecture de {} impossible : {e}", zip.display()))?;
    install_zip_in(&settings, &bytes, &zip_stem(zip), None)
}

// ---------- CurseForge, via le relais ----------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CfMod {
    pub id: u64,
    pub name: String,
    pub summary: String,
    pub authors: Vec<String>,
    pub downloads: u64,
    pub logo: Option<String>,
    pub url: Option<String>,
    pub updated: Option<String>,
    pub main_file_id: u64,
    pub distribution: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CfPage {
    pub mods: Vec<CfMod>,
    #[serde(default)]
    pub index: u64,
    #[serde(default)]
    pub total: u64,
}

#[derive(Debug, Deserialize)]
struct CfFile {
    id: u64,
    file_name: String,
    size: u64,
    sha1: Option<String>,
    download_url: Option<String>,
}


fn client(timeout: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("WildStarLauncher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout))
        .build()
        .map_err(|e| e.to_string())
}

async fn relay<T: for<'de> Deserialize<'de>>(query: &[(&str, String)]) -> Result<T, String> {
    // WILDSTAR_ADDONS_RELAY : autre relais, pour les essais.
    let base = std::env::var("WILDSTAR_ADDONS_RELAY").unwrap_or_else(|_| CURSEFORGE_RELAY.to_string());
    let url = reqwest::Url::parse_with_params(&base, query).map_err(|e| e.to_string())?;
    let r = client(30)?
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Catalogue injoignable : {e}"))?;
    let status = r.status();
    let body = r.bytes().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        let msg = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
            .unwrap_or_else(|| format!("le serveur a répondu {status}"));
        return Err(format!("Catalogue CurseForge indisponible : {msg}"));
    }
    serde_json::from_slice(&body).map_err(|e| format!("Réponse du catalogue illisible : {e}"))
}

pub async fn search(q: &str, index: u64) -> Result<CfPage, String> {
    relay(&[("action", "search".into()), ("q", q.chars().take(80).collect()), ("index", index.to_string())]).await
}

/// Les add-ons CurseForge installés dont le fichier principal a changé : dossier → (id du mod, nom).
pub async fn updates() -> Result<Vec<(String, u64, String)>, String> {
    let installed: Vec<(String, Origin)> =
        list_in(&settings_dir()?).into_iter().filter_map(|a| a.origin.map(|o| (a.folder, o))).collect();
    let mut out = Vec::new();
    for batch in installed.chunks(50) {
        let ids = batch.iter().map(|(_, o)| o.curseforge_id.to_string()).collect::<Vec<_>>().join(",");
        let page: CfPage = relay(&[("action", "mods".into()), ("ids", ids)]).await?;
        for (folder, o) in batch {
            if let Some(m) = page.mods.iter().find(|m| m.id == o.curseforge_id)
                && m.main_file_id != 0
                && m.main_file_id != o.file_id
            {
                out.push((folder.clone(), m.id, m.name.clone()));
            }
        }
    }
    Ok(out)
}

fn forgecdn(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https" && u.host_str().is_some_and(|h| h == "forgecdn.net" || h.ends_with(".forgecdn.net"))
    })
}

/// Télécharge et installe le fichier principal de l'add-on CurseForge `mod_id`.
pub async fn install_curseforge(mod_id: u64) -> Result<Vec<String>, String> {
    let settings = settings_dir()?;
    let reply: serde_json::Value = relay(&[("action", "file".into()), ("mod", mod_id.to_string())]).await?;
    let mod_ = reply.get("mod").cloned().and_then(|m| serde_json::from_value::<CfMod>(m).ok());
    let file: CfFile = serde_json::from_value(reply.get("file").cloned().unwrap_or_default())
        .map_err(|e| format!("Réponse du catalogue illisible : {e}"))?;
    let name = mod_.as_ref().map(|m| m.name.clone()).unwrap_or_else(|| format!("#{mod_id}"));
    let Some(url) = file.download_url.filter(|u| !u.is_empty()) else {
        return Err(format!("L'auteur de {name} n'autorise pas son téléchargement hors du site CurseForge. Ouvrez sa page pour l'installer à la main."));
    };
    if !forgecdn(&url) {
        return Err(format!("Lien de téléchargement inattendu pour {name}."));
    }
    if file.size > MAX_ZIP {
        return Err(format!("{name} est trop gros pour un add-on."));
    }
    let r = client(300)?.get(&url).send().await.map_err(|e| format!("Téléchargement de {name} impossible : {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Téléchargement de {name} : le CDN a répondu {}", r.status()));
    }
    let bytes = r.bytes().await.map_err(|e| format!("Téléchargement de {name} interrompu : {e}"))?;
    if file.size != 0 && bytes.len() as u64 != file.size {
        return Err(format!("{name} : taille inattendue, téléchargement abandonné."));
    }
    if let Some(sha) = file.sha1.as_deref().filter(|s| !s.is_empty())
        && hex::encode(&Sha1::digest(&bytes)[..]) != sha.to_ascii_lowercase()
    {
        return Err(format!("{name} : empreinte SHA-1 différente, téléchargement abandonné."));
    }
    let origin = Origin { curseforge_id: mod_id, file_id: file.id, file_name: file.file_name.clone() };
    let fallback = mod_.map(|m| m.name).filter(|n| check_folder(n).is_ok()).unwrap_or_else(|| zip_stem(Path::new(&file.file_name)));
    install_zip_in(&settings, &bytes, &fallback, Some(&origin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_zip(files: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn temp_settings(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wildstar-launcher-addons-{name}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_toc_attributes() {
        let toc = r#"<?xml version="1.0"?><Addon Author="Ann &amp; Bob" APIVersion="16" Name="Potato UI" Description='Une "interface"'><Script Name="a.lua"/></Addon>"#;
        assert_eq!(toc_attr(toc, "Name").as_deref(), Some("Potato UI"));
        assert_eq!(toc_attr(toc, "Author").as_deref(), Some("Ann & Bob"));
        assert_eq!(toc_attr(toc, "Description").as_deref(), Some("Une \"interface\""));
        assert_eq!(toc_attr(toc, "Version"), None);
    }

    #[test]
    fn finds_addon_roots() {
        let z = make_zip(&[("A/toc.xml", "<Addon/>"), ("A/Sub/toc.xml", "<Addon/>"), ("Pack/B/toc.xml", "<Addon/>"), ("Pack/C/toc.xml", "<Addon/>")]);
        let mut names: Vec<String> = addon_roots(&z, "x").unwrap().into_iter().map(|(_, n)| n).collect();
        names.sort();
        assert_eq!(names, ["A", "B", "C"]);
        let flat = make_zip(&[("toc.xml", "<Addon/>"), ("main.lua", "")]);
        assert_eq!(addon_roots(&flat, "MonAddon").unwrap()[0].1, "MonAddon");
        assert!(addon_roots(&make_zip(&[("readme.txt", "")]), "x").is_err());
        assert!(check_folder("..").is_err() && check_folder("a/b").is_err() && check_folder("Potato UI").is_ok());
    }

    #[test]
    fn install_disable_enable_remove() {
        let s = temp_settings("cycle");
        let z = make_zip(&[("Pack/Alpha/toc.xml", r#"<Addon Name="Alpha" Author="Moi"/>"#), ("Pack/Alpha/a.lua", "x")]);
        let origin = Origin { curseforge_id: 7, file_id: 70, file_name: "alpha.zip".into() };
        assert_eq!(install_zip_in(&s, &z, "x", Some(&origin)).unwrap(), ["Alpha"]);
        let list = list_in(&s);
        assert_eq!(list.len(), 1);
        assert!(list[0].enabled && list[0].name == "Alpha" && list[0].author == "Moi");
        assert_eq!(list[0].origin.as_ref(), Some(&origin));

        set_enabled_in(&s, "Alpha", false).unwrap();
        assert!(!enabled_root(&s).join("Alpha").exists() && disabled_root(&s).join("Alpha/a.lua").is_file());
        assert!(!list_in(&s)[0].enabled);
        // Mise à jour d'un add-on désactivé : il reste désactivé.
        install_zip_in(&s, &z, "x", Some(&origin)).unwrap();
        assert!(!list_in(&s)[0].enabled && !enabled_root(&s).join("Alpha").exists());
        set_enabled_in(&s, "Alpha", true).unwrap();
        assert!(list_in(&s)[0].enabled);

        remove_in(&s, "Alpha").unwrap();
        assert!(list_in(&s).is_empty());
        assert!(remove_in(&s, "..").is_err());
        let _ = fs::remove_dir_all(&s);
    }

    #[test]
    fn only_forgecdn_downloads() {
        assert!(forgecdn("https://edge.forgecdn.net/files/1/2/a.zip"));
        assert!(forgecdn("https://mediafilez.forgecdn.net/files/1/2/a.zip"));
        assert!(!forgecdn("http://edge.forgecdn.net/files/a.zip"));
        assert!(!forgecdn("https://forgecdn.net.evil.example/a.zip"));
        assert!(!forgecdn("https://example.com/a.zip"));
    }
}
