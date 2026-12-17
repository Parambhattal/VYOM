//! What `open NAME` starts on Windows (drive mode): a known folder, a Start
//! menu shortcut whose name matches, or the name itself for the shell to
//! find (App Paths and PATH: `notepad`, `calc`, `mspaint`).
//!
//! OS-neutral: the caller lists the shortcuts and the user's folders; the
//! `win` module starts what this picks.

use std::path::{Path, PathBuf};

/// What to hand to the shell.
#[derive(Debug, Clone, PartialEq)]
pub enum Launch {
    /// A folder or a shortcut file.
    Path(PathBuf),
    /// A bare command for the shell to resolve.
    Command(String),
}

/// Lowercase, without `.exe` / `.lnk`, quotes and extra spaces.
pub fn normalize(name: &str) -> String {
    let n = name.trim().trim_matches('"').trim().to_lowercase();
    let n = n.strip_suffix(".exe").or_else(|| n.strip_suffix(".lnk")).unwrap_or(&n);
    n.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Common spoken names for apps whose shortcut or command differs.
fn alias(n: &str) -> Option<&'static str> {
    Some(match n {
        "chrome" | "google chrome" => "google chrome",
        "edge" | "microsoft edge" => "microsoft edge",
        "word" | "microsoft word" => "word",
        "excel" | "microsoft excel" => "excel",
        "powerpoint" | "microsoft powerpoint" => "powerpoint",
        "calculator" => "calc",
        "paint" => "mspaint",
        "file explorer" | "explorer" | "files" => "explorer",
        "command prompt" | "cmd" => "cmd",
        "settings" => "ms-settings:",
        "terminal" | "windows terminal" => "wt",
        _ => return None,
    })
}

/// The user's folders by the names people say.
fn known_folder(n: &str, home: &Path) -> Option<PathBuf> {
    let sub = match n {
        "downloads" | "download" => "Downloads",
        "documents" | "my documents" => "Documents",
        "desktop" => "Desktop",
        "pictures" | "photos" => "Pictures",
        "music" => "Music",
        "videos" => "Videos",
        "home" => return Some(home.to_path_buf()),
        _ => return None,
    };
    Some(home.join(sub))
}

/// Pick what to start for `name`. `shortcuts` are the Start menu's .lnk
/// files; `home` is the user's profile folder; `exists` says whether a path
/// is there.
pub fn resolve(name: &str, shortcuts: &[PathBuf], home: &Path, exists: &dyn Fn(&Path) -> bool) -> Option<Launch> {
    let raw = name.trim().trim_matches('"').trim();
    if raw.is_empty() {
        return None;
    }
    // A full path the brain read off the screen.
    let as_path = Path::new(raw);
    if as_path.is_absolute() && exists(as_path) {
        return Some(Launch::Path(as_path.to_path_buf()));
    }
    // A web link or mail draft the brain checked (open_links.link_error):
    // the shell hands it to the default browser or mail app. `&` and `%`
    // belong in a query string; the shell never runs a link as a command.
    if is_link(raw) {
        return Some(Launch::Command(raw.to_string()));
    }
    let n = normalize(raw);
    if let Some(dir) = known_folder(&n, home).filter(|d| exists(d)) {
        return Some(Launch::Path(dir));
    }
    let wanted = alias(&n).map(str::to_string).unwrap_or_else(|| n.clone());
    let stem = |p: &PathBuf| {
        p.file_stem()
            .map(|s| normalize(&s.to_string_lossy()))
            .unwrap_or_default()
    };
    // Uninstallers and help links share names with the apps: never those.
    let usable = |p: &&PathBuf| {
        let s = stem(p);
        !s.contains("uninstall") && !s.contains("readme") && !s.contains("help")
    };
    for key in [&wanted, &n] {
        if let Some(p) = shortcuts.iter().filter(usable).find(|p| stem(p) == **key) {
            return Some(Launch::Path(p.clone()));
        }
    }
    // "word" finds "Word 2016"; the shortest name wins ("Word" over "WordPad").
    let mut close: Vec<&PathBuf> = shortcuts
        .iter()
        .filter(usable)
        .filter(|p| {
            let s = stem(p);
            s.split(' ').next() == Some(wanted.as_str()) || s.starts_with(&format!("{wanted} "))
        })
        .collect();
    close.sort_by_key(|p| stem(p).len());
    if let Some(p) = close.first() {
        return Some(Launch::Path((*p).clone()));
    }
    // Let the shell resolve it (App Paths, PATH, URI schemes).
    let cmd = alias(&n).unwrap_or(raw);
    if cmd.contains(['&', '|', '<', '>', '^', '%', '\n', '\r']) {
        return None;
    }
    Some(Launch::Command(cmd.to_string()))
}

/// The installed app named `name` in Windows' Apps folder (what the Start
/// menu lists, Store apps such as WhatsApp included), as (display name,
/// app id) pairs. Returns its app id: an exact name first, then a name that
/// starts with it ("whatsapp" finds "WhatsApp Beta" only when there is no
/// "WhatsApp"); the shortest wins.
pub fn pick_app(name: &str, apps: &[(String, String)]) -> Option<String> {
    let n = normalize(name);
    if n.is_empty() {
        return None;
    }
    let wanted = alias(&n).map(str::to_string).unwrap_or_else(|| n.clone());
    let usable = |(shown, _): &&(String, String)| {
        let s = normalize(shown);
        !s.contains("uninstall") && !s.contains("readme") && !s.contains("help")
    };
    for key in [&n, &wanted] {
        if let Some((_, id)) = apps.iter().filter(usable).find(|(shown, _)| normalize(shown) == **key) {
            return Some(id.clone());
        }
    }
    let mut close: Vec<&(String, String)> = apps
        .iter()
        .filter(usable)
        .filter(|(shown, _)| normalize(shown).starts_with(&format!("{n} ")))
        .collect();
    close.sort_by_key(|(shown, _)| shown.len());
    close.first().map(|(_, id)| id.clone())
}

/// An http, https or mailto address with nothing a shell or a quote could
/// read differently: no spaces, quotes, angle brackets, carets or control
/// characters.
pub fn is_link(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    let scheme = ["https://", "http://", "mailto:"].iter().any(|p| lower.starts_with(p));
    scheme
        && s.len() > 8
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "\"<>^`|\\".contains(c))
}

/// Every .lnk under `dirs`, a few folders deep (the Start menu's layout).
pub fn shortcuts(dirs: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 4 {
                    walk(&p, depth + 1, out);
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        walk(d, 0, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lnk(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|n| PathBuf::from(format!("/start/{n}.lnk"))).collect()
    }

    #[test]
    fn known_folders_shortcuts_and_commands() {
        let home = Path::new("/home/u");
        let all = |_: &Path| true;
        let links = lnk(&[
            "Google Chrome",
            "Uninstall Google Chrome",
            "Word",
            "WordPad",
            "Visual Studio Code",
        ]);
        assert_eq!(
            resolve("Downloads", &links, home, &all),
            Some(Launch::Path(home.join("Downloads")))
        );
        assert_eq!(
            resolve("chrome", &links, home, &all),
            Some(Launch::Path("/start/Google Chrome.lnk".into()))
        );
        assert_eq!(
            resolve("Visual Studio Code", &links, home, &all),
            Some(Launch::Path("/start/Visual Studio Code.lnk".into()))
        );
        assert_eq!(
            resolve("word", &links, home, &all),
            Some(Launch::Path("/start/Word.lnk".into()))
        );
        assert_eq!(
            resolve("Notepad", &links, home, &all),
            Some(Launch::Command("Notepad".into()))
        );
        assert_eq!(
            resolve("calculator", &links, home, &all),
            Some(Launch::Command("calc".into()))
        );
        assert_eq!(resolve("notepad & del x", &links, home, &all), None, "no shell syntax");
        assert_eq!(resolve("  ", &links, home, &all), None);
    }

    #[test]
    fn uninstallers_are_never_picked() {
        let home = Path::new("/home/u");
        let links = lnk(&["Uninstall Zoom"]);
        assert_eq!(
            resolve("zoom", &links, home, &|_: &Path| true),
            Some(Launch::Command("zoom".into()))
        );
    }

    #[test]
    fn links_go_to_the_shell_whole() {
        let home = PathBuf::from("/home");
        let yt = "https://www.youtube.com/results?search_query=tmkoc+episode%20100&sp=x";
        assert_eq!(resolve(yt, &[], &home, &|_| false), Some(Launch::Command(yt.into())));
        assert!(is_link("mailto:a@b.com?subject=Hi"));
        assert!(!is_link("https://x.com/a b"));
        assert!(!is_link("https://x.com/\"&calc"));
        assert!(!is_link("file:///c:/windows"));
        // Not a link: the old rule still refuses shell characters.
        assert_eq!(resolve("calc & notepad", &[], &home, &|_| false), None);
    }

    #[test]
    fn store_apps_are_found_by_name_in_the_apps_folder() {
        let apps: Vec<(String, String)> = [
            ("WhatsApp", "5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App"),
            ("WhatsApp Beta", "5319275A.51895FA4EA97F_cv1g1gvanyjgm!App"),
            ("Spotify Music", "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"),
            ("Uninstall Spotify", "x"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        assert_eq!(
            pick_app("WhatsApp", &apps).as_deref(),
            Some("5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App")
        );
        assert_eq!(
            pick_app("whatsapp.exe", &apps).as_deref(),
            Some("5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App")
        );
        assert_eq!(
            pick_app("spotify", &apps).as_deref(),
            Some("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify")
        );
        assert_eq!(pick_app("telegram", &apps), None);
        assert_eq!(pick_app("", &apps), None);
    }
}
