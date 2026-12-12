//! Mise à jour du launcher depuis les Releases GitHub du dépôt.
//!
//! Au démarrage, le launcher lit la dernière Release (`/releases/latest`). Si sa version est plus récente :
//! - Windows, exécutable portable : le nouvel exe est téléchargé, l'exe en cours est renommé en `.old`
//!   (Windows autorise le renommage d'un exe lancé), le nouveau prend sa place, puis il est relancé ;
//! - Windows installé (NSIS ou MSI) : l'installeur de la nouvelle version est téléchargé puis lancé ;
//! - Linux en AppImage : le fichier AppImage est remplacé puis relancé ;
//! - ailleurs (deb, rpm, macOS) : la page de la Release est ouverte.
//!
//! Chaque fichier téléchargé est vérifié avec l'empreinte SHA-256 que GitHub publie pour lui.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

const REPO: &str = "Tealwen/wildstar-launcher";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    /// « sha256:… », fourni par GitHub.
    digest: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub available: bool,
    /// Le launcher sait se mettre à jour tout seul ; sinon il ouvre la page de la Release.
    pub automatic: bool,
    pub notes: String,
    pub url: String,
}

#[derive(Serialize, Clone)]
pub struct UpdateProgress {
    pub done: u64,
    pub total: u64,
}

/// Comment ce launcher a été installé.
enum Kind {
    Portable,
    Nsis,
    Msi,
    AppImage(PathBuf),
    Other,
}

fn kind() -> Kind {
    if let Some(p) = std::env::var_os("APPIMAGE") {
        return Kind::AppImage(PathBuf::from(p));
    }
    if !cfg!(windows) {
        return Kind::Other;
    }
    let Ok(exe) = std::env::current_exe() else { return Kind::Other };
    let Some(dir) = exe.parent() else { return Kind::Other };
    if dir.join("uninstall.exe").is_file() {
        return Kind::Nsis;
    }
    // Un dossier où l'on peut écrire : exécutable portable. Sinon, installé par le MSI dans Program Files.
    let probe = dir.join(".wildstar-launcher-write-test");
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Kind::Portable
        }
        Err(_) => Kind::Msi,
    }
}

fn asset_for(kind: &Kind, assets: &[Asset]) -> Option<Asset> {
    let pick = |f: &dyn Fn(&str) -> bool| assets.iter().find(|a| f(&a.name)).cloned();
    match kind {
        Kind::Portable => pick(&|n| n.ends_with("portable-x64.exe")),
        Kind::Nsis => pick(&|n| n.ends_with("_x64-setup.exe")),
        Kind::Msi => pick(&|n| n.ends_with(".msi")),
        Kind::AppImage(_) => pick(&|n| n.ends_with(".AppImage")),
        Kind::Other => None,
    }
}

/// « v1.2.3 » → (1, 2, 3). Une partie non numérique compte pour 0.
fn parse_version(v: &str) -> (u64, u64, u64) {
    let mut it = v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map(|p| p.parse().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("WildStarLauncher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())
}

async fn latest_release() -> Result<Release, String> {
    let r = client()?
        .get(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("GitHub injoignable : {e}"))?;
    if !r.status().is_success() {
        return Err(format!("GitHub a répondu {}", r.status()));
    }
    let body = r.bytes().await.map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| format!("Réponse de GitHub illisible : {e}"))
}

pub async fn check() -> Result<UpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let rel = latest_release().await?;
    let latest = rel.tag_name.trim_start_matches(['v', 'V']).to_string();
    let available = !rel.draft && !rel.prerelease && parse_version(&latest) > parse_version(&current);
    let automatic = asset_for(&kind(), &rel.assets).is_some_and(|a| a.digest.is_some());
    Ok(UpdateInfo { current, latest, available, automatic, notes: rel.body, url: rel.html_url })
}

/// Supprime l'ancien exécutable laissé par une mise à jour précédente.
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(with_suffix(&exe, ".old"));
    }
}

fn with_suffix(p: &Path, s: &str) -> PathBuf {
    let mut o = p.as_os_str().to_owned();
    o.push(s);
    PathBuf::from(o)
}

async fn download(asset: &Asset, dest: &Path, progress: &(dyn Fn(UpdateProgress) + Sync)) -> Result<(), String> {
    let want = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .ok_or("GitHub ne donne pas d'empreinte pour ce fichier : mise à jour refusée.")?
        .to_ascii_lowercase();
    let r = client()?.get(&asset.browser_download_url).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("Téléchargement de la mise à jour : HTTP {}", r.status()));
    }
    let mut f = tokio::fs::File::create(dest).await.map_err(|e| format!("Impossible d'écrire {} : {e}", dest.display()))?;
    let mut h = Sha256::new();
    let mut done = 0u64;
    let mut stream = r.bytes_stream();
    let mut last = std::time::Instant::now();
    while let Some(piece) = stream.next().await {
        let piece = piece.map_err(|e| e.to_string())?;
        tokio::io::AsyncWriteExt::write_all(&mut f, &piece).await.map_err(|e| e.to_string())?;
        h.update(&piece);
        done += piece.len() as u64;
        if last.elapsed() > Duration::from_millis(150) {
            last = std::time::Instant::now();
            progress(UpdateProgress { done, total: asset.size });
        }
    }
    tokio::io::AsyncWriteExt::flush(&mut f).await.map_err(|e| e.to_string())?;
    drop(f);
    if hex::encode(&h.finalize()[..]) != want {
        let _ = std::fs::remove_file(dest);
        return Err("La mise à jour téléchargée ne correspond pas à l'empreinte publiée par GitHub : elle a été supprimée.".into());
    }
    progress(UpdateProgress { done: asset.size, total: asset.size });
    Ok(())
}

/// Ce qu'il reste à faire une fois la mise à jour téléchargée : l'appelant quitte le launcher ensuite.
pub enum Applied {
    /// Le launcher doit se fermer (nouvelle version ou installeur lancé).
    Restart,
    /// Pas de mise à jour automatique : la page de la Release a été ouverte.
    OpenedPage,
}

pub fn open_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    let mut c = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut c = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut c = std::process::Command::new("xdg-open");
    c.arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

pub async fn apply(progress: &(dyn Fn(UpdateProgress) + Sync)) -> Result<Applied, String> {
    let rel = latest_release().await?;
    let kind = kind();
    let Some(asset) = asset_for(&kind, &rel.assets).filter(|a| a.digest.is_some()) else {
        open_url(&rel.html_url)?;
        return Ok(Applied::OpenedPage);
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    match kind {
        Kind::Portable => {
            let new = with_suffix(&exe, ".new");
            download(&asset, &new, progress).await?;
            let old = with_suffix(&exe, ".old");
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&exe, &old).map_err(|e| format!("Remplacement impossible : {e}"))?;
            if let Err(e) = std::fs::rename(&new, &exe) {
                let _ = std::fs::rename(&old, &exe);
                return Err(format!("Remplacement impossible : {e}"));
            }
            std::process::Command::new(&exe).spawn().map_err(|e| e.to_string())?;
        }
        Kind::AppImage(path) => {
            let new = with_suffix(&path, ".new");
            download(&asset, &new, progress).await?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755));
            }
            std::fs::rename(&new, &path).map_err(|e| format!("Remplacement impossible : {e}"))?;
            std::process::Command::new(&path).spawn().map_err(|e| e.to_string())?;
        }
        Kind::Nsis | Kind::Msi => {
            let dest = std::env::temp_dir().join(&asset.name);
            download(&asset, &dest, progress).await?;
            if matches!(kind, Kind::Msi) {
                std::process::Command::new("msiexec").arg("/i").arg(&dest).spawn()
            } else {
                std::process::Command::new(&dest).spawn()
            }
            .map_err(|e| format!("L'installeur n'a pas pu être lancé : {e}"))?;
        }
        Kind::Other => unreachable!("aucun fichier choisi pour ce cas"),
    }
    Ok(Applied::Restart)
}

#[cfg(test)]
mod tests {
    use super::parse_version;

    #[test]
    fn versions() {
        assert!(parse_version("v0.3.0") > parse_version("0.2.9"));
        assert!(parse_version("0.10.0") > parse_version("0.9.1"));
        assert_eq!(parse_version("v1.2.3"), (1, 2, 3));
        assert_eq!(parse_version("1.2"), (1, 2, 0));
    }

    /// Réseau réel : lit la dernière Release du dépôt.
    #[test]
    #[ignore]
    fn reads_latest_release() {
        let info = tauri::async_runtime::block_on(super::check()).unwrap();
        println!("actuelle {} dernière {} disponible {} auto {}", info.current, info.latest, info.available, info.automatic);
        assert!(!info.latest.is_empty());
    }
}
