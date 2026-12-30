//! What's being heard: one recording at a time, in a bar under whichever screen is open, while its text follows. A
//! video opens over the screen and goes on in the bar once it's closed.

use std::cell::RefCell;
use std::ptr::NonNull;

use fusion_phone::client::Problem;
use fusion_phone::page::{Act, Go};
use fusion_phone::screens::For;
use fusion_phone::when::length;
use fusion_phone::{recording, review};
use objc2::rc::{Retained, Weak};
use objc2::{MainThreadMarker, MainThreadOnly, class, msg_send};
use objc2_av_foundation::{AVPlayer, AVPlayerItemStatus};
use objc2_avf_audio::AVAudioSession;
use objc2_core_media::{CMTime, CMTimeFlags};
use objc2_foundation::NSTimer;
use objc2_ui_kit::{
    NSObjectUIAccessibility, UIAction, UIButton, UIControlEvents, UIImage, UILabel,
    UIMenuElementState, UISlider, UIStackViewAlignment, UIView, UIViewController,
};

use crate::draw::{self, doing};
use crate::list::ask;
use crate::media::{self, Behind};
use crate::page::PageView;
use crate::platform::{background, ns, with_fusion};
use crate::theme;

/// How far one tap goes back, to hear something again.
const BACK: f64 = 15.0;
const SPEEDS: [(f32, &str); 6] = [
    (0.75, "Slower (0.75×)"),
    (1.0, "Normal speed"),
    (1.25, "1.25×"),
    (1.5, "1.5×"),
    (1.75, "1.75×"),
    (2.0, "Twice as fast"),
];

struct Now {
    id: String,
    player: Retained<AVPlayer>,
    /// What answers the player.
    behind: Behind,
    /// It has a picture.
    film: bool,
    /// It can be watched, though it may be only heard now.
    watch: bool,
    /// Its pieces didn't play: all of it is on its way.
    changing: bool,
    /// The most bits a second asked for; 0: as many as it likes.
    most: f64,
    /// Its noise is taken out.
    clean: bool,
    speed: f32,
    /// Where it starts, until it has begun: a player says nought until then.
    start: Option<f64>,
    bar: Bar,
    timer: Retained<NSTimer>,
    page: Weak<PageView>,
}

struct Bar {
    whole: Retained<UIView>,
    name: Retained<UILabel>,
    time: Retained<UILabel>,
    slider: Retained<UISlider>,
    play: Retained<UIButton>,
    more: Retained<UIButton>,
}

thread_local! {
    // (the main thread's only)
    static NOW: RefCell<Option<Now>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Now) -> T) -> Option<T> {
    // (nothing that's called from here comes back to this while it runs)
    NOW.with(|n| n.try_borrow_mut().ok()?.as_mut().map(f))
}

fn time(seconds: f64) -> CMTime {
    CMTime {
        value: (seconds.max(0.0) * 600.0) as i64,
        timescale: 600,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}

/// None: not known yet.
fn seconds(t: CMTime) -> Option<f64> {
    let (value, scale, flags) = (t.value, t.timescale, t.flags);
    (flags.contains(CMTimeFlags::Valid)
        && !flags.intersects(CMTimeFlags::ImpliedValueFlagsMask)
        && scale > 0)
        .then(|| value as f64 / f64::from(scale))
}

impl Now {
    // SAFETY (each block below): the player is made and used on the main thread only
    fn at(&self) -> f64 {
        self.start
            .or_else(|| seconds(unsafe { self.player.currentTime() }))
            .unwrap_or(0.0)
    }

    fn whole(&self) -> f64 {
        unsafe { self.player.currentItem() }
            .and_then(|i| seconds(unsafe { i.duration() }))
            .unwrap_or(0.0)
    }

    fn playing(&self) -> bool {
        unsafe { self.player.rate() > 0.0 }
    }

    fn go(&mut self, at: f64) {
        self.start = Some(at);
        unsafe { self.player.seekToTime(time(at)) };
    }

    fn play(&mut self) {
        // (at its end, it starts again)
        let whole = self.whole();
        if whole > 0.0 && self.at() >= whole - 0.3 {
            self.go(0.0);
        }
        unsafe { self.player.setRate(self.speed) };
    }

    /// A video in pieces gets as sharp as the way to the computer carries. The player can't tell: from this app, every
    /// piece comes in a blink.
    fn suit(&mut self) {
        let Behind::Pieces(s) = &self.behind else {
            return;
        };
        let Some(most) = s.carries().map(|c| c * 0.8) else {
            return;
        };
        if (most - self.most).abs() < self.most * 0.1 {
            return;
        }
        self.most = most;
        if let Some(i) = unsafe { self.player.currentItem() } {
            unsafe { i.setPreferredPeakBitRate(most) };
        }
    }

    fn pause(&self) {
        unsafe { self.player.pause() };
    }

    fn show(&mut self) {
        let at = seconds(unsafe { self.player.currentTime() }).unwrap_or(0.0);
        // (the player is there, or past it: from now on it says itself where it is)
        if self.start.is_some_and(|s| (at - s).abs() < 1.5) {
            self.start = None;
        }
        let (at, whole) = (self.at(), self.whole());
        let b = &self.bar;
        if !b.slider.isTracking() {
            b.slider.setMaximumValue(whole.max(1.0) as f32);
            b.slider.setValue(at as f32);
            let text = if whole > 0.0 {
                format!("{} of {}", length(at), length(whole))
            } else {
                length(at)
            };
            b.time.setText(Some(&ns(&text)));
            b.slider
                .setAccessibilityValue(Some(&ns(&text)), b.slider.mtm());
        }
        let (icon, name) = if self.playing() {
            ("pause.fill", "Pause")
        } else {
            ("play.fill", "Play")
        };
        if let Some(c) = b.play.configuration() {
            c.setImage(UIImage::systemImageNamed(&ns(icon)).as_deref());
            b.play.setConfiguration(Some(&c));
        }
        b.play.setAccessibilityLabel(Some(&ns(name)), b.play.mtm());
    }
}

/// Play from there. `watch`: a video opens over the screen.
pub fn play(on: &PageView, id: &str, name: &str, at: f64, watch: bool) {
    if crate::sound::recording() {
        return ask(
            on,
            "Fusion is recording",
            "What you play would be recorded too. Stop the recording first.",
            Vec::new(),
        );
    }
    let same = with(|n| {
        let same = n.id == id;
        if same {
            n.go(at);
            n.play();
            n.show();
        }
        same && (!watch || n.film)
    });
    if same == Some(true) {
        attach(on);
        if watch {
            film(on);
        }
        return;
    }
    let to = if watch { For::Watching } else { For::Hearing };
    fetch(on, id, name, at, to, false, 1.0);
}

/// Play where somebody talks longest.
pub fn play_voice(on: &PageView, name: &str) {
    let (to, who) = (Weak::new(on), name.to_string());
    on.busy(true);
    background(
        on.mtm(),
        move || with_fusion(|c, _| review::voice_at(c, &who)),
        move |r, _| {
            let Some(p) = to.load() else { return };
            p.busy(false);
            match r {
                Ok((id, name, at)) => play(&p, &id, &name, at, false),
                Err(why) => ask(&p, "This can't be played now", &why.to_string(), Vec::new()),
            }
        },
    );
}

fn fetch(on: &PageView, id: &str, name: &str, at: f64, how: For, clean: bool, speed: f32) {
    let (asked, id, name, to) = (
        id.to_string(),
        id.to_string(),
        name.to_string(),
        Weak::new(on),
    );
    on.busy(true);
    background(
        on.mtm(),
        move || -> Result<_, Problem> {
            if clean {
                with_fusion(|c, _| recording::cleaned(c, &asked))?;
            }
            media::source(&asked, clean, how)
        },
        move |r, mtm| {
            let Some(p) = to.load() else { return };
            p.busy(false);
            let (from, plays) = match r {
                Ok(r) => r,
                Err(why) => {
                    return ask(&p, "This can't be played now", &why.to_string(), Vec::new());
                }
            };
            let Some((item, behind)) = media::item(&from, mtm) else {
                return;
            };
            stop();
            // SAFETY: made and used on the main thread; the category's constant holds its own name
            let player = unsafe {
                // heard with the ringer off too, as any player is, and while another app is open
                let s = AVAudioSession::sharedInstance();
                let _ = s.setCategory_error(&ns("AVAudioSessionCategoryPlayback"));
                let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
                // (a television would look for the pieces on itself: it's sent the picture instead)
                player.setAllowsExternalPlayback(!plays.pieces);
                player
            };
            let mut now = Now {
                bar: bar(&id, &name, mtm),
                id,
                player,
                behind,
                film: plays.film,
                watch: plays.watch,
                changing: false,
                most: 0.0,
                clean,
                speed,
                start: None,
                timer: ticking(),
                page: Weak::new(&p),
            };
            if at > 0.0 {
                now.go(at);
            }
            now.play();
            now.show();
            NOW.with(|n| n.replace(Some(now)));
            choices(mtm);
            attach(&p);
            if how == For::Watching && plays.film {
                film(&p);
            }
        },
    );
}

fn ticking() -> Retained<NSTimer> {
    let block = block2::RcBlock::new(move |_: NonNull<NSTimer>| tick());
    // SAFETY: the block runs on this thread's run loop, the main one
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.25, true, &block) }
}

fn tick() {
    let now = with(|n| {
        n.show();
        n.suit();
        // SAFETY: read on the main thread
        let broken = unsafe {
            n.player
                .currentItem()
                .is_some_and(|i| i.status() == AVPlayerItemStatus::Failed)
        } && !n.changing;
        let pieces = broken && matches!(n.behind, Behind::Pieces(_));
        n.changing |= pieces;
        (n.page.load(), n.id.clone(), n.at(), broken, pieces)
    });
    let Some((Some(page), id, at, broken, pieces)) = now else {
        return;
    };
    if pieces {
        return whole(&page, id, at);
    }
    if broken {
        stop();
        page.bar_room(None);
        return ask(
            &page,
            "This can't be played now",
            "The sound didn't come. Check that your computer is awake and that the file is still there.",
            Vec::new(),
        );
    }
    page.follow(&id, at);
}

/// Its pieces didn't play: go on from there with all of it, in the same player.
fn whole(on: &PageView, id: String, at: f64) {
    let asked = id.clone();
    background(
        on.mtm(),
        move || media::source(&asked, false, For::Whole),
        move |r, mtm| {
            let next = r.ok().and_then(|(f, p)| Some((media::item(&f, mtm)?, p)));
            with(|n| {
                if n.id != id || !n.changing {
                    return;
                }
                n.changing = false;
                // (without one, the next look says that it can't be played)
                let Some(((item, behind), plays)) = next else {
                    n.behind = Behind::Nothing;
                    return;
                };
                // SAFETY: made and used on the main thread
                unsafe {
                    n.player.replaceCurrentItemWithPlayerItem(Some(&item));
                    n.player.setAllowsExternalPlayback(true);
                }
                n.behind = behind;
                n.film = plays.film;
                n.go(at);
                n.play();
            });
            choices(mtm);
        },
    );
}

/// Show the bar at the foot of `on`, if anything is being heard.
pub fn attach(on: &PageView) {
    if crate::sound::attach(on) {
        return;
    }
    let bar = with(|n| {
        let before = n.page.load();
        n.page = Weak::new(on);
        (n.bar.whole.clone(), before)
    });
    match bar {
        Some((bar, before)) => {
            if let Some(b) = before.filter(|b| !std::ptr::eq(&**b, on)) {
                b.bar_room(None);
            }
            on.bar_room(Some(&bar));
        }
        None => on.bar_room(None),
    }
}

/// Nothing is heard any more, and the bar goes.
pub fn stop() {
    let was = NOW.with(|n| n.try_borrow_mut().ok()?.take());
    if let Some(n) = was {
        n.pause();
        n.timer.invalidate();
        n.bar.whole.removeFromSuperview();
        if let Some(p) = n.page.load() {
            p.bar_room(None);
        }
    }
}

/// The video itself, over the screen.
fn film(on: &PageView) {
    let Some(player) = with(|n| n.player.clone()) else {
        return;
    };
    // SAFETY: AVKit is linked into the app, and its class makes a view controller that takes a player
    unsafe {
        let view: Retained<UIViewController> = msg_send![class!(AVPlayerViewController), new];
        let () = msg_send![&*view, setPlayer: &*player];
        on.presentViewController_animated_completion(&view, true, None);
    }
}

fn bar(id: &str, name: &str, mtm: MainThreadMarker) -> Bar {
    let whole = UIView::new(mtm);
    whole.setBackgroundColor(Some(&theme::surface()));
    let top = UIView::new(mtm);
    top.setBackgroundColor(Some(&theme::line()));
    draw::sized(&top, None, Some(1.0));
    let words = draw::stack(true, 0.0, mtm);
    let title = draw::label(
        name,
        &theme::font(15.0, theme::SEMIBOLD),
        &theme::ink(),
        mtm,
    );
    title.setNumberOfLines(1);
    let time = draw::label("", &theme::font(13.0, theme::REGULAR), &theme::quiet(), mtm);
    time.setNumberOfLines(1);
    words.addArrangedSubview(&title);
    words.addArrangedSubview(&time);
    words.setUserInteractionEnabled(false);
    draw::give(&words, 200.0);
    let play = draw::icon_button("pause.fill", "Pause", mtm);
    on(&play, || {
        with(|n| {
            if n.playing() {
                n.pause();
            } else {
                n.play();
            }
            n.show();
        });
    });
    let back = draw::icon_button("gobackward.15", "Back 15 seconds", mtm);
    on(&back, || {
        with(|n| {
            let to = (n.at() - BACK).max(0.0);
            n.go(to);
            n.show();
        });
    });
    let more = draw::icon_button("ellipsis", "Speed and sound", mtm);
    more.setShowsMenuAsPrimaryAction(true);
    let close = draw::icon_button("xmark", "Close the player", mtm);
    on(&close, stop);
    // (its name leads back to its text)
    let open = objc2_ui_kit::UIControl::new(mtm);
    draw::fill(&open, &words, 0.0, 0.0);
    open.setIsAccessibilityElement(true, mtm);
    open.setAccessibilityLabel(Some(&ns(&format!("Open {name}"))), mtm);
    let go = Go::Item {
        id: id.into(),
        name: name.into(),
    };
    open.addAction_forControlEvents(
        &doing(mtm, move || {
            let page = with(|n| n.page.load()).flatten();
            if let Some(p) = page
                && !p.shows(&go)
            {
                p.act(&Act::Open(go.clone()));
            }
        }),
        UIControlEvents::TouchUpInside,
    );
    let line = draw::stack(false, 4.0, mtm);
    line.setAlignment(UIStackViewAlignment::Center);
    line.addArrangedSubview(&play);
    line.addArrangedSubview(&open);
    line.addArrangedSubview(&back);
    line.addArrangedSubview(&more);
    line.addArrangedSubview(&close);
    let slider = UISlider::new(mtm);
    slider.setMinimumTrackTintColor(Some(&theme::accent()));
    slider.setAccessibilityLabel(Some(&ns("Where in the recording")), mtm);
    let s = Weak::new(&*slider);
    slider.addAction_forControlEvents(
        &doing(mtm, move || {
            if let Some(s) = s.load() {
                with(|n| {
                    n.go(f64::from(s.value()));
                    n.bar.time.setText(Some(&ns(&length(f64::from(s.value())))));
                });
            }
        }),
        UIControlEvents::ValueChanged,
    );
    let inside = draw::stack(true, 0.0, mtm);
    inside.addArrangedSubview(&line);
    inside.addArrangedSubview(&slider);
    let all = draw::stack(true, 4.0, mtm);
    all.addArrangedSubview(&top);
    let edge = UIView::new(mtm);
    draw::fill(&edge, &inside, 16.0, 4.0);
    all.addArrangedSubview(&edge);
    draw::fill(&whole, &all, 0.0, 0.0);
    Bar {
        whole,
        name: title,
        time,
        slider,
        play,
        more,
    }
}

fn on(b: &UIButton, what: impl Fn() + 'static) {
    b.addAction_forControlEvents(&doing(b.mtm(), what), UIControlEvents::TouchUpInside);
}

/// What the bar's three dots offer, with what's on now ticked.
fn choices(mtm: MainThreadMarker) {
    let Some((more, watch, clean, speed)) =
        with(|n| (n.bar.more.clone(), n.watch, n.clean, n.speed))
    else {
        return;
    };
    let item = |title: &str, on: bool, what: Box<dyn Fn()>| -> Retained<UIAction> {
        let a = doing(mtm, what);
        a.setTitle(&ns(title));
        a.setState(if on {
            UIMenuElementState::On
        } else {
            UIMenuElementState::Off
        });
        a
    };
    let mut all = Vec::new();
    if watch {
        all.push(item(
            "Watch the video",
            false,
            Box::new(|| {
                let now = with(|n| {
                    let name = n.bar.name.text().map(|t| t.to_string()).unwrap_or_default();
                    (n.page.load(), n.id.clone(), name, n.at())
                });
                if let Some((Some(p), id, name, at)) = now {
                    play(&p, &id, &name, at, true);
                }
            }),
        ));
    }
    all.push(item(
        "Clean the noise",
        clean,
        Box::new(move || {
            let again = with(|n| {
                let name = n.bar.name.text().map(|t| t.to_string()).unwrap_or_default();
                (n.page.load(), n.id.clone(), name, n.at(), n.speed)
            });
            if let Some((Some(p), id, name, at, speed)) = again {
                if !clean {
                    p.say("Taking the noise out. The first time takes a while.");
                }
                fetch(&p, &id, &name, at, For::Hearing, !clean, speed);
            }
        }),
    ));
    for (s, name) in SPEEDS {
        all.push(item(
            name,
            (s - speed).abs() < 0.01,
            Box::new(move || {
                with(|n| {
                    n.speed = s;
                    if n.playing() {
                        n.play();
                    }
                });
                choices(mtm);
            }),
        ));
    }
    more.setMenu(Some(&draw::menu(&all, mtm)));
}
