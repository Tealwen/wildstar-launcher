//! Appels système : lancement du jeu et place libre sur le disque.
//!
//! WildStar est un jeu Windows. Sous Linux et macOS, le launcher passe par Wine (variable WINE, sinon
//! `wine` dans le PATH) : ce chemin est expérimental.

use std::path::Path;

#[cfg(windows)]
fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Lance `exe` avec `args` comme ligne de commande entière, dans le dossier de l'exécutable.
///
/// WildStar64.exe lit le premier mot de sa ligne de commande comme /auth : il ne faut pas y mettre le
/// nom du programme (ce que fait std::process::Command), sinon c'est le launcher 32 bits qui démarre.
#[cfg(windows)]
pub fn launch_raw(exe: &Path, args: &str) -> Result<(), String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW};

    let app = wide(exe.as_os_str());
    let mut cmd = wide(std::ffi::OsStr::new(args));
    let dir = exe.parent().map(|p| wide(p.as_os_str()));
    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        CreateProcessW(
            app.as_ptr(),
            cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            0,
            std::ptr::null(),
            dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(format!("WildStar64.exe n'a pas pu être lancé : {}", std::io::Error::last_os_error()));
    }
    unsafe {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    Ok(())
}

/// Hors Windows : `wine WildStar64.exe <options>` (expérimental).
#[cfg(not(windows))]
pub fn launch_raw(exe: &Path, args: &str) -> Result<(), String> {
    let wine = std::env::var_os("WINE").unwrap_or_else(|| "wine".into());
    std::process::Command::new(&wine)
        .arg(exe)
        .args(args.split_whitespace())
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Wine n'a pas pu être lancé ({}) : {e}. Installez Wine ou indiquez son chemin dans la variable WINE.", wine.to_string_lossy()))
}

/// Octets libres pour l'utilisateur sur le disque de `path` (le premier dossier existant en remontant).
#[cfg(windows)]
pub fn free_space(path: &Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut p = path;
    while !p.exists() {
        p = p.parent()?;
    }
    let w = wide(p.as_os_str());
    let mut free = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

/// Hors Windows, la place libre n'est pas vérifiée.
#[cfg(not(windows))]
pub fn free_space(_path: &Path) -> Option<u64> {
    None
}

/// Met `text` dans le presse-papiers (la copie du WebView n'écrit rien quand la fenêtre n'a pas le focus).
#[cfg(windows)]
pub fn copy_text(text: &str) -> Result<(), String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

    let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let fail = || format!("Le presse-papiers est indisponible : {}", std::io::Error::last_os_error());
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err(fail());
        }
        let result = (|| {
            EmptyClipboard();
            let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
            if h.is_null() {
                return Err(fail());
            }
            let p = GlobalLock(h) as *mut u16;
            if p.is_null() {
                GlobalFree(h);
                return Err(fail());
            }
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            GlobalUnlock(h);
            // Le presse-papiers devient propriétaire de la mémoire seulement si l'appel réussit.
            if SetClipboardData(CF_UNICODETEXT as u32, h).is_null() {
                GlobalFree(h);
                return Err(fail());
            }
            Ok(())
        })();
        CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
pub fn copy_text(_text: &str) -> Result<(), String> {
    Err("copie gérée par la page".into())
}
