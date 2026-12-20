use super::*;

#[test]
fn taskbar_id_is_reserved() {
    let engine = super::super::package::engine();
    let mut packages =
        super::super::package::catalog(super::super::package::BUNDLED, &engine).unwrap();
    packages[0].id = "boom-taskbar".into();
    assert!(packages[0].compile(&engine).is_err());
}

#[test]
fn built_in_is_dormant_and_repairs_old_binaries() {
    let root = tempfile::tempdir().unwrap();
    let db = Storage::open(root.path()).unwrap();
    let mut host = Taskbar::open(&db).unwrap();
    assert!(!host.dir.exists() && host.row().installed && !host.row().enabled && host.replace);
    for action in ["install", "update", "remove"] {
        assert!(host.command(&db, action).is_err());
    }
    assert!(!host.dir.exists());
    host.prepare().unwrap();
    assert_eq!(fs::read(host.exe()).unwrap(), BINARY);
    fs::write(host.dir.join("pins.json"), "[]").unwrap();
    fs::write(host.dir.join("dock.json"), r#"{"size":44}"#).unwrap();
    host.command(&db, "reset").unwrap();
    assert!(!host.dir.join("dock.json").exists());
    assert_eq!(fs::read(host.dir.join("pins.json")).unwrap(), b"[]");
    assert!(host.replace && !host.row().enabled);
    fs::write(host.exe(), vec![0; BINARY.len()]).unwrap();
    host.prepare().unwrap();
    assert_eq!(fs::read(host.exe()).unwrap(), BINARY);
}
#[test]
fn isolated_process_lifecycle() {
    let root = tempfile::tempdir().unwrap();
    let db = Storage::open(root.path()).unwrap();
    let mut host = Taskbar::open(&db).unwrap();
    host.command(&db, "toggle").unwrap();
    std::thread::sleep(Duration::from_millis(450));
    let first = host.child.as_mut().unwrap();
    assert!(first.try_wait().unwrap().is_none());
    let pid = first.id();
    host.command(&db, "reset").unwrap();
    let settings = host.dir.join("dock.json");
    for _ in 0..80 {
        if fs::read_to_string(&settings).is_ok_and(|s| s.contains("\"tips\":true")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        fs::read_to_string(settings)
            .unwrap()
            .contains("\"tips\":true")
    );
    assert_eq!(pid, host.child.as_ref().unwrap().id());
    host.command(&db, "mode").unwrap();
    assert_ne!(host.child.as_ref().unwrap().id(), pid);
    assert!(!host.replace && !host.dir.join("original-state").exists());
    assert!(host.row().enabled);
    host.stop().unwrap();
    drop(host);
    let mut host = Taskbar::open(&db).unwrap();
    assert!(host.row().enabled && !host.replace);
    host.child.as_mut().unwrap().kill().unwrap();
    host.child.as_mut().unwrap().wait().unwrap();
    assert!(host.poll(&db));
    assert!(!host.row().enabled);
    assert_eq!(db.get(ON).unwrap().as_deref(), Some("0"));
    host.command(&db, "toggle").unwrap();
    host.command(&db, "toggle").unwrap();
    assert!(!host.row().enabled);
    assert!(host.exe().exists() && host.row().installed);
}
