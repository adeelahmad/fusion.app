//! This device's camera roll, for the photos that send themselves (ADR-195): what's in it, and a copy of one's files,
//! from Apple's PhotoKit. Which go and when is `rust/phone/src/roll.rs`.
//!
//! PhotoKit only by messages: the keyboard links this library too, and has neither the framework nor any use for it.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use fusion_phone::client::Problem;
use fusion_phone::roll::{self, Camera, Copied, Roll, Shot};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSDate, NSError, NSString, NSURL};

use crate::platform::{Net, clock, folder, ns, with_fusion_over};

/// How long one photo or film may take to come from iCloud.
const PATIENCE: Duration = Duration::from_secs(600);

/// PHAssetMediaType.
const VIDEO: isize = 2;
/// PHAssetResourceType: as taken, the film, what a photo and a film look like after an edit in Photos, and the moving
/// part of a Live Photo.
const TAKEN: isize = 1;
const FILM: isize = 2;
const EDITED: isize = 5;
const EDITED_FILM: isize = 6;
const MOVES: isize = 9;
/// PHAuthorizationStatus.
const ALL: isize = 3;
const SOME: isize = 4;
/// PHAccessLevel: reading takes the one that could write too; there is none for reading only.
const READ: isize = 2;

/// Whether iOS lets Fusion see the photos: all of them, or the ones the owner picked.
pub fn may() -> bool {
    // SAFETY: a class method of a framework linked into the app
    let is: isize =
        unsafe { msg_send![class!(PHPhotoLibrary), authorizationStatusForAccessLevel: READ] };
    is == ALL || is == SOME
}

/// Ask iOS to let Fusion see the photos; `then` runs on any thread.
pub fn ask(then: impl Fn(bool) + Send + 'static) {
    let answer = RcBlock::new(move |is: isize| then(is == ALL || is == SOME));
    // SAFETY: as in `may`; the block is copied by the framework and holds only what may go to another thread
    unsafe {
        let () = msg_send![class!(PHPhotoLibrary), requestAuthorizationForAccessLevel: READ, handler: &*answer];
    }
}

/// Send what's new. Blocking: never on the main thread. An error only where trying again later makes sense.
pub fn turn() -> Result<(), Problem> {
    let Some(folder) = folder() else {
        return Ok(());
    };
    let r = Roll::of(&folder);
    if !r.on {
        return Ok(());
    }
    if !may() {
        let _ = Roll::change(&folder, |r| {
            r.why = "iOS doesn't let Fusion see your photos: Settings › Fusion › Photos".into();
        });
        return Ok(());
    }
    let go = |net: &Net| {
        with_fusion_over(net, |c, _| {
            roll::turn(&folder, &Library, c, &clock(), &|| false)
        })
    };
    if r.mobile {
        go(&Net::new()).map(|_| ())
    } else {
        go(&Net::on_wifi()).map(|_| ())
    }
}

struct Library;

impl Camera for Library {
    fn shots(&self, since: f64, videos: bool) -> Result<Vec<Shot>, String> {
        autoreleasepool(|_| {
            // SAFETY: PhotoKit's own fetching, which may be done from any thread; every object is held while it's used
            unsafe {
                let options: Retained<AnyObject> = msg_send![class!(PHFetchOptions), new];
                let newest: Retained<AnyObject> = msg_send![class!(NSSortDescriptor),
                    sortDescriptorWithKey: &*ns("creationDate"), ascending: false];
                let order: Retained<AnyObject> =
                    msg_send![class!(NSArray), arrayWithObject: &*newest];
                let () = msg_send![&*options, setSortDescriptors: &*order];
                let all: Retained<AnyObject> =
                    msg_send![class!(PHAsset), fetchAssetsWithOptions: &*options];
                let n: usize = msg_send![&*all, count];
                let mut out = Vec::new();
                for i in 0..n {
                    let one: Retained<AnyObject> = msg_send![&*all, objectAtIndex: i];
                    let made: Option<Retained<NSDate>> = msg_send![&*one, creationDate];
                    let at = made.map_or(0.0, |d| d.timeIntervalSince1970());
                    // (newest first: the rest is older still. One without a day comes last, and goes with everything)
                    if at < since {
                        break;
                    }
                    let kind: isize = msg_send![&*one, mediaType];
                    if kind == VIDEO && !videos {
                        continue;
                    }
                    let id: Retained<NSString> = msg_send![&*one, localIdentifier];
                    out.push(Shot {
                        id: id.to_string(),
                        at,
                    });
                }
                Ok(out)
            }
        })
    }

    fn copy(&self, id: &str, into: &Path) -> Result<Copied, String> {
        autoreleasepool(|_| {
            // SAFETY: as in `shots`
            let parts: Vec<(isize, String, Retained<AnyObject>)> = unsafe {
                let ids: Retained<AnyObject> =
                    msg_send![class!(NSArray), arrayWithObject: &*ns(id)];
                let found: Retained<AnyObject> = msg_send![class!(PHAsset),
                    fetchAssetsWithLocalIdentifiers: &*ids, options: None::<&AnyObject>];
                let one: Option<Retained<AnyObject>> = msg_send![&*found, firstObject];
                let one = one.ok_or("it isn't in your photos any more")?;
                let all: Retained<AnyObject> =
                    msg_send![class!(PHAssetResource), assetResourcesForAsset: &*one];
                let n: usize = msg_send![&*all, count];
                (0..n)
                    .map(|i| {
                        let part: Retained<AnyObject> = msg_send![&*all, objectAtIndex: i];
                        let kind: isize = msg_send![&*part, type];
                        let name: Retained<NSString> = msg_send![&*part, originalFilename];
                        (kind, name.to_string(), part)
                    })
                    .collect()
            };
            let of = |kinds: &[isize]| kinds.iter().find_map(|k| parts.iter().find(|p| p.0 == *k));
            // (what it looks like in Photos: an edit made there comes as the edited one, under the name it was taken as)
            let (_, given, main) =
                of(&[EDITED, EDITED_FILM, TAKEN, FILM]).ok_or("it has no file")?;
            let taken = of(&[TAKEN, FILM]).map_or(given, |p| &p.1);
            let name = match (taken.rsplit_once('.'), given.rsplit_once('.')) {
                (Some((stem, _)), Some((_, ext))) => format!("{stem}.{ext}"),
                _ => taken.clone(),
            }
            .replace('/', "-");
            let file = write(main, into.join(&name))?;
            let live = match of(&[MOVES]) {
                // (its moving part is a nicety: the photo goes without it)
                Some((_, _, part)) => write(part, into.join("moves.MOV")).ok(),
                None => None,
            };
            Ok(Copied { name, file, live })
        })
    }
}

/// Write one of its files, waiting for it.
fn write(part: &AnyObject, to: PathBuf) -> Result<PathBuf, String> {
    let (said, heard) = mpsc::channel::<Option<String>>();
    let done = RcBlock::new(move |e: *mut NSError| {
        // SAFETY: null, or an error alive for this call
        let why = unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string());
        let _ = said.send(why);
    });
    let url = NSURL::fileURLWithPath(&ns(&to.to_string_lossy()));
    // SAFETY: PhotoKit's own writing, from any thread; the block is copied and holds only the channel's sender
    unsafe {
        let options: Retained<AnyObject> = msg_send![class!(PHAssetResourceRequestOptions), new];
        let () = msg_send![&*options, setNetworkAccessAllowed: true];
        let all: Retained<AnyObject> = msg_send![class!(PHAssetResourceManager), defaultManager];
        let () = msg_send![&*all, writeDataForAssetResource: part, toFile: &*url,
            options: &*options, completionHandler: &*done];
    }
    match heard.recv_timeout(PATIENCE) {
        Ok(None) => Ok(to),
        Ok(Some(why)) => Err(why),
        Err(_) => Err("iCloud took too long".into()),
    }
}
