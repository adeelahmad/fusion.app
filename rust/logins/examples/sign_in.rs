//! What a routine does when it signs in, for `rust/tools/logins_e2e.py` with real managers and invented logins:
//! `sign_in <home> <manager's id> <words of the login> <username|password|code> <site>`, the master password on its
//! input. It says yes for the person, and compares nothing: what would be typed goes to stdout.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use fusion_logins::{Answer, Asker, Logins, Place, Secret};

fn run() -> Result<(), String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [home, manager, words, what, site] = a.as_slice() else {
        return Err("sign_in <home> <manager> <words> <what> <site>".into());
    };
    let mut master = String::new();
    std::io::stdin()
        .read_to_string(&mut master)
        .map_err(|e| e.to_string())?;
    let l = Arc::new(Logins::new(home.as_ref()));
    l.unlock(manager, &Secret::new(master.trim_end().to_string()))?;
    let found = l.find(words, None, 1)?;
    let (_, login) = found.first().ok_or("no such login")?;
    let person = l.clone();
    l.on_ask(move |ask| {
        let (person, id) = (person.clone(), ask.id);
        std::thread::spawn(move || person.answer(id, Answer::Once));
    });
    let done = l.fill(
        &format!("login:{manager}/{}#{what}", login.id),
        &Asker {
            id: "e2e".into(),
            name: "The end-to-end test".into(),
            run: "1".into(),
        },
        &mut || Place {
            app: "org.mozilla.firefox".into(),
            site: site.clone(),
        },
        &mut |text| {
            print!("{text}");
            Ok(())
        },
        Duration::from_secs(20),
        &|| false,
    );
    l.lock_all();
    done.map_err(|r| r.0)
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
