//! Xbox / Microsoft Store: installed games, from Windows' package list and each package's MicrosoftGame.config,
//! plus the signed-in account's games. The store id is the package family name, which survives updates.
use super::xbox_account::{self, Title};
use super::StoreGame;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn scan(data: &Path) -> anyhow::Result<Vec<StoreGame>> {
    let titles = xbox_account::titles(data)?;
    Ok(merge(&titles, installed(&titles)))
}

/// The account's games plus the installed ones, which keep their own id's spelling and launch.
fn merge(titles: &[Title], installed: Vec<StoreGame>) -> Vec<StoreGame> {
    let mut games: HashMap<String, StoreGame> = installed.into_iter().map(|g| (g.id.to_lowercase(), g)).collect();
    for t in titles {
        let g = games.entry(t.id.to_lowercase()).or_insert_with(|| StoreGame {
            id: t.id.clone(),
            name: t.name.clone(),
            platform: t.platform.clone(),
            ..Default::default()
        });
        g.playtime_min = g.playtime_min.max(t.minutes);
        g.last_played = g.last_played.max(t.last_played);
    }
    let mut v: Vec<StoreGame> = games.into_values().collect();
    v.sort_by_key(|g| g.name.to_lowercase());
    v
}

/// `titles`: the account's games; older ones have no MicrosoftGame.config to tell them from apps.
pub fn installed(titles: &[Title]) -> Vec<StoreGame> {
    let mut games: HashMap<String, (Vec<u32>, StoreGame)> = HashMap::new();
    for (full, root) in packages() {
        let Some(id) = family(&full) else { continue };
        let read = |f: &str| std::fs::read_to_string(root.join(f)).ok();
        let title = titles.iter().find(|t| t.id.eq_ignore_ascii_case(&id));
        // Most packages are ordinary apps: only games have this file or are in the account's list.
        let config = match (read("MicrosoftGame.config"), title) {
            (Some(c), _) => c,
            (None, Some(_)) => String::new(),
            (None, None) => continue,
        };
        let name = title.map(|t| t.name.as_str());
        let Some(mut g) = read("AppxManifest.xml").and_then(|m| parse(&id, &config, &m, name)) else { continue };
        // WindowsApps holds junctions; the game's processes run from the real folder.
        g.install_dir = Some(real_dir(&root));
        let ver = version(&full);
        // An old version can linger next to the new one after an update.
        if games.get(&id).is_none_or(|(v, _)| *v < ver) {
            games.insert(id, (ver, g));
        }
    }
    let mut v: Vec<StoreGame> = games.into_values().map(|(_, g)| g).collect();
    v.sort_by_key(|g| g.name.to_lowercase());
    v
}

/// The family name ("Name_publisher") of a full package name ("Name_1.0.0.0_x64__publisher").
pub fn family(full: &str) -> Option<String> {
    let p: Vec<&str> = full.split('_').collect();
    (p.len() == 5 && !p[0].is_empty() && !p[4].is_empty()).then(|| format!("{}_{}", p[0], p[4]))
}

/// Whether a path has a folder of this package, of any version (Playnite imports keep the old one).
pub fn in_package(id: &str, dir: &str) -> bool {
    dir.split(['\\', '/']).filter_map(family).any(|f| f.eq_ignore_ascii_case(id))
}

/// The package family in a `shell:AppsFolder\<family>!<app>` launch.
pub fn launch_family(exe: &str) -> Option<&str> {
    let rest = exe.trim();
    let prefix = r"shell:AppsFolder\";
    let (start, rest) = (rest.get(..prefix.len())?, rest.get(prefix.len()..)?);
    start.eq_ignore_ascii_case(prefix).then(|| rest.split('!').next())?.filter(|f| !f.is_empty())
}

/// Whether Windows has this package family installed for the user.
pub fn is_installed(id: &str) -> bool {
    packages().iter().any(|(full, _)| family(full).is_some_and(|f| f.eq_ignore_ascii_case(id)))
}

fn version(full: &str) -> Vec<u32> {
    full.split('_').nth(1).unwrap_or("").split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

fn real_dir(root: &Path) -> String {
    let p = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()).display().to_string();
    p.strip_prefix(r"\\?\").unwrap_or(&p).to_string()
}

/// (full name, folder) of the user's installed packages.
#[cfg(windows)]
fn packages() -> Vec<(String, PathBuf)> {
    let key = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
    let Ok(root) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(key) else { return Vec::new() };
    root.enum_keys()
        .flatten()
        .filter_map(|full| {
            let dir: String = root.open_subkey(&full).ok()?.get_value("PackageRootFolder").ok()?;
            Some((full, PathBuf::from(dir)))
        })
        .collect()
}

#[cfg(not(windows))]
fn packages() -> Vec<(String, PathBuf)> {
    Vec::new()
}

/// A game from its MicrosoftGame.config and AppxManifest.xml; None when nothing in it can be started.
/// `known`: the account's name for it, when the files have none.
fn parse(id: &str, config: &str, manifest: &str, known: Option<&str>) -> Option<StoreGame> {
    let (config, manifest) = (strip_comments(config), strip_comments(manifest));
    let app = manifest
        .split("<Application ")
        .skip(1)
        .map(|a| a.split("</Application>").next().unwrap_or(a))
        .find(|a| attr(a, "AppListEntry").as_deref() != Some("none"))
        .and_then(|a| attr(a, "Id"))?;
    // Names can be resource references ("ms-resource:DisplayName"), which aren't text.
    let text = |s: String| Some(s.trim().to_string()).filter(|s| !s.is_empty() && !s.starts_with("ms-resource:"));
    let name = config
        .split_once("<ShellVisuals")
        .and_then(|(_, r)| attr(r.split('>').next()?, "DefaultDisplayName"))
        .and_then(text)
        .or_else(|| known.map(String::from))
        .or_else(|| element(&manifest, "DisplayName").and_then(text))?;
    let product = element(&config, "StoreId").filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()));
    Some(StoreGame {
        id: id.into(),
        name: name.replace(['™', '®'], "").trim().to_string(),
        installed: true,
        exe: Some(format!(r"shell:AppsFolder\{id}!{app}")),
        open: product.map(|p| format!("ms-windows-store://pdp/?productid={p}")),
        ..Default::default()
    })
}

fn strip_comments(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some((before, after)) = rest.split_once("<!--") {
        out.push_str(before);
        rest = after.split_once("-->").map_or("", |(_, r)| r);
    }
    out + rest
}

/// First `name="value"` in a piece of XML.
fn attr(xml: &str, name: &str) -> Option<String> {
    xml.match_indices(name).find_map(|(i, _)| {
        if !xml[..i].chars().next_back().is_none_or(char::is_whitespace) {
            return None;
        }
        let v = xml[i + name.len()..].trim_start().strip_prefix('=')?.trim_start();
        let q = v.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        v[1..].split(q).next().map(unescape)
    })
}

/// Text of the first `<name>` element.
fn element(xml: &str, name: &str) -> Option<String> {
    let (_, rest) = xml.split_once(&format!("<{name}>"))?;
    rest.split('<').next().map(|s| unescape(s.trim()))
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_packages_and_configs() {
        let full = "Microsoft.Pender_1.0.260.0_x64__8wekyb3d8bbwe";
        let id = family(full).unwrap();
        assert_eq!(id, "Microsoft.Pender_8wekyb3d8bbwe");
        assert!(family("not a package").is_none());
        assert!(version("A_1.10.0.0_x64__p") > version("A_1.9.0.0_x64__p"));
        assert!(in_package(&id, r"C:\Program Files\WindowsApps\Microsoft.Pender_0.9.0.0_x64__8wekyb3d8bbwe"));
        assert!(!in_package(&id, r"C:\Games\Pender"));

        let config = r#"<Game><!-- <StoreId>WRONG</StoreId> -->
            <ShellVisuals DefaultDisplayName="Gears &amp; War™: Reloaded" StoreLogo="x.png" />
            <StoreId>9P8PS6993LSL</StoreId></Game>"#;
        let manifest = r#"<Package><Properties><DisplayName>Manifest name</DisplayName></Properties><Applications>
            <Application Id="Helper" Executable="h.exe"><uap:VisualElements AppListEntry="none" /></Application>
            <Application Executable="GameLaunchHelper.exe" Id="Launch.GOWDE"><uap:VisualElements DisplayName="x" /></Application>
            </Applications></Package>"#;
        let g = parse(&id, config, manifest, Some("Account name")).unwrap();
        assert_eq!(g.name, "Gears & War: Reloaded");
        assert_eq!(g.exe.as_deref(), Some(r"shell:AppsFolder\Microsoft.Pender_8wekyb3d8bbwe!Launch.GOWDE"));
        assert_eq!(g.open.as_deref(), Some("ms-windows-store://pdp/?productid=9P8PS6993LSL"));
        assert_eq!(launch_family(g.exe.as_deref().unwrap()), Some(id.as_str()));
        assert_eq!(launch_family(r"C:\x.exe"), None);

        let resource = config.replace("Gears &amp; War™: Reloaded", "ms-resource:Name");
        assert_eq!(parse(&id, &resource, manifest, None).unwrap().name, "Manifest name");
        // DLC packages have nothing to start.
        assert!(parse(&id, config, "<Package></Package>", None).is_none());
        // An older game, known only through the account.
        assert_eq!(parse(&id, "", manifest, Some("Account name")).unwrap().name, "Account name");

        // The installed copy wins, whatever the account's spelling of its id.
        let title = |id: &str, name: &str, minutes| Title { id: id.into(), name: name.into(), minutes, platform: None, last_played: minutes.map(|m| m * 100) };
        let titles = [title("microsoft.pender_8wekyb3d8bbwe", "Gears", Some(30)), title("Other_x", "Other", None)];
        let all = merge(&titles, vec![g.clone()]);
        assert_eq!(all.iter().map(|g| (g.id.as_str(), g.installed, g.playtime_min)).collect::<Vec<_>>(), [(id.as_str(), true, Some(30)), ("Other_x", false, None)]);
        assert_eq!((all[0].last_played, all[1].last_played), (Some(3000), None));
    }

    /// Prints this PC's Xbox games: `cargo test -p gamut-core -- --ignored xbox_local --nocapture`
    #[test]
    #[ignore]
    fn xbox_local() {
        for g in installed(&[]) {
            println!("{g:?}");
        }
    }
}
