//! Other programs in the Tools menu (Settings → General).
use gamut_core::config::Tool;

/// Starts it like Explorer would: a UAC prompt for programs that need admin, files open in their app.
/// Arguments go to the program as typed, never through a shell. Blocks briefly: call it off the UI thread.
#[cfg(windows)]
pub fn start(t: &Tool) -> anyhow::Result<()> {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let path = t.path.trim();
    anyhow::ensure!(!path.is_empty(), "{} has no program set", t.label());
    anyhow::ensure!(std::path::Path::new(path).exists(), "{} isn't there anymore: {path}", t.label());
    let dir = t.dir().map(|d| HSTRING::from(d.as_os_str())).unwrap_or_default();
    let r = unsafe { ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(path), &HSTRING::from(t.args.trim()), &dir, SW_SHOWNORMAL) };
    // Values up to 32 are errors.
    anyhow::ensure!(r.0 as usize > 32, "Couldn't start {} (error {})", t.label(), r.0 as usize);
    Ok(())
}

#[cfg(not(windows))]
pub fn start(t: &Tool) -> anyhow::Result<()> {
    anyhow::bail!("Can't start {} here", t.label())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_folders() {
        let t = Tool { name: " ".into(), path: r"C:\Tools\DS4Windows\DS4Windows.exe".into(), args: String::new() };
        assert_eq!(t.label(), "DS4Windows");
        assert_eq!(t.dir(), Some(r"C:\Tools\DS4Windows".into()));
        assert_eq!(Tool { name: "Pad mapper".into(), ..t }.label(), "Pad mapper");
        assert_eq!(Tool::default().label(), "Program");
        // A missing program isn't started.
        assert!(start(&Tool { path: r"C:\Nowhere\gamut-no-such-tool.exe".into(), ..Default::default() }).is_err());
        assert!(start(&Tool::default()).is_err());
        // Rows left blank in Settings aren't in the menu.
        let c = gamut_core::Config { tools: vec![Tool::default(), Tool { path: r"C:\Tools\Pad.exe".into(), ..Default::default() }], ..Default::default() };
        assert_eq!(c.menu_tools().map(|t| t.label()).collect::<Vec<_>>(), ["Pad"]);
    }
}
