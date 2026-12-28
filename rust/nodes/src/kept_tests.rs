//! The machine that keeps tasks, stopped and started at bad moments.

use std::sync::atomic::AtomicU32;

use sha2::{Digest, Sha256};

use super::*;
use crate::sandboxes::b64;
use crate::steps::WireFile;

/// Says what its file holds; `wait` in the params makes it go on until it's stopped or `LET_GO` is set.
struct Worker {
    ran: AtomicU32,
    let_go: AtomicBool,
}

impl native::Worker for Worker {
    fn offers(&self) -> Vec<(String, u32)> {
        vec![("asr.whisper".into(), 1)]
    }
    fn device(&self) -> String {
        "cpu".into()
    }
    fn run(&self, o: &Order, cancel: &Arc<AtomicBool>) -> std::result::Result<Value, TaskError> {
        self.ran.fetch_add(1, Ordering::SeqCst);
        while o.params["wait"] == true && !self.let_go.load(Ordering::SeqCst) {
            if cancel.load(Ordering::SeqCst) {
                return Err(TaskError::new(Fault::Cancelled, "stopped"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let b = std::fs::read(&o.files["audio"]).map_err(|e| TaskError::failed(e.to_string()))?;
        Ok(json!({"heard": b.len(), "n": o.params["n"]}))
    }
}

fn home(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fusion-kept-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Up(Arc<Kept>, tokio::task::JoinHandle<()>);

/// Fusion starts here.
fn up(home: &Path) -> Up {
    let k = Arc::new(Kept::read(home).unwrap());
    let w = tokio::spawn(k.clone().work_through());
    Up(k, w)
}

impl Up {
    /// As when the power goes: nothing is written any more, and the work under way is lost.
    fn stop(&self) {
        self.1.abort();
        for t in lock(&self.0.tasks).values() {
            t.cancel.store(true, Ordering::SeqCst);
        }
    }

    async fn ask(&self, t: &str, run: &str, more: Vec<(&str, Py)>) -> Result<Dict> {
        let mut m = more;
        m.push(("run", s(run)));
        self.0
            .answer("MAC", t, &d(m))
            .await
            .unwrap_or(Ok(Dict::new()))
    }

    async fn list(&self, held: &[&str]) -> Vec<(String, String, u64)> {
        let held = held.iter().map(|r| s(*r)).collect();
        let got = self
            .ask("step.tasks", "", vec![("held", Py::List(held))])
            .await
            .unwrap();
        let v: Vec<Value> = serde_json::from_str(&text(&got, "tasks")).unwrap();
        v.iter()
            .map(|t| {
                (
                    t["run"].as_str().unwrap().into(),
                    t["state"].as_str().unwrap().into(),
                    t["before"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    fn state(&self, run: &str) -> String {
        let all = lock(&self.0.tasks);
        all.get(run)
            .map_or(String::new(), |t| t.rec.state.said().into())
    }

    async fn until(&self, run: &str, want: &str) {
        for _ in 0..1000 {
            if self.state(run) == want {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{run} never became {want}, it's {:?}", self.state(run));
    }
}

fn order(audio: &[u8], params: Value) -> Py {
    let o = WireOrder {
        kind: "asr.whisper".into(),
        version: 1,
        params,
        files: vec![WireFile {
            name: "audio".into(),
            file: "a.wav".into(),
            size: audio.len() as u64,
            sha256: crate::peer::hex(&Sha256::digest(audio)),
            ..WireFile::default()
        }],
        timeout_s: 60,
    };
    s(serde_json::to_string(&o).unwrap())
}

async fn send(up: &Up, run: &str, audio: &[u8], params: Value) {
    let got = up
        .ask("step.begin", run, vec![("order", order(audio, params))])
        .await
        .unwrap();
    assert_eq!(text(&got, "fault"), "", "{got:?}");
    let Some(Py::Dict(have)) = got.get_str("have") else {
        panic!("{got:?}")
    };
    let mut at = number(have, "audio") as usize;
    while at < audio.len() {
        let to = audio.len().min(at + PIECE as usize);
        let more = vec![
            ("name", s("audio")),
            ("offset", int(at as i64)),
            ("data", b64(&audio[at..to])),
        ];
        up.ask("step.piece", run, more).await.unwrap();
        at = to;
    }
    let got = up.ask("step.ready", run, Vec::new()).await.unwrap();
    assert_eq!(text(&got, "fault"), "");
}

const A: &str = "00000000000000aa";
const B: &str = "00000000000000bb";
const C: &str = "00000000000000cc";

#[tokio::test(flavor = "multi_thread")]
async fn work_goes_on_without_the_machine_that_sent_it_and_through_restarts() {
    let _one = crate::steps::WORKER.lock().await;
    let w = Arc::new(Worker {
        ran: AtomicU32::new(0),
        let_go: AtomicBool::new(false),
    });
    native::set_worker(Some(w.clone()));
    let h = home("goes-on");
    let audio: Vec<u8> = (0..PIECE as usize + 99)
        .map(|i| (i * 31 % 253) as u8)
        .collect();

    // half a file arrives; the link breaks, and this machine restarts
    let u = up(&h);
    let o = order(&audio, json!({"n": 1, "wait": true}));
    u.ask("step.begin", A, vec![("order", o.clone())])
        .await
        .unwrap();
    let first = vec![
        ("name", s("audio")),
        ("offset", int(0)),
        ("data", b64(&audio[..PIECE as usize])),
    ];
    u.ask("step.piece", A, first).await.unwrap();
    u.stop();
    let u = up(&h);
    let got = u.ask("step.begin", A, vec![("order", o)]).await.unwrap();
    let Some(Py::Dict(have)) = got.get_str("have") else {
        panic!("{got:?}")
    };
    assert_eq!(number(have, "audio"), PIECE as i64, "only the rest is sent");

    send(&u, A, &audio, json!({"n": 1, "wait": true})).await;
    send(&u, B, b"short", json!({"n": 2})).await;
    send(&u, C, b"held back", json!({"n": 3})).await;
    u.until(A, "working").await;
    assert_eq!(u.list(&[]).await[1].2, 1, "B waits behind A");
    // sent again after a lost answer: nothing changes
    send(&u, A, &audio, json!({"n": 1, "wait": true})).await;
    // nobody else sees them, or ends them
    assert!(!u.0.has("OTHER", A) && !u.0.done("OTHER", A));

    // nothing of the sound can be read where it waits
    for f in walk(&h.join("sandbox-remote/kept").join(B)) {
        let raw = std::fs::read(&f).unwrap();
        assert!(!raw.windows(5).any(|w| w == b"short"), "{}", f.display());
    }

    // stopped in the middle of A, as when the power goes; what was open is gone when it's back
    u.stop();
    w.let_go.store(true, Ordering::SeqCst);
    let u = up(&h);
    u.list(&[C]).await;
    u.until(A, "done").await;
    u.until(B, "done").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(u.list(&[C]).await[2].1, "waiting", "its run is paused");
    let left = walk(&h.join("sandbox-remote/kept").join(A));
    assert_eq!(left.len(), 2, "the record and the answer: {left:?}");

    // another restart with the answers here
    u.stop();
    let u = up(&h);
    let got = u.ask("step.wait", A, Vec::new()).await.unwrap();
    let v: Value = serde_json::from_str(&text(&got, "result")).unwrap();
    assert_eq!(v, json!({"heard": audio.len(), "n": 1}));
    // asked twice (the first answer got lost on the way), then it goes for good
    let again = u.ask("step.wait", A, Vec::new()).await.unwrap();
    assert_eq!(text(&again, "result"), text(&got, "result"));
    assert!(u.0.done("MAC", A) && !u.0.done("MAC", A));
    u.until(C, "done").await;
    u.0.done("MAC", B);
    u.0.done("MAC", C);
    assert!(walk(&h.join("sandbox-remote/kept")).is_empty());
    u.stop();
    native::set_worker(None);
    let _ = std::fs::remove_dir_all(&h);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pause_a_stop_a_full_disk_and_a_task_that_ends_fusion() {
    let _one = crate::steps::WORKER.lock().await;
    let w = Arc::new(Worker {
        ran: AtomicU32::new(0),
        let_go: AtomicBool::new(false),
    });
    native::set_worker(Some(w.clone()));
    let h = home("pause");
    let u = up(&h);
    // paused here: what's going stops, waits, and is done after the pause
    send(&u, A, b"one", json!({"wait": true})).await;
    u.until(A, "working").await;
    std::fs::write(h.join("paused.json"), r#"{"mode": "now"}"#).unwrap();
    u.until(A, "waiting").await;
    std::fs::remove_file(h.join("paused.json")).unwrap();
    u.until(A, "working").await;
    // called off while it's going: stopped, and nothing of it stays
    assert!(u.0.done("MAC", A));
    for _ in 0..500 {
        if walk(&h.join("sandbox-remote/kept").join(A)).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!h.join("sandbox-remote/kept").join(A).exists());

    // more than the disk holds: refused, in words, and it isn't the task's fault
    let huge = WireOrder {
        files: vec![WireFile {
            name: "audio".into(),
            size: 1 << 60,
            ..WireFile::default()
        }],
        ..WireOrder::default()
    };
    let o = s(serde_json::to_string(&huge).unwrap());
    let got = u.ask("step.begin", B, vec![("order", o)]).await.unwrap();
    let e: TaskError = serde_json::from_str(&text(&got, "fault")).unwrap();
    assert_eq!(e.fault, Fault::Away);
    assert!(e.message.contains("disk is full"), "{e}");

    // what arrived isn't what was sent
    u.ask("step.begin", B, vec![("order", order(b"right", json!({})))])
        .await
        .unwrap();
    let wrong = vec![
        ("name", s("audio")),
        ("offset", int(0)),
        ("data", b64(b"wrong")),
    ];
    u.ask("step.piece", B, wrong).await.unwrap();
    let got = u.ask("step.ready", B, Vec::new()).await.unwrap();
    assert!(text(&got, "fault").contains("didn't arrive whole"));
    u.0.done("MAC", B);

    // a task that stops Fusion each time isn't begun for ever
    send(&u, C, b"bad", json!({"wait": true})).await;
    u.until(C, "working").await;
    let mut u = u;
    for _ in 0..CRASHES - 1 {
        u.stop();
        u = up(&h);
        u.until(C, "working").await;
    }
    u.stop();
    let u = up(&h);
    u.until(C, "done").await;
    let got = u.ask("step.wait", C, Vec::new()).await.unwrap();
    assert!(text(&got, "fault").contains("stopped 3 times"), "{got:?}");

    // nobody comes back: not after a day, but after a month
    u.0.forget_gone(24);
    assert!(u.0.has("MAC", C));
    u.0.heard("MAC");
    u.0.forget_gone(QUIET_HOURS - 1);
    assert!(u.0.has("MAC", C));
    u.0.forget_gone(1);
    assert!(!u.0.has("MAC", C));
    u.stop();
    w.let_go.store(true, Ordering::SeqCst);
    native::set_worker(None);
    let _ = std::fs::remove_dir_all(&h);
}

#[tokio::test(flavor = "multi_thread")]
async fn work_done_for_a_replaced_computer_answers_the_one_that_took_over() {
    let _one = crate::steps::WORKER.lock().await;
    let w = Arc::new(Worker {
        ran: AtomicU32::new(0),
        let_go: AtomicBool::new(true),
    });
    native::set_worker(Some(w.clone()));
    let h = home("adopt");
    let u = up(&h);
    send(&u, A, b"same", json!({"n": 1})).await;
    u.until(A, "done").await;

    // the same work asked for again by the same computer is another task
    send(&u, B, b"same", json!({"n": 1})).await;
    u.until(B, "done").await;
    assert_eq!(w.ran.load(Ordering::SeqCst), 2);
    u.0.done("MAC", B);

    // another computer takes over: the task it doesn't know is shown as one left behind, and it's its answer
    let turn = Py::List(vec![int(1), s("00000000000000ee")]);
    Turns::of(&h).hear("MAC", &d(vec![("turn", turn)])).unwrap();
    let got = u.ask("step.tasks", "", Vec::new()).await.unwrap();
    let v: Value = serde_json::from_str(&text(&got, "tasks")).unwrap();
    assert_eq!(v[0]["left"], true);
    let ask = vec![("order", order(b"same", json!({"n": 1})))];
    let got = u.ask("step.begin", C, ask).await.unwrap();
    assert_eq!(text(&got, "state"), "done");
    assert!(!u.0.has("MAC", A) && u.0.has("MAC", C));
    // and after a restart it still is
    u.stop();
    let u = up(&h);
    let got = u.ask("step.wait", C, Vec::new()).await.unwrap();
    let v: Value = serde_json::from_str(&text(&got, "result")).unwrap();
    assert_eq!(v, json!({"heard": 4, "n": 1}));
    assert_eq!(w.ran.load(Ordering::SeqCst), 2, "not done again");
    u.stop();
    native::set_worker(None);
    let _ = std::fs::remove_dir_all(&h);
}

fn walk(d: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        if e.path().is_dir() {
            out.extend(walk(&e.path()));
        } else {
            out.push(e.path());
        }
    }
    out
}
