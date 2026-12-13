//! `pytts voices` (commands.py's `voices`) and its terminal UI (voices_tui.py's VoicesApp, Textual there,
//! ratatui and crossterm here): the catalogue's voices on the left, their speakers on the right, one per
//! file, and the highlighted speaker's lines below. The same keys and actions:
//!
//!   p play the highlighted speaker (or voice, when the left side has the focus); p again / ] the next
//!   sample, [ the previous · s stop · n name speaker(s) (marked with space, else the highlighted one)
//!   e rename / merge a voice · x unname speaker / forget a voice · f speakers that sound like this one
//!   a auto-name the unnamed speakers that match a voice · / filter by file · r reload · q quit
//!
//! Tab moves between the two sides, the arrows (and Page Up/Down, Home, End) along one. What the screen
//! shows and does is `Voices` (no terminal needed: the tests drive it on a copy of a catalogue); the
//! terminal part draws it and turns keys into its actions.

use std::collections::{BTreeSet, HashMap};
use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use fusion_catalogue::Store;
use fusion_catalogue::vec as V;
use fusion_config::{Env, PyError};
use fusion_reads::listen as L;
use fusion_reads::py::str_or_empty;
use pycompat::argparse::{Kind, Opts, Type};
use pycompat::{Dict, Py};
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, Padding, Paragraph, Row, Table, TableState,
};
use tui_input::Input;
use tui_input::backend::crossterm::EventHandler as _;

use crate::common::{self as C, Ctx, Done, Fail, arg, d, get, int, s};
use crate::listen::{Player, TempDir, fix_path, need_ffmpeg, pf};

pub const UNNAMED: &str = "__unnamed__";
pub const ALL: &str = "__all__";
const SIMILAR: &str = "similar";
/// A name suggested from this similarity.
pub const SUGGEST_SIM: f64 = 0.45;
/// Auto-naming from this similarity.
pub const AUTO_SIM: f64 = 0.65;
/// voice.py's MATCH_SIM: a voice "matches" from this cosine.
const MATCH_SIM: f64 = 0.45;
/// How long a notice stays (Textual's notifications: 5 s).
const NOTICE_FOR: Duration = Duration::from_secs(5);

type R<T> = Result<T, PyError>;

fn repr(t: &str) -> String {
    pycompat::str_repr(t)
}

fn plural(n: usize) -> &'static str {
    if n != 1 { "s" } else { "" }
}

fn id_of(r: &Dict) -> i64 {
    match get(r, "id") {
        Py::Int(n) => n.to_string().parse().unwrap_or(0),
        _ => 0,
    }
}

fn number(v: &Py) -> f64 {
    fusion_reads::py::number(v).unwrap_or(0.0)
}

/// `{x:spec}` of a float, as Python formats it.
fn fmt(x: f64, spec: &str) -> String {
    pf(&Py::Float(x), spec).unwrap_or_default()
}

/// `x or 0` of a number column.
fn or_zero(v: &Py) -> Py {
    if v.truthy() { v.clone() } else { int(0) }
}

fn file_name(path: &str) -> String {
    fusion_config::path::PurePath::new(path).name().to_string()
}

// ------------------------------------------------------------------------------------- the command

pub fn voices(ctx: &Ctx, argv: &[String]) -> Done {
    let mut p = C::parser(
        "voices",
        "Browse the voices in the catalogue: listen, name, rename, merge, forget (terminal UI). Keys: p play · \
         s stop · n name · e rename · x unname/forget · f similar · a auto-name · space mark · / filter · q quit",
    );
    p.add(
        &["--list"],
        Opts::new()
            .kind(Kind::StoreTrue)
            .help("print the named voices instead of opening the UI"),
    );
    p.add(
        &["--regroup"],
        Opts::new().kind(Kind::StoreTrue).help(
            "dissolve the Unknown voices you haven't renamed and group every speaker again (e.g. after \
             changing group_sim)",
        ),
    );
    p.add(
        &["--seconds"],
        Opts::new()
            .typ(Type::Float)
            .default_value(Py::Float(12.0))
            .help("length of the samples you hear (default 12)"),
    );
    let ns = C::parse(&p, argv, ctx)?;
    let cfg = C::settings(ctx, &ns, &[])?;
    fix_path();
    let db = str_or_empty(cfg.get("db"));
    if db.is_empty() || !Path::new(&db).is_file() {
        return Err(Fail::System(format!(
            "no catalogue yet at {}: run Fusion on some recordings first",
            cfg.get("db").to_str()
        )));
    }
    let regroup = arg(&ns, "regroup").truthy();
    let json = arg(&ns, "json").truthy();
    if regroup || cfg.get("group_voices").truthy() {
        let st = C::open_store(&cfg, true)?;
        let got = st.group_speakers(None, number(cfg.get("group_sim")), 8.0, regroup);
        let _ = st.close();
        let got = got?;
        let (linked, new) = (
            number(get(&got, "linked")) as i64,
            number(get(&got, "new")) as i64,
        );
        if (linked != 0 || new != 0) && !json {
            eprintln!(
                "grouped {} speakers: {linked} into known voices, {new} new Unknown",
                linked + new
            );
        }
    }
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if arg(&ns, "list").truthy() || json || regroup || !tty {
        let st = C::open_store(&cfg, true)?;
        let listed = st.voices().and_then(|rows| {
            Ok((
                rows,
                st.speakers(&Py::None, &Py::Bool(true), &Py::None)?.len(),
            ))
        });
        let _ = st.close();
        let (rows, unnamed) = listed?;
        let mut lines = Vec::new();
        for r in &rows {
            lines.push(format!(
                "{} {} speakers  {} files  {} min{}",
                pf(get(r, "name"), "24s")?,
                pf(get(r, "speakers"), "4d")?,
                pf(get(r, "files"), "4d")?,
                pf(get(r, "minutes"), "7.1f")?,
                if get(r, "auto").truthy() {
                    "  (auto: rename to name it)"
                } else {
                    ""
                }
            ));
        }
        let listing = if lines.is_empty() {
            "no voices yet".to_string()
        } else {
            lines.join("\n")
        };
        C::out(
            &ns,
            &Py::Dict(d(vec![
                ("voices", Py::List(rows.into_iter().map(Py::Dict).collect())),
                ("unnamed_speakers", int(unnamed as i64)),
            ])),
            &format!("{listing}\n({unnamed} unnamed speakers)"),
        );
        return Ok(0);
    }
    let seconds = number(arg(&ns, "seconds"));
    let st = C::open_store(&cfg, true)?;
    let mut app = Voices::open(
        st,
        &db,
        seconds,
        &str_or_empty(cfg.get("ffmpeg_path")),
        ctx.env.clone(),
    )?;
    let ran = run(&mut app);
    app.close();
    ran
}

// ------------------------------------------------------------------------------------- the screen's state

/// Which side has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Voices,
    Speakers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Information,
    Warning,
    Error,
}

pub struct Notice {
    pub text: String,
    pub severity: Severity,
    at: Instant,
}

/// What the answer to a question goes to.
#[derive(Clone, Debug, PartialEq)]
pub enum Then {
    Name(Vec<i64>),
    Rename(String),
    Filter,
    Forget(String),
    Unname(Vec<i64>),
    Auto(String, Vec<i64>),
}

/// A question an action asks before it acts (voices_tui.py's Prompt and Confirm screens).
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// A line of text: Enter answers it (stripped; empty is no answer), Esc cancels.
    Prompt {
        title: String,
        value: String,
        then: Then,
    },
    /// y answers yes; n or Esc, no.
    Confirm { question: String, then: Then },
}

/// The answer to an Ask.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Text(Option<String>),
    Yes(bool),
}

/// A sample being cut for the play keys (only the latest one plays, as the original's exclusive worker).
struct Cutting {
    rx: Receiver<R<f64>>,
    wav: PathBuf,
    title: String,
    index: usize,
    of: usize,
}

/// The screen: VoicesApp's state and actions.
pub struct Voices {
    st: Arc<Store>,
    pub db_path: String,
    seconds: f64,
    ffmpeg_setting: String,
    env: Env,
    /// UNNAMED, ALL, a voice's name, or "similar".
    pub view: String,
    similar_title: String,
    /// The voices (store.voices()).
    pub voices: Vec<Dict>,
    unnamed: usize,
    speakers_n: usize,
    /// The speakers shown on the right, in order.
    pub rows: Vec<Dict>,
    pub marked: BTreeSet<i64>,
    pub path_filter: String,
    cents: HashMap<i64, Vec<f32>>,
    voice_cents: Vec<(String, Vec<f32>)>,
    first_load: bool,
    samples: Vec<(Dict, Vec<L::Turn>)>,
    sample_i: i64,
    sample_key: String,
    pub voice_cursor: usize,
    pub speaker_cursor: usize,
    pub focus: Focus,
    pub sub_title: String,
    pub detail: String,
    pub notices: Vec<Notice>,
    player: Player,
    tmp: TempDir,
    cutting: Option<Cutting>,
}

impl Voices {
    /// `on_mount`: the catalogue opened and the screen filled, on the first Unknown voice (the ones
    /// waiting for a name), else the first voice.
    pub fn open(
        st: Arc<Store>,
        db_path: &str,
        seconds: f64,
        ffmpeg_setting: &str,
        env: Env,
    ) -> R<Voices> {
        let mut v = Voices {
            st,
            db_path: db_path.into(),
            seconds,
            ffmpeg_setting: ffmpeg_setting.into(),
            env,
            view: UNNAMED.into(),
            similar_title: String::new(),
            voices: Vec::new(),
            unnamed: 0,
            speakers_n: 0,
            rows: Vec::new(),
            marked: BTreeSet::new(),
            path_filter: String::new(),
            cents: HashMap::new(),
            voice_cents: Vec::new(),
            first_load: true,
            samples: Vec::new(),
            sample_i: -1,
            sample_key: String::new(),
            voice_cursor: 0,
            speaker_cursor: 0,
            focus: Focus::Voices,
            sub_title: db_path.into(),
            detail: String::new(),
            notices: Vec::new(),
            player: Player::new(),
            tmp: TempDir::new("pytts_voices_")?,
            cutting: None,
        };
        v.reload(true)?;
        Ok(v)
    }

    /// `on_unmount`: the sound stopped, the catalogue closed (the samples' folder goes with `tmp`).
    pub fn close(&mut self) {
        self.player.stop();
        let _ = self.st.close();
    }

    pub fn notify(&mut self, text: &str, severity: Severity) {
        self.notices.push(Notice {
            text: text.into(),
            severity,
            at: Instant::now(),
        });
    }

    /// The notices still showing.
    pub fn expire_notices(&mut self) {
        self.notices.retain(|n| n.at.elapsed() < NOTICE_FOR);
    }

    /// The left side's rows: their keys.
    pub fn keys(&self) -> Vec<String> {
        let mut k = vec![UNNAMED.to_string(), ALL.to_string()];
        k.extend(self.voices.iter().map(|v| get(v, "name").to_str()));
        k
    }

    fn voice_cent(&self, name: &str) -> Option<&Vec<f32>> {
        self.voice_cents
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, c)| c)
    }

    /// `reload(keep_voice)`: voiceprints, voices and the left side read again; the view kept when it
    /// still exists.
    pub fn reload(&mut self, keep_voice: bool) -> R<()> {
        let (rows, mat) = self.st.centroids()?;
        self.speakers_n = rows.len();
        self.unnamed = rows
            .iter()
            .filter(|r| matches!(get(r, "voice"), Py::None))
            .count();
        self.cents = rows.iter().map(id_of).zip(mat).collect();
        let voices = self.st.voices()?;
        self.voice_cents.clear();
        for v in &voices {
            if let Some(full) = self.st.voice(get(v, "name"))?
                && !matches!(get(&full, "centroid"), Py::None)
            {
                let c = V::vec(get(&full, "centroid"))?;
                self.voice_cents
                    .push((get(v, "name").to_str(), V::unit32(&c)));
            }
        }
        self.voices = voices;
        let fixed = [UNNAMED, ALL, SIMILAR];
        if self.first_load {
            self.first_load = false;
            let auto = self.voices.iter().find(|v| get(v, "auto").truthy());
            self.view = match auto.or(self.voices.first()) {
                Some(v) => get(v, "name").to_str(),
                None => UNNAMED.into(),
            };
        } else if keep_voice
            && !fixed.contains(&self.view.as_str())
            && self.voice_cent(&self.view).is_none()
        {
            self.view = UNNAMED.into();
        }
        match self.keys().iter().position(|k| *k == self.view) {
            Some(i) => self.voice_cursor = i,
            None => {
                // (a list of similar speakers: the left side's cursor goes back to its first row)
                self.voice_cursor = 0;
                self.view = UNNAMED.into();
            }
        }
        self.show_speakers(None)
    }

    /// `show_speakers(similar)`: the right side for the view (or these similar speakers), the path
    /// filter applied; the cursor on its first row.
    pub fn show_speakers(&mut self, similar: Option<Vec<Dict>>) -> R<()> {
        let is_similar = similar.is_some();
        let mut rows = match similar {
            Some(r) => r,
            None => match self.view.as_str() {
                UNNAMED => self.st.speakers(&Py::None, &Py::Bool(true), &Py::None)?,
                ALL => self.st.speakers(&Py::None, &Py::Bool(false), &Py::None)?,
                v => self.st.speakers(&Py::None, &Py::Bool(false), &s(v))?,
            },
        };
        if !self.path_filter.is_empty() {
            let f = pycompat::lower(&self.path_filter);
            rows.retain(|r| pycompat::lower(&get(r, "path").to_str()).contains(&f));
        }
        let what = if is_similar {
            self.similar_title.clone()
        } else {
            match self.view.as_str() {
                UNNAMED => "unnamed speakers".to_string(),
                ALL => "all speakers".to_string(),
                v => format!("voice {}", repr(v)),
            }
        };
        self.sub_title = format!(
            "{what} · {} shown{}",
            rows.len(),
            if self.path_filter.is_empty() {
                String::new()
            } else {
                format!(" · filter {}", repr(&self.path_filter))
            }
        );
        self.rows = rows;
        self.speaker_cursor = 0;
        self.show_detail()
    }

    /// The best-matching voice for a voiceprint: (name, similarity), the first of equals.
    fn best_voice(&self, c: &[f32]) -> Option<(&str, f64)> {
        let mut best: Option<(&str, f64)> = None;
        for (n, v) in &self.voice_cents {
            let Ok(sim) = V::dot32(v, c) else { continue };
            let sim = f64::from(sim);
            if best.is_none_or(|(_, b)| sim > b) {
                best = Some((n.as_str(), sim));
            }
        }
        best
    }

    /// `match_text(r)`: the Match column: its similarity to the voice shown, or the voice it sounds like.
    pub fn match_text(&self, r: &Dict) -> String {
        if let Some(sim) = r.get_str("similarity") {
            return pf(sim, ".2f").unwrap_or_default();
        }
        let Some(c) = self.cents.get(&id_of(r)) else {
            return String::new();
        };
        if self.voice_cents.is_empty() {
            return String::new();
        }
        if self.view != UNNAMED
            && self.view != ALL
            && let Some(v) = self.voice_cent(&self.view)
        {
            return V::dot32(v, c).map_or(String::new(), |sim| fmt(f64::from(sim), ".2f"));
        }
        if get(r, "voice").truthy() {
            return String::new();
        }
        match self.best_voice(c) {
            Some((name, sim)) if sim >= SUGGEST_SIM => format!("{name}? {}", fmt(sim, ".2f")),
            _ => String::new(),
        }
    }

    /// `suggestion(r)`: the voice a speaker sounds like, when it's close enough.
    pub fn suggestion(&self, r: &Dict) -> String {
        let Some(c) = self.cents.get(&id_of(r)) else {
            return String::new();
        };
        match self.best_voice(c) {
            Some((name, sim)) if sim >= SUGGEST_SIM => name.to_string(),
            _ => String::new(),
        }
    }

    pub fn current_speaker(&self) -> Option<&Dict> {
        self.rows.get(self.speaker_cursor)
    }

    /// The voice under the left side's cursor (None on "(unnamed)" and "(all speakers)").
    pub fn current_voice(&self) -> Option<String> {
        let key = self.keys().get(self.voice_cursor).cloned()?;
        (key != UNNAMED && key != ALL).then_some(key)
    }

    /// The speakers an action works on: the marked ones, else the highlighted one.
    pub fn targets(&self) -> Vec<i64> {
        if !self.marked.is_empty() {
            return self.marked.iter().copied().collect();
        }
        self.current_speaker().map(id_of).into_iter().collect()
    }

    /// `show_detail()`: the highlighted speaker and its first lines.
    pub fn show_detail(&mut self) -> R<()> {
        let Some(r) = self.current_speaker() else {
            self.detail = format!(
                "no speakers here{}",
                if self.view != UNNAMED {
                    ""
                } else {
                    " (every speaker is named)"
                }
            );
            return Ok(());
        };
        let Some(sp) = self.st.speaker_by_id(get(r, "id"))? else {
            self.detail = String::new();
            return Ok(());
        };
        let segs: Vec<Dict> = self
            .st
            .segments(get(&sp, "media_id"))?
            .into_iter()
            .filter(|seg| get(seg, "speaker") == get(&sp, "label"))
            .take(4)
            .collect();
        let voice = get(&sp, "voice");
        let mut lines = vec![format!(
            "#{} {}{} · {} min · {} turns · {}",
            get(&sp, "id").to_str(),
            get(&sp, "label").to_str(),
            if voice.truthy() {
                format!(" · {}", voice.to_str())
            } else {
                String::new()
            },
            fmt(number(get(&sp, "seconds")) / 60.0, ".1f"),
            or_zero(get(&sp, "turns")).to_str(),
            get(&sp, "path").to_str()
        )];
        for seg in &segs {
            let line: String = get(seg, "text").to_str().chars().take(110).collect();
            lines.push(format!(
                "  [{}] {line}",
                fusion_reads::text::hms(fusion_reads::py::number(get(seg, "t0")), false)
            ));
        }
        if !self.marked.is_empty() {
            lines.push(format!("  {} marked", self.marked.len()));
        }
        self.detail = lines.join("\n");
        Ok(())
    }

    /// The left side's cursor moved (RowHighlighted): its voice shown.
    pub fn move_voices(&mut self, to: usize) -> R<()> {
        let keys = self.keys();
        let to = to.min(keys.len().saturating_sub(1));
        self.voice_cursor = to;
        if keys[to] != self.view {
            self.view = keys[to].clone();
            self.show_speakers(None)?;
        }
        Ok(())
    }

    /// The right side's cursor moved: its speaker's lines shown.
    pub fn move_speakers(&mut self, to: usize) -> R<()> {
        self.speaker_cursor = to.min(self.rows.len().saturating_sub(1));
        self.show_detail()
    }

    /// The left side's rows as shown: (Voice, Spk, Files, Min) and whether it's an Unknown voice.
    pub fn voice_table(&self) -> Vec<([String; 4], bool)> {
        let mut out = vec![
            (
                [
                    "(unnamed)".into(),
                    self.unnamed.to_string(),
                    String::new(),
                    String::new(),
                ],
                false,
            ),
            (
                [
                    "(all speakers)".into(),
                    self.speakers_n.to_string(),
                    String::new(),
                    String::new(),
                ],
                false,
            ),
        ];
        for v in &self.voices {
            out.push((
                [
                    get(v, "name").to_str(),
                    get(v, "speakers").to_str(),
                    get(v, "files").to_str(),
                    fmt(number(get(v, "minutes")), ".1f"),
                ],
                get(v, "auto").truthy(),
            ));
        }
        out
    }

    /// The right side's rows as shown: mark, #, Spk, Min, Turns, Voice, Match, File.
    pub fn speaker_table(&self) -> Vec<[String; 8]> {
        self.rows
            .iter()
            .map(|r| {
                let voice = get(r, "voice");
                [
                    if self.marked.contains(&id_of(r)) {
                        "●"
                    } else {
                        ""
                    }
                    .to_string(),
                    get(r, "id").to_str(),
                    get(r, "label").to_str(),
                    fmt(number(get(r, "seconds")) / 60.0, ".1f"),
                    or_zero(get(r, "turns")).to_str(),
                    if voice.truthy() {
                        voice.to_str()
                    } else {
                        String::new()
                    },
                    self.match_text(r),
                    file_name(&get(r, "path").to_str()),
                ]
            })
            .collect()
    }

    // --------------------------------------------------------------------------------- actions

    /// The voice (left side focused) or speaker (right side) the play keys act on.
    pub fn play_target(&self) -> Option<String> {
        if self.focus == Focus::Voices
            && let Some(v) = self.current_voice()
        {
            return Some(v);
        }
        self.current_speaker().map(|r| id_of(r).to_string())
    }

    /// `step_sample(step)`: a sample of the target, the first when the target is new, else `step` along
    /// (cut while the screen goes on; it plays when it's ready, unless another was asked for since).
    pub fn step_sample(&mut self, step: i64) {
        let Some(target) = self.play_target() else {
            self.notify("nothing to play here", Severity::Warning);
            return;
        };
        if let Err(e) = self.cut(&target, step) {
            self.notify(&format!("can't play: {}", e.message), Severity::Error);
        }
    }

    fn cut(&mut self, target: &str, step: i64) -> R<()> {
        if target != self.sample_key || self.samples.is_empty() {
            self.samples = L::plan(&L::sources(&self.st, target)?, self.seconds);
            self.sample_key = target.into();
            self.sample_i = if step >= 0 { -1 } else { 1 };
        }
        if self.samples.is_empty() {
            return Err(PyError::new("LookupError", "no speech stored for it"));
        }
        let n = self.samples.len();
        self.sample_i = (self.sample_i + if step == 0 { 1 } else { step }).rem_euclid(n as i64);
        let index = self.sample_i as usize;
        let (speaker, turns) = self.samples[index].clone();
        let wav = self
            .tmp
            .0
            .join(format!("sample_{}_{index}.wav", id_of(&speaker)));
        let ffmpeg = need_ffmpeg(&self.ffmpeg_setting)?;
        let media = get(&speaker, "path").to_str();
        let (tx, rx) = mpsc::channel();
        let (out, seconds) = (wav.clone(), self.seconds);
        std::thread::spawn(move || {
            let _ = tx.send(L::make_sample(&ffmpeg, &media, &turns, &out, seconds, true));
        });
        self.cutting = Some(Cutting {
            rx,
            wav,
            title: L::title(&speaker),
            index,
            of: n,
        });
        Ok(())
    }

    /// Whether a sample is being cut.
    pub fn cutting(&self) -> bool {
        self.cutting.is_some()
    }

    /// A sample that's been cut is played.
    pub fn poll_cut(&mut self) {
        let Some(c) = &self.cutting else { return };
        let got = match c.rx.try_recv() {
            Ok(got) => got,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(PyError::new("RuntimeError", "the sample wasn't cut"))
            }
        };
        let Some(c) = self.cutting.take() else { return };
        let played = got.and_then(|secs| self.player.play(&c.wav, &self.env).map(|()| secs));
        match played {
            Ok(secs) => self.notify(
                &format!(
                    "▶ {} · sample {}/{} ({}s) · p or ] next · [ previous · s stop",
                    c.title,
                    c.index + 1,
                    c.of,
                    fmt(secs, ".0f")
                ),
                Severity::Information,
            ),
            Err(e) => self.notify(&format!("can't play: {}", e.message), Severity::Error),
        }
    }

    pub fn stop(&mut self) {
        self.player.stop();
    }

    /// space: the highlighted speaker marked (or not), the cursor one down.
    pub fn mark(&mut self) -> R<()> {
        let Some(id) = self.current_speaker().map(id_of) else {
            return Ok(());
        };
        if !self.marked.remove(&id) {
            self.marked.insert(id);
        }
        if self.speaker_cursor + 1 < self.rows.len() {
            self.speaker_cursor += 1;
        }
        self.show_detail()
    }

    /// n: a name for the targets, suggested from their voice or the voice they sound like.
    pub fn name(&mut self) -> Option<Ask> {
        let ids = self.targets();
        let Some(first_id) = ids.first().copied() else {
            self.notify(
                "highlight (or mark with space) the speakers to name",
                Severity::Warning,
            );
            return None;
        };
        let mut default = match self.rows.iter().find(|r| id_of(r) == first_id) {
            Some(first) if get(first, "voice").truthy() => get(first, "voice").to_str(),
            Some(first) => self.suggestion(first),
            None => String::new(),
        };
        if ![UNNAMED, ALL, SIMILAR].contains(&self.view.as_str()) && default.is_empty() {
            default = self.view.clone();
        }
        Some(Ask::Prompt {
            title: format!("Name for {} speaker{}:", ids.len(), plural(ids.len())),
            value: default,
            then: Then::Name(ids),
        })
    }

    /// e: a new name for the voice (an existing one merges the two).
    pub fn rename(&mut self) -> Option<Ask> {
        let voice = self.current_voice().or_else(|| {
            (![UNNAMED, ALL, SIMILAR].contains(&self.view.as_str())).then(|| self.view.clone())
        });
        let Some(voice) = voice else {
            self.notify(
                "pick a named voice on the left to rename",
                Severity::Warning,
            );
            return None;
        };
        Some(Ask::Prompt {
            title: format!("Rename {} to (an existing name merges them):", repr(&voice)),
            value: voice.clone(),
            then: Then::Rename(voice),
        })
    }

    /// x: forget the voice (left side), or unname the named targets (right side).
    pub fn remove(&mut self) -> R<Option<Ask>> {
        let voice = if self.focus == Focus::Voices {
            self.current_voice()
        } else {
            None
        };
        if let Some(voice) = voice {
            let n = self
                .st
                .speakers(&Py::None, &Py::Bool(false), &s(&voice))?
                .len();
            return Ok(Some(Ask::Confirm {
                question: format!(
                    "Forget the name {}? Its {n} speaker{} stay in the catalogue, unnamed.",
                    repr(&voice),
                    plural(n)
                ),
                then: Then::Forget(voice),
            }));
        }
        let ids: Vec<i64> = self
            .targets()
            .into_iter()
            .filter(|i| {
                self.rows
                    .iter()
                    .find(|r| id_of(r) == *i)
                    .is_some_and(|r| get(r, "voice").truthy())
            })
            .collect();
        if ids.is_empty() {
            self.notify("nothing named to unname here", Severity::Warning);
            return Ok(None);
        }
        Ok(Some(Ask::Confirm {
            question: format!("Unname {} speaker{}?", ids.len(), plural(ids.len())),
            then: Then::Unname(ids),
        }))
    }

    /// f: the speakers that sound like the highlighted voice (left side) or speaker, closest first.
    pub fn similar(&mut self) -> R<()> {
        let voice = if self.focus == Focus::Voices {
            self.current_voice()
        } else {
            None
        };
        let (q, exclude, title) = if let Some(v) = &voice {
            (
                self.voice_cent(v).cloned(),
                None,
                format!("sounds like {}", repr(v)),
            )
        } else if let Some(r) = self.current_speaker() {
            let id = id_of(r);
            (
                self.cents.get(&id).cloned(),
                Some(id),
                format!(
                    "sounds like #{id} {} · {}",
                    get(r, "label").to_str(),
                    file_name(&get(r, "path").to_str())
                ),
            )
        } else {
            return Ok(());
        };
        let Some(q) = q else {
            self.notify("no voiceprint to compare", Severity::Warning);
            return Ok(());
        };
        let q = V::unit32(&q);
        let (rows, _) = self.st.centroids()?;
        let mut hits: Vec<(f64, Dict)> = Vec::new();
        for mut row in rows {
            let id = id_of(&row);
            if Some(id) == exclude {
                continue;
            }
            let Some(sim) = self.cents.get(&id).and_then(|c| V::dot32(c, &q).ok()) else {
                continue;
            };
            let sim = f64::from(sim);
            if sim >= MATCH_SIM - 0.1 {
                row.insert(s("similarity"), Py::Float(sim));
                hits.push((sim, row));
            }
        }
        hits.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        hits.truncate(100);
        self.view = SIMILAR.into();
        self.similar_title = title;
        self.show_speakers(Some(hits.into_iter().map(|(_, r)| r).collect()))?;
        self.focus = Focus::Speakers;
        Ok(())
    }

    /// a: the unnamed speakers that sound like the voice, to be named after it.
    pub fn auto(&mut self) -> R<Option<Ask>> {
        let voice = self
            .current_voice()
            .or_else(|| self.voice_cent(&self.view).map(|_| self.view.clone()));
        let Some((voice, q)) = voice.and_then(|v| self.voice_cent(&v).cloned().map(|q| (v, q)))
        else {
            self.notify("pick a named voice on the left first", Severity::Warning);
            return Ok(None);
        };
        let rows = self.st.speakers(&Py::None, &Py::Bool(true), &Py::None)?;
        let ids: Vec<i64> = rows
            .iter()
            .map(id_of)
            .filter(|id| {
                self.cents
                    .get(id)
                    .and_then(|c| V::dot32(c, &q).ok())
                    .is_some_and(|sim| f64::from(sim) >= AUTO_SIM)
            })
            .collect();
        let at = pycompat::float_repr(AUTO_SIM);
        if ids.is_empty() {
            self.notify(
                &format!("no unnamed speaker sounds like {} (≥ {at})", repr(&voice)),
                Severity::Information,
            );
            return Ok(None);
        }
        Ok(Some(Ask::Confirm {
            question: format!(
                "Name {} unnamed speaker{} that sound like {} (≥ {at})?",
                ids.len(),
                plural(ids.len()),
                repr(&voice)
            ),
            then: Then::Auto(voice, ids),
        }))
    }

    /// /: which files to show.
    pub fn filter(&self) -> Ask {
        Ask::Prompt {
            title: "Show files whose path contains (empty = all):".into(),
            value: self.path_filter.clone(),
            then: Then::Filter,
        }
    }

    /// r: marks cleared, everything read again.
    pub fn reload_all(&mut self) -> R<()> {
        self.marked.clear();
        self.reload(true)?;
        self.notify("reloaded", Severity::Information);
        Ok(())
    }

    /// An answer acted on.
    pub fn answer(&mut self, then: Then, answer: Answer) -> R<()> {
        match (then, answer) {
            (Then::Name(ids), Answer::Text(Some(name))) => {
                self.st.name_speakers(&name, &ids)?;
                self.marked.clear();
                self.notify(
                    &format!(
                        "named {} speaker{} {}",
                        ids.len(),
                        plural(ids.len()),
                        repr(&name)
                    ),
                    Severity::Information,
                );
                self.reload(true)
            }
            (Then::Rename(voice), Answer::Text(Some(new))) if new != voice => {
                let how = self.st.rename_voice(&voice, &new)?;
                self.view = new.clone();
                self.notify(
                    &format!("{how} {} → {}", repr(&voice), repr(&new)),
                    Severity::Information,
                );
                self.reload(true)
            }
            (Then::Filter, Answer::Text(t)) => {
                self.path_filter = t.unwrap_or_default();
                self.show_speakers(None)
            }
            (Then::Forget(voice), Answer::Yes(true)) => {
                self.st.delete_voice(&voice)?;
                self.view = UNNAMED.into();
                self.notify(&format!("forgot {}", repr(&voice)), Severity::Information);
                self.reload(true)
            }
            (Then::Unname(ids), Answer::Yes(true)) => {
                self.st.unname_speakers(&ids)?;
                self.marked.clear();
                self.notify(&format!("unnamed {}", ids.len()), Severity::Information);
                self.reload(true)
            }
            (Then::Auto(voice, ids), Answer::Yes(true)) => {
                self.st.name_speakers(&voice, &ids)?;
                self.notify(
                    &format!("named {} more {}", ids.len(), repr(&voice)),
                    Severity::Information,
                );
                self.reload(true)
            }
            _ => Ok(()),
        }
    }
}

// ------------------------------------------------------------------------------------- the terminal

/// The question on screen, with its text field.
struct Dialog {
    ask: Ask,
    input: Input,
}

impl Dialog {
    fn new(ask: Ask) -> Dialog {
        let input = match &ask {
            Ask::Prompt { value, .. } => Input::new(value.clone()),
            Ask::Confirm { .. } => Input::default(),
        };
        Dialog { ask, input }
    }

    /// A key on the dialog: Some(answer) when it's answered.
    fn key(&mut self, ev: &Event, key: &KeyEvent) -> Option<Answer> {
        match &self.ask {
            Ask::Prompt { .. } => match key.code {
                KeyCode::Esc => Some(Answer::Text(None)),
                KeyCode::Enter => {
                    let t = pycompat::strip(self.input.value()).to_string();
                    Some(Answer::Text((!t.is_empty()).then_some(t)))
                }
                _ => {
                    self.input.handle_event(ev);
                    None
                }
            },
            Ask::Confirm { .. } => match key.code {
                KeyCode::Char('y') => Some(Answer::Yes(true)),
                KeyCode::Char('n') | KeyCode::Esc => Some(Answer::Yes(false)),
                _ => None,
            },
        }
    }

    fn then(&self) -> Then {
        match &self.ask {
            Ask::Prompt { then, .. } | Ask::Confirm { then, .. } => then.clone(),
        }
    }
}

/// The terminal's side of the screen: the tables' scroll positions and the open question.
struct Ui {
    voices: TableState,
    speakers: TableState,
    dialog: Option<Dialog>,
}

const KEYS: [(&str, &str); 13] = [
    ("p", "Play/next"),
    ("]", "Next"),
    ("[", "Prev"),
    ("s", "Stop"),
    ("n", "Name"),
    ("e", "Rename"),
    ("x", "Unname/Forget"),
    ("f", "Similar"),
    ("a", "Auto-name"),
    ("space", "Mark"),
    ("/", "Filter"),
    ("r", "Reload"),
    ("q", "Quit"),
];

const ACCENT: Color = Color::Rgb(0xff, 0xa6, 0x2b);
const PRIMARY: Color = Color::Rgb(0x01, 0x78, 0xd4);
const STRIPE: Color = Color::Rgb(0x26, 0x26, 0x2e);

fn io_error(e: std::io::Error) -> Fail {
    Fail::Error(PyError::new("OSError", e.to_string()))
}

/// The screen in the terminal until q.
fn run(app: &mut Voices) -> Done {
    let mut terminal = ratatui::try_init().map_err(io_error)?;
    let mut ui = Ui {
        voices: TableState::new(),
        speakers: TableState::new(),
        dialog: None,
    };
    let done = (|| -> Done {
        loop {
            app.poll_cut();
            app.expire_notices();
            terminal.draw(|f| draw(f, app, &mut ui)).map_err(io_error)?;
            let wait = if app.cutting() { 30 } else { 200 };
            if !event::poll(Duration::from_millis(wait)).map_err(io_error)? {
                continue;
            }
            let ev = event::read().map_err(io_error)?;
            let Event::Key(key) = ev else { continue };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if let Some(dialog) = ui.dialog.as_mut() {
                if let Some(answer) = dialog.key(&ev, &key) {
                    let then = dialog.then();
                    ui.dialog = None;
                    if let Err(e) = app.answer(then, answer) {
                        app.notify(&format!("{}: {}", e.kind, e.message), Severity::Error);
                    }
                }
                continue;
            }
            if quits(&key) {
                return Ok(0);
            }
            if let Err(e) = on_key(app, &mut ui, &key) {
                app.notify(&format!("{}: {}", e.kind, e.message), Severity::Error);
            }
        }
    })();
    ratatui::restore();
    done
}

fn quits(key: &KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    matches!(key.code, KeyCode::Char('q')) && !ctrl
        || ctrl && matches!(key.code, KeyCode::Char('c' | 'q'))
}

/// A key on the screen: its action.
fn on_key(app: &mut Voices, ui: &mut Ui, key: &KeyEvent) -> R<()> {
    let page = 10;
    let mut ask = None;
    match key.code {
        KeyCode::Char('p' | ']') => app.step_sample(1),
        KeyCode::Char('[') => app.step_sample(-1),
        KeyCode::Char('s') => app.stop(),
        KeyCode::Char('n') => ask = app.name(),
        KeyCode::Char('e') => ask = app.rename(),
        KeyCode::Char('x') => ask = app.remove()?,
        KeyCode::Char('f') => app.similar()?,
        KeyCode::Char('a') => ask = app.auto()?,
        KeyCode::Char(' ') => app.mark()?,
        KeyCode::Char('/') => ask = Some(app.filter()),
        KeyCode::Char('r') => app.reload_all()?,
        KeyCode::Tab | KeyCode::BackTab => {
            app.focus = match app.focus {
                Focus::Voices => Focus::Speakers,
                Focus::Speakers => Focus::Voices,
            };
        }
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::PageUp
        | KeyCode::PageDown
        | KeyCode::Home
        | KeyCode::End => {
            let (at, n) = match app.focus {
                Focus::Voices => (app.voice_cursor, app.keys().len()),
                Focus::Speakers => (app.speaker_cursor, app.rows.len()),
            };
            let last = n.saturating_sub(1);
            let to = match key.code {
                KeyCode::Up => at.saturating_sub(1),
                KeyCode::Down => (at + 1).min(last),
                KeyCode::PageUp => at.saturating_sub(page),
                KeyCode::PageDown => (at + page).min(last),
                KeyCode::Home => 0,
                _ => last,
            };
            match app.focus {
                Focus::Voices => app.move_voices(to)?,
                Focus::Speakers => app.move_speakers(to)?,
            }
        }
        _ => {}
    }
    if let Some(a) = ask {
        ui.dialog = Some(Dialog::new(a));
    }
    Ok(())
}

/// `text` cut into lines of at most `width` characters at spaces.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let needed = if line.is_empty() { 0 } else { 1 } + word.chars().count();
        if !line.is_empty() && line.chars().count() + needed > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    lines.push(line);
    lines
}

fn draw(f: &mut Frame, app: &Voices, ui: &mut Ui) {
    let [head, body, detail, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(8),
        Constraint::Length(1),
    ])
    .areas(f.area());
    let title = Line::from(vec![
        Span::raw("⭘ "),
        Span::styled("fusion voices", Style::new().add_modifier(Modifier::BOLD)),
        Span::raw(" — "),
        Span::styled(
            app.sub_title.as_str(),
            Style::new().add_modifier(Modifier::DIM),
        ),
    ]);
    f.render_widget(
        Paragraph::new(title.centered()).style(Style::new().bg(PRIMARY).fg(Color::White)),
        head,
    );
    let [left, right] =
        Layout::horizontal([Constraint::Length(42), Constraint::Fill(1)]).areas(body);
    draw_voices(f, app, ui, left);
    draw_speakers(f, app, ui, right);
    let block = Block::new()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(ACCENT))
        .padding(Padding::horizontal(1));
    f.render_widget(Paragraph::new(app.detail.as_str()).block(block), detail);
    let mut keys = Vec::new();
    for (k, what) in KEYS {
        keys.push(Span::styled(
            format!(" {k} "),
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
        keys.push(Span::raw(format!("{what} ")));
    }
    f.render_widget(Paragraph::new(Line::from(keys)), foot);
    draw_notices(
        f,
        app,
        Rect::new(body.x, body.y, body.width, body.height + detail.height),
    );
    if let Some(dialog) = &ui.dialog {
        draw_dialog(f, dialog, f.area());
    }
}

fn cursor_style(focused: bool) -> Style {
    if focused {
        Style::new()
            .bg(PRIMARY)
            .fg(Color::White)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().bg(Color::DarkGray)
    }
}

fn width_of(cells: impl Iterator<Item = usize>, header: &str) -> u16 {
    u16::try_from(cells.chain([header.chars().count()]).max().unwrap_or(1)).unwrap_or(u16::MAX)
}

fn draw_voices(f: &mut Frame, app: &Voices, ui: &mut Ui, area: Rect) {
    let rows = app.voice_table();
    let w = |i: usize, h: &str| width_of(rows.iter().map(|(c, _)| c[i].chars().count()), h);
    let widths = [
        Constraint::Length(w(0, "Voice")),
        Constraint::Length(w(1, "Spk")),
        Constraint::Length(w(2, "Files")),
        Constraint::Length(w(3, "Min")),
    ];
    let lines: Vec<Row> = rows
        .iter()
        .enumerate()
        .map(|(i, (cells, auto))| {
            let name = if *auto {
                Span::styled(
                    cells[0].clone(),
                    Style::new().add_modifier(Modifier::DIM | Modifier::ITALIC),
                )
            } else {
                Span::raw(cells[0].clone())
            };
            let row = Row::new(vec![
                Line::from(name),
                Line::from(cells[1].clone()),
                Line::from(cells[2].clone()),
                Line::from(cells[3].clone()),
            ]);
            if i % 2 == 1 {
                row.style(Style::new().bg(STRIPE))
            } else {
                row
            }
        })
        .collect();
    let table = Table::new(lines, widths)
        .header(
            Row::new(["Voice", "Spk", "Files", "Min"])
                .style(Style::new().add_modifier(Modifier::BOLD)),
        )
        .column_spacing(2)
        .block(
            Block::new()
                .borders(Borders::RIGHT)
                .border_style(Style::new().fg(ACCENT))
                .padding(Padding::left(1)),
        )
        .row_highlight_style(cursor_style(app.focus == Focus::Voices));
    ui.voices.select(Some(app.voice_cursor));
    f.render_stateful_widget(table, area, &mut ui.voices);
}

fn draw_speakers(f: &mut Frame, app: &Voices, ui: &mut Ui, area: Rect) {
    let rows = app.speaker_table();
    let heads = ["", "#", "Spk", "Min", "Turns", "Voice", "Match", "File"];
    let mut widths: Vec<Constraint> = (0..7)
        .map(|i| {
            Constraint::Length(width_of(
                rows.iter().map(|c| c[i].chars().count()),
                heads[i],
            ))
        })
        .collect();
    widths.push(Constraint::Fill(1));
    let lines: Vec<Row> = rows
        .into_iter()
        .enumerate()
        .map(|(i, cells)| {
            let row = Row::new(cells);
            if i % 2 == 1 {
                row.style(Style::new().bg(STRIPE))
            } else {
                row
            }
        })
        .collect();
    let table = Table::new(lines, widths)
        .header(Row::new(heads).style(Style::new().add_modifier(Modifier::BOLD)))
        .column_spacing(2)
        .block(Block::new().padding(Padding::left(1)))
        .row_highlight_style(cursor_style(app.focus == Focus::Speakers));
    ui.speakers
        .select((!app.rows.is_empty()).then_some(app.speaker_cursor));
    f.render_stateful_widget(table, area, &mut ui.speakers);
}

/// The notices, newest at the bottom, in the lower right corner (Textual's toasts).
fn draw_notices(f: &mut Frame, app: &Voices, area: Rect) {
    let width = area.width.min(60);
    let mut bottom = area.bottom();
    for n in app.notices.iter().rev().take(4) {
        let lines = wrap(&n.text, usize::from(width.saturating_sub(4)));
        let height = u16::try_from(lines.len()).unwrap_or(1).saturating_add(2);
        if bottom < area.top() + height {
            break;
        }
        let at = Rect::new(
            area.right().saturating_sub(width),
            bottom - height,
            width,
            height,
        );
        let color = match n.severity {
            Severity::Information => Color::Green,
            Severity::Warning => Color::Yellow,
            Severity::Error => Color::Red,
        };
        f.render_widget(Clear, at);
        let block = Block::new()
            .borders(Borders::LEFT)
            .border_type(BorderType::Thick)
            .border_style(Style::new().fg(color))
            .padding(Padding::new(1, 1, 1, 1))
            .style(Style::new().bg(STRIPE));
        f.render_widget(
            Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>()).block(block),
            at,
        );
        bottom -= height;
    }
}

/// Prompt and Confirm: a box in the middle, its question, the text field (Prompt) and the keys.
fn draw_dialog(f: &mut Frame, dialog: &Dialog, area: Rect) {
    let width = area.width.min(72);
    let inner = usize::from(width.saturating_sub(6));
    let (question, hint) = match &dialog.ask {
        Ask::Prompt { title, .. } => (title.as_str(), "Enter to confirm · Esc to cancel"),
        Ask::Confirm { question, .. } => (question.as_str(), "y = yes · n / Esc = no"),
    };
    let lines = wrap(question, inner);
    let field = if matches!(dialog.ask, Ask::Prompt { .. }) {
        3
    } else {
        0
    };
    let text_h = u16::try_from(lines.len()).unwrap_or(1);
    let height = (text_h + field + 1 + 4).min(area.height);
    let at = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Clear, at);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(ACCENT))
        .padding(Padding::new(2, 2, 1, 1));
    let inside = block.inner(at);
    f.render_widget(block, at);
    let [q, input, h] = Layout::vertical([
        Constraint::Length(text_h),
        Constraint::Length(field),
        Constraint::Length(1),
    ])
    .areas(inside);
    f.render_widget(
        Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>()),
        q,
    );
    if field > 0 {
        let room = usize::from(input.width.saturating_sub(3));
        let scroll = dialog.input.visual_scroll(room);
        let shown = Paragraph::new(dialog.input.value())
            .scroll((0, u16::try_from(scroll).unwrap_or(0)))
            .block(Block::bordered().border_style(Style::new().fg(PRIMARY)));
        f.render_widget(shown, input);
        let x = dialog.input.visual_cursor().max(scroll) - scroll + 1;
        f.set_cursor_position((input.x + u16::try_from(x).unwrap_or(0), input.y + 1));
    }
    f.render_widget(
        Paragraph::new(Span::styled(hint, Style::new().add_modifier(Modifier::DIM))),
        h,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy of the fixture's catalogue (4 voices, 12 speakers with voiceprints, lines and turns).
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let dir = std::env::temp_dir()
                .join(format!("pytts_voices_test_{tag}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(&dir);
            let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixture/home/pytts.db");
            let _ = std::fs::copy(from, dir.join("pytts.db"));
            Scratch(dir)
        }

        fn db(&self) -> String {
            self.0.join("pytts.db").to_string_lossy().into_owned()
        }

        fn open(&self) -> Voices {
            let st = Arc::new(
                Store::new(&self.db())
                    .and_then(Store::open)
                    .unwrap_or_else(|e| panic!("{e:?}")),
            );
            // (a player that isn't there: nothing plays while testing)
            let mut env = Env::default();
            env.set("PYTTS_PLAYER", "/nonexistent/player");
            Voices::open(st, &self.db(), 12.0, "", env).unwrap_or_else(|e| panic!("{e:?}"))
        }

        /// (speaker id, its voice's name) for every speaker, as the catalogue has them now.
        fn named(&self) -> Vec<(i64, String)> {
            let st = Store::new(&self.db())
                .and_then(Store::open)
                .unwrap_or_else(|e| panic!("{e:?}"));
            let rows = st
                .speakers(&Py::None, &Py::Bool(false), &Py::None)
                .unwrap_or_else(|e| panic!("{e:?}"));
            let _ = st.close();
            let mut out: Vec<(i64, String)> = rows
                .iter()
                .map(|r| {
                    (
                        id_of(r),
                        if get(r, "voice").truthy() {
                            get(r, "voice").to_str()
                        } else {
                            String::new()
                        },
                    )
                })
                .collect();
            out.sort();
            out
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ok<T>(r: R<T>) -> T {
        r.unwrap_or_else(|e| panic!("{}: {}", e.kind, e.message))
    }

    #[test]
    fn it_opens_on_the_first_unknown_voice() {
        let c = Scratch::new("open");
        let mut v = c.open();
        assert_eq!(v.view, "Unknown 1");
        assert_eq!(v.keys()[v.voice_cursor], "Unknown 1");
        let table = v.voice_table();
        assert_eq!(table[0].0[0], "(unnamed)");
        assert_eq!(table[0].0[1], "0");
        assert_eq!(table[1].0[1], "12");
        // the Unknown voices come last (store.voices orders them so) and are shown apart
        assert_eq!(
            table.last().map(|r| (r.0[0].as_str(), r.1)),
            Some(("Unknown 1", true))
        );
        assert_eq!(v.sub_title, "voice 'Unknown 1' · 2 shown");
        let rows = v.speaker_table();
        assert_eq!(rows.len(), 2);
        // (in path order: 2023-11-11 Budget review.wav first)
        assert_eq!(rows[0][1], "12");
        assert_eq!(rows[0][5], "Unknown 1");
        assert_eq!(rows[0][7], "2023-11-11 Budget review.wav");
        // a voice shown: each speaker's similarity to it
        assert!(rows[0][6].parse::<f64>().is_ok(), "{:?}", rows[0]);
        assert!(
            v.detail
                .starts_with("#12 S2 · Unknown 1 · 0.9 min · 18 turns · "),
            "{}",
            v.detail
        );
        assert!(
            v.detail
                .lines()
                .nth(1)
                .is_some_and(|l| l.starts_with("  [")),
            "{}",
            v.detail
        );
        // the whole list, then a named voice
        ok(v.move_voices(1));
        assert_eq!((v.view.as_str(), v.rows.len()), (ALL, 12));
        assert_eq!(v.sub_title, "all speakers · 12 shown");
        ok(v.move_voices(2));
        assert_eq!(v.view, "Ali");
        ok(v.move_voices(0));
        assert_eq!(v.detail, "no speakers here (every speaker is named)");
        v.close();
    }

    #[test]
    fn naming_renaming_merging_and_forgetting() {
        let c = Scratch::new("names");
        let mut v = c.open();
        // n on a speaker: named, the screen read again (all speakers, in path order: 11, 12, 1, 2, 3, 4...)
        ok(v.move_voices(1));
        v.focus = Focus::Speakers;
        ok(v.move_speakers(4)); // #3 S3 (Sara)
        let Some(Ask::Prompt { title, value, then }) = v.name() else {
            panic!("no prompt")
        };
        assert_eq!(
            (title.as_str(), value.as_str()),
            ("Name for 1 speaker:", "Sara")
        );
        ok(v.answer(then, Answer::Text(Some("Zara".into()))));
        assert!(c.named().contains(&(3, "Zara".into())));
        assert_eq!(
            v.notices.last().map(|n| n.text.as_str()),
            Some("named 1 speaker 'Zara'")
        );
        // marked speakers are named together
        ok(v.move_speakers(0));
        ok(v.mark());
        ok(v.mark());
        assert_eq!(v.targets(), vec![11, 12]);
        assert_eq!(v.speaker_cursor, 2);
        assert!(v.detail.ends_with("  2 marked"), "{}", v.detail);
        let Some(Ask::Prompt { value, then, .. }) = v.name() else {
            panic!("no prompt")
        };
        assert_eq!(value, "Ali");
        ok(v.answer(then, Answer::Text(Some("Family".into()))));
        assert!(v.marked.is_empty());
        assert!(
            c.named().contains(&(11, "Family".into()))
                && c.named().contains(&(12, "Family".into()))
        );
        // e: renamed onto an existing name, the two merge
        let at = v.keys().iter().position(|k| k == "Zara").unwrap_or(0);
        v.focus = Focus::Voices;
        ok(v.move_voices(at));
        let Some(Ask::Prompt { title, value, then }) = v.rename() else {
            panic!("no prompt")
        };
        assert_eq!(title, "Rename 'Zara' to (an existing name merges them):");
        assert_eq!(value, "Zara");
        ok(v.answer(then, Answer::Text(Some("Family".into()))));
        assert_eq!(v.view, "Family");
        assert_eq!(
            v.notices.last().map(|n| n.text.as_str()),
            Some("merged 'Zara' → 'Family'")
        );
        assert!(c.named().contains(&(3, "Family".into())));
        // x on the left: the name forgotten, its speakers kept unnamed
        let Some(Ask::Confirm { question, then }) = ok(v.remove()) else {
            panic!("no question")
        };
        assert_eq!(
            question,
            "Forget the name 'Family'? Its 3 speakers stay in the catalogue, unnamed."
        );
        ok(v.answer(then.clone(), Answer::Yes(false)));
        assert!(c.named().contains(&(11, "Family".into())));
        ok(v.answer(then, Answer::Yes(true)));
        assert_eq!(v.view, UNNAMED);
        assert_eq!(v.rows.len(), 3);
        assert!(c.named().iter().filter(|(_, n)| n.is_empty()).count() == 3);
        // x on the right: unname the named ones among the targets
        ok(v.move_voices(1));
        v.focus = Focus::Speakers;
        ok(v.move_speakers(3)); // #2, Ali's
        let Some(Ask::Confirm { question, then }) = ok(v.remove()) else {
            panic!("no question")
        };
        assert_eq!(question, "Unname 1 speaker?");
        ok(v.answer(then, Answer::Yes(true)));
        assert!(c.named().contains(&(2, String::new())));
        // with nothing named among the targets, nothing to ask
        ok(v.move_voices(0));
        v.focus = Focus::Speakers;
        assert!(ok(v.remove()).is_none());
        assert_eq!(
            v.notices.last().map(|n| n.text.as_str()),
            Some("nothing named to unname here")
        );
        v.close();
    }

    #[test]
    fn similar_speakers_auto_naming_and_the_filter() {
        let c = Scratch::new("similar");
        let mut v = c.open();
        // f on a voice: its speakers first, closest first
        let at = v.keys().iter().position(|k| k == "Ali").unwrap_or(0);
        ok(v.move_voices(at));
        ok(v.similar());
        assert_eq!(v.view, "similar");
        assert_eq!(v.focus, Focus::Speakers);
        assert!(
            v.sub_title.starts_with("sounds like 'Ali' · "),
            "{}",
            v.sub_title
        );
        let sims: Vec<f64> = v
            .speaker_table()
            .iter()
            .map(|r| r[6].parse().unwrap_or(-1.0))
            .collect();
        assert!(
            !sims.is_empty() && sims.windows(2).all(|w| w[0] >= w[1]),
            "{sims:?}"
        );
        assert!(sims.iter().all(|s| *s >= 0.35));
        // a: the unnamed speakers that sound like a voice
        ok(c_unname(&c, &[4, 7]));
        ok(v.reload(true));
        let at = v.keys().iter().position(|k| k == "Ali").unwrap_or(0);
        v.focus = Focus::Voices;
        ok(v.move_voices(at));
        match ok(v.auto()) {
            Some(Ask::Confirm {
                question,
                then: Then::Auto(voice, ids),
            }) => {
                assert_eq!(voice, "Ali");
                assert!(
                    question.starts_with("Name ")
                        && question.ends_with(" that sound like 'Ali' (≥ 0.65)?")
                );
                assert!(ids.iter().all(|i| [4, 7].contains(i)));
                ok(v.answer(Then::Auto(voice, ids.clone()), Answer::Yes(true)));
                for i in ids {
                    assert!(c.named().contains(&(i, "Ali".into())));
                }
            }
            Some(other) => panic!("{other:?}"),
            None => assert!(
                v.notices
                    .last()
                    .is_some_and(|n| n.text.starts_with("no unnamed speaker"))
            ),
        }
        // /: only the files whose path has the text
        ok(v.move_voices(1));
        let Ask::Prompt { then, .. } = v.filter() else {
            panic!("no prompt")
        };
        ok(v.answer(then, Answer::Text(Some("BUDGET".into()))));
        assert_eq!(v.rows.len(), 4);
        assert_eq!(v.sub_title, "all speakers · 4 shown · filter 'BUDGET'");
        let Ask::Prompt { then, .. } = v.filter() else {
            panic!("no prompt")
        };
        ok(v.answer(then, Answer::Text(None)));
        assert_eq!(v.rows.len(), 12);
        v.close();
    }

    fn c_unname(c: &Scratch, ids: &[i64]) -> R<()> {
        let st = Store::new(&c.db())?.open()?;
        st.unname_speakers(ids)?;
        st.close()
    }

    #[test]
    fn playing_what_cant_be_cut_says_why() {
        let c = Scratch::new("play");
        let mut v = c.open();
        // (the fixture's recordings aren't on this machine: no audio can be cut from them)
        v.step_sample(1);
        let until = Instant::now() + Duration::from_secs(20);
        while v.cutting() && Instant::now() < until {
            v.poll_cut();
            std::thread::sleep(Duration::from_millis(20));
        }
        let last = v.notices.last().map(|n| (n.text.clone(), n.severity));
        assert!(
            last.as_ref()
                .is_some_and(|(t, s)| t.starts_with("can't play: ") && *s == Severity::Error),
            "{last:?}"
        );
        // nothing highlighted: nothing to play
        ok(v.move_voices(0));
        v.focus = Focus::Speakers;
        v.step_sample(1);
        assert_eq!(
            v.notices.last().map(|n| n.text.as_str()),
            Some("nothing to play here")
        );
        v.close();
    }

    #[test]
    fn the_screen_draws_what_it_holds() {
        let c = Scratch::new("draw");
        let mut v = c.open();
        v.notify("reloaded", Severity::Information);
        let mut ui = Ui {
            voices: TableState::new(),
            speakers: TableState::new(),
            dialog: Some(Dialog::new(v.filter())),
        };
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40))
            .unwrap_or_else(|e| panic!("{e}"));
        let drawn = term.draw(|f| draw(f, &v, &mut ui));
        assert!(drawn.is_ok());
        let screen: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        for want in [
            "fusion voices",
            "voice 'Unknown 1' · 2 shown",
            "(unnamed)",
            "(all speakers)",
            "Hina",
            "Voice",
            "Match",
            "Budget review",
            "Play/next",
            "Unname/Forget",
            "Show files whose path contains (empty = all):",
            "Enter to confirm · Esc to cancel",
            "reloaded",
        ] {
            assert!(screen.contains(want), "{want} isn't on the screen");
        }
        v.close();
    }

    #[test]
    fn dialogs_answer_as_the_original_s() {
        let key = |c: KeyCode| KeyEvent::new(c, KeyModifiers::NONE);
        let ev = |c: KeyCode| Event::Key(key(c));
        let mut d = Dialog::new(Ask::Prompt {
            title: "t".into(),
            value: "  Ali ".into(),
            then: Then::Filter,
        });
        assert_eq!(
            d.key(&ev(KeyCode::Enter), &key(KeyCode::Enter)),
            Some(Answer::Text(Some("Ali".into())))
        );
        let mut d = Dialog::new(Ask::Prompt {
            title: "t".into(),
            value: "x".into(),
            then: Then::Filter,
        });
        assert_eq!(
            d.key(&ev(KeyCode::Backspace), &key(KeyCode::Backspace)),
            None
        );
        assert_eq!(
            d.key(&ev(KeyCode::Enter), &key(KeyCode::Enter)),
            Some(Answer::Text(None))
        );
        let mut d = Dialog::new(Ask::Prompt {
            title: "t".into(),
            value: "x".into(),
            then: Then::Filter,
        });
        assert_eq!(
            d.key(&ev(KeyCode::Esc), &key(KeyCode::Esc)),
            Some(Answer::Text(None))
        );
        let mut d = Dialog::new(Ask::Confirm {
            question: "q".into(),
            then: Then::Filter,
        });
        assert_eq!(
            d.key(&ev(KeyCode::Char('x')), &key(KeyCode::Char('x'))),
            None
        );
        assert_eq!(
            d.key(&ev(KeyCode::Char('y')), &key(KeyCode::Char('y'))),
            Some(Answer::Yes(true))
        );
        assert_eq!(
            d.key(&ev(KeyCode::Esc), &key(KeyCode::Esc)),
            Some(Answer::Yes(false))
        );
        assert!(quits(&key(KeyCode::Char('q'))));
        assert!(quits(&KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        )));
        assert!(!quits(&key(KeyCode::Char('c'))));
        assert_eq!(wrap("a bb ccc dddd", 6), vec!["a bb", "ccc", "dddd"]);
    }
}
