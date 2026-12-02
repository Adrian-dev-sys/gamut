//! `gamut://` links: registering the protocol, and desktop shortcuts that use it.
use gamut_core::{links, Game, Paths};
use std::path::{Path, PathBuf};

/// A link Gamut was started with, handled once the window is up.
pub static PENDING: std::sync::Mutex<Option<(links::Verb, i64)>> = std::sync::Mutex::new(None);

/// The command line's link: Some(None) for none, None for a bad one (or a link with anything else).
pub fn from_args(all: &[String]) -> Option<Option<(links::Verb, i64)>> {
    let is_link = |a: &String| a.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("gamut:"));
    if !all.iter().skip(1).any(is_link) {
        return Some(None);
    }
    match (all.len(), all.get(1).and_then(|a| links::parse(a))) {
        (2, Some(l)) => Some(Some(l)),
        _ => None,
    }
}

/// The installed gamut.exe: not a portable copy or a build from the repo, which mustn't take the protocol over.
fn installed(exe: &Path) -> bool {
    let portable = exe.parent().is_some_and(|d| d.join("portable.txt").exists());
    let build = exe.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target"));
    !portable && !build
}

/// Points `gamut://` at this exe when it's the installed one.
pub fn register() {
    let Ok(exe) = std::env::current_exe() else { return };
    if !installed(&exe) {
        return;
    }
    match links::register(&exe) {
        Ok(true) => log::info!("registered gamut:// links"),
        Ok(false) => {}
        Err(e) => log::warn!("couldn't register gamut:// links: {e:#}"),
    }
}

/// The user's Desktop folder (it may be moved, e.g. to OneDrive).
#[cfg(windows)]
fn desktop() -> anyhow::Result<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KNOWN_FOLDER_FLAG(0), None)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        Ok(PathBuf::from(s?))
    }
}

/// The game's icon as `.ico`: its own icon, else the middle of its cover; None without either.
fn icon(paths: &Paths, id: i64) -> Option<PathBuf> {
    let src = [paths.icon(id), paths.cover(id)].into_iter().find(|p| p.exists())?;
    let img = image::ImageReader::open(&src).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let side = img.width().min(img.height());
    let square = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
    let out = paths.icons.join(format!("{id}.ico"));
    square.resize_exact(256, 256, image::imageops::FilterType::Lanczos3).to_rgba8().save_with_format(&out, image::ImageFormat::Ico).ok()?;
    Some(out)
}

/// Puts a shortcut that plays the game on the desktop. Slow (image work): run it off the UI thread.
pub fn shortcut(paths: &Paths, g: &Game) -> anyhow::Result<PathBuf> {
    let dir = desktop()?;
    let icon = icon(paths, g.id).map_or_else(|| std::env::current_exe(), Ok)?;
    let path = links::shortcut_path(&dir, &g.name, g.id);
    std::fs::write(&path, links::shortcut_text(g.id, &icon))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_comes_alone() {
        let a = |v: &[&str]| from_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&["gamut.exe"]), Some(None));
        assert_eq!(a(&["gamut.exe", "--tray"]), Some(None));
        assert_eq!(a(&["gamut.exe", "gamut://play/4"]), Some(Some((links::Verb::Play, 4))));
        // A quote in the link splits it into more arguments: none of them count.
        assert_eq!(a(&["gamut.exe", "gamut://play/4", "--quit"]), None);
        assert_eq!(a(&["gamut.exe", "--signin", "GAMUT://x"]), None);
        assert_eq!(a(&["gamut.exe", "gamut://erase/4"]), None);
    }

    #[test]
    fn only_the_installed_exe_registers() {
        assert!(installed(Path::new(r"C:\Users\A\AppData\Local\Programs\Gamut\gamut.exe")));
        assert!(!installed(Path::new(r"C:\src\gamut\target\release\gamut.exe")));
    }

    #[test]
    fn icons_come_from_the_cover_when_there_is_no_icon() {
        let root = std::env::temp_dir().join(format!("gamut-linkicon-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let paths = Paths::at(root.clone()).unwrap();
        assert_eq!(icon(&paths, 1), None);
        image::RgbImage::new(60, 90).save_with_format(paths.cover(1), image::ImageFormat::Png).unwrap();
        let ico = icon(&paths, 1).unwrap();
        let back = image::open(&ico).unwrap();
        assert_eq!((back.width(), back.height()), (256, 256));
        let _ = std::fs::remove_dir_all(&root);
    }
}
