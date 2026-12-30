//! What Fusion keeps locked (`fusion_stores::locked`, ADR-150): `fusion encryption`, and `/api/encryption…` for
//! System › Backups.

use std::process::ExitCode;
use std::sync::Arc;

use fusion_config::{Env, Paths};
use fusion_reads::api::{Api, Reply, Request, fail};
use fusion_reads::jobs;
use fusion_stores::locked as L;
use fusion_stores::offsite::Here;
use fusion_stores::vault as V;
use fusion_stores::vault_lock as VL;
use serde_json::{Value, json};

pub const ROUTES: [&str; 13] = [
    "GET /api/encryption",
    "POST /api/encryption/recovery",
    "POST /api/encryption/databases",
    "POST /api/encryption/forget-readable",
    "GET /api/encryption/vault",
    "POST /api/encryption/vault/in",
    "POST /api/encryption/vault/out",
    "POST /api/encryption/vault/passphrase",
    "POST /api/encryption/vault/open",
    "POST /api/encryption/vault/used",
    "POST /api/encryption/vault/close",
    "POST /api/encryption/vault/change",
    "POST /api/encryption/vault/plain",
];

const USAGE: &str = "usage: fusion encryption [status | recovery | lock | unlock | open | forget-readable | gpg | vault]

Fusion's databases, locked so that nobody reads them from the disk without this computer's key.

  status            what is locked and what isn't
  recovery          type your recovery key, to show you have it (needed once, before locking)
  lock              lock the databases when Fusion starts next (needs a checked backup)
  unlock            make them readable again when Fusion starts next
  open              get back into a locked archive with your passphrase or your recovery key
  forget-readable   delete the readable copies kept from before the databases were locked, and lock the files
                    Fusion made (frames, thumbnails, pages, attachments)
  gpg               the messages your GPG keys open: `fusion encryption gpg | gpg --decrypt` prints a recovery key
  gpg add FILE      let the GPG key in FILE open the archive and its backups too (gpg --armor --export you > FILE)
  gpg remove FINGERPRINT
  vault             what the vault holds, with the name of each file's folder
  vault out FOLDER DIR
                    copy one of those out, readable, into DIR (works without the catalogue)";

/// A command that reads the vault asks for its own passphrase, when it has one.
fn vault_asked(h: &Here) -> Result<(), String> {
    if VL::on(h) {
        let secret = fusion_cli::backup::hidden("The vault's passphrase, or your recovery key: ")?;
        VL::open_files(h, &secret).map_err(|e| e.message)?;
    }
    Ok(())
}

fn here(env: &Env, config: Option<String>, db: Option<String>) -> Result<Here, String> {
    let api = Api::new(env.clone(), config, db);
    let cfg = api.cfg().map_err(|e| e.message)?;
    let home = std::path::PathBuf::from(Paths::from_env(env).home.to_string());
    Ok(Here::new((*cfg).clone(), env.clone(), home))
}

/// `fusion encryption …`
pub fn command(words: &[String]) -> ExitCode {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match here(&Env::process(), None, None).and_then(|h| act(&h, &words)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("fusion encryption: {e}");
            ExitCode::FAILURE
        }
    }
}

fn act(h: &Here, words: &[&str]) -> Result<ExitCode, String> {
    let said = |e: fusion_config::PyError| e.message;
    let secret = fusion_cli::backup::hidden;
    const NEXT: &str = "when Fusion starts next: quit it and open it again";
    match words {
        [] | ["status"] => show(&L::status(h).map_err(said)?),
        ["recovery"] => {
            L::recovery_typed(h, &secret("Recovery key: ")?).map_err(said)?;
            println!("That's the right recovery key.");
        }
        ["lock"] => {
            L::ask(h, true).map_err(said)?;
            println!("The databases will be locked {NEXT}.");
        }
        ["unlock"] => {
            L::ask(h, false).map_err(said)?;
            println!("The databases will be readable again {NEXT}.");
        }
        ["open"] => {
            let passphrase = secret("Passphrase (or Enter for the recovery key): ")?;
            let recovery = if passphrase.is_empty() {
                secret("Recovery key: ")?
            } else {
                String::new()
            };
            L::open_with(h, &passphrase, &recovery).map_err(said)?;
            println!("This computer has the archive's key again. Open Fusion.");
        }
        ["forget-readable"] => {
            let n = L::forget_readable(h).map_err(said)?;
            println!("Deleted {n} readable copies.");
            let n = L::settle_files(h).map_err(said)?;
            println!("Locked {n} of the files Fusion made.");
        }
        ["gpg"] => {
            let keys = L::gpg_keys(h);
            if keys.is_empty() {
                return Err("no GPG key was added".to_string());
            }
            for (who, message) in keys {
                eprintln!("For {who}:");
                println!("{message}");
            }
        }
        ["gpg", "add", file] => {
            let key = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
            fusion_stores::gpg::add(h, &key).map_err(said)?;
            println!("Added. Each place gets it with its next backup.");
        }
        ["gpg", "remove", fingerprint] => {
            fusion_stores::gpg::remove(h, &fingerprint.to_uppercase()).map_err(said)?;
            println!("Removed. Each place forgets it with its next backup.");
        }
        ["vault"] => {
            vault_asked(h)?;
            for (folder, name, was) in V::folders(h) {
                println!("{folder}  {name}  (was {was})");
            }
        }
        ["vault", "out", folder, to] => {
            vault_asked(h)?;
            let at = V::take_out_folder(h, folder, std::path::Path::new(to)).map_err(said)?;
            println!("Copied to {}. The vault still has it.", at.display());
        }
        ["-h" | "--help" | "help"] => println!("{USAGE}"),
        _ => {
            eprintln!("{USAGE}");
            return Ok(ExitCode::from(2));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn show(v: &Value) {
    let d = &v["databases"];
    let open = d["readable"].as_array().map_or(0, Vec::len);
    println!("{} databases locked, {open} readable", d["locked"]);
    match d["waiting"].as_str() {
        Some("lock") => println!("They will be locked when Fusion starts next."),
        Some("open") => println!("They will be readable again when Fusion starts next."),
        _ => {}
    }
    if let Some(e) = d["error"].as_str() {
        println!("The last try stopped: {e}");
    }
    if d["key_beside"] == true && d["locked"].as_u64().unwrap_or(0) > 0 {
        println!(
            "The key is in Fusion's own folder: whoever copies the whole folder has it too. With Fusion closed, \
             fusion secrets os moves it to this computer's key store."
        );
    }
    if d["old_passphrase"] == true {
        println!(
            "Your passphrase was set by an older Fusion. Set it again, even the same one, and it becomes harder to guess."
        );
    }
    match v["files"]["state"].as_str() {
        Some("new") => println!("Files Fusion makes are locked; the ones from before aren't yet."),
        Some("lock") => {
            println!("The files Fusion made before are being locked while Fusion runs.")
        }
        Some("open") => {
            println!("The files Fusion made are being made readable while Fusion runs.")
        }
        Some("locked") => println!("The files Fusion makes are locked."),
        _ => {}
    }
    if let Some(e) = v["files"]["error"].as_str() {
        println!("Some of them weren't changed: {e}");
    }
    let n = v["readable_copies"]["count"].as_u64().unwrap_or(0);
    if n > 0 {
        println!(
            "{n} readable copies from before ({:.1} MB): fusion encryption forget-readable deletes them",
            v["readable_copies"]["bytes"].as_f64().unwrap_or(0.0) / 1e6
        );
    }
}

/// `/api/encryption…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    ROUTES.contains(&route).then(|| answer(api, route, req))
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> fusion_config::Result<Reply> {
    let place = crate::place::get();
    let h = match here(&api.env, place.config.clone(), place.db.clone()) {
        Ok(h) => h,
        Err(e) => return Ok(fail(&e, 500)),
    };
    if route.contains("/vault") {
        return vault(api, h, route, req);
    }
    let done = match route {
        "GET /api/encryption" => Ok(false),
        "POST /api/encryption/recovery" => {
            let key = pycompat::Py::Dict(req.json()?);
            L::recovery_typed(&h, &fusion_stores::backup::text_of(&key, "recovery_key"))
                .map(|()| false)
        }
        "POST /api/encryption/databases" => match req.json()?.get_str("lock") {
            Some(pycompat::Py::Bool(lock)) => L::ask(&h, *lock).map(|()| true),
            _ => L::never_mind(&h).map(|()| false),
        },
        _ => L::forget_readable(&h).map(|_| {
            let mine = Here::new(h.cfg.clone(), h.env.clone(), h.home.clone());
            L::settle_files_in_background(mine, |m| eprintln!("fusion: {m}"));
            false
        }),
    };
    match done {
        Ok(restarting) => {
            let mut v = L::status(&h)?;
            v["restarting"] = json!(restarting);
            if restarting {
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    fusion_server::ask_restart();
                });
            }
            Ok(crate::dictionary::answer(&v))
        }
        Err(e) if e.kind == "LockError" => Ok(fail(&e.message, 400)),
        Err(e) => Err(e),
    }
}

/// The vault's own lock (ADR-226). None: another of its routes.
fn vault_lock(
    h: &Here,
    st: &fusion_catalogue::Store,
    route: &str,
    req: &Request,
) -> fusion_config::Result<Option<Reply>> {
    let mut body = pycompat::Py::None;
    let text = |b: &pycompat::Py, k: &str| fusion_stores::backup::text_of(b, k);
    let what = route.rsplit('/').next().unwrap_or_default();
    if matches!(what, "passphrase" | "open" | "change" | "plain") {
        body = pycompat::Py::Dict(req.json()?);
    }
    let done = match what {
        "passphrase" => VL::turn_on(h, &text(&body, "passphrase"), &text(&body, "recovery_key")),
        "open" => VL::open(h, &text(&body, "secret")),
        "used" => {
            fusion_crypt::door::use_vault();
            Ok(())
        }
        "close" => VL::close(h),
        "change" => VL::change_passphrase(h, &text(&body, "secret"), &text(&body, "passphrase")),
        "plain" => VL::turn_off(h, &text(&body, "secret")),
        _ => return Ok(None),
    };
    match done {
        Ok(()) => V::list(h, st).map(|v| Some(crate::dictionary::answer(&v))),
        Err(e) if e.kind == "LockError" => Ok(Some(fail(&e.message, 400))),
        Err(e) => Err(e),
    }
}

/// `/api/encryption/vault…`: what's in it, and moving a file in or out (a job: a long video takes a while).
fn vault(api: &Arc<Api>, h: Here, route: &str, req: &Request) -> fusion_config::Result<Reply> {
    let st = api.store()?;
    if route.starts_with("GET") {
        return Ok(crate::dictionary::answer(&V::list(&h, &st)?));
    }
    if let Some(r) = vault_lock(&h, &st, route, req)? {
        return Ok(r);
    }
    let body = pycompat::Py::Dict(req.json()?);
    let what = V::What::parse(&fusion_stores::backup::text_of(&body, "id"))?;
    let to = fusion_stores::backup::text_of(&body, "to");
    let into = route.ends_with("/in");
    let title = if into {
        "Moving a file to the vault"
    } else {
        "Taking a file out of the vault"
    };
    let work: jobs::Work = Arc::new(move |_: &Arc<jobs::Job>| {
        let to = (!to.is_empty()).then(|| std::path::Path::new(&to));
        let path = if into {
            V::put_in(&h, &st, what)?;
            None
        } else {
            Some(V::take_out(&h, &st, what, to)?)
        };
        fusion_config::Result::Ok(fusion_reads::py::dict([(
            "path",
            path.map_or(pycompat::Py::None, |p| {
                fusion_reads::py::s(p.to_string_lossy())
            }),
        )]))
    });
    let job = jobs::new_job(api, "vault", title, work);
    Ok(crate::dictionary::answer(&json!({"job": job.id})))
}
