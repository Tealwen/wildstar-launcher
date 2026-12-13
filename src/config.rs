//! Réglages du launcher, enregistrés en JSON dans le dossier de configuration de l'application.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Le client que le launcher installe : WildStar build 16042, archivé sur Internet Archive.
pub const CLIENT_BUILD: &str = "16042";
/// Sources du zip, dans l'ordre d'essai : (nom affiché, URL). Toutes servent le même fichier ; le SHA-1 est
/// contrôlé à la fin, quelle que soit la source. Internet Archive bride chaque adresse IP à quelques Mo/s
/// après une rafale : il ne sert qu'en secours.
pub const CLIENT_SOURCES: &[(&str, &str)] = &[
    ("le serveur Phynaria", "https://launcher.phynaria.fr:8443/PhynariaLauncherV2/files/game/WildStar-16042.zip"),
    ("Internet Archive", "https://archive.org/download/wildstar_client/WildStar-16042.zip"),
];
pub const CLIENT_ZIP: &str = "WildStar-16042.zip";
/// Taille et SHA-1 publiés par Internet Archive (https://archive.org/metadata/wildstar_client).
pub const CLIENT_ZIP_SIZE: u64 = 17_045_305_451;
pub const CLIENT_ZIP_SHA1: &str = "4cee12ce3521e4cd755a0b729435043a0abcb182";
/// Fichier écrit à la racine du client quand l'extraction est allée au bout.
pub const INSTALL_MARKER: &str = ".wildstar-launcher";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Dossier du client : celui qui contient Client64 et Patch.
    pub install_dir: PathBuf,
    /// Adresse du serveur (auth, authNc et patcher).
    pub server: String,
    /// Langue du jeu : fr, en ou de.
    pub lang: String,
    pub realm_data_center_id: u32,
    /// Supprimer le zip une fois le client extrait (17 Go).
    pub delete_zip: bool,
    /// Fermer le launcher quand le jeu démarre.
    pub close_on_launch: bool,
    /// Connexions simultanées pour le téléchargement (1 à 16).
    pub connections: u32,
    /// Installer et tenir à jour le Bezgelor Field Kit (add-on du jeu).
    pub field_kit: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            install_dir: default_install_dir(),
            server: "bezgelor.com".into(),
            lang: "fr".into(),
            realm_data_center_id: 9,
            delete_zip: true,
            close_on_launch: false,
            connections: 8,
            field_kit: true,
        }
    }
}

impl Config {
    /// La ligne de commande entière passée à WildStar64.exe : elle doit commencer par /auth.
    pub fn game_args(&self) -> String {
        let s = &self.server;
        format!(
            "/auth {s} /authNc {s} /lang {} /patcher {s} /SettingsKey WildStar /realmDataCenterId {}",
            self.lang, self.realm_data_center_id
        )
    }

    pub fn sanitize(&mut self) {
        self.server = self.server.trim().to_string();
        if self.server.is_empty() || self.server.contains(char::is_whitespace) {
            self.server = "bezgelor.com".into();
        }
        if !matches!(self.lang.as_str(), "fr" | "en" | "de") {
            self.lang = "fr".into();
        }
        self.connections = self.connections.clamp(1, 16);
        if self.install_dir.as_os_str().is_empty() {
            self.install_dir = default_install_dir();
        }
    }

    pub fn load(path: &Path) -> Self {
        let mut c: Config = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        c.sanitize();
        c
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, s).map_err(|e| e.to_string())
    }
}

/// Un client NCSOFT déjà installé est repris tel quel ; sinon le client va dans Jeux\WildStar du profil,
/// hors de Program Files, pour que le launcher puisse remettre les dates des fichiers de Patch.
fn default_install_dir() -> PathBuf {
    let ncsoft = PathBuf::from(r"C:\Program Files (x86)\NCSOFT\WildStar");
    if ncsoft.join("Client64").join("WildStar64.exe").is_file() {
        return ncsoft;
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Games").join("WildStar")
}
