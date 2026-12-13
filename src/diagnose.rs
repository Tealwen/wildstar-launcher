//! « Vérifier et réparer » : les causes courantes d'un client qui ne démarre pas.
//!
//! Idée et liste des vérifications reprises du script WildStar-Fix.ps1 d'un joueur de Bezgelor. Seules
//! deux choses sont modifiées : les dates des fichiers (quand taille et SHA-1 correspondent aux listes du
//! client) et la marque « téléchargé depuis Internet » des .exe et .dll de Client64. Tout le reste est
//! seulement signalé.

use crate::config::{Config, CLIENT_BUILD};
use crate::patch_index;
use serde::Serialize;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Ports du serveur Bezgelor : (rôle, port).
const PORTS: &[(&str, u16)] = &[("Connexion", 6600), ("Royaume", 23115), ("Monde", 24000)];
const RECENT: Duration = Duration::from_secs(14 * 24 * 3600);

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Info,
    Warn,
    Fail,
}

#[derive(Serialize, Debug)]
pub struct Check {
    pub level: Level,
    pub title: String,
    pub detail: String,
    /// Ce que le joueur peut faire.
    pub todo: Option<String>,
}

#[derive(Serialize)]
pub struct Diagnosis {
    pub checks: Vec<Check>,
    /// Le rapport en texte, à copier sur Discord.
    pub text: String,
}

fn check(level: Level, title: impl Into<String>, detail: impl Into<String>, todo: Option<&str>) -> Check {
    Check { level, title: title.into(), detail: detail.into(), todo: todo.map(str::to_string) }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

/// Lance toutes les vérifications. Bloquant (lecture de fichiers, réseau) : à appeler hors du fil de l'interface.
pub fn run(config: &Config, version: &str) -> Diagnosis {
    let dir = &config.install_dir;
    let mut checks = Vec::new();

    // Le serveur se teste en parallèle du reste.
    let server = config.server.clone();
    let net = std::thread::spawn(move || server_checks(&server));

    let exe = dir.join("Client64").join("WildStar64.exe");
    if exe.is_file() {
        client_checks(dir, &mut checks);
        for (list, critical) in [(&patch_index::PATCH, true), (&patch_index::CLIENT64, false), (&patch_index::CLIENT, false)] {
            dates_check(dir, list, critical, &mut checks);
        }
        #[cfg(windows)]
        unblock_check(dir, &mut checks);
    } else {
        checks.push(check(
            Level::Fail,
            "Client",
            format!("pas de Client64\\WildStar64.exe dans {}", dir.display()),
            Some("installez le client, ou choisissez dans les réglages le dossier qui contient Client64 et Patch"),
        ));
    }
    disk_check(dir, &mut checks);
    checks.extend(net.join().unwrap_or_default());
    crash_reports_check(dir, &mut checks);
    #[cfg(windows)]
    windows_checks(&exe, &mut checks);

    let text = report_text(version, dir, &checks);
    Diagnosis { checks, text }
}

fn client_checks(dir: &Path, checks: &mut Vec<Check>) {
    match std::fs::metadata(dir.join("Patch").join("ClientData.archive")) {
        Ok(m) => checks.push(check(
            Level::Ok,
            "Client",
            format!("WildStar64.exe et Patch\\ClientData.archive ({:.1} Go) sont là", m.len() as f64 / 1e9),
            None,
        )),
        Err(_) => checks.push(check(
            Level::Fail,
            "Client",
            "Patch\\ClientData.archive manque : le client est incomplet",
            Some("réinstallez le client (bouton Installer après avoir choisi un dossier vide)"),
        )),
    }
    if let Ok(v) = std::fs::read_to_string(dir.join("version.txt")) {
        let v = v.lines().next().unwrap_or("").trim().to_string();
        if v.contains(CLIENT_BUILD) {
            checks.push(check(Level::Ok, "Version du client", CLIENT_BUILD, None));
        } else {
            checks.push(check(
                Level::Fail,
                "Version du client",
                format!("version.txt indique « {v} »"),
                Some("Bezgelor demande le client build 16042"),
            ));
        }
    }
}

fn dates_check(dir: &Path, list: &patch_index::List, critical: bool, checks: &mut Vec<Check>) {
    let title = format!("Dates des fichiers ({})", list.folder);
    let rep = match patch_index::check(dir, list, true) {
        Ok(r) => r,
        // Client.index (client 32 bits) peut manquer sans gêner le jeu.
        Err(_) if !critical && list.folder == "Client" => return,
        Err(e) => {
            let level = if critical { Level::Fail } else { Level::Warn };
            checks.push(check(level, title, e, None));
            return;
        }
    };
    if rep.unreadable {
        checks.push(check(Level::Warn, title, format!("Patch\\{} n'a pas été compris : non vérifié", list.index), None));
        return;
    }
    let mut detail = format!("{} à la bonne date", rep.ok);
    if !rep.fixed.is_empty() {
        detail += &format!(", {}", plural(rep.fixed.len(), "remise", "remises"));
    }
    if rep.denied.is_empty() && rep.mismatched.is_empty() {
        checks.push(check(Level::Ok, title, detail, None));
        return;
    }
    if !rep.denied.is_empty() {
        checks.push(check(
            if critical { Level::Fail } else { Level::Warn },
            title.clone(),
            format!("{detail} ; accès refusé pour {}", rep.denied.join(", ")),
            Some("lancez le launcher une fois en administrateur, ou déplacez le client hors de Program Files (par exemple C:\\Games\\WildStar)"),
        ));
    }
    if !rep.mismatched.is_empty() {
        let (level, todo) = if critical {
            (Level::Fail, "ces fichiers ne sont pas ceux du client 16042 : le jeu ouvrira l'ancien patcher. Réinstallez le client")
        } else {
            (Level::Warn, "un mod, ReShade ou un correctif graphique change ces fichiers, c'est souvent sans danger ; si le jeu ne démarre pas, réinstallez le client")
        };
        checks.push(check(level, title, format!("différents de la liste du jeu : {}", rep.mismatched.join(", ")), Some(todo)));
    }
}

fn disk_check(dir: &Path, checks: &mut Vec<Check>) {
    let Some(free) = crate::win::free_space(dir) else { return };
    let gb = free as f64 / 1e9;
    let detail = format!("{gb:.1} Go libres");
    if gb < 2.0 {
        checks.push(check(Level::Fail, "Place libre", detail, Some("libérez au moins 2 Go sur ce disque")));
    } else if gb < 5.0 {
        checks.push(check(Level::Warn, "Place libre", detail, None));
    } else {
        checks.push(check(Level::Ok, "Place libre", detail, None));
    }
}

fn server_checks(server: &str) -> Vec<Check> {
    // Toutes les adresses, IPv4 d'abord : beaucoup de connexions n'ont pas de route IPv6.
    let mut addrs: Vec<std::net::IpAddr> = match (server, 0u16).to_socket_addrs() {
        Ok(a) => a.map(|a| a.ip()).collect(),
        Err(_) => Vec::new(),
    };
    addrs.sort_by_key(|a| a.is_ipv6());
    addrs.dedup();
    let addrs = match addrs.is_empty() {
        false => std::sync::Arc::new(addrs),
        true => {
            return vec![check(
                Level::Fail,
                "Serveur",
                format!("{server} est introuvable"),
                Some("vérifiez la connexion Internet (et un éventuel VPN ou bloqueur DNS)"),
            )]
        }
    };
    let probes: Vec<_> = PORTS
        .iter()
        .map(|&(role, port)| {
            let addrs = addrs.clone();
            std::thread::spawn(move || {
                let open = addrs
                    .iter()
                    .any(|&ip| TcpStream::connect_timeout(&(ip, port).into(), Duration::from_secs(3)).is_ok());
                (role, port, open)
            })
        })
        .collect();
    probes
        .into_iter()
        .filter_map(|p| p.join().ok())
        .map(|(role, port, open)| {
            let title = format!("Serveur {role} (port {port})");
            if open {
                check(Level::Ok, title, "répond", None)
            } else {
                check(
                    Level::Fail,
                    title,
                    "pas de réponse",
                    Some("le serveur est peut-être arrêté (voir Discord), ou un pare-feu bloque ce port"),
                )
            }
        })
        .collect()
}

fn ago(t: SystemTime) -> (Duration, String) {
    let age = SystemTime::now().duration_since(t).unwrap_or_default();
    let h = age.as_secs() / 3600;
    let text = if h < 48 { format!("il y a {h} h") } else { format!("il y a {} jours", h / 24) };
    (age, text)
}

fn crash_reports_check(dir: &Path, checks: &mut Vec<Check>) {
    let newest = std::fs::read_dir(dir.join("Errors"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            if !m.is_file() {
                return None;
            }
            Some((m.modified().ok()?, e.file_name().to_string_lossy().into_owned()))
        })
        .max();
    match newest {
        None => checks.push(check(Level::Ok, "Rapports de plantage", "aucun", None)),
        Some((t, name)) => {
            let (age, when) = ago(t);
            if age < RECENT {
                checks.push(check(
                    Level::Warn,
                    "Rapports de plantage",
                    format!("le plus récent est {name} ({when})"),
                    Some("si le jeu plante, envoyez ce rapport et ce fichier du dossier Errors sur Discord"),
                ));
            } else {
                checks.push(check(Level::Ok, "Rapports de plantage", format!("le plus récent date d'{}", when.trim_start_matches("il y a ")), None));
            }
        }
    }
}

/// Retire la marque « téléchargé depuis Internet » (flux Zone.Identifier) des .exe et .dll de Client64 :
/// Windows peut bloquer ces fichiers quand le client vient d'un zip téléchargé et extrait par Windows.
#[cfg(windows)]
fn unblock_check(dir: &Path, checks: &mut Vec<Check>) {
    let mut marked = Vec::new();
    for e in std::fs::read_dir(dir.join("Client64")).into_iter().flatten().flatten() {
        let p = e.path();
        let ext = p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase());
        if !matches!(ext.as_deref(), Some("exe" | "dll")) || !p.is_file() {
            continue;
        }
        let mut ads = p.into_os_string();
        ads.push(":Zone.Identifier");
        if std::fs::metadata(&ads).is_ok() {
            marked.push(ads);
        }
    }
    if marked.is_empty() {
        checks.push(check(Level::Ok, "Blocage Windows", "aucun fichier de Client64 n'est marqué « téléchargé depuis Internet »", None));
        return;
    }
    let total = marked.len();
    let done = marked.iter().filter(|a| std::fs::remove_file(a).is_ok()).count();
    if done == total {
        checks.push(check(Level::Ok, "Blocage Windows", format!("{} dans Client64", plural(done, "fichier débloqué", "fichiers débloqués")), None));
    } else {
        checks.push(check(
            Level::Warn,
            "Blocage Windows",
            format!("{done} fichier(s) débloqué(s) sur {total}"),
            Some("lancez le launcher une fois en administrateur"),
        ));
    }
}

// ----------------------------------------------------------------------------------------------------
// Journaux et réglages de Windows : plantages, antivirus, protection contre les ransomwares.

#[cfg(windows)]
fn hidden_command(program: &str, args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new(program).args(args).creation_flags(CREATE_NO_WINDOW).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Un événement lu dans le XML de wevtutil : id, date (UTC, ISO) et valeurs de EventData.
#[derive(Debug)]
struct Event {
    id: u32,
    time: String,
    data: Vec<String>,
}

fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let j = s[i..].find(end)? + i;
    Some(&s[i..j])
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Découpe la sortie `wevtutil qe … /f:xml` (des éléments <Event> à la suite) sans bibliothèque XML.
fn parse_events(xml: &str) -> Vec<Event> {
    xml.split("<Event ")
        .skip(1)
        .filter_map(|ev| {
            let id = between(ev, "<EventID", "</EventID>")?.rsplit('>').next()?.trim().parse().ok()?;
            let time = between(ev, "SystemTime='", "'").or_else(|| between(ev, "SystemTime=\"", "\""))?.to_string();
            let data = ev
                .split("<Data")
                .skip(1)
                .map(|d| match d.find('>') {
                    // <Data Name='x'/> : valeur vide
                    Some(i) if !d[..i].ends_with('/') => unescape(d[i + 1..].split("</Data>").next().unwrap_or("")),
                    _ => String::new(),
                })
                .collect();
            Some(Event { id, time, data })
        })
        .collect()
}

/// « 2026-12-13T15:18:06.1234Z » → « 13/12 15:18 (UTC) ».
fn short_time(iso: &str) -> String {
    let (date, time) = iso.split_once('T').unwrap_or((iso, ""));
    let mut d = date.split('-');
    let (_, m, day) = (d.next(), d.next().unwrap_or(""), d.next().unwrap_or(""));
    format!("{day}/{m} {} UTC", time.get(..5).unwrap_or(""))
}

#[cfg(windows)]
fn query_events(log: &str, ids: &[u32]) -> Option<Vec<Event>> {
    let ids = ids.iter().map(|i| format!("EventID={i}")).collect::<Vec<_>>().join(" or ");
    let q = format!("/q:*[System[({ids}) and TimeCreated[timediff(@SystemTime) <= {}]]]", RECENT.as_millis());
    hidden_command("wevtutil", &["qe", log, &q, "/f:xml", "/rd:true", "/c:300"]).map(|x| parse_events(&x))
}

fn mentions_game(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    ["wildstar", "houston", "ncsoft", "bezgelor"].iter().any(|w| t.contains(w))
}

#[cfg(windows)]
fn windows_checks(exe: &Path, checks: &mut Vec<Check>) {
    // Plantages et blocages (journal Application, événements 1000 et 1002).
    match query_events("Application", &[1000, 1002]) {
        None => checks.push(check(Level::Info, "Journal de Windows", "illisible", None)),
        Some(evs) => {
            let crashes: Vec<_> = evs.iter().filter(|e| e.data.iter().any(|d| mentions_game(d))).take(3).collect();
            if crashes.is_empty() {
                checks.push(check(Level::Ok, "Journal de Windows", "aucun plantage de WildStar ces 14 derniers jours", None));
            }
            for (i, e) in crashes.iter().enumerate() {
                let get = |n: usize| e.data.get(n).map(String::as_str).unwrap_or("?");
                let what = if e.id == 1002 {
                    format!("{} ne répondait plus", get(0))
                } else {
                    format!("{} a planté dans {} (code {})", get(0), get(3), get(6))
                };
                let todo = (i + 1 == crashes.len()).then_some(
                    "le fichier après « planté dans » est la cause. Une DLL de Windows (ucrtbase, MSVCR, d3d, dxgi) désigne un runtime manquant, DirectX ou le pilote graphique ou un overlay ; un dxgi.dll dans Client64 désigne ReShade ou un mod. Envoyez ce rapport sur Discord",
                );
                checks.push(check(Level::Warn, "Journal de Windows", format!("{} : {what}", short_time(&e.time)), todo));
            }
        }
    }

    // Defender : menaces détectées (1116, 1117) et accès contrôlé aux dossiers (1123).
    let defender = query_events("Microsoft-Windows-Windows Defender/Operational", &[1116, 1117, 1123]);
    let cfa_blocked = defender.as_ref().and_then(|evs| {
        evs.iter().find(|e| e.id == 1123 && e.data.iter().any(|d| mentions_game(d)))
    });
    match &defender {
        None => checks.push(check(
            Level::Info,
            "Antivirus (Defender)",
            "historique illisible sans droits administrateur",
            Some("regardez dans Sécurité Windows > Protection contre les virus et menaces > Historique de protection"),
        )),
        Some(evs) => {
            let threats: Vec<_> =
                evs.iter().filter(|e| e.id != 1123 && e.data.iter().any(|d| mentions_game(d))).take(3).collect();
            if threats.is_empty() {
                checks.push(check(Level::Ok, "Antivirus (Defender)", "rien de WildStar bloqué ces 14 derniers jours", None));
            }
            for e in threats {
                // Nom de la menace (Threat Name) et chemin (Path) : on garde ce qui ressemble à l'un et l'autre.
                let name = e.data.iter().find(|d| d.contains(':') && d.contains('/')).cloned().unwrap_or_default();
                let path = e.data.iter().find(|d| mentions_game(d)).cloned().unwrap_or_default();
                checks.push(check(
                    Level::Fail,
                    "Antivirus (Defender)",
                    format!("{} : a bloqué {name} {}", short_time(&e.time), path.trim_start_matches("file:_")),
                    Some("ouvrez Sécurité Windows > Protection contre les virus et menaces > Historique de protection, et autorisez-le si c'est le jeu ou le launcher"),
                ));
            }
        }
    }

    let how_to = format!(
        "Sécurité Windows > Protection contre les virus et menaces > Gérer la protection contre les ransomwares > Autoriser une application via l'accès contrôlé aux dossiers > ajoutez {}",
        exe.display()
    );
    if let Some(e) = cfa_blocked {
        checks.push(check(
            Level::Fail,
            "Accès contrôlé aux dossiers",
            format!("a bloqué WildStar le {} : il ne peut pas écrire ses réglages dans Documents, et se ferme aussitôt", short_time(&e.time)),
            Some(&how_to),
        ));
        return;
    }
    match controlled_folder_access(exe) {
        Some((1, true)) => checks.push(check(Level::Ok, "Accès contrôlé aux dossiers", "activé, WildStar64.exe est autorisé", None)),
        Some((1, false)) => checks.push(check(
            Level::Warn,
            "Accès contrôlé aux dossiers",
            "la protection contre les ransomwares est activée : si le jeu ne fait rien au lancement, c'est sans doute elle",
            Some(&how_to),
        )),
        Some((2, _)) => checks.push(check(Level::Ok, "Accès contrôlé aux dossiers", "mode audit seulement (ne bloque rien)", None)),
        Some(_) => checks.push(check(Level::Ok, "Accès contrôlé aux dossiers", "désactivé", None)),
        None => {}
    }
}

/// Lit (mode, exe autorisé) de l'accès contrôlé aux dossiers dans le registre ; la stratégie de groupe passe en premier.
#[cfg(windows)]
fn controlled_folder_access(exe: &Path) -> Option<(u32, bool)> {
    const KEYS: [&str; 2] = [
        r"HKLM\SOFTWARE\Policies\Microsoft\Windows Defender\Windows Defender Exploit Guard\Controlled Folder Access",
        r"HKLM\SOFTWARE\Microsoft\Windows Defender\Windows Defender Exploit Guard\Controlled Folder Access",
    ];
    let exe = exe.to_string_lossy().to_lowercase();
    let mut mode = None;
    let mut allowed = false;
    for key in KEYS {
        if mode.is_none() {
            let value = hidden_command("reg", &["query", key, "/v", "EnableControlledFolderAccess"]).and_then(|out| {
                let v = out.lines().find(|l| l.contains("EnableControlledFolderAccess"))?.split_whitespace().last()?.to_string();
                u32::from_str_radix(v.trim_start_matches("0x"), 16).ok()
            });
            mode = value;
        }
        let apps = format!(r"{key}\AllowedApplications");
        if let Some(out) = hidden_command("reg", &["query", &apps]) {
            allowed |= out.to_lowercase().contains(&exe);
        }
    }
    // Clé lisible mais sans valeur : la protection n'a jamais été activée.
    if mode.is_none() && hidden_command("reg", &["query", KEYS[1]]).is_some() {
        mode = Some(0);
    }
    mode.map(|m| (m, allowed))
}

// ----------------------------------------------------------------------------------------------------

fn report_text(version: &str, dir: &Path, checks: &[Check]) -> String {
    let mut s = format!("WildStar Launcher {version} : vérification du client\nDossier : {}\n\n", dir.display());
    for c in checks {
        let tag = match c.level {
            Level::Ok => "[OK]  ",
            Level::Info => "[INFO]",
            Level::Warn => "[ATTN]",
            Level::Fail => "[ÉCHEC]",
        };
        s += &format!("{tag} {} : {}\n", c.title, c.detail);
        if let Some(t) = &c.todo {
            s += &format!("       -> {t}\n");
        }
    }
    let fails = checks.iter().filter(|c| c.level == Level::Fail).count();
    s += &if fails == 0 { "\nTout est bon.\n".to_string() } else { format!("\n{} : voir les lignes [ÉCHEC].\n", plural(fails, "problème", "problèmes")) };
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_wevtutil_xml() {
        let xml = "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='Application Error'/>\
            <EventID Qualifiers='0'>1000</EventID><TimeCreated SystemTime='2026-12-10T21:04:05.1234567Z'/></System>\
            <EventData><Data>WildStar64.exe</Data><Data>1.0.16042.0</Data><Data>5b9f</Data><Data>ucrtbase.dll</Data>\
            <Data>10.0</Data><Data>abc</Data><Data>0xc0000409</Data><Data/></EventData></Event>\
            <Event xmlns='x'><System><EventID>1002</EventID><TimeCreated SystemTime='2026-12-11T08:00:00Z'/></System>\
            <EventData><Data Name='AppName'>notepad.exe &amp; co</Data></EventData></Event>";
        let evs = parse_events(xml);
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].id, 1000);
        assert_eq!(evs[0].data[0], "WildStar64.exe");
        assert_eq!(evs[0].data[3], "ucrtbase.dll");
        assert_eq!(evs[0].data[6], "0xc0000409");
        assert_eq!(evs[0].data[7], "");
        assert_eq!(short_time(&evs[0].time), "10/12 21:04 UTC");
        assert_eq!(evs[1].id, 1002);
        assert_eq!(evs[1].data[0], "notepad.exe & co");
        assert!(mentions_game("C:\\Games\\WildStar\\Client64\\WildStar64.exe"));
        assert!(!mentions_game("notepad.exe"));
    }

    /// Diagnostic complet en lecture… et réparation : à lancer seulement sur un client de test (WILDSTAR_DIR).
    #[test]
    #[ignore]
    fn run_on_client() {
        let mut config = Config::default();
        config.install_dir = std::env::var_os("WILDSTAR_DIR").expect("WILDSTAR_DIR").into();
        println!("{}", run(&config, "test").text);
    }
}
