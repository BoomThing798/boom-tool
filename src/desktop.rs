//! 只列出指定格子的第一层文件。扫描时不解析或打开快捷方式的目标。
use std::{
    ffi::OsStr,
    fs::{self, Metadata},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[cfg(windows)]
use {
    std::os::windows::fs::MetadataExt,
    windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM,
    },
};

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    pub shortcut: bool,
    pub category: String,
    pub kind: String,
    /// Unix 时间戳，纳秒。
    pub modified: i64,
}

fn displayable(name: &OsStr, meta: &Metadata) -> bool {
    #[cfg(windows)]
    if meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0 {
        return false;
    }
    !name.eq_ignore_ascii_case("desktop.ini")
}

pub fn visible(path: &Path) -> Result<bool, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    Ok(displayable(path.file_name().ok_or("缺少名称")?, &meta))
}

pub fn scan(dir: &Path) -> Result<Vec<Entry>, String> {
    let children =
        fs::read_dir(dir).map_err(|e| format!("无法读取目录 {}（{e}）", dir.display()))?;
    let mut entries = Vec::new();
    for child in children.flatten() {
        let Ok(meta) = child.metadata() else { continue };
        let name = child.file_name();
        if displayable(&name, &meta) {
            entries.push(describe(&child.path(), &name, &meta));
        }
    }
    entries.sort_by_cached_key(|e| e.name.to_lowercase());
    Ok(entries)
}

/// 收纳后仍以项目自身的路径和属性为准，保留失效的链接供用户处理。
pub fn inspect(path: &Path) -> Result<Entry, String> {
    let filename = path.file_name().ok_or_else(|| "缺少项目名称".to_owned())?;
    let meta = fs::symlink_metadata(path)
        .map_err(|err| format!("无法读取项目 {}（{err}）", path.display()))?;
    Ok(describe(path, filename, &meta))
}

fn describe(path: &Path, filename: &OsStr, meta: &Metadata) -> Entry {
    #[cfg(windows)]
    let folder = meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0;
    #[cfg(not(windows))]
    let folder = meta.is_dir();

    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let (category, kind, shortcut) = if folder {
        ("文件夹", "文件夹", false)
    } else {
        classify(&ext)
    };
    let name = if shortcut {
        path.file_stem().unwrap_or(filename)
    } else {
        filename
    };
    let modified = meta.modified().map_or(0, |time| {
        let nanos = match time.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i128,
            Err(e) => -(e.duration().as_nanos() as i128),
        };
        nanos.clamp(i64::MIN as i128, i64::MAX as i128) as i64
    });
    Entry {
        path: path.to_owned(),
        name: name.to_string_lossy().into_owned(),
        folder,
        shortcut,
        category: category.to_owned(),
        kind: if kind.is_empty() {
            format!("{} 文件", ext.to_uppercase())
        } else {
            kind.to_owned()
        },
        modified,
    }
}

fn classify(ext: &str) -> (&'static str, &'static str, bool) {
    match ext {
        "lnk" => ("应用程序", "快捷方式", true),
        "url" | "website" => ("应用程序", "网页快捷方式", true),
        "appref-ms" | "pif" => ("应用程序", "程序快捷方式", true),
        "exe" | "com" => ("应用程序", "可执行程序", false),
        "bat" | "cmd" => ("应用程序", "批处理文件", false),
        "ps1" | "vbs" | "wsf" => ("应用程序", "脚本文件", false),
        "msi" | "msix" | "msixbundle" | "appx" | "appxbundle" => ("应用程序", "安装包", false),
        "pdf" => ("文档", "PDF 文档", false),
        "doc" | "docx" | "docm" | "odt" | "wps" | "rtf" => ("文档", "文字文档", false),
        "xls" | "xlsx" | "xlsm" | "ods" | "et" | "csv" | "tsv" => ("文档", "电子表格", false),
        "ppt" | "pptx" | "pptm" | "odp" | "dps" => ("文档", "演示文稿", false),
        "txt" | "md" | "markdown" | "log" => ("文档", "文本文档", false),
        "htm" | "html" | "mhtml" => ("文档", "网页文件", false),
        "ofd" | "epub" | "mobi" => ("文档", "电子文档", false),
        "jpg" | "jpeg" | "jfif" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico"
        | "svg" | "avif" | "heic" | "heif" | "dng" | "raw" | "psd" => {
            ("图片与视频", "图片文件", false)
        }
        "mp4" | "m4v" | "avi" | "mov" | "mkv" | "webm" | "wmv" | "flv" | "mpeg" | "mpg" | "3gp"
        | "rmvb" | "m2ts" => ("图片与视频", "视频文件", false),
        "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "cab" | "lzma"
        | "lz4" => ("压缩包", "压缩文件", false),
        "mp3" | "wav" | "aac" | "m4a" | "flac" | "ogg" | "wma" => ("其他文件", "音频文件", false),
        "" => ("其他文件", "文件", false),
        _ => ("其他文件", "", false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn scans_first_level_and_preserves_shortcuts() {
        let personal = tempdir().unwrap();

        let nested = personal.path().join("资料.lnk");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("内部文档.txt"), []).unwrap();
        fs::write(personal.path().join("Desktop.INI"), []).unwrap();
        fs::write(personal.path().join("程序.v2.LNK"), []).unwrap();
        fs::write(personal.path().join("站点.url"), []).unwrap();

        let result = scan(personal.path()).unwrap();
        assert_eq!(result.len(), 3);
        let program = result.iter().find(|e| e.name == "程序.v2").unwrap();
        assert!(program.shortcut);
        let folder = result.iter().find(|e| e.folder).unwrap();
        assert_eq!(folder.name, "资料.lnk");
        assert!(!folder.shortcut);
        assert_eq!(folder.category, "文件夹");
        let site = result.iter().find(|e| e.name == "站点").unwrap();
        assert!(site.shortcut);
        assert_eq!(site.name, "站点");
        assert_eq!(site.kind, "网页快捷方式");
    }

    #[test]
    fn inspect_keeps_file_extensions_and_handles_missing_items() {
        let dir = tempdir().unwrap();
        for (file, category) in [
            ("工具.exe", "应用程序"),
            ("项目计划.XLSX", "文档"),
            ("照片.HEIC", "图片与视频"),
            ("录屏.mp4", "图片与视频"),
            ("资料.tar.gz", "压缩包"),
            ("未知.xyz", "其他文件"),
            ("无扩展名", "其他文件"),
        ] {
            let path = dir.path().join(file);
            fs::write(&path, []).unwrap();
            let e = inspect(&path).unwrap();
            assert_eq!(e.name, file);
            assert_eq!(e.category, category);
            assert!(!e.shortcut && !e.folder && !e.kind.is_empty());
        }
        assert!(inspect(&dir.path().join("不存在")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn excludes_hidden_and_system_items() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;

        let dir = tempdir().unwrap();
        for (name, flag) in [
            ("hidden.txt", FILE_ATTRIBUTE_HIDDEN),
            ("system.txt", FILE_ATTRIBUTE_SYSTEM),
        ] {
            let path = dir.path().join(name);
            fs::write(&path, []).unwrap();
            let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), flag) }, 0);
        }
        assert!(scan(dir.path()).unwrap().is_empty());
    }
}
