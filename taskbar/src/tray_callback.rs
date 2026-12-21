//! Native tray-icon (Tauri) notification relay. Other toolkits stay on Explorer.
//! Protocol: https://github.com/tauri-apps/tray-icon/blob/dev/src/platform_impl/windows/mod.rs
use super::*;

const TRAY_EVENT: u32 = 6002;

// Explorer reports the resting icon rectangle even while the bottom bar
// slides off screen. Only relax Y for a verified single horizontal row.
fn matches_slot(pt: POINT, r: RECT, one_row: bool) -> bool {
    let height = r.bottom - r.top;
    height > 0
        && (r.left..r.right).contains(&pt.x)
        && ((r.top..r.bottom).contains(&pt.y)
            || (one_row && pt.y >= r.bottom && pt.y < r.bottom + height))
}
unsafe fn target(item: &Item) -> Option<(HWND, usize)> {
    let mut client = RECT::default();
    if GetClientRect(item.toolbar, &mut client) == 0 {
        return None;
    }
    let root = GetAncestor(item.toolbar, GA_ROOT);
    if root.is_null() || root != FindWindowW(w!("Shell_TrayWnd"), null()) {
        return None;
    }
    let origin = item.origin();
    let mut window = null_mut();
    loop {
        window = FindWindowExW(null_mut(), window, w!("tray_icon_app"), null());
        if window.is_null() {
            return None;
        }
        // Only use a registration Windows confirms for this exact icon.
        // Unrecognized IDs and GUID-only registrations use Explorer.
        for id in 1..=16 {
            let key = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as _,
                hWnd: window,
                uID: id,
                ..Default::default()
            };
            let mut rect = RECT::default();
            if Shell_NotifyIconGetRect(&key, &mut rect) == 0
                && matches_slot(
                    origin,
                    rect,
                    client.bottom == rect.bottom - rect.top && client.right > client.bottom,
                )
            {
                return Some((window, id as usize));
            }
        }
    }
}
pub(super) unsafe fn left(item: &Item, double: bool) -> bool {
    let Some((window, id)) = target(item) else {
        return false;
    };
    let mut pid = 0;
    if GetWindowThreadProcessId(window, &mut pid) == 0 || pid == 0 {
        return false;
    }
    AllowSetForegroundWindow(pid);
    // The library reads Shell_NotifyIconGetRect while dispatching each
    // event. Wait for the callback before hiding the toolbar again.
    let press = if double {
        WM_LBUTTONDBLCLK
    } else {
        WM_LBUTTONDOWN
    };
    for message in [press, WM_LBUTTONUP] {
        let mut result = 0;
        if SendMessageTimeoutW(
            window,
            TRAY_EVENT,
            id,
            message as _,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            80,
            &mut result,
        ) == 0
        {
            // A timed-out call may still be processed. Never duplicate it.
            break;
        }
    }
    true
}
#[test]
fn match_visible_and_retracted_bar_but_not_adjacent_icons() {
    let r = RECT {
        left: 3118,
        right: 3148,
        top: 1390,
        bottom: 1440,
    };
    assert!(matches_slot(POINT { x: 3133, y: 1415 }, r, false));
    assert!(matches_slot(POINT { x: 3133, y: 1463 }, r, true));
    assert!(!matches_slot(POINT { x: 3133, y: 1463 }, r, false));
    assert!(!matches_slot(POINT { x: 3148, y: 1415 }, r, true));
    assert!(!matches_slot(POINT { x: 3103, y: 1415 }, r, true));
    assert!(!matches_slot(POINT { x: 3133, y: 1520 }, r, true));
}
