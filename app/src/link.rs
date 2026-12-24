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

/// A `.lnk` file's target, arguments and working folder (None if it has no file target, e.g. a store link).
#[cfg(windows)]
pub fn shortcut_target(lnk: &Path) -> Option<(String, String, String)> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let text = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
    unsafe {
        // The UI thread already has COM (single-threaded); this is a no-op there.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(lnk.as_os_str()), STGM_READ).ok()?;
        let (mut target, mut args, mut dir) = ([0u16; 1024], [0u16; 1024], [0u16; 1024]);
        link.GetPath(&mut target, std::ptr::null_mut(), 0).ok()?;
        let _ = link.GetArguments(&mut args);
        let _ = link.GetWorkingDirectory(&mut dir);
        let target = text(&target);
        (!target.trim().is_empty()).then(|| (target, text(&args), text(&dir)))
    }
}

#[cfg(not(windows))]
pub fn shortcut_target(_: &Path) -> Option<(String, String, String)> {
    None
}

/// Games for the jump list: the one just started first, then the most recently played. (id, name)
pub fn recent(games: &[Game], first: Option<i64>) -> Vec<(i64, String)> {
    let mut list: Vec<&Game> = games.iter().filter(|g| !g.hidden && ((g.last_played > 0 && !g.is_helper()) || Some(g.id) == first)).collect();
    list.sort_by_key(|g| (Some(g.id) != first, std::cmp::Reverse(g.last_played)));
    list.into_iter().take(8).map(|g| (g.id, g.name.clone())).collect()
}

/// Puts `games` under "Recent games" in Gamut's taskbar jump list, as gamut://play links. Off the UI thread;
/// only the installed exe, and failures are only logged.
pub fn jump_list(paths: Paths, games: Vec<(i64, String)>) {
    let Ok(exe) = std::env::current_exe() else { return };
    if !installed(&exe) {
        return;
    }
    std::thread::spawn(move || {
        // Icons Gamut made for shortcuts are reused; others are made now.
        let items: Vec<_> = games
            .into_iter()
            .map(|(id, name)| {
                let ico = paths.icons.join(format!("{id}.ico"));
                let icon = if ico.exists() { Some(ico) } else { icon(&paths, id) };
                (links::url(links::Verb::Play, id), name, icon.unwrap_or_else(|| exe.clone()))
            })
            .collect();
        #[cfg(windows)]
        if let Err(e) = write_jump_list(&exe, &items) {
            log::warn!("couldn't update the jump list: {e}");
        }
    });
}

#[cfg(windows)]
fn write_jump_list(exe: &Path, items: &[(String, String, PathBuf)]) -> windows::core::Result<()> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
    use windows::Win32::System::Com::StructuredStorage::{PropVariantChangeType, PROPVARIANT, PVCHF_DEFAULT};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, ShellLink};
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let r = (|| {
            let list: ICustomDestinationList = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
            let mut slots = 0u32;
            // Entries the user removed from the list can't be added back (AppendCategory would fail).
            let removed: IObjectArray = list.BeginList(&mut slots)?;
            let mut gone = Vec::new();
            for i in 0..removed.GetCount()? {
                let Ok(l) = removed.GetAt::<IShellLinkW>(i) else { continue };
                let mut buf = [0u16; 512];
                if l.GetArguments(&mut buf).is_ok() {
                    gone.push(String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]));
                }
            }
            let coll: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
            let items: Vec<_> = items.iter().filter(|(url, ..)| !gone.contains(url)).collect();
            for (url, name, icon) in &items {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                link.SetPath(&HSTRING::from(exe.as_os_str()))?;
                link.SetArguments(&HSTRING::from(url.as_str()))?;
                link.SetIconLocation(&HSTRING::from(icon.as_os_str()), 0)?;
                let mut title = PROPVARIANT::default();
                PropVariantChangeType(&mut title, &PROPVARIANT::from(name.as_str()), PVCHF_DEFAULT, VT_LPWSTR)?;
                let store: IPropertyStore = link.cast()?;
                store.SetValue(&PKEY_Title, &title)?;
                store.Commit()?;
                coll.AddObject(&link)?;
            }
            if !items.is_empty() {
                list.AppendCategory(&HSTRING::from("Recent games"), &coll.cast::<IObjectArray>()?)?;
            }
            list.CommitList()
        })();
        if init {
            CoUninitialize();
        }
        r
    }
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
    fn recent_games_lead_with_the_one_just_started() {
        let g = |id, last, hidden| Game { id, last_played: last, hidden, ..Game::new_custom(format!("Game {id}"), None) };
        let games = [g(1, 50, false), g(2, 0, false), g(3, 90, false), g(4, 99, true)];
        let ids = |v: Vec<(i64, String)>| v.into_iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(ids(recent(&games, None)), [3, 1]);
        assert_eq!(ids(recent(&games, Some(2))), [2, 3, 1]);
        let many: Vec<Game> = (1..20).map(|i| g(i, i, false)).collect();
        assert_eq!(recent(&many, None).len(), 8);
    }

    #[test]
    fn only_the_installed_exe_registers() {
        assert!(installed(Path::new(r"C:\Users\A\AppData\Local\Programs\Gamut\gamut.exe")));
        assert!(!installed(Path::new(r"C:\src\gamut\target\release\gamut.exe")));
    }

    #[cfg(windows)]
    #[test]
    fn shortcuts_give_their_program() {
        use windows::core::{Interface, HSTRING};
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        let d = std::env::temp_dir().join(format!("gamut-lnk-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("Game.exe");
        std::fs::write(&exe, "x").unwrap();
        let lnk = d.join("A Game.lnk");
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            l.SetPath(&HSTRING::from(exe.as_os_str())).unwrap();
            l.SetArguments(&HSTRING::from("-windowed -x")).unwrap();
            l.SetWorkingDirectory(&HSTRING::from(d.as_os_str())).unwrap();
            l.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(lnk.as_os_str()), true).unwrap();
        }
        let (t, a, w) = shortcut_target(&lnk).unwrap();
        // Compared as files: temp may be a short 8.3 path (runner~1) and the link gives the long one.
        let same = |a: &str, b: &std::path::Path| std::fs::canonicalize(a).unwrap() == std::fs::canonicalize(b).unwrap();
        assert!(same(&t, &exe) && a == "-windowed -x" && same(&w, &d), "{t} | {a} | {w}");
        assert_eq!(shortcut_target(&d.join("none.lnk")), None);
        let _ = std::fs::remove_dir_all(&d);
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
