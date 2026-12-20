//! The Dock launcher uses the user's own Start menu shortcuts. Scan only
//! while open and load artwork only for the visible page.
use super::*;
use std::{collections::HashMap, path::Path};
use tiny_skia::Pixmap;

struct App {
    name: String,
    path: PathBuf,
}
fn collect(dir: &Path, depth: u32, out: &mut Vec<App>) {
    if depth > 8 || out.len() > 4000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect(&path, depth + 1, out)
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
        {
            let name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            out.push(App { name, path });
        }
    }
}
pub struct Launcher {
    pub overflow: bool,
    apps: Vec<App>,
    filtered: Vec<usize>,
    cache: HashMap<usize, Pixmap>,
    pub query: String,
    pub selected: usize,
    pub top: usize,
}
pub const ROWS: usize = 7;
impl Launcher {
    pub fn new(pins: &[PathBuf], english: bool) -> Self {
        let mut apps: Vec<_> = pins
            .iter()
            .map(|p| App {
                name: p
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                path: p.clone(),
            })
            .collect();
        for (zh, en, target) in [
            ("所有应用", "All apps", "shell:AppsFolder"),
            ("系统设置", "Settings", "ms-settings:"),
        ] {
            apps.push(App {
                name: if english { en } else { zh }.into(),
                path: target.into(),
            });
        }
        let start = apps.len();
        for key in ["APPDATA", "ProgramData"] {
            if let Some(root) = std::env::var_os(key) {
                collect(
                    &PathBuf::from(root).join(r"Microsoft\Windows\Start Menu\Programs"),
                    0,
                    &mut apps,
                );
            }
        }
        apps[start..].sort_by_cached_key(|a| a.name.to_lowercase());
        apps.dedup_by(|a, b| a.name == b.name && a.path == b.path);
        Self::from_apps(apps, false)
    }
    pub fn matches_hidden(&self, dock: &apps::Apps, visible: std::ops::Range<usize>) -> bool {
        self.apps.iter().map(|a| &a.path).eq(dock
            .list
            .iter()
            .enumerate()
            .filter(|(index, _)| !visible.contains(index))
            .map(|(_, item)| &item.path))
    }
    pub fn more(dock: &apps::Apps, visible: std::ops::Range<usize>) -> Self {
        let mut cache = HashMap::new();
        let mut apps = Vec::new();
        for (index, item) in dock.list.iter().enumerate() {
            if visible.contains(&index) {
                continue;
            }
            if let Some(img) = dock.icons.get(&item.path) {
                cache.insert(apps.len(), img.clone());
            }
            let name = if item.title.is_empty() {
                item.path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            } else {
                item.title.clone()
            };
            apps.push(App {
                name,
                path: item.path.clone(),
            });
        }
        let mut list = Self::from_apps(apps, true);
        list.cache = cache;
        list
    }
    pub fn rows(&self) -> usize {
        if self.overflow {
            self.apps.len().clamp(1, ROWS)
        } else {
            ROWS
        }
    }
    fn from_apps(apps: Vec<App>, overflow: bool) -> Self {
        Self {
            overflow,
            filtered: (0..apps.len()).collect(),
            apps,
            cache: HashMap::new(),
            query: String::new(),
            selected: 0,
            top: 0,
        }
    }
    pub fn filter(&mut self, c: char) {
        if c == '\u{8}' {
            self.query.pop();
        } else if !c.is_control() && self.query.len() < 120 {
            self.query.push(c)
        } else {
            return;
        }
        let q = self.query.to_lowercase();
        self.filtered = self
            .apps
            .iter()
            .enumerate()
            .filter_map(|(i, a)| a.name.to_lowercase().contains(&q).then_some(i))
            .collect();
        self.selected = 0;
        self.top = 0;
    }
    pub fn len(&self) -> usize {
        self.filtered.len()
    }
    pub fn step(&mut self, n: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(n)
            .min(self.len().saturating_sub(1));
        self.top = self
            .top
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(self.rows()));
    }
    pub unsafe fn row(&mut self, n: usize) -> Option<(&str, Option<&Pixmap>)> {
        let &i = self.filtered.get(n)?;
        let app = &self.apps[i];
        if let std::collections::hash_map::Entry::Vacant(entry) = self.cache.entry(i) {
            let path = if app.path == Path::new("shell:AppsFolder") {
                PathBuf::from(std::env::var_os("SystemRoot")?).join(r"System32\shell32.dll")
            } else if app.path == Path::new("ms-settings:") {
                PathBuf::from(std::env::var_os("SystemRoot")?)
                    .join(r"ImmersiveControlPanel\SystemSettings.exe")
            } else {
                app.path.clone()
            };
            if let Some(icon) = surface::load_icon(&path) {
                entry.insert(icon);
            }
        }
        Some((&app.name, self.cache.get(&i)))
    }
    pub fn target(&self, n: usize) -> Option<PathBuf> {
        Some(self.apps[*self.filtered.get(n)?].path.clone())
    }
}
#[test]
fn overflow_includes_both_sides_of_scrolled_dock() {
    let mut dock = apps::Apps::load(&std::env::temp_dir().join("boom-overflow-test"));
    dock.list = (0..12)
        .map(|n| apps::App {
            path: n.to_string().into(),
            title: format!("App {n}"),
            hwnd: null_mut(),
        })
        .collect();
    let mut bubble = Launcher::more(&dock, 2..6);
    assert_eq!((bubble.len(), bubble.rows()), (8, 7));
    assert_eq!(bubble.target(1), Some("1".into()));
    assert_eq!(bubble.target(2), Some("6".into()));
    bubble.step(7);
    assert_eq!(bubble.top, 1);
    assert!(bubble.matches_hidden(&dock, 2..6));
    assert!(!bubble.matches_hidden(&dock, 3..7));
    assert_eq!(Launcher::more(&dock, 0..10).rows(), 2);
}
#[test]
fn filter_repositions_keyboard_selection() {
    let mut l = Launcher {
        overflow: false,
        apps: (0..12)
            .map(|n| App {
                name: format!("Code{n}"),
                path: n.to_string().into(),
            })
            .collect(),
        filtered: (0..12).collect(),
        cache: HashMap::new(),
        query: String::new(),
        selected: 0,
        top: 0,
    };
    l.step(10);
    assert_eq!(l.top, 4);
    for c in "code9".chars() {
        l.filter(c);
    }
    assert_eq!(l.len(), 1);
    assert_eq!(l.target(l.selected), Some(PathBuf::from("9")));
    l.filter('x');
    assert_eq!(l.target(l.selected), None);
}
