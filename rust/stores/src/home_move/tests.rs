use super::*;

type R = std::result::Result<(), Box<dyn std::error::Error>>;

struct At(PathBuf);

impl At {
    fn new(name: &str) -> io::Result<At> {
        let d = std::env::temp_dir().join(format!("home-move-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("drive"))?;
        let h = d.join("config/home");
        std::fs::create_dir_all(h.join("made/2026"))?;
        std::fs::create_dir_all(h.join("spaces/work"))?;
        std::fs::create_dir_all(h.join("models"))?;
        std::fs::write(h.join("config.yml"), "workers: 1\n")?;
        std::fs::write(h.join("made/2026/letter.md"), "Dear Rose")?;
        let mut big = vec![0u8; 3 * BLOCK + 17];
        big[2 * BLOCK + 5] = 7;
        std::fs::write(h.join("models/m.bin"), big)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(h.join("models"), h.join("spaces/work/models"))?;
        for db in ["pytts.db", "spaces/work/pytts.db"] {
            let c = fusion_db::open(h.join(db)).map_err(io::Error::other)?;
            c.execute_batch(
                "PRAGMA journal_mode = WAL; CREATE TABLE t(x TEXT); INSERT INTO t VALUES ('first')",
            )
            .map_err(io::Error::other)?;
        }
        Ok(At(real(&d)?))
    }
    fn home(&self) -> PathBuf {
        self.0.join("config/home")
    }
    fn drive(&self) -> PathBuf {
        self.0.join("drive/Fusion")
    }
    /// A move to `to` as if it were on another disk.
    fn begin(&self, to: &Path) -> Result<Moving> {
        let mut m = begin(&self.home(), to)?;
        m.rename = false;
        m.id = new_id()?;
        m.stage = "copying".into();
        m.save(&self.home())?;
        Ok(m)
    }
    fn rows(&self, db: &str) -> std::result::Result<Vec<String>, rusqlite::Error> {
        let c = fusion_db::open(self.home().join(db))?;
        let mut q = c.prepare("SELECT x FROM t ORDER BY rowid")?;
        let r = q.query_map([], |r| r.get(0))?;
        r.collect()
    }
    fn olds(&self) -> std::result::Result<Vec<String>, String> {
        Ok(status(&self.home())?["old"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|o| o["path"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }
}

impl Drop for At {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn go(home: &Path) -> Result<bool> {
    copy(home, &AtomicBool::new(false), &|_, _| {})
}

fn letter(home: &Path) -> String {
    std::fs::read_to_string(home.join("made/2026/letter.md")).unwrap_or_default()
}

#[test]
fn to_another_disk_and_back() -> R {
    let a = At::new("there")?;
    let home = a.home();
    a.begin(&a.drive())?;
    assert!(go(&home)?);
    // the databases wait: one may be open in this very program
    assert!(!a.drive().join("pytts.db").exists());
    assert!(a.drive().join("models/m.bin").exists());
    // at work in between: a row, a changed file, a new one, one deleted
    let c = fusion_db::open(home.join("pytts.db"))?;
    c.execute("INSERT INTO t VALUES ('second')", [])?;
    drop(c);
    std::fs::write(home.join("made/2026/letter.md"), "Dear Jack")?;
    std::fs::write(home.join("made/new.md"), "new")?;
    std::fs::remove_file(home.join("config.yml"))?;
    let said = finish(&home)?.ok_or("nothing done")?;
    assert!(said.contains("every file checked"), "{said}");
    assert!(matches!(H::look(&home)?, State::Moved(_)));
    assert_eq!(real(&home)?, a.drive());
    assert_eq!(letter(&home), "Dear Jack");
    assert!(home.join("made/new.md").exists() && !home.join("config.yml").exists());
    assert_eq!(a.rows("pytts.db")?, ["first", "second"]);
    assert_eq!(a.rows("spaces/work/pytts.db")?, ["first"]);
    assert_eq!(
        std::fs::read(home.join("spaces/work/models/m.bin"))?,
        std::fs::read(a.drive().join("models/m.bin"))?
    );
    assert!(Moving::load(&home).is_none() && !a.drive().join(LIST).exists());
    // the old one is whole, says where the home went, and goes only when asked
    let old = a.olds()?;
    assert_eq!(old.len(), 1);
    let kept = PathBuf::from(&old[0]);
    assert_eq!(letter(&kept), "Dear Jack");
    assert!(kept.join(LEFT).exists() && !kept.join(MARK).exists());
    assert!(forget_old(&home, &a.drive().to_string_lossy()).is_err());
    forget_old(&home, &old[0])?;
    assert!(!kept.exists() && a.olds()?.is_empty());
    // and back to the address
    a.begin(&home)?;
    assert!(go(&home)?);
    finish(&home)?;
    assert_eq!(H::look(&home)?, State::Here);
    assert!(std::fs::read_link(&home).is_err() && letter(&home) == "Dear Jack");
    assert_eq!(a.olds()?, [a.drive().to_string_lossy().into_owned()]);
    assert!(a.drive().join(LEFT).exists());
    Ok(())
}

#[test]
fn from_one_folder_to_another() -> R {
    let a = At::new("other")?;
    let home = a.home();
    a.begin(&a.drive())?;
    go(&home)?;
    finish(&home)?;
    let second = a.0.join("second");
    a.begin(&second)?;
    go(&home)?;
    finish(&home)?;
    assert_eq!(real(&home)?, second);
    assert_eq!(a.olds()?.len(), 2);
    assert!(a.drive().join(LEFT).exists() && !a.drive().join(MARK).exists());
    // on one disk: only renamed
    let third = a.0.join("third");
    let m = begin(&home, &third)?;
    assert!(m.rename && m.stage == "ready");
    finish(&home)?;
    assert_eq!(real(&home)?, third);
    assert!(!second.exists() && letter(&home) == "Dear Rose");
    begin(&home, &home)?;
    finish(&home)?;
    assert!(!third.exists() && H::look(&home)? == State::Here && letter(&home) == "Dear Rose");
    Ok(())
}

#[test]
fn a_stopped_copy_goes_on_where_it_was() -> R {
    let a = At::new("stopped")?;
    let home = a.home();
    a.begin(&a.drive())?;
    let stop = AtomicBool::new(false);
    let r = copy(&home, &stop, &|_, _| stop.store(true, Ordering::Relaxed));
    assert!(!r?);
    assert_eq!(real(&home)?, home);
    // (a crash can cut the list's last line)
    let list = a.drive().join(LIST);
    let mut f = File::options().append(true).open(&list)?;
    f.write_all(b"{\"f\":\"61")?;
    assert!(go(&home)?);
    let first = std::fs::metadata(a.drive().join("models/m.bin"))?.modified()?;
    finish(&home)?;
    assert_eq!(
        std::fs::metadata(home.join("models/m.bin"))?.modified()?,
        first
    );
    assert_eq!(letter(&home), "Dear Rose");
    Ok(())
}

#[test]
fn a_drive_that_goes_leaves_the_home_where_it_was() -> R {
    let a = At::new("gone")?;
    let home = a.home();
    a.begin(&a.drive())?;
    go(&home)?;
    let away = a.0.join("away");
    std::fs::rename(a.0.join("drive"), &away)?;
    let e = finish(&home).err().ok_or("it went on")?;
    assert!(e.contains("Connect it"), "{e}");
    assert_eq!(H::look(&home)?, State::Here);
    assert_eq!(Moving::load(&home).ok_or("no move")?.stage, "stopped");
    std::fs::rename(&away, a.0.join("drive"))?;
    go(&home)?;
    finish(&home)?;
    assert_eq!(real(&home)?, a.drive());
    Ok(())
}

#[test]
fn a_cancelled_move_takes_only_its_own_away() -> R {
    let a = At::new("cancel")?;
    std::fs::write(a.0.join("drive/mine.txt"), "mine")?;
    let m = a.begin(&a.0.join("drive"))?;
    // (a folder with things in it gets one of its own)
    assert_eq!(m.to, a.drive());
    go(&a.home())?;
    cancel(&a.home())?;
    assert!(!a.drive().exists() && a.0.join("drive/mine.txt").exists());
    assert_eq!(letter(&a.home()), "Dear Rose");
    assert!(finish(&a.home())?.is_none());
    Ok(())
}

#[test]
fn folders_that_will_not_do() -> R {
    let a = At::new("wrong")?;
    let no = |p: &Path| plan(&a.home(), p).err().unwrap_or_default();
    assert!(no(&a.home()).contains("already"));
    assert!(no(&a.home().join("made/x")).contains("inside"));
    assert!(no(Path::new("x/y")).contains("whole path"));
    assert!(no(&a.0.join("no/such/place")).contains("isn't there"));
    std::fs::create_dir_all(a.drive())?;
    std::fs::write(a.drive().join("x"), "x")?;
    assert!(no(&a.0.join("drive")).contains("with things in it"));
    std::fs::create_dir_all(a.0.join("Dropbox"))?;
    assert!(no(&a.0.join("Dropbox/f")).contains("synced"));
    Ok(())
}

#[test]
fn the_folder_used_after_its_drive_is_gone_for_good() -> R {
    let a = At::new("use")?;
    let home = a.home();
    a.begin(&a.drive())?;
    go(&home)?;
    finish(&home)?;
    let old = a.olds()?;
    std::fs::rename(a.drive(), a.0.join("elsewhere"))?;
    assert!(matches!(H::look(&home)?, State::Missing { .. }));
    assert!(use_folder(&home, &a.0.join("drive")).is_err());
    let said = use_folder(&home, &a.0.join("elsewhere"))?;
    assert!(!said.contains("copy from before"), "{said}");
    assert!(matches!(H::look(&home)?, State::Moved(_)));
    std::fs::remove_dir_all(a.0.join("elsewhere"))?;
    let said = use_folder(&home, Path::new(&old[0]))?;
    assert!(said.contains("copy from before"), "{said}");
    assert_eq!(letter(&home), "Dear Rose");
    // (in use now, so never deleted as an old one)
    assert!(forget_old(&home, &old[0]).is_err());
    Ok(())
}
