//! Pictures as they come from the owner's Fusion, its player, and a file opened as it is.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, mpsc};

use dispatch2::MainThreadBound;
use fusion_phone::client::Problem;
use fusion_phone::screens;
use fusion_phone::store::Secrets;
use objc2::rc::{Retained, Weak};
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, class, msg_send};
use objc2_av_foundation::{AVPlayer, AVPlayerItem, AVURLAsset};
use objc2_avf_audio::AVAudioSession;
use objc2_core_media::{CMTime, CMTimeFlags};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSHTTPCookie, NSString, NSURL};
use objc2_ui_kit::{UIImage, UIImageView, UIViewController};

use crate::list::ask;
use crate::page::PageView;
use crate::platform::{Keychain, background, ns, to_main, with_fusion};

/// How many pictures are kept to show again (each is small: 480 pixels a side at most).
const KEPT: usize = 160;
/// How many are asked for at once.
const WORKERS: usize = 4;

type Want = (String, MainThreadBound<Weak<UIImageView>>);

#[derive(Default)]
struct Kept {
    by: HashMap<String, Retained<UIImage>>,
    /// The oldest first.
    order: Vec<String>,
}

thread_local! {
    // (the main thread's only)
    static KEEP: RefCell<Kept> = RefCell::default();
}

fn queue() -> &'static mpsc::Sender<Want> {
    static QUEUE: OnceLock<mpsc::Sender<Want>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Want>();
        let rx: &'static Mutex<mpsc::Receiver<Want>> = Box::leak(Box::new(Mutex::new(rx)));
        for _ in 0..WORKERS {
            std::thread::spawn(move || {
                loop {
                    let next = rx
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .recv();
                    let Ok((path, to)) = next else { return };
                    // (a picture that doesn't come leaves its grey frame)
                    let Ok(b) = with_fusion(|c, _| c.bytes(&path)) else {
                        to_main(move |mtm| drop(to.into_inner(mtm)));
                        continue;
                    };
                    to_main(move |mtm| {
                        let Some(image) = UIImage::imageWithData(&NSData::with_bytes(&b)) else {
                            return drop(to.into_inner(mtm));
                        };
                        keep(path, &image);
                        if let Some(v) = to.into_inner(mtm).load() {
                            v.setImage(Some(&image));
                        }
                    });
                }
            });
        }
        tx
    })
}

fn keep(path: String, image: &Retained<UIImage>) {
    KEEP.with_borrow_mut(|k| {
        if k.by.insert(path.clone(), image.clone()).is_none() {
            k.order.push(path);
        }
        if k.order.len() > KEPT {
            let oldest = k.order.remove(0);
            k.by.remove(&oldest);
        }
    });
}

/// Unpaired, or paired with another Fusion: what was shown is nobody's business any more.
pub fn forget() {
    KEEP.with_borrow_mut(|k| *k = Kept::default());
}

/// Show the picture this call answers in `v`, once it's here.
pub fn show(path: &str, v: &UIImageView) {
    if let Some(i) = KEEP.with_borrow(|k| k.by.get(path).cloned()) {
        return v.setImage(Some(&i));
    }
    let to = MainThreadBound::new(Weak::new(v), v.mtm());
    let _ = queue().send((path.to_string(), to));
}

/// Where the player finds a recording or video, and the token it brings.
fn source(id: &str) -> Result<(String, String), Problem> {
    let token = Keychain.token().ok_or(Problem::Unpaired)?;
    with_fusion(|c, _| {
        c.address(&screens::plays(c, id)?)
            .map(|a| (a, token))
            .ok_or(Problem::Unreachable)
    })
}

/// The token as a cookie for this address alone: the player sends no header of ours.
fn cookie(url: &NSURL, token: &str) -> Option<Retained<NSHTTPCookie>> {
    let host = url.host()?;
    let of = |s: &str| -> Retained<AnyObject> { ns(s).into() };
    let keys = [ns("Domain"), ns("Path"), ns("Name"), ns("Value")];
    let values: [Retained<AnyObject>; 4] =
        [host.into(), of("/phone/v1/"), of("fusion_phone"), of(token)];
    let all = NSDictionary::from_retained_objects(
        &keys.iter().map(|k| &**k).collect::<Vec<&NSString>>(),
        &values,
    );
    // SAFETY: these are NSHTTPCookie's own names for its parts, each with a string
    unsafe { NSHTTPCookie::cookieWithProperties(&all) }
}

pub fn play(on: &PageView, id: &str, at: f64) {
    let (id, to) = (id.to_string(), Weak::new(on));
    background(
        on.mtm(),
        move || source(&id),
        move |r, mtm| {
            let Some(p) = to.load() else { return };
            match r {
                Ok((address, token)) => start(&p, &address, &token, at, mtm),
                Err(why) => ask(&p, "This can't be played now", &why.to_string(), Vec::new()),
            }
        },
    );
}

fn start(on: &UIViewController, address: &str, token: &str, at: f64, mtm: MainThreadMarker) {
    let Some(url) = NSURL::URLWithString(&ns(address)) else {
        return;
    };
    let Some(cookie) = cookie(&url, token) else {
        return;
    };
    let cookies: Retained<AnyObject> = NSArray::from_retained_slice(&[cookie]).into();
    let bearer: Retained<AnyObject> = ns(&format!("Bearer {token}")).into();
    let headers: Retained<AnyObject> =
        NSDictionary::from_retained_objects(&[&*ns("Authorization")], &[bearer]).into();
    // (the second name isn't in Apple's papers, though players everywhere rely on it: the cookie stands without it)
    let options = NSDictionary::from_retained_objects(
        &[
            &*ns("AVURLAssetHTTPCookiesKey"),
            &*ns("AVURLAssetHTTPHeaderFieldsKey"),
        ],
        &[cookies, headers],
    );
    // SAFETY: the options' own names (a constant holds its own name), each with its kind of value; the player and
    // its view are made and used on the main thread; AVKit is linked into the app, and its class makes a view controller
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&url, Some(&options));
        let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
        let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
        if at > 0.0 {
            player.seekToTime(CMTime {
                value: (at * 600.0) as i64,
                timescale: 600,
                flags: CMTimeFlags::Valid,
                epoch: 0,
            });
        }
        // heard with the ringer off too, as any player is
        let _ = AVAudioSession::sharedInstance()
            .setCategory_error(&ns("AVAudioSessionCategoryPlayback"));
        let view: Retained<UIViewController> = msg_send![class!(AVPlayerViewController), new];
        let () = msg_send![&*view, setPlayer: &*player];
        on.presentViewController_animated_completion(&view, true, None);
        player.play();
    }
}

/// Fetch the file itself and show it as iOS shows any file, from where it can be shared or saved.
pub fn open(on: &PageView, id: &str, name: &str) {
    let (id, to) = (id.to_string(), Weak::new(on));
    // (its name is its owner's: never a way to another folder)
    let name = name.replace(['/', '\\'], " ");
    let name = name.trim_matches(['.', ' ']).to_string();
    on.busy(true);
    background(
        on.mtm(),
        move || -> Result<String, String> {
            let b =
                with_fusion(|c, _| c.bytes(&format!("file?id={id}"))).map_err(|e| e.to_string())?;
            let dir = std::env::temp_dir().join("opened");
            // one at a time: what was opened before goes
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let at = dir.join(if name.is_empty() { "File" } else { &name });
            std::fs::write(&at, b).map_err(|e| e.to_string())?;
            Ok(at.to_string_lossy().into_owned())
        },
        move |r, _| {
            let Some(p) = to.load() else { return };
            p.busy(false);
            match r {
                Ok(at) if p.preview(&at) => {}
                Ok(_) => ask(
                    &p,
                    "This file can't be shown here",
                    "This device has nothing that shows this kind of file. Open it on your computer.",
                    Vec::new(),
                ),
                Err(why) => ask(&p, "This file didn't come", &why, Vec::new()),
            }
        },
    );
}
