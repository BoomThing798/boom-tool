use super::*;
#[test]
fn native_migration_and_uninstall_keep_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let db = Storage::open(dir.path()).unwrap();
    db.set("todo", "1").unwrap();
    db.change_todo(
        "save",
        &crate::TodoItem {
            title: "保留".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let mut host = Plugins::open(&db).unwrap();
    assert!(host.enabled(-2));
    assert!(!host.loaded.contains_key("clipboard"));
    host.change(&db, "todo", None).unwrap();
    let host = Plugins::open(&db).unwrap();
    assert!(!host.loaded.contains_key("todo"));
    assert_eq!(db.todos(0, "保留").unwrap().len(), 1);
    assert_eq!(db.get("todo").unwrap().as_deref(), Some("0"));
}
#[test]
fn install_upgrade_reject_downgrade_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let db = Storage::open(dir.path()).unwrap();
    let mut host = Plugins::open(&db).unwrap();
    let old: Package =
        serde_json::from_str(include_str!("../../plugins/examples/counter.boom-plugin")).unwrap();
    host.change(&db, "counter", Some(old.clone())).unwrap();
    assert!(!host.enabled(old.slot() as i64));
    host.toggle(&db, old.slot() as i64, true).unwrap();
    let mut new = old.clone();
    new.version = "1.1.0".into();
    new.script = r#"#{value:"updated"}"#.into();
    host.change(&db, "counter", Some(new.clone())).unwrap();
    assert!(host.change(&db, "counter", Some(old.clone())).is_err());
    new.version = "2.0.0".into();
    new.script = r#"eval("1")"#.into();
    assert!(host.change(&db, "counter", Some(new)).is_err());
    let mut host = Plugins::open(&db).unwrap();
    let l = &host.loaded["counter"];
    assert_eq!(l.package.version, "1.1.0");
    assert!(l.enabled);
    assert_eq!(
        package::run(&host.engine, &l.ast, &Input::default()).unwrap()["value"].to_string(),
        "updated"
    );
    host.change(&db, "counter", None).unwrap();
    assert!(!Plugins::open(&db).unwrap().loaded.contains_key("counter"));
}
#[test]
fn rejects_unsupported_api_invalid_access_and_oversized_input() {
    let e = package::engine();
    let mut p = package::catalog(package::BUNDLED, &e)
        .unwrap()
        .pop()
        .unwrap();
    p.api = 9;
    assert!(p.compile(&e).is_err());
    p.api = 1;
    for script in [
        "#{value: clipboard}",
        "#{value: read_file(\"secret\")}",
        "#{value: todo}",
        "#{value: 1/0}",
    ] {
        p.script = script.into();
        assert!(p.compile(&e).is_err());
    }
    p.script = "x".repeat(8193);
    assert!(p.compile(&e).is_err());
}

#[test]
fn damaged_plugin_registry_does_not_block_launch() {
    let dir = tempfile::tempdir().unwrap();
    let db = Storage::open(dir.path()).unwrap();
    db.set(store::KEY, "{bad").unwrap();
    let host = Plugins::open(&db).unwrap();
    assert_eq!(host.loaded.len(), 0);
    assert_eq!(
        db.get("plugins.recovery.v1").unwrap().as_deref(),
        Some("{bad")
    );
}

#[test]
fn native_plugin_upgrade_changes_retention_without_changing_others() {
    let dir = tempfile::tempdir().unwrap();
    let db = Storage::open(dir.path()).unwrap();
    let mut host = Plugins::open(&db).unwrap();
    let mut p = host
        .available
        .iter()
        .find(|p| p.id == "clipboard")
        .unwrap()
        .clone();
    host.change(&db, "clipboard", Some(p.clone())).unwrap();
    host.toggle(&db, CLIP, true).unwrap();
    p.script = "#{limit: 24}".into();
    p.version = "1.0.1".into();
    host.change(&db, "clipboard", Some(p)).unwrap();
    let host = Plugins::open(&db).unwrap();
    let clip = &host.loaded["clipboard"];
    assert!(clip.enabled);
    assert_eq!(
        package::run(&host.engine, &clip.ast, &Input::default()).unwrap()["limit"]
            .as_int()
            .unwrap(),
        24
    );
    assert!(!host.enabled(-2));
}
