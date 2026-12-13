#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod fieldkit;
mod install;
mod patch_index;
mod updater;
mod win;

use config::{CLIENT_BUILD, CLIENT_ZIP, CLIENT_ZIP_SIZE, Config, INSTALL_MARKER};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

/// Place prise par le client une fois extrait (un peu plus que le zip, par prudence).
const EXTRACTED_ESTIMATE: u64 = CLIENT_ZIP_SIZE + CLIENT_ZIP_SIZE / 50;

struct AppState {
    config: Mutex<Config>,
    config_path: PathBuf,
    cancel: Arc<AtomicBool>,
    busy: AtomicBool,
}

#[derive(Serialize)]
struct StateDto {
    config: Config,
    /// installed, extract_pending, download_paused, not_installed
    status: &'static str,
    busy: bool,
    build: &'static str,
    zip_total: u64,
    part_bytes: u64,
    free_bytes: Option<u64>,
    needed_bytes: u64,
    game_args: String,
    /// Le Bezgelor Field Kit est dans le dossier Addons du jeu.
    field_kit_installed: bool,
}

fn client_present(dir: &Path) -> bool {
    dir.join("Client64").join("WildStar64.exe").is_file() && dir.join("Patch").join("Patch.index").is_file()
}

fn snapshot(state: &AppState) -> StateDto {
    let config = state.config.lock().unwrap().clone();
    let dir = &config.install_dir;
    let zip = dir.join(CLIENT_ZIP);
    let part = install::part_path(&zip);
    let zip_done = std::fs::metadata(&zip).is_ok_and(|m| m.len() == CLIENT_ZIP_SIZE);
    let part_on_disk = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let part_bytes = if zip_done { 0 } else { install::downloaded_bytes(&zip) };
    let marker = dir.join(INSTALL_MARKER).is_file();
    // Un client sans marqueur (installé à la main ou par NCSOFT) compte comme installé s'il n'y a pas
    // de téléchargement en cours à côté.
    let status = if client_present(dir) && (marker || (!zip_done && part_on_disk == 0)) {
        "installed"
    } else if zip_done {
        "extract_pending"
    } else if part_on_disk > 0 {
        "download_paused"
    } else {
        "not_installed"
    };
    let needed_bytes = match status {
        "installed" => 0,
        "extract_pending" => EXTRACTED_ESTIMATE,
        // Le .part est créé d'emblée à sa taille finale : seule la place pas encore réservée compte.
        _ => CLIENT_ZIP_SIZE - part_on_disk.min(CLIENT_ZIP_SIZE) + EXTRACTED_ESTIMATE,
    };
    StateDto {
        game_args: config.game_args(),
        field_kit_installed: fieldkit::wildstar_settings_dir().is_some_and(|d| fieldkit::is_installed(&d)),
        free_bytes: win::free_space(dir),
        config,
        status,
        busy: state.busy.load(Ordering::SeqCst),
        build: CLIENT_BUILD,
        zip_total: CLIENT_ZIP_SIZE,
        part_bytes,
        needed_bytes,
    }
}

#[tauri::command]
fn get_state(state: State<'_, AppState>) -> StateDto {
    snapshot(&state)
}

#[tauri::command]
fn save_config(state: State<'_, AppState>, mut config: Config) -> Result<StateDto, String> {
    if state.busy.load(Ordering::SeqCst) {
        let current = state.config.lock().unwrap().install_dir.clone();
        if current != config.install_dir {
            return Err("Impossible de changer de dossier pendant une installation.".into());
        }
    }
    config.sanitize();
    config.save(&state.config_path)?;
    *state.config.lock().unwrap() = config;
    Ok(snapshot(&state))
}

#[tauri::command]
async fn choose_folder(app: AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Dossier d'installation de WildStar")
        .pick_folder(move |p| {
            let _ = tx.send(p.and_then(|p| p.into_path().ok()));
        });
    rx.await.ok().flatten().map(|p| p.display().to_string())
}

#[derive(Clone, Serialize)]
struct Finished {
    ok: bool,
    message: String,
}

#[tauri::command]
fn install(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if state.busy.swap(true, Ordering::SeqCst) {
        return Err("Une installation est déjà en cours.".into());
    }
    let snap = snapshot(&state);
    if let Some(free) = snap.free_bytes
        && free < snap.needed_bytes
    {
        state.busy.store(false, Ordering::SeqCst);
        return Err(format!(
            "Pas assez de place sur le disque : il faut {:.1} Go libres, il y en a {:.1}.",
            snap.needed_bytes as f64 / 1e9,
            free as f64 / 1e9
        ));
    }
    state.cancel.store(false, Ordering::SeqCst);
    let cancel = state.cancel.clone();
    let config = snap.config;
    tauri::async_runtime::spawn(async move {
        let result = run_install(&app, &config, cancel).await;
        app.state::<AppState>().busy.store(false, Ordering::SeqCst);
        let finished = match result {
            Ok(msg) => Finished { ok: true, message: msg },
            Err(e) => Finished { ok: false, message: e },
        };
        let _ = app.emit("install-finished", finished);
    });
    Ok(())
}

async fn run_install(app: &AppHandle, config: &Config, cancel: Arc<AtomicBool>) -> Result<String, String> {
    let dir = config.install_dir.clone();
    let zip = dir.join(CLIENT_ZIP);
    let emitter = app.clone();
    let report: Arc<dyn Fn(install::Progress) + Send + Sync> = Arc::new(move |p| {
        let _ = emitter.emit("progress", p);
    });

    install::download(&zip, config.connections as usize, cancel.clone(), report.clone()).await?;

    {
        let (zip, dir, cancel, report) = (zip.clone(), dir.clone(), cancel.clone(), report.clone());
        tauri::async_runtime::spawn_blocking(move || install::extract(&zip, &dir, &cancel, &*report))
            .await
            .map_err(|e| e.to_string())??;
    }
    if config.delete_zip {
        let _ = std::fs::remove_file(&zip);
    }

    report(install::Progress {
        phase: "repair",
        done: 0,
        total: 0,
        rate: 0.0,
        message: "Remise des dates des fichiers de Patch".into(),
    });
    let rep = tauri::async_runtime::spawn_blocking(move || patch_index::repair(&dir))
        .await
        .map_err(|e| e.to_string())??;
    if !rep.denied.is_empty() {
        return Err(denied_message(rep.denied.len()));
    }
    Ok(format!("WildStar {CLIENT_BUILD} est installé."))
}

fn denied_message(n: usize) -> String {
    format!(
        "{n} date(s) de fichier dans Patch n'ont pas pu être remises (accès refusé) : le jeu ouvrirait l'ancien patcher. \
         Lancez le launcher une fois en administrateur, ou installez le client hors de Program Files."
    )
}

#[tauri::command]
fn cancel_install(state: State<'_, AppState>) {
    state.cancel.store(true, Ordering::SeqCst);
}

#[derive(Serialize)]
struct PlayResult {
    notes: Vec<String>,
}

#[tauri::command]
async fn play(app: AppHandle) -> Result<PlayResult, String> {
    let state = app.state::<AppState>();
    if state.busy.load(Ordering::SeqCst) {
        return Err("Attendez la fin de l'installation.".into());
    }
    let config = state.config.lock().unwrap().clone();
    let dir = config.install_dir.clone();
    let exe = dir.join("Client64").join("WildStar64.exe");
    if !exe.is_file() {
        return Err(format!("WildStar64.exe est introuvable dans {}. Installez le client ou choisissez son dossier dans les réglages.", exe.parent().unwrap().display()));
    }
    let rep = tauri::async_runtime::spawn_blocking(move || patch_index::repair(&dir))
        .await
        .map_err(|e| e.to_string())??;
    if !rep.denied.is_empty() {
        return Err(denied_message(rep.denied.len()));
    }
    let mut notes = Vec::new();
    if rep.unreadable {
        notes.push("Patch\\Patch.index n'a pas été compris : les dates n'ont pas été vérifiées.".into());
    }
    for name in &rep.mismatched {
        notes.push(format!("Patch\\{name} n'est pas le fichier que liste Patch.index : réinstallez le client si le patcher s'ouvre."));
    }
    if !rep.fixed.is_empty() {
        notes.push(format!("{} date(s) de fichier remise(s) dans Patch.", rep.fixed.len()));
    }
    // Le Field Kit ne bloque jamais le lancement : un problème devient une simple note.
    match fieldkit::sync(config.field_kit).await {
        Ok(Some(msg)) => notes.push(msg),
        Ok(None) => {}
        Err(e) => notes.push(e),
    }
    win::launch_raw(&exe, &config.game_args())?;
    if config.close_on_launch {
        app.exit(0);
    } else if let Some(w) = app.get_webview_window("main") {
        let _ = w.minimize();
    }
    Ok(PlayResult { notes })
}

#[tauri::command]
fn open_install_dir(state: State<'_, AppState>) -> Result<(), String> {
    let dir = state.config.lock().unwrap().install_dir.clone();
    let target = if dir.exists() { dir } else { dir.parent().map(Path::to_path_buf).unwrap_or(dir) };
    updater::open_url(&target.to_string_lossy())
}

/// Applique tout de suite le réglage du Field Kit (après l'enregistrement des réglages).
#[tauri::command]
async fn sync_field_kit(app: AppHandle) -> Result<Option<String>, String> {
    let enabled = app.state::<AppState>().config.lock().unwrap().field_kit;
    fieldkit::sync(enabled).await
}

#[tauri::command]
async fn check_update() -> Result<updater::UpdateInfo, String> {
    updater::check().await
}

/// Télécharge et installe la dernière version, puis ferme le launcher (la nouvelle version démarre).
#[tauri::command]
async fn apply_update(app: AppHandle) -> Result<(), String> {
    if app.state::<AppState>().busy.load(Ordering::SeqCst) {
        return Err("Attendez la fin de l'installation du client avant de mettre le launcher à jour.".into());
    }
    let emitter = app.clone();
    let progress = move |p: updater::UpdateProgress| {
        let _ = emitter.emit("update-progress", p);
    };
    match updater::apply(&progress).await? {
        updater::Applied::Restart => app.exit(0),
        updater::Applied::OpenedPage => {}
    }
    Ok(())
}

fn main() {
    updater::cleanup();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let config_path = app.path().app_config_dir()?.join("config.json");
            let config = Config::load(&config_path);
            app.manage(AppState {
                config: Mutex::new(config),
                config_path,
                cancel: Arc::new(AtomicBool::new(false)),
                busy: AtomicBool::new(false),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            save_config,
            choose_folder,
            install,
            cancel_install,
            play,
            open_install_dir,
            check_update,
            sync_field_kit,
            apply_update
        ])
        .run(tauri::generate_context!())
        .expect("erreur au démarrage du launcher");
}
