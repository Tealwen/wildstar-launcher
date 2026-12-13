//! Bezgelor Field Kit : add-on de Bezgelor pour signaler un problème depuis le jeu (https://bezgelor.com/help/field-kit).
//!
//! Il s'installe dans `%APPDATA%\NCSOFT\WildStar\Addons\BezgelorFieldKit` (dossier avec un `toc.xml`) ; le jeu
//! charge tout seul les add-ons de ce dossier.
//! - Activé : à chaque lancement du jeu, le zip publié par Bezgelor (~120 Ko) est téléchargé ; s'il diffère de la
//!   version installée (SHA-256), l'add-on est remplacé. Sans réseau, la version installée est gardée.
//! - Désactivé : l'add-on est rangé dans `AddonsDisabled`, comme tout add-on désactivé depuis l'onglet Add-ons,
//!   sans être supprimé ; le jeu ne le charge plus.

use crate::addons;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const FIELD_KIT_URL: &str = "https://bezgelor.com/downloads/field-kit.zip";
pub const ADDON: &str = "BezgelorFieldKit";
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
    addons::enabled_root(settings).join(ADDON)
}

fn disabled_dir(settings: &Path) -> PathBuf {
    addons::disabled_root(settings).join(ADDON)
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

/// Installe (ou remplace) l'add-on à partir du zip donné, toujours activé. Renvoie vrai si quelque chose a changé.
fn install_from(settings: &Path, zip_bytes: &[u8]) -> Result<bool, String> {
    let sha = hex::encode(&Sha256::digest(zip_bytes)[..]);
    if is_installed(settings) && fs::read_to_string(addon_dir(settings).join(STAMP)).is_ok_and(|s| s.trim() == sha) {
        return Ok(false);
    }
    // Le dossier qui contient le toc.xml le moins profond est l'add-on, à quelque niveau qu'il soit dans le zip.
    let roots = addons::addon_roots(zip_bytes, ADDON)?;
    let root = roots.iter().find(|(_, n)| n.eq_ignore_ascii_case(ADDON)).or(roots.first()).unwrap().0.clone();
    let staging = settings.join("AddonsDownload").join(ADDON);
    let _ = fs::remove_dir_all(&staging);
    addons::extract_tree(zip_bytes, &root, &staging)?;
    if !staging.join("toc.xml").is_file() {
        return Err("Le Field Kit extrait n'a pas de toc.xml.".into());
    }
    fs::write(staging.join(STAMP), &sha).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(disabled_dir(settings));
    addons::replace_with(settings, ADDON, &staging)?;
    let _ = fs::remove_dir_all(settings.join("AddonsDownload"));
    Ok(true)
}

/// Range l'add-on dans AddonsDisabled. Renvoie vrai s'il était actif.
fn disable_in(settings: &Path) -> Result<bool, String> {
    if !addon_dir(settings).exists() {
        return Ok(false);
    }
    addons::set_enabled_in(settings, ADDON, false)?;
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
            if disabled_dir(settings).join("toc.xml").is_file() {
                addons::set_enabled_in(settings, ADDON, true)?;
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
        // Désactivé : rangé dans AddonsDisabled, pas supprimé.
        assert_eq!(rt(sync_in(&s, false)).unwrap().as_deref(), Some("Bezgelor Field Kit désactivé."));
        assert!(!addon_dir(&s).exists());
        assert!(disabled_dir(&s).join("toc.xml").is_file());
        assert_eq!(rt(sync_in(&s, false)).unwrap(), None);
        // Réactivé : réinstallé, la copie désactivée disparaît.
        assert_eq!(rt(sync_in(&s, true)).unwrap().as_deref(), Some("Bezgelor Field Kit installé."));
        assert!(is_installed(&s) && !disabled_dir(&s).exists());
        let _ = fs::remove_dir_all(&s);
    }

    #[test]
    fn nested_folder_is_flattened() {
        use std::io::Write;
        let s = temp_settings("nested");
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in [("BezgelorFieldKit/BezgelorFieldKit/toc.xml", "<Addon/>"), ("BezgelorFieldKit/BezgelorFieldKit/a.lua", "x")] {
            w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        let zip = w.finish().unwrap().into_inner();
        assert!(install_from(&s, &zip).unwrap());
        assert!(addon_dir(&s).join("toc.xml").is_file());
        assert!(addon_dir(&s).join("a.lua").is_file());
        assert!(!install_from(&s, &zip).unwrap());
        let _ = fs::remove_dir_all(&s);
    }
}
