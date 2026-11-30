//! The applications the launcher offers: the desktop entries in the
//! `applications` directories of the XDG data directories, as the desktop
//! entry specification says to find them and which of them to show.
//!
//! Parsing an entry and its `Exec` line is left to the
//! `freedesktop-desktop-entry` crate; which entries there are and which are
//! shown is decided here.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use freedesktop_desktop_entry::DesktopEntry;

/// An application to offer.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    /// The desktop file ID without `.desktop`, e.g. `org.gnome.Evince`:
    /// what its windows' app ids usually are, and what its scope is named
    /// after.
    pub id: String,
    /// `Name=`, in the user's language if the entry has it.
    pub name: String,
    /// `GenericName=`, e.g. "Web Browser".
    pub generic_name: Option<String>,
    /// `Keywords=`, more words to find it by.
    pub keywords: Vec<String>,
    /// `Icon=`: a name to look up in the icon theme, or an absolute path.
    pub icon: Option<String>,
    /// The command line, its field codes expanded for no files.
    pub exec: Vec<String>,
    /// `Terminal=true`: it runs in a terminal.
    pub terminal: bool,
    /// `Path=`, the directory to run it in.
    pub working_dir: Option<PathBuf>,
}

/// What decides which entries are shown, besides the entries themselves.
pub struct Filter<'a> {
    /// The user's languages, as [`crate::canoe::locale_variants`] gives
    /// them, best first.
    pub locales: &'a [String],
    /// The names in `XDG_CURRENT_DESKTOP`, for `OnlyShowIn=` and
    /// `NotShowIn=`.
    pub desktops: &'a [String],
    /// The directories of `PATH`, for `TryExec=`.
    pub path: &'a [PathBuf],
}

/// How deep to look into subdirectories of `applications`, which a
/// symbolic link could make go on forever.
const MAX_DEPTH: usize = 8;

/// The applications in this session's data directories, sorted by name.
pub fn installed() -> Vec<App> {
    let locales = crate::canoe::locale_variants();
    let desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect();
    let path: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    let filter = Filter {
        locales: &locales,
        desktops: &desktops,
        path: &path,
    };
    load(&crate::canoe::xdg_data_dirs(), &filter)
}

/// The applications in the `applications` directories of `data_dirs` that
/// `filter` lets through, sorted by name. An entry in an earlier directory
/// hides those with the same desktop file ID in later ones, even if it isn't
/// shown itself: that is how `Hidden=true` in `~/.local/share` removes an
/// application.
pub fn load(data_dirs: &[PathBuf], filter: &Filter) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in data_dirs {
        let mut files = Vec::new();
        collect_entries(&dir.join("applications"), "", 0, &mut files);
        for (id, path) in files {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(app) = read_app(id, &path, filter) {
                apps.push(app);
            }
        }
    }
    apps.sort_by_cached_key(|app| (app.name.to_lowercase(), app.id.clone()));
    apps
}

/// The desktop entries under `dir`, with their desktop file IDs: their
/// paths relative to the `applications` directory, `/` replaced by `-`.
fn collect_entries(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        if path.is_dir() {
            collect_entries(&path, &format!("{prefix}{name}-"), depth + 1, out);
        } else if let Some(stem) = name.strip_suffix(".desktop") {
            out.push((format!("{prefix}{stem}"), path));
        }
    }
}

/// The application the entry at `path` describes, if it is one to show.
fn read_app(id: String, path: &Path, filter: &Filter) -> Option<App> {
    let entry = DesktopEntry::from_path(path, Some(filter.locales)).ok()?;
    if entry.type_() != Some("Application") || entry.hidden() || entry.no_display() {
        return None;
    }
    let names_desktop = |names: Vec<&str>| {
        names.iter().any(|name| {
            filter
                .desktops
                .iter()
                .any(|desktop| desktop.eq_ignore_ascii_case(name))
        })
    };
    if entry
        .only_show_in()
        .is_some_and(|names| !names_desktop(names))
    {
        return None;
    }
    if entry.not_show_in().is_some_and(names_desktop) {
        return None;
    }
    if let Some(try_exec) = entry.try_exec() {
        if !is_executable(try_exec, filter.path) {
            return None;
        }
    }
    let exec = entry
        .parse_exec_with_uris(&[], filter.locales)
        .ok()
        .filter(|argv| !argv.is_empty())?;
    let name = entry.name(filter.locales)?.into_owned();
    let nonempty = |s: Option<std::borrow::Cow<str>>| {
        s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    };
    Some(App {
        generic_name: nonempty(entry.generic_name(filter.locales)),
        keywords: entry
            .keywords(filter.locales)
            .unwrap_or_default()
            .into_iter()
            .map(|word| word.trim().to_string())
            .filter(|word| !word.is_empty())
            .collect(),
        icon: entry.icon().map(str::to_string).filter(|s| !s.is_empty()),
        terminal: entry.terminal(),
        working_dir: entry.path().filter(|s| !s.is_empty()).map(PathBuf::from),
        exec,
        name,
        id,
    })
}

/// Whether `program` names an executable file: as a path if it has a `/`,
/// otherwise in one of the directories of `path`.
fn is_executable(program: &str, path: &[PathBuf]) -> bool {
    let executable = |file: &Path| {
        file.metadata()
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        return executable(Path::new(program));
    }
    path.iter().any(|dir| executable(&dir.join(program)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("canoe-launcher-apps-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        /// Write `content` to `path`, below the scratch directory.
        fn write(&self, path: &str, content: &str) -> PathBuf {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            path
        }

        fn path(&self, path: &str) -> PathBuf {
            self.0.join(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn entry(name: &str, extra: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName={name}\nExec={name}\n{extra}")
    }

    fn load_with(dirs: &[PathBuf], desktops: &[&str], path: &[PathBuf]) -> Vec<App> {
        let locales = vec!["de_DE".to_string(), "de".to_string()];
        let desktops: Vec<String> = desktops.iter().map(|d| d.to_string()).collect();
        load(
            dirs,
            &Filter {
                locales: &locales,
                desktops: &desktops,
                path,
            },
        )
    }

    fn names(apps: &[App]) -> Vec<&str> {
        apps.iter().map(|app| app.name.as_str()).collect()
    }

    #[test]
    fn reads_what_the_launcher_needs() {
        let scratch = Scratch::new("fields");
        scratch.write(
            "data/applications/org.mozilla.firefox.desktop",
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Firefox\n\
             GenericName=Web Browser\n\
             GenericName[de]=Webbrowser\n\
             Keywords=Internet;WWW;\n\
             Icon=firefox\n\
             Exec=firefox --name \"Mozilla Firefox\" %u\n\
             Path=/tmp\n\
             \n\
             [Desktop Action new-window]\n\
             Name=New Window\n\
             Exec=firefox --new-window %u\n",
        );
        let apps = load_with(&[scratch.path("data")], &[], &[]);
        assert_eq!(
            apps,
            vec![App {
                id: "org.mozilla.firefox".to_string(),
                name: "Firefox".to_string(),
                generic_name: Some("Webbrowser".to_string()),
                keywords: vec!["Internet".to_string(), "WWW".to_string()],
                icon: Some("firefox".to_string()),
                exec: vec![
                    "firefox".to_string(),
                    "--name".to_string(),
                    "Mozilla Firefox".to_string()
                ],
                terminal: false,
                working_dir: Some(PathBuf::from("/tmp")),
            }]
        );
    }

    #[test]
    fn ids_of_entries_in_subdirectories_join_the_path_with_dashes() {
        let scratch = Scratch::new("subdirs");
        scratch.write("data/applications/kde/okular.desktop", &entry("Okular", ""));
        let apps = load_with(&[scratch.path("data")], &[], &[]);
        assert_eq!(apps[0].id, "kde-okular");
    }

    #[test]
    fn earlier_directories_hide_entries_with_the_same_id() {
        let scratch = Scratch::new("shadow");
        scratch.write("home/applications/foot.desktop", &entry("My Foot", ""));
        scratch.write("sys/applications/foot.desktop", &entry("Foot", ""));
        scratch.write(
            "home/applications/gone.desktop",
            &entry("Gone", "Hidden=true"),
        );
        scratch.write("sys/applications/gone.desktop", &entry("Gone", ""));
        scratch.write("sys/applications/xterm.desktop", &entry("XTerm", ""));
        let apps = load_with(&[scratch.path("home"), scratch.path("sys")], &[], &[]);
        assert_eq!(names(&apps), vec!["My Foot", "XTerm"]);
    }

    #[test]
    fn leaves_out_entries_not_to_show() {
        let scratch = Scratch::new("filter");
        let dir = "data/applications";
        scratch.write(&format!("{dir}/a.desktop"), &entry("Shown", ""));
        scratch.write(
            &format!("{dir}/b.desktop"),
            &entry("NoDisplay", "NoDisplay=true"),
        );
        scratch.write(
            &format!("{dir}/c.desktop"),
            "[Desktop Entry]\nType=Link\nName=Link\nURL=https://example.com\n",
        );
        scratch.write(
            &format!("{dir}/d.desktop"),
            &entry("Only GNOME", "OnlyShowIn=GNOME;"),
        );
        scratch.write(
            &format!("{dir}/e.desktop"),
            &entry("Only Canoe", "OnlyShowIn=GNOME;Canoe;"),
        );
        scratch.write(
            &format!("{dir}/f.desktop"),
            &entry("Not Canoe", "NotShowIn=canoe;"),
        );
        scratch.write(
            &format!("{dir}/g.desktop"),
            "[Desktop Entry]\nType=Application\nName=No Exec\n",
        );
        scratch.write(&format!("{dir}/h.txt"), &entry("Not an entry", ""));
        let apps = load_with(&[scratch.path("data")], &["canoe"], &[]);
        assert_eq!(names(&apps), vec!["Only Canoe", "Shown"]);
    }

    #[test]
    fn try_exec_must_name_an_executable() {
        let scratch = Scratch::new("tryexec");
        let bin = scratch.write("bin/present", "#!/bin/sh\n");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        scratch.write("bin/not-executable", "");
        let dir = "data/applications";
        scratch.write(
            &format!("{dir}/a.desktop"),
            &entry("Present", "TryExec=present"),
        );
        let absolute = format!("TryExec={}", bin.display());
        scratch.write(&format!("{dir}/b.desktop"), &entry("Absolute", &absolute));
        scratch.write(
            &format!("{dir}/c.desktop"),
            &entry("Missing", "TryExec=missing"),
        );
        scratch.write(
            &format!("{dir}/d.desktop"),
            &entry("Not Executable", "TryExec=not-executable"),
        );
        let apps = load_with(&[scratch.path("data")], &[], &[scratch.path("bin")]);
        assert_eq!(names(&apps), vec!["Absolute", "Present"]);
    }

    #[test]
    fn sorts_by_name_ignoring_case() {
        let scratch = Scratch::new("sort");
        scratch.write("data/applications/1.desktop", &entry("zathura", ""));
        scratch.write("data/applications/2.desktop", &entry("Alacritty", ""));
        scratch.write("data/applications/3.desktop", &entry("btop", ""));
        let apps = load_with(&[scratch.path("data")], &[], &[]);
        assert_eq!(names(&apps), vec!["Alacritty", "btop", "zathura"]);
    }
}
