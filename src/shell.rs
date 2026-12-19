//! Windows Shell 交互。图标提取只读，不启动程序、不解析远程快捷方式目标。
use image::{RgbaImage, imageops};
use std::{
    fs,
    io::Read,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};
use windows::{
    Win32::{
        Foundation::{RPC_E_CHANGED_MODE, SIZE},
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
            DeleteDC, GetDIBits, GetObjectW, HBITMAP,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
        },
        System::{Com::*, Environment::ExpandEnvironmentStringsW},
        UI::{
            Shell::*,
            WindowsAndMessaging::{GetIconInfo, HICON, ICONINFO, SW_SHOWNORMAL},
        },
    },
    core::{HSTRING, Interface, Owned, PCWSTR},
};

pub fn show_desktop() -> Result<(), String> {
    let _com = Apartment::enter()?;
    unsafe {
        let shell: IShellDispatch4 =
            CoCreateInstance(&Shell, None, CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER)
                .map_err(|e| e.to_string())?;
        shell.ToggleDesktop().map_err(|e| e.to_string())
    }
}

pub(crate) struct Apartment(bool);

impl Apartment {
    pub(crate) fn enter() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        // UI 框架可能已在本线程使用另一种模式初始化 COM。
        if hr == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        hr.ok()
            .map_err(|e| format!("无法初始化 Windows Shell（{e}）"))?;
        Ok(Self(true))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn checked(path: &Path) -> Result<HSTRING, String> {
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err("需要完整的 Windows 文件路径".into());
    }
    Ok(HSTRING::from(path))
}

/// 始终交给系统处理文件本身，保留 .lnk 的参数、工作目录和用户的文件关联。
pub fn open(path: &Path) -> Result<(), String> {
    execute(checked(path)?, path)
}
pub fn releases() -> Result<(), String> {
    let url = "https://github.com/BoomThing798/boom-tool/releases";
    execute(HSTRING::from(url), Path::new(url))
}
fn execute(name: HSTRING, path: &Path) -> Result<(), String> {
    let _com = Apartment::enter()?;
    let code = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::null(),
            &name,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    }
    .0 as isize;
    if code > 32 {
        return Ok(());
    }
    let reason = match code {
        2 | 3 => "文件或目标路径不存在",
        5 => "访问被拒绝",
        0 | 8 => "系统资源不足",
        11 => "程序格式无效",
        26 => "文件正在被占用",
        27 | 31 => "请先设置此类文件的默认应用",
        28..=30 => "关联的应用未响应",
        32 => "缺少程序依赖",
        _ => "系统无法启动此项目",
    };
    Err(format!("无法打开 {}，{reason}（{code}）", path.display()))
}

/// 使用完整 PIDL 选择桌面项目本身，支持文件夹、空格、逗号及中文路径。
pub fn reveal(path: &Path) -> Result<(), String> {
    let name = checked(path)?;
    let _com = Apartment::enter()?;
    let mut pidl = ptr::null_mut();
    unsafe {
        let parsed = SHParseDisplayName(&name, None, &mut pidl, 0, None);
        if pidl.is_null() {
            return Err(format!("找不到项目 {}", path.display()));
        }
        let result = parsed.and_then(|_| SHOpenFolderAndSelectItems(pidl, None, 0));
        CoTaskMemFree(Some(pidl.cast()));
        result.map_err(|e| format!("无法在资源管理器中定位 {}（{e}）", path.display()))
    }
}

// 只允许读取本地、已落盘的资源。先检查根盘，再逐级排除目录联接和云占位文件。
fn local(path: &Path) -> Option<fs::Metadata> {
    checked(path).ok()?;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    let root = HSTRING::from(format!("{}:\\", letter as char).as_str());
    if unsafe { PathIsNetworkPathW(&root) }.as_bool() {
        return None;
    }
    let skip = FILE_ATTRIBUTE_REPARSE_POINT
        | FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN;
    let mut result = None;
    for item in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = fs::symlink_metadata(item).ok()?;
        if meta.file_attributes() & skip.0 != 0 {
            return None;
        }
        result = Some(meta);
    }
    result
}

fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

/// GetDIBits 读成从上到下排列的 32 位 BGRA。内存大小由受限的实际位图尺寸决定。
fn bitmap(handle: HBITMAP) -> Option<RgbaImage> {
    if handle.is_invalid() {
        return None;
    }
    let mut bm = BITMAP::default();
    let count = unsafe {
        GetObjectW(
            handle.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut bm).cast()),
        )
    };
    let (w, h) = (bm.bmWidth, bm.bmHeight);
    if count == 0 || !(1..=1024).contains(&w) || !(1..=1024).contains(&h) {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut image = RgbaImage::new(w as u32, h as u32);
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let read = GetDIBits(
            dc,
            handle,
            0,
            h as u32,
            Some(image.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        if read != h {
            return None;
        }
    }
    Some(image)
}

// 图标工厂返回预乘 BGRA。先缩放，再还原成 Slint from_rgba8 所需的直通 alpha。
fn finish(mut image: RgbaImage, size: u32) -> Option<RgbaImage> {
    if image.dimensions() != (size, size) {
        image = imageops::resize(&image, size, size, imageops::FilterType::Lanczos3);
    }
    let mut visible = false;
    for pixel in image.pixels_mut() {
        let [b, g, r, a] = pixel.0;
        if a == 0 {
            pixel.0 = [0; 4];
        } else {
            let channel =
                |v: u8| ((u16::from(v) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
            pixel.0 = [channel(r), channel(g), channel(b), a];
            visible = true;
        }
    }
    visible.then_some(image)
}

fn from_icon(icon: Owned<HICON>, size: u32) -> Option<RgbaImage> {
    if icon.is_invalid() {
        return None;
    }
    let mut info = ICONINFO::default();
    // GetIconInfo 产生两份独立位图，均由调用方释放。
    unsafe { GetIconInfo(*icon, &mut info) }.ok()?;
    let mask = unsafe { Owned::new(info.hbmMask) };
    let color = unsafe { Owned::new(info.hbmColor) };
    let mut image = bitmap(*color)?;
    if image.pixels().all(|p| p[3] == 0) {
        // 旧式 24 位资源的透明度来自 AND 掩码，颜色位图本身没有 alpha。
        let mask = bitmap(*mask)?;
        if mask.dimensions() != image.dimensions() {
            return None;
        }
        for (p, m) in image.pixels_mut().zip(mask.pixels()) {
            if m[0] == 0 {
                p[3] = 255;
            } else {
                p.0 = [0; 4];
            }
        }
    }
    finish(image, size)
}

fn factory(path: &Path, size: u32, cached: bool) -> Option<RgbaImage> {
    let request = SIZE {
        cx: size as i32,
        cy: size as i32,
    };
    let mut flags = SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK;
    if cached {
        flags |= SIIGBF_INCACHEONLY;
    }
    let handle = unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        Owned::new(item.GetImage(request, flags).ok()?)
    };
    finish(bitmap(*handle)?, size)
}

fn resource(path: &Path, index: i32, size: u32) -> Option<RgbaImage> {
    if !local(path)?.is_file() {
        return None;
    }
    let mut icon = HICON::default();
    unsafe {
        SHDefExtractIconW(&HSTRING::from(path), index, 0, Some(&mut icon), None, size)
            .ok()
            .ok()?;
        from_icon(Owned::new(icon), size)
    }
}

fn wide_path(text: &[u16]) -> PathBuf {
    let len = text.iter().position(|&v| v == 0).unwrap_or(text.len());
    PathBuf::from(HSTRING::from_wide(&text[..len]).to_os_string())
}

fn stock(id: SHSTOCKICONID, size: u32) -> Option<RgbaImage> {
    let mut stock = SHSTOCKICONINFO {
        cbSize: size_of::<SHSTOCKICONINFO>() as u32,
        ..Default::default()
    };
    unsafe { SHGetStockIconInfo(id, SHGSI_ICONLOCATION, &mut stock) }.ok()?;
    resource(&wide_path(&stock.szPath), stock.iIcon, size)
}

fn associated(ext: &str, size: u32) -> Option<RgbaImage> {
    // 使用虚拟文件名查询文件关联，不把仅供显示的远端地址交给 Shell。
    let mut info = SHFILEINFOW::default();
    let name = HSTRING::from(format!("item.{ext}").as_str());
    unsafe {
        if SHGetFileInfoW(
            &name,
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | SHGFI_LARGEICON,
        ) == 0
        {
            return None;
        }
        from_icon(Owned::new(info.hIcon), size)
    }
}

fn expand(text: &str, link: &Path) -> Option<PathBuf> {
    let text = text.trim().trim_matches('"');
    if text.is_empty() || text.contains('\0') || text.contains("://") {
        return None;
    }
    let mut buf = vec![0u16; 32768];
    let count = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(text), Some(&mut buf)) } as usize;
    if !(2..=buf.len()).contains(&count) {
        return None;
    }
    let path = wide_path(&buf[..count]);
    let path = if path.is_absolute() {
        path
    } else {
        link.parent()?.join(path)
    };
    Some(path)
}

fn url_icon(path: &Path, size: u32) -> Option<RgbaImage> {
    // 只读取本地 IconFile/IconIndex，不读取 URL 对应网页或下载 favicon。
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(65536)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = if let Some(chars) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let words: Vec<_> = chars
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        String::from_utf16_lossy(&words)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let mut file = None;
    let mut index = 0;
    for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
        if key.trim().eq_ignore_ascii_case("IconFile") {
            file = expand(value, path);
        } else if key.trim().eq_ignore_ascii_case("IconIndex") {
            index = value.trim().parse().unwrap_or(0);
        }
    }
    resource(&file?, index, size)
}

// Read only. Do not resolve MSI shortcuts or probe network, removable or offline drives.
fn missing_target(path: &Path) -> Option<bool> {
    if extension(path) != "lnk" || !local(path)?.is_file() {
        return None;
    }
    let _com = Apartment::enter().ok()?;
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let file: IPersistFile = link.cast().ok()?;
    unsafe { file.Load(&HSTRING::from(path), STGM_READ) }.ok()?;
    let mut buf = vec![0u16; 32768];
    unsafe { link.GetPath(&mut buf, ptr::null_mut(), SLGP_RAWPATH.0 as u32) }.ok()?;
    let target = expand(&wide_path(&buf).to_string_lossy(), path)?;
    if target.to_string_lossy().contains('%') {
        return None;
    }
    let Component::Prefix(prefix) = target.components().next()? else {
        return None;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return None;
    };
    let drive = HSTRING::from(format!("{}:\\", letter as char).as_str());
    if unsafe { windows::Win32::Storage::FileSystem::GetDriveTypeW(&drive) } != 3 {
        return None;
    }
    for part in target.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(part) {
            Ok(meta)
                if meta.file_attributes()
                    & (FILE_ATTRIBUTE_REPARSE_POINT
                        | FILE_ATTRIBUTE_OFFLINE
                        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                        | FILE_ATTRIBUTE_RECALL_ON_OPEN)
                        .0
                    != 0 =>
            {
                return None;
            }
            Ok(_) => (),
            Err(e) => return Some(e.kind() == std::io::ErrorKind::NotFound),
        }
    }
    Some(false)
}

pub fn broken_link(path: &Path) -> bool {
    missing_target(path) == Some(true)
}

fn link_icon(path: &Path, size: u32) -> Option<RgbaImage> {
    // 只读加载，绝不调用 Resolve 或 Save。优先使用快捷方式自定义的图标和资源索引。
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let file: IPersistFile = link.cast().ok()?;
    unsafe { file.Load(&HSTRING::from(path), STGM_READ) }.ok()?;
    let mut buf = vec![0u16; 32768];
    let mut index = 0;
    if unsafe { link.GetIconLocation(&mut buf, &mut index) }.is_ok()
        && let Some(resource_path) = expand(&wide_path(&buf).to_string_lossy(), path)
        && let Some(image) = resource(&resource_path, index, size)
    {
        return Some(image);
    }
    buf.fill(0);
    unsafe { link.GetPath(&mut buf, ptr::null_mut(), SLGP_RAWPATH.0 as u32) }.ok()?;
    let target = expand(&wide_path(&buf).to_string_lossy(), path)?;
    ordinary(&target, &extension(&target), &local(&target)?, size)
}

fn ordinary(path: &Path, ext: &str, meta: &fs::Metadata, size: u32) -> Option<RgbaImage> {
    if meta.is_dir() {
        return stock(SIID_FOLDER, size);
    }
    match ext {
        "exe" | "com" | "dll" | "ico" | "cpl" | "scr" => {
            factory(path, size, false).or_else(|| resource(path, 0, size))
        }
        _ => factory(path, size, true).or_else(|| associated(ext, size)),
    }
}

/// 返回 size × size 的透明图标。建议在后台线程调用。
pub fn icon(path: &Path, size: u32) -> Result<RgbaImage, String> {
    checked(path)?;
    if !(1..=512).contains(&size) {
        return Err("图标尺寸须为 1 到 512 像素".into());
    }
    let _com = Apartment::enter()?;
    let ext = extension(path);
    let image = local(path).and_then(|meta| match ext.as_str() {
        "lnk" if meta.is_file() => link_icon(path, size).or_else(|| factory(path, size, true)),
        "url" | "website" if meta.is_file() => url_icon(path, size),
        _ => ordinary(path, &ext, &meta, size),
    });
    image
        .or_else(|| match ext.as_str() {
            "url" | "website" => stock(SIID_INTERNET, size),
            "lnk" => stock(SIID_APPLICATION, size),
            _ => associated(&ext, size),
        })
        .or_else(|| stock(SIID_DOCNOASSOC, size))
        .ok_or_else(|| format!("无法读取图标 {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_is_straight_rgba_with_transparent_background() {
        let data = RgbaImage::from_raw(
            2,
            2,
            vec![10, 20, 40, 128, 22, 23, 24, 0, 30, 20, 10, 255, 0, 0, 0, 0],
        )
        .unwrap();
        let image = finish(data, 2).unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [80, 40, 20, 128]);
        assert_eq!(image.get_pixel(1, 0).0, [0; 4]);
        assert_eq!(image.get_pixel(0, 1).0, [10, 20, 30, 255]);
    }

    #[test]
    fn invalid_paths_and_network_icon_locations_are_rejected() {
        let fake = Path::new(r"C:\test\example.url");
        assert!(expand("https://invalid.example/icon.ico", fake).is_none());
        assert!(local(Path::new(r"\\invalid.example\share\icon.ico")).is_none());
        assert!(icon(fake, 0).is_err());
        assert!(checked(Path::new("relative.exe")).is_err());
        assert!(checked(Path::new("C:\\bad\0path")).is_err());
    }

    #[test]
    fn marks_missing_local_targets_without_modifying_the_link() {
        let _com = Apartment::enter().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let link = tmp.path().join("demo.lnk");
        let target = tmp.path().join("demo.exe");
        fs::write(&target, b"test").unwrap();
        unsafe {
            let shortcut: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            shortcut.SetPath(&HSTRING::from(target.as_path())).unwrap();
            let persist: IPersistFile = shortcut.cast().unwrap();
            persist.Save(&HSTRING::from(link.as_path()), true).unwrap();
        }
        let before = fs::read(&link).unwrap();
        assert!(!broken_link(&link));
        fs::remove_file(target).unwrap();
        assert!(broken_link(&link));
        assert_eq!(before, fs::read(&link).unwrap());
    }
    #[test]
    fn reads_shell_icons_from_local_resources_without_launching() {
        let temp = tempfile::tempdir().unwrap();
        let url = temp.path().join("测试, 快捷方式.url");
        fs::write(
            &url,
            "[InternetShortcut]\r\nIconFile=%SystemRoot%\\System32\\shell32.dll\r\nIconIndex=3\r\n",
        )
        .unwrap();
        let _com = Apartment::enter().unwrap();
        let exe = std::env::current_exe().unwrap();
        let lnk = temp.path().join("本地应用.lnk");
        let resource = expand(r"%SystemRoot%\System32\shell32.dll", &lnk).unwrap();
        // 仅在测试临时目录创建 .lnk，显式指定不同于目标程序的图标。
        unsafe {
            let shortcut: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            shortcut.SetPath(&HSTRING::from(exe.as_path())).unwrap();
            shortcut
                .SetIconLocation(&HSTRING::from(resource.as_path()), 3)
                .unwrap();
            let persist: IPersistFile = shortcut.cast().unwrap();
            persist.Save(&HSTRING::from(lnk.as_path()), true).unwrap();
        }
        let expected = url_icon(&url, 96).unwrap();
        assert!(link_icon(&lnk, 96).is_some_and(|image| image == expected));
        for path in [temp.path().to_path_buf(), url, lnk, exe] {
            let image = icon(&path, 64).unwrap();
            assert_eq!(image.dimensions(), (64, 64));
            assert!(image.pixels().any(|p| p[3] > 0));
            assert!(image.pixels().any(|p| p[3] == 0));
        }
    }
}
