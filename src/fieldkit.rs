//! Bezgelor Field Kit : add-on de Bezgelor pour signaler un problème depuis le jeu (https://bezgelor.com/help/field-kit).
//!
//! Il s'installe dans `%APPDATA%\NCSOFT\WildStar\Addons\BezgelorFieldKit` (dossier avec un `toc.xml`) ; le jeu
//! charge tout seul les add-ons de ce dossier.
//! - Activé : à chaque lancement du jeu, le zip publié par Bezgelor (~120 Ko) est téléchargé ; s'il diffère de la
//!   version installée (SHA-256), l'add-on est remplacé. Sans réseau, la version installée est gardée.
//! - Désactivé : l'add-on est sorti du dossier Addons (déplacé dans `BezgelorFieldKit.disabled`, à côté), sans
//!   être supprimé, pour que le jeu ne le charge plus.

use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const FIELD_KIT_URL: &str = "https://bezgelor.com/downloads/field-kit.zip";
const ADDON: &str = "BezgelorFieldKit";
/// Empreinte du zip installé, écrite dans le dossier de l'add-on.
const STAMP: &str = ".wildstar-launcher-sha256";

/// Dossier des réglages de WildStar (Windows) : celui qui contient Addons.
pub fn wildstar_settings_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("NCSOFT").join("WildStar"))
    } else {
        None
    }
}

fn addon_dir(settings: &Path) -> PathBuf {
    settings.join("Addons").join(ADDON)
}

fn disabled_dir(settings: &Path) -> PathBuf {
    settings.join(format!("{ADDON}.disabled"))
}

pub fn is_installed(settings: &Path) -> bool {
    addon_dir(settings).join("toc.xml").is_file()
}

async fn fetch() -> Result<Vec<u8>, String> {
    let r = reqwest::Client::builder()
        .user_agent(concat!("WildStarLauncher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?
        .get(FIELD_KIT_URL)
        .send()
        .await
        .map_err(|e| format!("bezgelor.com injoignable : {e}"))?;
    if !r.status().is_success() {
        return Err(format!("bezgelor.com a répondu {}", r.status()));
    }
    Ok(r.bytes().await.map_err(|e| e.to_string())?.to_vec())
}

/// Extrait l'add-on du zip dans `dest` : le dossier qui contient `toc.xml` devient `dest`, quel que soit le
/// niveau où il se trouve dans le zip (BezgelorFieldKit/, BezgelorFieldKit/BezgelorFieldKit/…).
fn extract_addon(zip_bytes: &[u8], dest: &Path) -> Result<(), String> {
    let mut a = zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| format!("Zip du Field Kit illisible : {e}"))?;
    let mut root: Option<PathBuf> = None;
    for i in 0..a.len() {
        let e = a.by_index_raw(i).map_err(|e| e.to_string())?;
        if let Some(p) = e.enclosed_name()
            && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("toc.xml"))
        {
            let parent = p.parent().map(Path::to_path_buf).unwrap_or_default();
            // Le toc.xml le moins profond est celui de l'add-on.
            if root.as_ref().is_none_or(|r| parent.components().count() < r.components().count()) {
                root = Some(parent);
            }
        }
    }
    let root = root.ok_or("Le zip du Field Kit ne contient pas de toc.xml.")?;
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for i in 0..a.len() {
        let mut e = a.by_index(i).map_err(|e| e.to_string())?;
        let Some(p) = e.enclosed_name() else { continue };
        let Ok(rel) = p.strip_prefix(&root) else { continue };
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
    if !dest.join("toc.xml").is_file() {
        return Err("Le Field Kit extrait n'a pas de toc.xml.".into());
    }
    Ok(())
}

/// Installe (ou remplace) l'add-on à partir du zip donné. Renvoie vrai si quelque chose a changé.
fn install_from(settings: &Path, zip_bytes: &[u8]) -> Result<bool, String> {
    let sha = hex::encode(&Sha256::digest(zip_bytes)[..]);
    let dir = addon_dir(settings);
    if is_installed(settings) && fs::read_to_string(dir.join(STAMP)).is_ok_and(|s| s.trim() == sha) {
        return Ok(false);
    }
    let addons = settings.join("Addons");
    let staging = addons.join(format!("{ADDON}.new"));
    let _ = fs::remove_dir_all(&staging);
    extract_addon(zip_bytes, &staging)?;
    fs::write(staging.join(STAMP), &sha).map_err(|e| e.to_string())?;
    // On remplace seulement l'add-on lui-même, une fois la nouvelle version prête.
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("Impossible de remplacer l'ancien Field Kit : {e}"))?;
    }
    fs::rename(&staging, &dir).map_err(|e| format!("Impossible d'installer le Field Kit : {e}"))?;
    let _ = fs::remove_dir_all(disabled_dir(settings));
    Ok(true)
}

/// Sort l'add-on du dossier Addons. Renvoie vrai s'il y était.
fn disable_in(settings: &Path) -> Result<bool, String> {
    let dir = addon_dir(settings);
    if !dir.exists() {
        return Ok(false);
    }
    let parked = disabled_dir(settings);
    let _ = fs::remove_dir_all(&parked);
    fs::rename(&dir, &parked).map_err(|e| format!("Impossible de désactiver le Field Kit : {e}"))?;
    Ok(true)
}

/// Met l'add-on dans l'état voulu. Renvoie une phrase pour l'utilisateur quand quelque chose a changé.
pub async fn sync(enabled: bool) -> Result<Option<String>, String> {
    let Some(settings) = wildstar_settings_dir() else {
        return Ok(None);
    };
    sync_in(&settings, enabled).await
}

async fn sync_in(settings: &Path, enabled: bool) -> Result<Option<String>, String> {
    if !enabled {
        return Ok(disable_in(settings)?.then(|| "Bezgelor Field Kit désactivé.".to_string()));
    }
    let was_installed = is_installed(settings);
    let zip = match fetch().await {
        Ok(z) => z,
        // Sans réseau, on garde la version installée ; sinon on remet celle qui avait été désactivée.
        Err(e) if was_installed => return Ok(Some(format!("Field Kit non mis à jour ({e}) : la version installée est gardée."))),
        Err(e) => {
            let parked = disabled_dir(settings);
            if parked.join("toc.xml").is_file() {
                fs::create_dir_all(settings.join("Addons")).map_err(|e| e.to_string())?;
                fs::rename(&parked, addon_dir(settings)).map_err(|e| e.to_string())?;
                return Ok(Some("Bezgelor Field Kit réactivé (version précédente, bezgelor.com injoignable).".into()));
            }
            return Err(format!("Le Field Kit n'a pas pu être téléchargé : {e}"));
        }
    };
    let changed = install_from(settings, &zip)?;
    Ok(changed.then(|| if was_installed { "Bezgelor Field Kit mis à jour." } else { "Bezgelor Field Kit installé." }.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_settings(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wildstar-launcher-fk-{name}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Réseau réel (bezgelor.com), dans un faux dossier de réglages : jamais dans le vrai %APPDATA%.
    #[test]
    #[ignore]
    fn enable_update_disable_reenable() {
        let s = temp_settings("cycle");
        let rt = |f| tauri::async_runtime::block_on(f);
        assert_eq!(rt(sync_in(&s, true)).unwrap().as_deref(), Some("Bezgelor Field Kit installé."));
        assert!(addon_dir(&s).join("toc.xml").is_file());
        assert!(addon_dir(&s).join("FieldKit.lua").is_file());
        // Même version : rien à faire.
        assert_eq!(rt(sync_in(&s, true)).unwrap(), None);
        // Désactivé : sorti de Addons, pas supprimé.
        assert_eq!(rt(sync_in(&s, false)).unwrap().as_deref(), Some("Bezgelor Field Kit désactivé."));
        assert!(!addon_dir(&s).exists());
        assert!(disabled_dir(&s).join("toc.xml").is_file());
        assert_eq!(rt(sync_in(&s, false)).unwrap(), None);
        // Réactivé : réinstallé, l'ancienne copie mise de côté disparaît.
        assert_eq!(rt(sync_in(&s, true)).unwrap().as_deref(), Some("Bezgelor Field Kit installé."));
        assert!(is_installed(&s) && !disabled_dir(&s).exists());
        let _ = fs::remove_dir_all(&s);
    }

    #[test]
    #[cfg(windows)] // le zip de test est fait par PowerShell
    fn nested_folder_is_flattened() {
        // Zip fait à la main : BezgelorFieldKit/BezgelorFieldKit/toc.xml.
        let s = temp_settings("nested");
        let src = s.join("src").join(ADDON).join(ADDON);
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("toc.xml"), "<Addon/>").unwrap();
        fs::write(src.join("a.lua"), "x").unwrap();
        let zip = s.join("k.zip");
        let ok = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &format!("Compress-Archive -Path '{}' -DestinationPath '{}'", s.join("src").join(ADDON).display(), zip.display())])
            .status()
            .unwrap();
        assert!(ok.success());
        let changed = install_from(&s, &fs::read(&zip).unwrap()).unwrap();
        assert!(changed);
        assert!(addon_dir(&s).join("toc.xml").is_file());
        assert!(addon_dir(&s).join("a.lua").is_file());
        let _ = fs::remove_dir_all(&s);
    }
}
