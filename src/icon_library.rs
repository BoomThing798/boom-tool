//! Offline Tabler index. Only the requested page is rasterized.
use crate::{Badge, IconCatalog, IconPage};
use slint::{ComponentHandle, Image, ModelRc, SharedPixelBuffer, SharedString, VecModel};
use std::sync::LazyLock;

const PAGE: usize = 40;
static ICONS: LazyLock<Vec<(&str, &str)>> = LazyLock::new(|| {
    include_str!("../assets/tabler/icons.tsv")
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect()
});

const COMMON: &str = "folder folders apps layout-grid device-desktop code terminal devices device-gamepad-2 puzzle music headphones video camera photo palette brush book file-text notes calendar clock checklist mail message-circle brand-wechat brand-qq brand-github brand-vscode brand-windows world cloud download briefcase tools settings heart star bookmark home";
const SEARCH: &str = include_str!("../assets/tabler/keywords.txt");

pub fn bind<'a, C: ComponentHandle>(ui: &'a C)
where
    IconCatalog<'a>: slint::Global<'a, C>,
{
    let library = ui.global::<IconCatalog>();
    library.set_license(include_str!("../assets/tabler/LICENSE").into());
    library.on_lookup(|query, page| lookup(&query, page));
}

pub fn symbol(name: &str) -> Option<Badge> {
    let i = ICONS.binary_search_by_key(&name, |(key, _)| *key).ok()?;
    let (key, body) = ICONS[i];
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24" width="24" height="24">{body}</svg>"#
    );
    let tree = resvg::usvg::Tree::from_str(&svg, &Default::default()).ok()?;
    let mut pix = resvg::tiny_skia::Pixmap::new(64, 64)?;
    let scale = 64. / 24.;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pix.as_mut(),
    );
    Some(Badge {
        kind: -1,
        symbol: SharedString::from(key),
        picture: Image::from_rgba8_premultiplied(SharedPixelBuffer::clone_from_slice(
            pix.data(),
            64,
            64,
        )),
    })
}

fn matches(query: &str) -> Vec<&'static str> {
    let text = query.trim().to_lowercase().replace('_', "-");
    let mut names = Vec::new();
    if text.is_empty() {
        names.extend(
            COMMON
                .split_whitespace()
                .filter(|key| ICONS.binary_search_by_key(key, |(key, _)| *key).is_ok()),
        );
        let featured = names.len();
        for &(name, _) in ICONS.iter() {
            if !names[..featured].contains(&name) {
                names.push(name);
            }
        }
        return names;
    }
    let words: Vec<Vec<&str>> = text
        .split_whitespace()
        .map(|word| {
            SEARCH
                .lines()
                .filter_map(|line| line.split_once(' '))
                .find(|(keys, _)| keys.split('|').any(|k| k == word))
                .map_or_else(
                    || vec![word],
                    |(_, terms)| terms.split_whitespace().collect(),
                )
        })
        .collect();
    let mut ranked = Vec::new();
    for &(name, _) in ICONS.iter() {
        if words
            .iter()
            .all(|alternatives| alternatives.iter().any(|word| name.contains(word)))
        {
            let exact = words[0].contains(&name);
            let prefix = words[0].iter().any(|term| name.starts_with(term));
            ranked.push((!exact, !prefix, name.len(), name));
        }
    }
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, _, _, name)| name).collect()
}

fn lookup(query: &str, page: i32) -> IconPage {
    let names = matches(query);
    let items = names
        .iter()
        .skip(page.max(0) as usize * PAGE)
        .take(PAGE)
        .filter_map(|name| symbol(name))
        .collect::<Vec<_>>();
    IconPage {
        items: ModelRc::new(VecModel::from(items)),
        total: names.len() as i32,
        pages: names.len().div_ceil(PAGE) as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;
    #[test]
    fn offline_search_and_paging() {
        let all = matches("");
        assert_eq!(all.len(), 7009);
        assert_eq!(
            all.iter().collect::<std::collections::HashSet<_>>().len(),
            all.len()
        );
        assert_eq!(matches(" 文件夹 ")[0], "folder");
        assert!(matches("游戏").contains(&"device-gamepad-2"));
        assert_eq!(matches(" GitHub ")[0], "brand-github");
        assert_eq!(matches("device gamepad")[0], "device-gamepad");
        assert!(matches("no-such-icon-1234").is_empty());
        assert_eq!(lookup("", 0).items.row_count(), PAGE);
        assert_eq!(lookup("", 175).items.row_count(), 9);
        assert!(symbol("../folder").is_none());
    }
    #[test]
    fn icon_name_survives_reopening() {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::storage::Storage::open(tmp.path()).unwrap();
        let icon = symbol("music").unwrap();
        db.set("grid.3.badge", &crate::group_icon::encode(&icon).unwrap())
            .unwrap();
        let badge = crate::group_icon::load(&db, 3, false).unwrap();
        assert_eq!(badge.symbol, "music");
        assert_eq!(badge.picture.size().width, 64);
    }
    #[test]
    #[ignore = "render the entire bundled collection"]
    fn render_catalog() {
        for &(key, _) in ICONS.iter() {
            let image = symbol(key).unwrap_or_else(|| panic!("{key}"));
            assert!(
                image
                    .picture
                    .to_rgba8()
                    .unwrap()
                    .as_bytes()
                    .chunks_exact(4)
                    .any(|p| p[3] > 0),
                "{key}"
            );
        }
    }
}
