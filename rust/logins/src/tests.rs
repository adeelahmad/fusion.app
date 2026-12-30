//! Invented logins only. A real KeePass file is written for the tests; Bitwarden's and 1Password's programs are played
//! by small scripts here (`rust/tools/logins_e2e.py` runs the real ones that can be run without an account).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use keepass::DatabaseKey;
use keepass::config::{DatabaseConfig, KdfConfig};
use keepass::db::{Database, fields};

use crate::place::{How, Spot};
use crate::*;

const MASTER: &str = "correct horse battery";
const WORD: &str = "s3cret-of-the-bakery";

/// Entries: Bakery (bakery.example, with a code), Bank (bank.example), Loop (points at another), Old (in the bin).
fn keepass(dir: &Path) -> PathBuf {
    let mut config = DatabaseConfig::default();
    config.kdf_config = KdfConfig::Aes { rounds: 10 };
    let mut db = Database::with_config(config);
    let mut root = db.root_mut();
    for (title, user, word, url) in [
        ("Bakery", "nadia", WORD, "https://www.bakery.example/login"),
        ("Bank", "nadia@post.example", "bank-pass", "bank.example"),
        (
            "Loop",
            "nadia",
            "{REF:P@I:46C9B1FFBD4ABC4BBB260C6190BAD20C}",
            "loop.example",
        ),
    ] {
        root.add_entry().edit(|e| {
            e.set_unprotected(fields::TITLE, title);
            e.set_unprotected(fields::USERNAME, user);
            e.set_protected(fields::PASSWORD, word);
            e.set_unprotected(fields::URL, url);
            if title == "Bakery" {
                e.set_unprotected("KP2A_URL_1", "https://shop.example");
                e.set_protected(
                    fields::OTP,
                    "otpauth://totp/Bakery:nadia?secret=JBSWY3DPEHPK3PXP&period=30&digits=6&issuer=Bakery",
                );
            }
        });
    }
    let mut bin = root.add_group();
    bin.add_entry().edit(|e| {
        e.set_unprotected(fields::TITLE, "Old");
        e.set_protected(fields::PASSWORD, "old");
    });
    let bin = bin.id().uuid();
    db.meta.recyclebin_uuid = Some(bin);
    let at = dir.join("Home.kdbx");
    db.save(
        &mut std::fs::File::create(&at).unwrap(),
        DatabaseKey::new().with_password(MASTER),
    )
    .unwrap();
    at
}

fn secret(s: &str) -> Secret {
    Secret::new(s.into())
}

fn routine() -> Asker {
    Asker {
        id: "routine:7".into(),
        name: "Order bread".into(),
        run: "1".into(),
    }
}

fn page(site: &str) -> Place {
    Place {
        app: "com.apple.Safari".into(),
        site: site.into(),
    }
}

struct Set {
    dir: tempfile::TempDir,
    logins: Arc<Logins>,
    manager: String,
}

fn set() -> Set {
    let dir = tempfile::tempdir().unwrap();
    let logins = Arc::new(Logins::new(dir.path()));
    let m = logins.add_keepass(&keepass(dir.path()), None).unwrap();
    Set {
        dir,
        logins,
        manager: m.id,
    }
}

impl Set {
    fn open(&self) -> &Set {
        assert_eq!(self.logins.unlock(&self.manager, &secret(MASTER)), Ok(3));
        self
    }

    fn pointer(&self, name: &str, what: &str) -> String {
        let all = self.logins.find(name, None, 10).unwrap();
        assert_eq!(all.len(), 1, "{name}");
        format!("login:{}/{}#{what}", self.manager, all[0].1.id)
    }

    /// Answers whatever is asked, as the person would.
    fn person(&self, says: Vec<Answer>) -> std::thread::JoinHandle<Vec<Ask>> {
        let l = self.logins.clone();
        std::thread::spawn(move || {
            let mut heard = Vec::new();
            let end = Instant::now() + Duration::from_secs(20);
            for a in says {
                let ask = loop {
                    if let Some(x) = l.asks().first() {
                        break x.clone();
                    }
                    assert!(Instant::now() < end, "nothing was asked");
                    std::thread::sleep(Duration::from_millis(5));
                };
                l.answer(ask.id, a).unwrap();
                heard.push(ask);
            }
            heard
        })
    }

    fn fill(&self, pointer: &str, who: &Asker, at: &Place) -> Result<String, String> {
        self.fill_for(pointer, who, at, Duration::from_secs(20))
    }

    fn fill_for(
        &self,
        pointer: &str,
        who: &Asker,
        at: &Place,
        wait: Duration,
    ) -> Result<String, String> {
        let typed = RefCell::new(String::new());
        self.logins
            .fill(
                pointer,
                who,
                &mut || at.clone(),
                &mut |t| {
                    typed.borrow_mut().push_str(t);
                    Ok(())
                },
                wait,
                &|| false,
            )
            .map_err(|r| {
                assert!(typed.borrow().is_empty(), "typed, and then refused");
                r.0
            })?;
        Ok(typed.into_inner())
    }
}

const NOW: Duration = Duration::ZERO;

#[test]
fn pointers() {
    let p = Pointer::read("login:keepass-1a/0b-c_d#code").unwrap();
    assert_eq!(
        (p.manager.as_str(), p.login.as_str(), p.what),
        ("keepass-1a", "0b-c_d", What::Code)
    );
    assert_eq!(p.to_string(), "login:keepass-1a/0b-c_d#code");
    for bad in [
        "",
        "login:",
        "login:a/b",
        "login:a/b#notes",
        "login:a/--reveal#password",
        "login:-a/b#password",
        "login:a/b c#password",
        "login:a/b;rm#password",
        "login:a/../b#password",
        "LOGIN:a/b#password",
        "login:/b#code",
    ] {
        assert_eq!(Pointer::read(bad), None, "{bad}");
    }
}

#[test]
fn only_its_own_site() {
    let fits = |saved: &str, how: How, at: &str| {
        Spot::of(&page(at))
            .unwrap()
            .takes(&[Site::read(saved, how).unwrap()])
    };
    for (saved, at) in [
        ("bakery.example", "https://bakery.example/login"),
        ("https://www.bakery.example/x", "https://bakery.example/"),
        ("https://bakery.example", "https://accounts.bakery.example/"),
        ("https://bakery.example", "https://BAKERY.example./"),
        ("http://bakery.example", "https://bakery.example/"),
        ("http://192.168.1.1", "http://192.168.1.1/"),
        ("https://nas.example:5001", "https://nas.example:5001/"),
        ("localhost:3000", "http://localhost:3000/"),
        ("nadia.github.io", "https://nadia.github.io/"),
    ] {
        assert!(fits(saved, How::Under, at), "{saved} at {at}");
    }
    for (saved, at) in [
        ("bakery.example", "https://bakery.example.evil.test/"),
        ("bakery.example", "https://notbakery.example/"),
        (
            "bakery.example",
            "https://evil.test/?u=https://bakery.example/",
        ),
        ("bakery.example", "https://bakery.example@evil.test/"),
        ("bakery.example", "https://bаkery.example/"), // a Cyrillic а
        ("bakery.example", "http://bakery.example/"),
        ("http://bakery.example", "http://accounts.bakery.example/"),
        ("accounts.bakery.example", "https://bakery.example/"),
        ("bakery.example", "https://bakery.example:8443/"),
        ("https://nas.example:5001", "https://nas.example/"),
        ("nadia.github.io", "https://omar.github.io/"),
        ("github.io", "https://omar.github.io/"),
        ("co.uk", "https://bank.co.uk/"),
        ("192.168.1.1", "https://2.192.168.1.1.evil.test/"),
    ] {
        assert!(!fits(saved, How::Under, at), "{saved} at {at}");
    }
    let b = "https://bakery.example/shop";
    assert!(!fits(b, How::Host, "https://a.bakery.example/shop"));
    assert!(fits(b, How::Starts, "https://bakery.example/shop/2"));
    assert!(!fits(b, How::Starts, "https://bakery.example/x"));
    assert!(fits(b, How::Exact, b) && !fits(b, How::Exact, "https://bakery.example/shop/2"));
    // an app the person says; a browser that says no address never
    let at = |app: &str, site: &str| {
        Spot::of(&Place {
            app: app.into(),
            site: site.into(),
        })
    };
    assert!(at("com.example.Bread", "").unwrap().takes(&[]));
    for (app, site) in [
        ("com.google.Chrome", ""),
        ("com.google.chrome.canary", " "),
        ("", ""),
        ("com.apple.Safari", "about:blank"),
        ("com.apple.Safari", "file:///Users/x/login.html"),
        ("com.apple.Safari", "data:text/html,hi"),
        ("com.apple.Safari", "nonsense"),
    ] {
        assert!(at(app, site).is_err(), "{app} {site}");
    }
}

#[test]
fn a_keepass_file() {
    let s = set();
    assert!(s.logins.find("", None, 10).unwrap().is_empty(), "locked");
    s.open();
    let all = s.logins.find("", None, 10).unwrap();
    let names: Vec<_> = all.iter().map(|(_, l)| l.name.as_str()).collect();
    assert_eq!(names, ["Bakery", "Bank", "Loop"], "without the recycle bin");
    assert_eq!(all[0].1.sites.len(), 2);
    assert_eq!(all[0].1.has_code, Some(true));
    let of = |site| s.logins.find("", Some(site), 10).unwrap().len();
    assert_eq!(
        (
            of("shop.example"),
            of("https://my.bank.example/x"),
            of("evil.test")
        ),
        (1, 1, 0)
    );
    assert_eq!(s.logins.find("NADIA bak", None, 10).unwrap().len(), 1);
    // what's listed never has a password in it
    assert!(!serde_json::to_string(&all).unwrap().contains(WORD));

    let again = s.logins.add_keepass(&s.dir.path().join("Home.kdbx"), None);
    assert!(again.unwrap_err().contains("already"));
    let not = s.dir.path().join("a.kdbx");
    std::fs::write(&not, "hello").unwrap();
    assert!(
        s.logins
            .add_keepass(&not, None)
            .unwrap_err()
            .contains("isn't a KeePass")
    );
    assert!(s.logins.add_keepass(Path::new("Home.kdbx"), None).is_err());
}

#[test]
fn asked_first_then_typed() {
    let s = set();
    s.open();
    let (at, who) = (page("https://bakery.example/login"), routine());
    let p = s.pointer("Bakery", "password");

    // no answer, and no
    assert!(
        s.fill_for(&p, &who, &at, NOW)
            .unwrap_err()
            .contains("Nobody said")
    );
    let t = s.person(vec![Answer::No]);
    assert!(s.fill(&p, &who, &at).unwrap_err().contains("You said no"));
    let asked = &t.join().unwrap()[0];
    assert_eq!(
        (asked.login_name.as_str(), asked.user.as_str()),
        ("Bakery", "nadia")
    );
    assert_eq!(
        (asked.place.as_str(), asked.is_app),
        ("bakery.example", false)
    );

    // this time: this run, this site, every part of the login
    let t = s.person(vec![Answer::Once]);
    assert_eq!(s.fill(&p, &who, &at).unwrap(), WORD);
    t.join().unwrap();
    let user = s.pointer("Bakery", "username");
    assert_eq!(s.fill_for(&user, &who, &at, NOW).unwrap(), "nadia");
    let code = s
        .fill_for(&s.pointer("Bakery", "code"), &who, &at, NOW)
        .unwrap();
    assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
    let next = Asker {
        run: "2".into(),
        ..routine()
    };
    assert!(s.fill_for(&p, &next, &at, NOW).is_err());
    assert!(
        s.fill_for(&p, &who, &page("https://shop.example/"), NOW)
            .is_err()
    );
    assert!(s.logins.allowed().unwrap().is_empty());

    // always: every run, until it's taken back
    let t = s.person(vec![Answer::Always]);
    s.fill(&p, &next, &at).unwrap();
    t.join().unwrap();
    let third = Asker {
        run: "3".into(),
        ..routine()
    };
    assert_eq!(s.fill_for(&p, &third, &at, NOW).unwrap(), WORD);
    let other = Asker {
        id: "routine:8".into(),
        ..third.clone()
    };
    assert!(s.fill_for(&p, &other, &at, NOW).is_err());
    let bank = s.pointer("Bank", "password");
    assert!(
        s.fill_for(&bank, &third, &page("https://bank.example"), NOW)
            .is_err()
    );
    let a = s.logins.allowed().unwrap();
    assert!(a.len() == 1 && a[0].last.is_some() && a[0].place == "https://bakery.example");
    s.logins.disallow(a[0].id).unwrap();
    assert!(s.logins.disallow(a[0].id).is_err());
    assert!(s.fill_for(&p, &third, &at, NOW).is_err());
    assert!(s.logins.asks().is_empty(), "nothing is left waiting");
}

#[test]
fn never_where_it_doesnt_belong() {
    let s = set();
    s.open();
    let p = s.pointer("Bakery", "password");
    // refused before the person is asked: a yes to a lookalike is what a thief wants
    let e = s
        .fill(&p, &routine(), &page("https://bakery.example.evil.test/"))
        .unwrap_err();
    assert!(
        e.contains("is for www.bakery.example and others") && e.contains("evil.test"),
        "{e}"
    );
    assert!(s.fill(&p, &routine(), &page("")).is_err());
    let e = s
        .fill(
            &s.pointer("Loop", "password"),
            &routine(),
            &page("https://bank.example"),
        )
        .unwrap_err();
    assert!(e.contains("Loop"));

    // it moved on while the person was thinking
    let moves = |to: &'static str| {
        let t = s.person(vec![Answer::Once]);
        let n = Cell::new(0);
        let r = s.logins.fill(
            &p,
            &Asker {
                run: to.into(),
                ..routine()
            },
            &mut || {
                n.set(n.get() + 1);
                page(if n.get() == 1 {
                    "https://bakery.example/"
                } else {
                    to
                })
            },
            &mut |_| panic!("typed"),
            Duration::from_secs(20),
            &|| false,
        );
        t.join().unwrap();
        r.unwrap_err().0
    };
    assert!(moves("https://evil.test/").contains("typed nothing"));
    assert!(moves("https://shop.example/").contains("typed nothing"));
    assert!(moves("").contains("typed nothing"));
}

#[test]
fn locked_until_the_person_unlocks() {
    let s = set();
    s.open();
    let (p, at) = (
        s.pointer("Bakery", "password"),
        page("https://bakery.example"),
    );
    s.logins.lock_all();
    assert!(
        s.fill_for(&p, &routine(), &at, NOW)
            .unwrap_err()
            .contains("is locked")
    );

    let l = s.logins.clone();
    let id = s.manager.clone();
    let told = Arc::new(std::sync::Mutex::new(Vec::new()));
    let hears = told.clone();
    s.logins
        .on_ask(move |a| hears.lock().unwrap().push(a.needs));
    let t = std::thread::spawn(move || {
        let wait = |needs| loop {
            if let Some(a) = l.asks().into_iter().find(|a| a.needs == needs) {
                return a;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let a = wait(Needs::Unlock);
        assert!(
            a.login_name.is_empty(),
            "nothing of the login while it's locked"
        );
        assert!(
            l.answer(a.id, Answer::Always).is_err(),
            "a yes to what isn't shown"
        );
        l.unlock(&id, &secret(MASTER)).unwrap();
        l.answer(wait(Needs::Allow).id, Answer::Once).unwrap();
    });
    assert_eq!(s.fill(&p, &routine(), &at).unwrap(), WORD);
    t.join().unwrap();
    assert_eq!(*told.lock().unwrap(), [Needs::Unlock, Needs::Allow]);

    // Lock takes back "this time" too
    s.logins.lock(&s.manager);
    s.logins.lock_all();
    s.open();
    assert!(s.fill_for(&p, &routine(), &at, NOW).is_err());

    // stopping the routine ends the waiting
    let r = s.logins.fill(
        &p,
        &routine(),
        &mut || at.clone(),
        &mut |_| panic!("typed"),
        Duration::from_secs(20),
        &|| true,
    );
    assert_eq!(r.unwrap_err().0, "Stopped.");
}

#[test]
fn wrong_passwords_slow_down() {
    let s = set();
    for _ in 0..3 {
        let e = s.logins.unlock(&s.manager, &secret("guess")).unwrap_err();
        assert!(e.contains("isn't the right"), "{e}");
    }
    let e = s.logins.unlock(&s.manager, &secret(MASTER)).unwrap_err();
    assert!(e.contains("Try again in"), "{e}");
    assert!(!s.logins.is_open(&s.manager));
}

#[test]
fn locks_by_itself() {
    let s = set();
    s.open();
    let every = Duration::from_secs(10);
    let (at, clock) = (Instant::now(), SystemTime::now());
    let after = |secs| {
        s.logins.tick_at(
            every,
            at + Duration::from_secs(secs),
            clock + Duration::from_secs(secs),
        )
    };
    s.logins.set_minutes(1).unwrap();
    after(0);
    after(10);
    assert!(s.logins.is_open(&s.manager));
    after(70);
    assert!(!s.logins.is_open(&s.manager), "unused for a minute");

    s.logins.set_minutes(240).unwrap();
    assert!(s.logins.set_minutes(0).is_err() && s.logins.set_minutes(241).is_err());
    s.open();
    after(80);
    assert!(s.logins.is_open(&s.manager));
    // (asleep: the clock went on, the process didn't)
    s.logins.tick_at(
        every,
        at + Duration::from_secs(90),
        clock + Duration::from_secs(3600),
    );
    assert!(!s.logins.is_open(&s.manager), "the computer slept");
}

#[test]
fn nothing_secret_is_kept() {
    let s = set();
    s.open();
    let (p, at) = (
        s.pointer("Bakery", "password"),
        page("https://bakery.example"),
    );
    let t = s.person(vec![Answer::Always]);
    s.fill(&p, &routine(), &at).unwrap();
    t.join().unwrap();
    // a typing that fails and quotes what it was given
    let r = s.logins.fill(
        &p,
        &routine(),
        &mut || at.clone(),
        &mut |t| Err(format!("no key for {t}")),
        NOW,
        &|| false,
    );
    assert_eq!(r.unwrap_err().0, "It couldn't be typed.");
    s.fill_for(&s.pointer("Bank", "password"), &routine(), &at, NOW)
        .unwrap_err();

    let used = s.logins.used(10).unwrap();
    assert_eq!(
        used.iter().map(|u| u.ok).collect::<Vec<_>>(),
        [false, false, true]
    );
    assert_eq!(
        (used[2].login_name.as_str(), used[2].what.as_str()),
        ("Bakery", "password")
    );
    let mut files = 0;
    for f in std::fs::read_dir(s.dir.path()).unwrap() {
        let f = f.unwrap().path();
        let bytes = std::fs::read(&f).unwrap();
        for secret in [WORD, MASTER, "JBSWY3DPEHPK3PXP", "bank-pass"] {
            let has = bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
            assert!(!has, "{} has a secret", f.display());
        }
        files += 1;
    }
    assert!(files >= 2);
    s.logins.clear_used().unwrap();
    assert!(s.logins.used(10).unwrap().is_empty());
    assert_eq!(s.logins.forget("routine:7"), Ok(1));
}

#[test]
fn removing_takes_what_was_allowed() {
    let s = set();
    s.open();
    let p = s.pointer("Bakery", "password");
    let t = s.person(vec![Answer::Always]);
    s.fill(&p, &routine(), &page("https://bakery.example"))
        .unwrap();
    t.join().unwrap();
    s.logins.remove(&s.manager).unwrap();
    assert!(s.logins.remove(&s.manager).is_err());
    assert!(s.logins.allowed().unwrap().is_empty());
    assert!(
        s.fill(&p, &routine(), &page("https://bakery.example"))
            .unwrap_err()
            .contains("isn't connected")
    );
    assert!(s.dir.path().join("Home.kdbx").exists(), "the file stays");
}

#[test]
fn nothing_is_made_for_somebody_without_one() {
    let dir = tempfile::tempdir().unwrap();
    let l = Logins::new(dir.path());
    l.tick(Duration::from_secs(10));
    assert!(l.managers().unwrap().is_empty() && l.allowed().unwrap().is_empty());
    assert!(l.used(5).unwrap().is_empty() && l.minutes() == 15 && l.forget("x") == Ok(0));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[cfg(unix)]
mod programs {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let at = dir.join(name);
        std::fs::write(&at, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
        at
    }

    /// `bw` as it answers: the password comes on its input, the session in its surroundings. It writes down how it was
    /// called.
    const BW: &str = r#"
D=$(dirname "$0"); echo "$*" >> "$D/calls"
[ -n "$FUSION_TEST_LEAK" ] && echo leak >> "$D/calls"
case "$1" in
status) echo '{"serverUrl":null,"userEmail":"nadia@post.example","status":"locked"}'; exit 0;;
unlock) read -r P < /dev/stdin; [ "$P" = "correct horse battery" ] && printf 'SESSION==' && exit 0
  echo "Invalid master password. $P" >&2; exit 1;;
esac
[ "$BW_SESSION" = "SESSION==" ] || { echo "Vault is locked." >&2; exit 1; }
case "$1 $2" in
"list items") cat <<'J'
[{"id":"11111111-2222-3333-4444-555555555555","type":1,"name":"Bakery","reprompt":0,"login":{"username":"nadia",
"password":"s3cret-of-the-bakery","totp":null,"uris":[{"match":null,"uri":"https://bakery.example"},
{"match":4,"uri":".*"},{"match":5,"uri":"https://never.example"}]}},
{"id":"b","type":1,"name":"Vault","reprompt":1,"login":{"username":null,"password":"x","uris":null}},
{"id":"c","type":2,"name":"A note"}]
J
;;
"get password") [ "$3" = "11111111-2222-3333-4444-555555555555" ] && printf 's3cret-of-the-bakery';;
"get totp") echo "No TOTP available for this login." >&2; exit 1;;
esac
"#;

    #[test]
    fn bitwarden() {
        let dir = tempfile::tempdir().unwrap();
        let l = Logins::new(dir.path());
        let m = l.add_bitwarden(&script(dir.path(), "bw", BW)).unwrap();
        assert_eq!(m.name, "Bitwarden (nadia@post.example)");
        let e = l.unlock(&m.id, &secret("guess-me")).unwrap_err();
        assert!(
            e.contains("isn't the right") && !e.contains("guess-me"),
            "{e}"
        );
        assert_eq!(l.unlock(&m.id, &secret(MASTER)), Ok(2));
        let all = l.find("bakery", None, 5).unwrap();
        assert_eq!(
            all[0].1.sites.len(),
            1,
            "a pattern and a never are left out"
        );
        let s = Set {
            dir,
            logins: Arc::new(l),
            manager: m.id.clone(),
        };
        let at = page("https://bakery.example");
        let t = s.person(vec![Answer::Once]);
        assert_eq!(
            s.fill(&s.pointer("Bakery", "password"), &routine(), &at)
                .unwrap(),
            WORD
        );
        t.join().unwrap();
        assert!(
            s.fill_for(&s.pointer("Bakery", "code"), &routine(), &at, NOW)
                .unwrap_err()
                .contains("one-time code")
        );
        let e = s.fill(
            &s.pointer("Vault", "password"),
            &routine(),
            &Place {
                app: "x.y".into(),
                site: String::new(),
            },
        );
        assert!(e.unwrap_err().contains("each time"));
        s.logins.lock_all();
        let calls = std::fs::read_to_string(s.dir.path().join("calls")).unwrap();
        assert!(
            calls.trim_end().ends_with("lock --nointeraction"),
            "{calls}"
        );
        for never in [MASTER, "guess-me", "SESSION", WORD, "leak"] {
            assert!(!calls.contains(never), "{never} in {calls}");
        }
    }

    const OP: &str = r#"
echo "$*" >> "$(dirname "$0")/calls"
case "$*" in
"account list --format json") echo '[{"url":"my.1password.example","email":"nadia@post.example","account_uuid":"ACC1"}]';;
"item list --categories Login --format json --account ACC1") echo '[{"id":"abc123","title":"Bakery","category":"LOGIN",
"additional_information":"nadia","urls":[{"primary":true,"href":"https://bakery.example"}]}]';;
"item get abc123 --format json --reveal --account ACC1") echo '{"id":"abc123","fields":[
{"id":"username","type":"STRING","purpose":"USERNAME","value":"nadia"},
{"id":"password","type":"CONCEALED","purpose":"PASSWORD","value":"s3cret-of-the-bakery"},{"id":"notesPlain"}]}';;
"item get abc123 --otp --account ACC1") echo 123456;;
*) echo "[ERROR] dismissed" >&2; exit 1;;
esac
"#;

    #[test]
    fn onepassword() {
        let dir = tempfile::tempdir().unwrap();
        let l = Logins::new(dir.path());
        let op = script(dir.path(), "op", OP);
        assert!(l.add_onepassword(&op, Some("other")).is_err());
        let m = l.add_onepassword(&op, None).unwrap();
        assert_eq!(l.unlock(&m.id, &secret("")), Ok(1));
        let s = Set {
            dir,
            logins: Arc::new(l),
            manager: m.id,
        };
        let at = page("https://bakery.example");
        let t = s.person(vec![Answer::Once]);
        assert_eq!(
            s.fill(&s.pointer("Bakery", "password"), &routine(), &at)
                .unwrap(),
            WORD
        );
        t.join().unwrap();
        assert_eq!(
            s.fill_for(&s.pointer("Bakery", "code"), &routine(), &at, NOW)
                .unwrap(),
            "123456"
        );
        assert_eq!(
            s.fill_for(&s.pointer("Bakery", "username"), &routine(), &at, NOW)
                .unwrap(),
            "nadia"
        );
    }

    #[test]
    fn a_program_anybody_can_change() {
        let dir = tempfile::tempdir().unwrap();
        let l = Logins::new(dir.path());
        let bw = script(dir.path(), "bw", BW);
        std::fs::set_permissions(&bw, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(l.add_bitwarden(&bw).unwrap_err().contains("Anybody"));
        assert!(
            l.add_bitwarden(Path::new("bw"))
                .unwrap_err()
                .contains("full path")
        );
        assert!(!dir.path().join("calls").exists(), "it was never run");
    }

    #[test]
    fn one_that_hangs_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let slow = script(dir.path(), "slow", "exec sleep 30");
        let e = program::run(&slow, &[], &[], None, Duration::from_millis(100));
        assert!(e.err().unwrap().contains("stopped it"));
    }
}
