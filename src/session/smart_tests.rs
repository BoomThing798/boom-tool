use super::*;
use crate::collection::{create, move_items};
use tempfile::{TempDir, tempdir};

struct Desktop {
    db: Storage,
    personal: PathBuf,
    public: PathBuf,
    _tmp: TempDir,
}
impl Desktop {
    fn new(n: usize, m: usize) -> Self {
        let tmp = tempdir().unwrap();
        let db = Storage::open(&tmp.path().join("data")).unwrap();
        let personal = tmp.path().join("user");
        let public = tmp.path().join("shared");
        for (dir, count, kind) in [(&personal, n, "user"), (&public, m, "shared")] {
            fs::create_dir(dir).unwrap();
            let group = create(&db, kind, 0).unwrap();
            let items = (0..count)
                .map(|i| {
                    let p = dir.join(format!("{kind}-{i}.lnk"));
                    fs::write(&p, format!("item-{i}")).unwrap();
                    p
                })
                .collect::<Vec<_>>();
            if count > 0 {
                move_items(&db, &items, Some(group)).unwrap();
            }
        }
        for r in db.tracked().unwrap() {
            db.mark(
                &r.path,
                &identity::key(&r.path).unwrap(),
                Some((26, 51)),
                STORED,
            )
            .unwrap();
        }
        Self {
            db,
            personal,
            public,
            _tmp: tmp,
        }
    }
    fn exit(&self) -> Outcome {
        smart_exit(&self.db, &self.personal, &self.public, false)
    }
    fn start(&self) -> Outcome {
        smart::run(&self.db, &self.personal, &self.public, false, false)?;
        change(
            &self.db,
            &[self.personal.clone(), self.public.clone()],
            false,
            false,
        )
    }
}

#[test]
fn mixed_round_trip_with_cache_and_interruption() {
    let d = Desktop::new(2, 2);
    d.exit().unwrap();
    let file = d.personal.join("shared-0.lnk");
    let key = identity::key(&file).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"item-0");
    assert!(d.public.read_dir().unwrap().next().is_none());
    d.exit().unwrap(); // guardian after abrupt termination midway through exit
    assert_eq!(d.personal.read_dir().unwrap().count(), 4);
    d.start().unwrap();
    d.start().unwrap();
    assert_eq!(d.personal.read_dir().unwrap().count(), 0);
    for r in d.db.tracked().unwrap() {
        assert_eq!(r.state, STORED);
        assert_eq!(r.position, Some((26, 51)));
        assert_eq!(identity::key(&r.path).unwrap(), r.key.unwrap());
    }
    d.exit().unwrap();
    assert_eq!(identity::key(&file).unwrap(), key);
}
#[test]
fn never_reclaim_edited_replaced_or_conflicting_copies() {
    let d = Desktop::new(1, 3);
    let a = d.personal.join("shared-0.lnk");
    let b = d.personal.join("shared-1.lnk");
    let c = d.personal.join("shared-2.lnk");
    fs::write(&c, b"before").unwrap();
    d.exit().unwrap();
    assert_eq!(fs::read(&c).unwrap(), b"before");
    assert!(d.personal.join("shared-2 (Boom 1).lnk").exists());
    fs::write(&a, b"edited").unwrap();
    fs::rename(&b, d.personal.join("renamed.lnk")).unwrap();
    fs::write(&b, b"item-1").unwrap();
    let replacement = identity::key(&b).unwrap();
    d.start().unwrap();
    assert_eq!(fs::read(&a).unwrap(), b"edited");
    assert_eq!(identity::key(&b).unwrap(), replacement);
    assert_eq!(fs::read(&c).unwrap(), b"before");
    assert!(!d.personal.join("shared-2 (Boom 1).lnk").exists());
    d.exit().unwrap();
    assert_eq!(fs::read(&a).unwrap(), b"edited");
    assert_eq!(identity::key(&b).unwrap(), replacement);
}
#[test]
fn normal_exit_and_update_disarm_recovery() {
    let d = Desktop::new(1, 1);
    assert_eq!(mode(&d.db).unwrap(), SMART);
    d.db.set("runtime.guard-owner", "update").unwrap();
    watch::finish(&d.db, true).unwrap();
    assert_eq!(
        d.db.get("runtime.update-ready").unwrap().as_deref(),
        Some("1")
    );
    assert_eq!(
        d.db.get("runtime.guard-owner").unwrap().as_deref(),
        Some("")
    );
    assert!(d.db.tracked().unwrap().iter().all(|r| r.path.exists()));
    d.db.set(EXIT_MODE, "2").unwrap();
    watch::finish(&d.db, false).unwrap();
    assert_eq!(
        d.db.get("runtime.update-ready").unwrap().as_deref(),
        Some("0")
    );
}
#[test]
fn force_stop_only_isolated_child_then_run_guardian() {
    use std::process::Command;
    let d = Desktop::new(1, 1);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "session::smart_tests::victim", "--ignored"])
        .env("BOOM_TEST_VICTIM", d.db.root())
        .spawn()
        .unwrap();
    let token = format!("{}-test", child.id());
    d.db.set("runtime.guard-owner", &token).unwrap();
    let root = d.db.root().to_owned();
    let personal = d.personal.clone();
    let public = d.public.clone();
    let guard = std::thread::spawn(move || {
        watch::observe(&root, &token, |db| {
            smart_exit(db, &personal, &public, false)
        })
    });
    for _ in 0..600 {
        if d.db.root().join("ready").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(d.db.root().join("ready").exists());
    guard.join().unwrap().unwrap();
    assert_eq!(d.personal.read_dir().unwrap().count(), 2);
    assert_eq!(d.db.get("runtime.active").unwrap().as_deref(), Some("0"));
}

#[test]
#[ignore = "only launched by force_stop_only_isolated_child_then_run_guardian"]
fn victim() {
    if let Some(dir) = std::env::var_os("BOOM_TEST_VICTIM") {
        let dir = PathBuf::from(dir);
        let _lease = watch::lock(&dir).unwrap();
        fs::write(dir.join("ready"), b"ready").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}

#[test]
#[ignore = "benchmark with no system desktop access"]
fn measure_smart_sessions() {
    let d = Desktop::new(72, 40);
    for _ in 0..4 {
        let t = std::time::Instant::now();
        d.exit().unwrap();
        let exit = t.elapsed();
        assert_eq!(d.personal.read_dir().unwrap().count(), 112);
        let t = std::time::Instant::now();
        d.start().unwrap();
        println!("smart 72+40 exit={exit:?} start={:?}", t.elapsed());
        assert_eq!(d.personal.read_dir().unwrap().count(), 0);
    }
}

#[test]
fn cold_start_recovers_only_journaled_replicas_and_originals() {
    let d = Desktop::new(2, 2);
    d.exit().unwrap();
    let r =
        d.db.tracked()
            .unwrap()
            .into_iter()
            .find(|r| r.original.parent() == Some(d.personal.as_path()))
            .unwrap();
    d.db.mark(&r.path, r.key.as_deref().unwrap(), None, RETURNING)
        .unwrap();
    let user_file = d.personal.join("extra.lnk");
    fs::write(&user_file, b"user").unwrap();
    let db = Storage::open(d.db.root()).unwrap();
    smart::run(&db, &d.personal, &d.public, false, false).unwrap();
    change(&db, &[d.personal.clone(), d.public.clone()], false, false).unwrap();
    assert!(
        db.tracked()
            .unwrap()
            .iter()
            .all(|r| r.state == STORED && r.path.exists())
    );
    assert_eq!(fs::read(user_file).unwrap(), b"user");
}
