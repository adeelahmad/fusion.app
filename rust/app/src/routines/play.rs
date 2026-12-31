//! A task being done, one at a time: from the page, from a workflow, or found by the agent itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fusion_pilot::run::Mind;
use fusion_reads::api::Api;
use fusion_routines::lesson::Lesson;
use fusion_routines::play::{self, Around, Playing, State};
use fusion_routines::routine::Line;
use fusion_routines::{Step, Target};
use fusion_steps::approve;
use serde_json::{Value, json};

use super::record::{self, Draft};
use super::{OWN, agent, change, held, read};
use crate::dictionary::now;

pub use fusion_routines::play::Answer;

/// What's being done, or was done last.
#[derive(Clone)]
struct Now {
    /// The task's id; empty: one step of a workflow, or a try.
    id: String,
    title: String,
    playing: Arc<Playing>,
    said: Vec<String>,
    /// The approval that asks elsewhere, while it asks.
    asks: Arc<Mutex<Option<i64>>>,
    /// The agent finds the way itself.
    tried: bool,
    answer: Arc<Mutex<String>>,
    /// The computer, while it's used: nothing else in Fusion presses or types meanwhile, and Esc stops it.
    turn: Arc<Mutex<Option<fusion_pilot::Turn>>>,
}

impl Now {
    /// The computer is free for something else.
    fn let_go(&self) {
        held(&self.turn).take();
    }
}

static NOW: Mutex<Option<Now>> = Mutex::new(None);

pub fn busy() -> bool {
    held(&NOW)
        .as_ref()
        .is_some_and(|n| !n.playing.now().state.over())
        || fusion_pilot::taken()
}

pub fn busy_with(id: &str) -> bool {
    held(&NOW)
        .as_ref()
        .is_some_and(|n| n.id == id && !n.playing.now().state.over())
}

pub fn state() -> Value {
    let Some(n) = held(&NOW).clone() else {
        return json!({"state": "off"});
    };
    let mut v = json!(n.playing.now());
    v["id"] = json!(n.id);
    v["title"] = json!(n.title);
    v["steps"] = json!(n.said);
    v["tried"] = json!(n.tried);
    v["answer"] = json!(*held(&n.answer));
    v
}

pub fn stop() {
    if let Some(n) = &*held(&NOW)
        && !n.playing.now().state.over()
    {
        n.playing.stop();
        fusion_pilot::stop();
    }
}

/// The page is done with how the last one went.
pub fn forget() {
    let mut n = held(&NOW);
    if n.as_ref().is_some_and(|n| n.playing.now().state.over()) {
        *n = None;
    }
}

/// The person's answer: `{answer: yes|no|skip|mine}`, or `{this: i}` for the thing that was meant.
pub fn answer(home: &Path, b: &Value) -> Result<(), String> {
    let a = match (b["answer"].as_str(), b["this"].as_u64()) {
        (_, Some(i)) => Answer::This(usize::try_from(i).unwrap_or(usize::MAX)),
        (Some("yes"), _) => Answer::Yes,
        (Some("no"), _) => Answer::No,
        (Some("skip"), _) => Answer::Skip,
        (Some("mine"), _) => Answer::Mine,
        _ => return Err("answer: yes, no, skip or mine; or this: the number of the one".into()),
    };
    let n = held(&NOW)
        .clone()
        .ok_or("Nothing is being done, so there's nothing to answer.")?;
    // (the same question elsewhere is answered with it)
    let asks = *held(&n.asks);
    if !n.playing.answer(a.clone()) {
        return Err("That question isn't open any more.".into());
    }
    if let Some(id) = asks {
        let _ = approve::answer(home, id, a == Answer::Yes, "you", "app", None);
    }
    Ok(())
}

/// Tells the person where they are, and hears their answer from there.
struct Tells {
    api: Arc<Api>,
    home: PathBuf,
    /// The task's id; empty: none.
    id: String,
    title: String,
    /// This time: a yes to a login for once ends with it.
    run: String,
    playing: Arc<Playing>,
    asks: Arc<Mutex<Option<i64>>>,
}

impl Around for Tells {
    fn needs(&mut self, state: &State, question: &str) {
        // (what the fields hold is asked about on the page alone: a notice and an approval are kept on disk)
        let whole = question;
        let question = whole.split(" It says: ").next().unwrap_or(whole);
        let more = if question == whole {
            ""
        } else {
            " What's written in it is shown in Train your own agent."
        };
        if !matches!(state, State::Asking { .. }) {
            notice(&self.api, &self.title, question);
            return;
        }
        let ask = approve::Ask {
            title: question.trim_end_matches('.').to_string(),
            message: format!("Your agent is doing “{}”.{more}", self.title),
            flow: "routines".into(),
            run: format!("routine-{}", crate::dictionary::new_id()),
            node: "ask".into(),
            item: 0,
            resource: 0,
            resource_name: None,
            context: Value::Null,
            timeout_s: Some(play::WAIT.as_secs_f64()),
            on_timeout_approve: false,
            telegram: true,
            people: 1,
            who: Vec::new(),
        };
        let a = match approve::request(Some(&self.api), &self.home, ask) {
            Ok(a) => a,
            Err(e) => {
                // (the page still asks)
                fusion_reads::logs::warning(&format!("your agent: {e}"));
                return;
            }
        };
        *held(&self.asks) = Some(a.id);
        let (home, playing, asks) = (self.home.clone(), self.playing.clone(), self.asks.clone());
        std::thread::spawn(move || {
            // (it's asking from a moment after this)
            std::thread::sleep(Duration::from_millis(300));
            loop {
                let asking = matches!(playing.now().state, State::Asking { .. })
                    && *held(&asks) == Some(a.id);
                match approve::get(&home, a.id) {
                    Ok(Some(x)) if x.state == approve::State::Pending => {
                        if !asking {
                            // answered on the page, or stopped: it isn't open elsewhere any more
                            let _ = approve::answer(&home, a.id, false, "you", "app", None);
                            break;
                        }
                    }
                    Ok(Some(x)) => {
                        if asking {
                            playing.answer(if x.state == approve::State::Approved {
                                Answer::Yes
                            } else {
                                Answer::No
                            });
                        }
                        break;
                    }
                    _ => break,
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            let mut asks = held(&asks);
            if *asks == Some(a.id) {
                *asks = None;
            }
        });
    }

    fn guess(&mut self, lesson: &Lesson, there: &[Target]) -> Option<usize> {
        agent::guess(&self.home, lesson, there)
    }

    fn login(
        &mut self,
        from: &str,
        at: &mut dyn FnMut() -> fusion_pilot::desk::Place,
        typing: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> Option<Result<(), String>> {
        let asker = fusion_logins::Asker {
            id: signs_in(&self.id),
            name: if self.id.is_empty() {
                "A step of a workflow".into()
            } else {
                self.title.clone()
            },
            run: self.run.clone(),
        };
        let mut place = || {
            let p = at();
            fusion_logins::Place {
                app: p.app,
                site: p.site,
            }
        };
        let playing = self.playing.clone();
        let went =
            crate::logins::shared().fill(from, &asker, &mut place, typing, play::WAIT, &|| {
                playing.stopped()
            });
        Some(went.map_err(|e| e.0))
    }
}

/// A task as the password manager's permissions know it: "always" is kept under this.
pub fn signs_in(id: &str) -> String {
    if id.is_empty() {
        "workflow-step".into()
    } else {
        format!("routine:{id}")
    }
}

/// Said in the bell, on the desktop and on the phone.
fn notice(api: &Arc<Api>, title: &str, body: &str) {
    let Some(n) = fusion_reads::notify::get(api) else {
        return;
    };
    let key = format!("routine:{title}:{body}");
    let (title, body) = (format!("“{title}” needs you"), body.to_string());
    let render = move |_: i64, _: &pycompat::Dict| {
        (
            title.clone(),
            body.clone(),
            Some("/train-agent".to_string()),
        )
    };
    n.add(
        "routine",
        &key,
        &render,
        pycompat::Dict::new(),
        fusion_reads::notify::More {
            level: Some("both".into()),
            ..fusion_reads::notify::More::default()
        },
    );
}

/// Takes the computer for one task; None: something is using it.
fn begin(id: &str, title: &str, said: Vec<String>, tried: bool) -> Option<Now> {
    let mut at = held(&NOW);
    if at.as_ref().is_some_and(|n| !n.playing.now().state.over()) || record::on() {
        return None;
    }
    let turn = fusion_pilot::turn()?;
    let n = Now {
        id: id.to_string(),
        title: title.to_string(),
        playing: Playing::new(said.len()),
        said,
        asks: Arc::default(),
        tried,
        answer: Arc::default(),
        turn: Arc::new(Mutex::new(Some(turn))),
    };
    *at = Some(n.clone());
    watch(&n);
    Some(n)
}

/// Stops it when the computer's own Stop is pressed (Esc, or any other Stop in Fusion), even while it asks.
fn watch(n: &Now) {
    let n = n.clone();
    std::thread::spawn(move || {
        loop {
            match &*held(&n.turn) {
                None => return,
                Some(t) if t.stopped() => {
                    n.playing.stop();
                    return;
                }
                Some(_) => {}
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

const TAKEN: &str = "Fusion is using the computer already. Wait for it, or stop it.";

/// Lines done now, on this thread. What was put right and how it went is kept with the task.
fn go(api: &Arc<Api>, home: &Path, n: &Now, goal: &str, lines: &[Line]) -> play::Now {
    let mut around = Tells {
        api: api.clone(),
        home: home.to_path_buf(),
        id: n.id.clone(),
        title: n.title.clone(),
        run: crate::dictionary::new_id(),
        playing: n.playing.clone(),
        asks: n.asks.clone(),
    };
    let task = play::Task {
        goal,
        lines,
        routine: &n.id,
        now: now(),
        own: &OWN,
        patience: play::PATIENCE,
    };
    let went = match crate::pilot::here() {
        Ok(mut desk) => play::play(&task, desk.as_mut(), &n.playing, &mut around),
        Err(why) => {
            n.playing.fail(&why);
            play::Went::default()
        }
    };
    n.let_go();
    let end = n.playing.now();
    if n.id.is_empty() {
        return end;
    }
    let how = match &end.state {
        State::Done => "done",
        State::Unsure { .. } => "unsure",
        State::Failed { .. } => "failed",
        _ => "stopped",
    };
    let kept = change(home, &n.id, |r| {
        for l in &mut r.steps {
            if let Some(right) = went.put_right.get(&l.n)
                && let Step::Press { on, .. }
                | Step::Type { on: Some(on), .. }
                | Step::Scroll { on: Some(on), .. } = &mut l.step
            {
                on.clone_from(right);
            }
        }
        (r.runs, r.ran_at, r.ran) = (r.runs + 1, now(), how.into());
        Ok(r.learn)
    });
    if kept == Ok(true)
        && let Err(e) = agent::learn(api, went.lessons.into_iter().map(Lesson::trimmed).collect())
    {
        fusion_reads::logs::warning(&format!("your agent: {e}"));
    }
    end
}

fn ready(
    home: &Path,
    id: &str,
    with: &BTreeMap<String, String>,
) -> Result<(String, String, Vec<Line>), String> {
    let r = read(home, id)?;
    if let Some((n, why)) = r.problems().first() {
        let at = r.steps.iter().position(|l| l.n == *n).unwrap_or(0) + 1;
        return Err(format!("Step {at}: {why}"));
    }
    let mut all = r.last.clone();
    all.extend(with.clone());
    let (goal, lines) = (r.goal(&all)?, r.filled(&all)?);
    if !with.is_empty() {
        change(home, id, |r| {
            r.last = all;
            Ok(())
        })?;
    }
    Ok((r.title, goal, lines))
}

/// Starts a task, in a thread of its own.
pub fn start(
    api: &Arc<Api>,
    home: &Path,
    id: &str,
    with: &BTreeMap<String, String>,
) -> Result<(), String> {
    let (title, goal, lines) = ready(home, id, with)?;
    let said = lines.iter().map(|l| l.step.said()).collect();
    let n = begin(id, &title, said, false).ok_or(TAKEN)?;
    let (api, home, playing, free) = (
        api.clone(),
        home.to_path_buf(),
        n.playing.clone(),
        n.turn.clone(),
    );
    std::thread::Builder::new()
        .name("doing a task".into())
        .spawn(move || {
            go(&api, &home, &n, &goal, &lines);
        })
        .map(|_| ())
        .map_err(|e| {
            held(&free).take();
            playing.fail("It couldn't start.");
            format!("It couldn't start: {e}")
        })
}

/// What a workflow does: a kept task, or steps by themselves. It waits for the end. `Ok(None)`: something else is
/// using the computer.
pub fn whole(
    api: &Arc<Api>,
    home: &Path,
    what: &What,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<play::Now>, String> {
    let (id, title, goal, lines) = match what {
        What::Task(id, with) => {
            let (title, goal, lines) = ready(home, id, with)?;
            (id.as_str(), title, goal, lines)
        }
        What::Step(s) => {
            let line = Line {
                n: 1,
                step: (**s).clone(),
                turned: None,
            };
            ("", s.said(), s.said(), vec![line])
        }
    };
    let said = lines.iter().map(|l| l.step.said()).collect();
    let Some(n) = begin(id, &title, said, false) else {
        return Ok(None);
    };
    let end = std::thread::scope(|s| {
        let work = s.spawn(|| go(api, home, &n, &goal, &lines));
        while !work.is_finished() {
            if stopped() {
                n.playing.stop();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        work.join().ok()
    });
    end.map(Some).ok_or_else(|| {
        n.let_go();
        n.playing.fail("It stopped by itself.");
        "It stopped by itself.".into()
    })
}

pub enum What {
    Task(String, BTreeMap<String, String>),
    Step(Box<Step>),
}

/// The agent finds the way to `goal` itself. What it did is shown to be kept, or thrown away.
pub fn attempt(api: &Arc<Api>, home: &Path, goal: &str) -> Result<(), String> {
    let mut mind: Box<dyn Mind + Send> = Box::new(agent::Thinks::new(home)?);
    let n = begin("", goal, Vec::new(), true).ok_or(TAKEN)?;
    let (api, home, goal, playing, free) = (
        api.clone(),
        home.to_path_buf(),
        goal.to_string(),
        n.playing.clone(),
        n.turn.clone(),
    );
    std::thread::Builder::new()
        .name("finding the way".into())
        .spawn(move || {
            let mut around = Tells {
                api,
                home,
                id: String::new(),
                title: goal.clone(),
                run: crate::dictionary::new_id(),
                playing: n.playing.clone(),
                asks: n.asks.clone(),
            };
            let task = play::Task {
                goal: &goal,
                lines: &[],
                routine: "",
                now: now(),
                own: &OWN,
                patience: play::PATIENCE,
            };
            let mut desk = match crate::pilot::here() {
                Ok(d) => d,
                Err(why) => {
                    n.let_go();
                    return n.playing.fail(&why);
                }
            };
            let (lessons, said) =
                play::attempt(&task, desk.as_mut(), mind.as_mut(), &n.playing, &mut around);
            (*held(&n.answer)).clone_from(&said);
            let mut d = Draft {
                goal: goal.clone(),
                tried: true,
                answer: said,
                ..Draft::default()
            };
            for (i, l) in lessons.into_iter().enumerate() {
                if let Some(step) = l.step {
                    let turned = fusion_routines::routine::turned(&step, &l.screen);
                    d.screens.insert(i + 1, l.screen);
                    d.lines.push(Line {
                        n: i + 1,
                        step,
                        turned,
                    });
                }
            }
            d.end = desk.look().ok();
            n.let_go();
            if !d.lines.is_empty() {
                record::show(d);
            }
        })
        .map(|_| ())
        .map_err(|e| {
            held(&free).take();
            playing.fail("It couldn't start.");
            format!("It couldn't start: {e}")
        })
}
