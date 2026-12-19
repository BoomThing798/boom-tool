//! Public shortcuts stay in their managed folders. A disposable replica moves
//! between a private cache and the personal desktop. Neither end is overwritten.
use super::*;
use crate::{identity::replica, relocate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const JOURNAL: &str = "desktop.replicas.v1";
type Positions = Vec<(PathBuf, (i32, i32))>;

#[derive(Clone, Serialize, Deserialize)]
struct Copy {
    file: String,
    desktop: PathBuf,
    stamp: String,
}

fn shortcut(p: &Path) -> bool {
    p.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"))
}

fn target(row: &Tracked, personal: &Path, used: &mut HashSet<String>) -> Result<PathBuf, String> {
    let name = relocate::valid_name(row.original.file_name().ok_or("缺少快捷方式名称")?)?;
    let stem = row
        .original
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("没有名称")?;
    let ext = &name[stem.len()..];
    for i in 0..10000 {
        let candidate = if i == 0 {
            name.to_owned()
        } else {
            let suffix = format!(" (Boom {i}){ext}");
            let mut stem = stem;
            while stem.encode_utf16().count() + suffix.encode_utf16().count() > 255 {
                stem = &stem[..stem.char_indices().next_back().ok_or("文件名过长")?.0];
            }
            format!("{stem}{suffix}")
        };
        let dest = personal.join(&candidate);
        if used.insert(candidate.to_lowercase())
            && !present(&dest)?
            && !present(&row.original.with_file_name(candidate))?
        {
            return Ok(dest);
        }
    }
    Err("没有可用的桌面副本名称".into())
}

pub(super) fn sync(
    db: &Storage,
    personal: &Path,
    expose: bool,
    shell: bool,
) -> Result<Positions, String> {
    let public = desktop_position::public().ok_or("无法定位公共桌面")?;
    run(db, personal, &public, expose, shell)
}

pub(super) fn run(
    db: &Storage,
    personal: &Path,
    public: &Path,
    expose: bool,
    shell: bool,
) -> Result<Positions, String> {
    if personal
        .as_os_str()
        .eq_ignore_ascii_case(public.as_os_str())
    {
        return Err("个人与公共桌面路径重合".into());
    }
    let before = db.get(JOURNAL)?.unwrap_or_else(|| "{}".into());
    let mut copies: std::collections::BTreeMap<String, Copy> =
        serde_json::from_str(&before).map_err(|_| "副本记录无效，保留桌面现状")?;
    if copies.is_empty() && !expose {
        return Ok(vec![]);
    }
    let rows = db.tracked()?;
    let mut used = rows
        .iter()
        .filter(|r| r.original.parent() == Some(personal))
        .filter_map(|r| r.original.file_name())
        .map(|s| s.to_string_lossy().to_lowercase())
        .collect::<HashSet<_>>();
    let cache = db.root().join("DesktopCache");
    let mut errors = vec![];
    let mut requests = vec![];
    let mut groups = HashSet::new();
    let mut keys = HashSet::new();
    for mut row in rows {
        if !row
            .original
            .parent()
            .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(public.as_os_str()))
        {
            continue;
        }
        let action = (|| -> Outcome {
            if prune_link(db, &row)? {
                return Ok(());
            }
            let dir = row.path.parent().ok_or("缺少收纳目录")?;
            if !groups.contains(dir) {
                if !collection::managed(db, &row.path)? {
                    return Err("原收纳格子不存在".into());
                }
                groups.insert(dir.to_owned());
            }
            let key = match &row.key {
                Some(k) => k.clone(),
                None if row.state == STORED => {
                    let k = identity::key(&row.path)?;
                    db.mark(&row.path, &k, None, STORED)?;
                    row.key = Some(k.clone());
                    k
                }
                None => return Err("缺少原件身份".into()),
            };
            if !keys.insert(key.clone()) {
                return Err("重复的快捷方式身份".into());
            }
            if reconcile(db, &row, &key)? != STORED {
                return Ok(());
            }
            row.state = STORED;
            if !shortcut(&row.original) || !key.ends_with(":f") {
                if expose {
                    return Err("公共桌面的非快捷方式仍保存在收纳目录，可手动还原".into());
                }
                return Ok(());
            }
            let old = copies.get(&key).cloned();
            if let Some(copy) = &old {
                let leaf = Path::new(&copy.file);
                if leaf.file_name() != Some(leaf.as_os_str())
                    || !shortcut(leaf)
                    || copy.desktop.parent() != Some(personal)
                    || !shortcut(&copy.desktop)
                    || !copy
                        .file
                        .starts_with(&format!("{:x}-", Sha256::digest(key.as_bytes())))
                {
                    return Err("副本不在预期目录，保留现状".into());
                }
                relocate::check_path(&copy.desktop)?;
                relocate::valid_name(leaf.as_os_str())?;
                relocate::valid_name(copy.desktop.file_name().ok_or("没有名称")?)?;
            } else if !expose {
                return Ok(());
            }
            let dest = if expose {
                Some(target(&row, personal, &mut used)?)
            } else {
                None
            };
            requests.push((row.clone(), key, old, dest));
            Ok(())
        })();
        if let Err(e) = action {
            errors.push(format!("{}　{e}", row.original.display()));
        }
    }
    if !requests.is_empty() {
        fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    }
    let prepared = batch::parallel(requests, |group| {
        group
            .into_iter()
            .map(|(row, key, old, dest)| {
                let action = prepare(&cache, &row, &key, old, dest);
                (row, key, action)
            })
            .collect()
    });
    let mut positions = vec![];
    let mut saved = vec![];
    let mut plans = vec![];
    let desktop = std::cell::OnceCell::new();
    for (mut row, key, action) in prepared {
        match action {
            Err(e) => errors.push(format!("{}　{e}", row.original.display())),
            Ok(Action::Keep) => {}
            Ok(Action::Release) => {
                copies.remove(&key);
            }
            Ok(Action::Visible(path)) => {
                if let Some(pos) = row.position {
                    positions.push((path, pos));
                }
            }
            Ok(Action::Move(copy, file)) => {
                let (dst, pos) = if expose {
                    (copy.desktop.clone(), row.position)
                } else {
                    if shell
                        && let Some(position) = desktop
                            .get_or_init(desktop_position::Desktop::open)
                            .as_ref()
                            .and_then(|d| d.position(&copy.desktop))
                        && row.position != Some(position)
                    {
                        row.position = Some(position);
                        saved.push(row);
                    }
                    (cache.join(&copy.file), None)
                };
                plans.push((file, dst, pos));
                copies.insert(key, copy);
            }
        }
    }
    drop(desktop);
    let after = serde_json::to_string(&copies).map_err(|e| e.to_string())?;
    if after != before {
        db.set(JOURNAL, &after)?;
    }
    db.mark_batch(&saved)?;
    // No new name is published until its ID and digest are committed. Keep
    // the same verified handles locked across the transaction and rename.
    if !plans.is_empty() {
        let dest = replica::Destination::open(if expose { personal } else { &cache })?;
        let results = batch::parallel(plans, |group| {
            group
                .into_iter()
                .map(|(file, path, pos)| {
                    let result = dest.publish(file, &path);
                    (path, pos, result)
                })
                .collect()
        });
        for (path, pos, result) in results {
            match result {
                Ok(()) => {
                    if let Some(pos) = pos {
                        positions.push((path, pos));
                    }
                }
                Err(e) => errors.push(format!("{}　{e}", path.display())),
            }
        }
    }
    if errors.is_empty() {
        Ok(positions)
    } else {
        if shell && !positions.is_empty() {
            desktop_position::restore(&positions);
        }
        errors.truncate(5);
        Err(errors.join("\n"))
    }
}

enum Action {
    Keep,
    Release,
    Visible(PathBuf),
    Move(Copy, fs::File),
}

fn prepare(
    cache: &Path,
    row: &Tracked,
    key: &str,
    old: Option<Copy>,
    dest: Option<PathBuf>,
) -> Result<Action, String> {
    if let Some(mut copy) = old {
        let cached = cache.join(&copy.file);
        if present(&cached)? {
            let Some(ref dest) = dest else {
                return Ok(Action::Keep);
            };
            if replica::same_content(&row.path, key, &copy.stamp)?
                && let Some(file) = replica::verified(&cached, &copy.stamp)?
            {
                copy.desktop = dest.clone();
                return Ok(Action::Move(copy, file));
            }
        } else if present(&copy.desktop)? {
            if identity::key(&row.path)? != key {
                return Err("收纳原件身份变化，保留桌面副本".into());
            }
            if let Some(file) = replica::verified(&copy.desktop, &copy.stamp)? {
                return if dest.is_some() {
                    Ok(Action::Visible(copy.desktop))
                } else {
                    Ok(Action::Move(copy, file))
                };
            }
        }
    }
    let Some(desktop) = dest else {
        return Ok(Action::Release);
    };
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file = format!(
        "{:x}-{nonce}.{}",
        Sha256::digest(key.as_bytes()),
        row.original.extension().unwrap().to_string_lossy()
    );
    let (stamp, handle) = replica::create(&row.path, key, &cache.join(&file))?;
    Ok(Action::Move(
        Copy {
            file,
            desktop,
            stamp,
        },
        handle,
    ))
}
