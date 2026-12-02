//! Store launchers a game's start may open (Epic, EA App…), to close again once the game is over.

/// Store name (`health::store`) and the launcher's exe names. Steam isn't here: it stays open.
pub const LAUNCHERS: [(&str, &[&str]); 5] = [
    ("Epic", &["EpicGamesLauncher.exe"]),
    ("EA App", &["EADesktop.exe"]),
    ("Ubisoft Connect", &["upc.exe", "UbisoftConnect.exe"]),
    ("Battle.net", &["Battle.net.exe"]),
    ("GOG", &["GalaxyClient.exe"]),
];

pub fn has_launcher(store: &str) -> bool {
    LAUNCHERS.iter().any(|(s, _)| *s == store)
}

/// Of `procs`, the ones that are `store`'s launcher.
pub fn pids(store: &str, procs: &[(u32, std::path::PathBuf)]) -> Vec<u32> {
    let Some((_, exes)) = LAUNCHERS.iter().find(|(s, _)| *s == store) else { return Vec::new() };
    let is = |p: &std::path::Path| p.file_name().and_then(|f| f.to_str()).is_some_and(|f| exes.iter().any(|e| e.eq_ignore_ascii_case(f)));
    procs.iter().filter(|(_, p)| is(p)).map(|(pid, _)| *pid).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn finds_only_that_stores_launcher() {
        let procs = vec![
            (1, PathBuf::from(r"C:\Program Files\Epic Games\Launcher\EpicGamesLauncher.exe")),
            (2, PathBuf::from(r"C:\Program Files\Electronic Arts\EA Desktop\eadesktop.exe")),
            (3, PathBuf::from(r"D:\Games\A Game\Game.exe")),
        ];
        assert_eq!(pids("Epic", &procs), [1]);
        assert_eq!(pids("EA App", &procs), [2]);
        assert!(pids("Steam", &procs).is_empty() && !has_launcher("Steam") && has_launcher("GOG"));
    }
}
