//! The Photos app's library on a Mac, asked through a process of its own.
//!
//! Apple's PhotoKit ends the whole process when the app around it may not ask for photos (Fusion started from a
//! terminal, say), and can wait on iCloud for ever. So `fusion photos-app` ([`serve`]) does the asking, a line of
//! JSON a request and answer, and Fusion can stop it.
//!
//! ```text
//! > {"do":"list"}                                  < {"thing":{…}} … {"done":true,"some":false}
//! > {"do":"fetch","id":"…","n":0,"to":"/…"}        < {"at":0.4} … {"done":true}
//!                                                  < {"error":"…","end":false}
//! ```

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{Fetch, From, Part, Thing, Trouble};

/// How long a file may sit still before it's left for the next run: iCloud can take minutes to start on one.
const STILL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Ask {
    List,
    Fetch { id: String, n: usize, to: PathBuf },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Answer {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thing: Option<Thing>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
    /// The person let Fusion see only some of their photos.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub some: bool,
    /// How much of a file has come from iCloud, 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Nothing else will work either.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub end: bool,
}

/// The Photos app's library.
pub struct Photos {
    command: Box<dyn Fn() -> Command + Send>,
    helper: Option<(Child, ChildStdin, Receiver<Answer>)>,
    /// The person let Fusion see only some of their photos.
    pub some: bool,
    pub still: Duration,
}

impl Drop for Photos {
    fn drop(&mut self) {
        self.end();
    }
}

impl Photos {
    /// `command` starts the helper: this same program, asked for [`serve`].
    pub fn new(command: impl Fn() -> Command + Send + 'static) -> Photos {
        Photos {
            command: Box::new(command),
            helper: None,
            some: false,
            still: STILL,
        }
    }

    fn end(&mut self) {
        if let Some((mut child, stdin, _)) = self.helper.take() {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// One request. `each` sees every answer up to the last, and is called now and then between them; false: stop.
    fn ask(
        &mut self,
        ask: &Ask,
        each: &mut dyn FnMut(Option<Answer>) -> bool,
        moves: &dyn Fn() -> u64,
    ) -> Result<Answer, Trouble> {
        let no = |e: std::io::Error| Trouble::End(format!("Photos can't be asked: {e}."));
        if self.helper.is_none() {
            let mut child = (self.command)()
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(no)?;
            let (Some(stdin), Some(out)) = (child.stdin.take(), child.stdout.take()) else {
                return Err(Trouble::End("Photos can't be asked.".into()));
            };
            let (tell, told) = channel();
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if let Ok(a) = serde_json::from_str(&line)
                        && tell.send(a).is_err()
                    {
                        break;
                    }
                }
            });
            self.helper = Some((child, stdin, told));
        }
        let Some((_, stdin, told)) = &mut self.helper else {
            return Err(Trouble::End("Photos can't be asked.".into()));
        };
        let mut text = serde_json::to_string(ask).map_err(|e| Trouble::End(e.to_string()))?;
        text.push('\n');
        // (when it's gone already, the answer below says so)
        let _ = stdin
            .write_all(text.as_bytes())
            .and_then(|()| stdin.flush());
        let (mut since, mut size) = (Instant::now(), 0);
        loop {
            let went = match told.recv_timeout(Duration::from_millis(250)) {
                Ok(a) if a.done => return Ok(a),
                Ok(a) => {
                    if let Some(e) = a.error {
                        return Err(if a.end {
                            Trouble::End(e)
                        } else {
                            Trouble::This(e)
                        });
                    }
                    since = Instant::now();
                    each(Some(a))
                }
                Err(RecvTimeoutError::Timeout) => {
                    let now = moves();
                    if now != size {
                        size = now;
                        since = Instant::now();
                    }
                    each(None)
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.end();
                    return Err(Trouble::End(
                        "macOS didn't let Fusion ask for your photos. Open the Fusion app itself (not from a \
                         terminal), try again, and choose Allow Full Access when macOS asks."
                            .into(),
                    ));
                }
            };
            if !went {
                self.end();
                return Err(Trouble::Stopped);
            }
            if matches!(ask, Ask::Fetch { .. }) && since.elapsed() > self.still {
                self.end();
                return Err(Trouble::This(
                    "iCloud didn't send it. Fusion tries again the next time you carry on.".into(),
                ));
            }
        }
    }

    /// Every picture and video in the library, with its albums. The first time, macOS asks the person, and this waits
    /// for their answer. `going` hears how many have been seen.
    pub fn list(&mut self, going: &mut dyn FnMut(usize) -> bool) -> Result<Vec<Thing>, Trouble> {
        let mut things = Vec::new();
        let last = self.ask(
            &Ask::List,
            &mut |a| {
                if let Some(t) = a.and_then(|a| a.thing) {
                    things.push(t);
                }
                going(things.len())
            },
            &|| 0,
        )?;
        self.some = last.some;
        Ok(things)
    }
}

impl Fetch for Photos {
    fn fetch(
        &mut self,
        part: &Part,
        to: &Path,
        going: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), Trouble> {
        let From::Photos(id, n) = &part.from else {
            return Err(Trouble::This("it isn't in Photos".into()));
        };
        let ask = Ask::Fetch {
            id: id.clone(),
            n: *n,
            to: to.into(),
        };
        let size = || std::fs::metadata(to).map_or(0, |m| m.len());
        self.ask(&ask, &mut |_| going(size()), &size).map(|_| ())
    }
}

/// Whether this computer has a Photos app to ask.
pub fn here() -> bool {
    cfg!(target_os = "macos")
}

/// The helper: answers on standard output until standard input ends. Its exit code.
pub fn serve() -> i32 {
    let out = std::io::stdout();
    let tell = |a: &Answer| {
        let mut o = out.lock();
        serde_json::to_string(a).is_ok_and(|t| writeln!(o, "{t}").and_then(|()| o.flush()).is_ok())
    };
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let last = match serde_json::from_str::<Ask>(&line) {
            Ok(ask) => work(&ask, &tell),
            Err(e) => Answer {
                error: Some(e.to_string()),
                ..Answer::default()
            },
        };
        if !tell(&last) {
            return 1;
        }
    }
    0
}

#[cfg(target_vendor = "apple")]
fn work(ask: &Ask, tell: &dyn Fn(&Answer) -> bool) -> Answer {
    let done = match ask {
        Ask::List => crate::photokit::list(&|t| {
            tell(&Answer {
                thing: Some(t),
                ..Answer::default()
            })
        }),
        Ask::Fetch { id, n, to } => crate::photokit::fetch(id, *n, to, &|at| {
            tell(&Answer {
                at: Some(at),
                ..Answer::default()
            })
        })
        .map(|()| false),
    };
    match done {
        Ok(some) => Answer {
            done: true,
            some,
            ..Answer::default()
        },
        Err(e) => Answer {
            end: matches!(e, Trouble::End(_)),
            error: Some(e.to_string()),
            ..Answer::default()
        },
    }
}

#[cfg(not(target_vendor = "apple"))]
fn work(_: &Ask, _: &dyn Fn(&Answer) -> bool) -> Answer {
    Answer {
        error: Some("The Photos app is only on a Mac. Use Apple's download instead.".into()),
        end: true,
        ..Answer::default()
    }
}
