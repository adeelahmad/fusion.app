//! Apple's PhotoKit, read only. Called from the helper process alone ([`crate::library`]).
//!
//! What it doesn't give any app: the names people gave faces, captions and keywords. Nothing here asks to change the
//! library, and there is no call to do it with.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSArray, NSData, NSError, NSString};
use objc2_photos::{
    PHAccessLevel, PHAsset, PHAssetCollection, PHAssetCollectionSubtype, PHAssetCollectionType,
    PHAssetMediaType, PHAssetResource, PHAssetResourceManager, PHAssetResourceRequestOptions,
    PHAssetResourceType, PHAssetSourceType, PHAuthorizationStatus, PHFetchOptions, PHPhotoLibrary,
};

use crate::export::cannot_write;
use crate::{From, Part, Role, Thing, Trouble, split};

/// Asks the person when they haven't been asked. True: they let Fusion see only some of their photos.
fn allowed() -> Result<bool, Trouble> {
    // (Apple has no "read only" level: ReadWrite is the one that can read. Nothing here writes.)
    let level = PHAccessLevel::ReadWrite;
    // SAFETY: a class method with no conditions; called on one thread.
    let mut status = unsafe { PHPhotoLibrary::authorizationStatusForAccessLevel(level) };
    if status == PHAuthorizationStatus::NotDetermined {
        let (tell, told) = channel();
        let answer = RcBlock::new(move |s: PHAuthorizationStatus| {
            let _ = tell.send(s);
        });
        // SAFETY: the block only sends on a channel, which any thread may do, and is kept until it has answered.
        unsafe { PHPhotoLibrary::requestAuthorizationForAccessLevel_handler(level, &answer) };
        status = told.recv().unwrap_or(PHAuthorizationStatus::Denied);
    }
    match status {
        PHAuthorizationStatus::Authorized => Ok(false),
        PHAuthorizationStatus::Limited => Ok(true),
        PHAuthorizationStatus::Restricted => Err(Trouble::End(
            "This Mac doesn't let apps see Photos (Screen Time or your organisation's rules). Use Apple's download \
             instead."
                .into(),
        )),
        _ => Err(Trouble::End(
            "Fusion isn't allowed to see your photos. In System Settings › Privacy & Security › Photos, set Fusion to \
             Full Access, then try again."
                .into(),
        )),
    }
}

fn everything() -> Retained<PHFetchOptions> {
    // SAFETY: a new object, set before anything else sees it.
    unsafe {
        let o = PHFetchOptions::new();
        o.setIncludeHiddenAssets(true);
        o.setIncludeAllBurstAssets(true);
        o.setIncludeAssetSourceTypes(
            PHAssetSourceType::TypeUserLibrary
                | PHAssetSourceType::TypeCloudShared
                | PHAssetSourceType::TypeiTunesSynced,
        );
        o
    }
}

/// Every picture and video, given to `each` (false: stop). True: only some of them could be seen.
pub fn list(each: &dyn Fn(Thing) -> bool) -> Result<bool, Trouble> {
    let some = allowed()?;
    let mut albums: HashMap<String, Vec<String>> = HashMap::new();
    let options = everything();
    // SAFETY: PhotoKit's fetches may be used from any thread; every index is below the count of the result it's
    // asked of, and results don't change under the caller.
    unsafe {
        let all = PHAssetCollection::fetchAssetCollectionsWithType_subtype_options(
            PHAssetCollectionType::Album,
            PHAssetCollectionSubtype::Any,
            None,
        );
        for i in 0..all.count() {
            autoreleasepool(|_| {
                let album = all.objectAtIndex(i);
                // (faces synced from an old iPhoto aren't albums the person made)
                if album.assetCollectionSubtype() == PHAssetCollectionSubtype::AlbumSyncedFaces {
                    return;
                }
                let name = album
                    .localizedTitle()
                    .map(|t| t.to_string())
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| "Untitled album".into());
                let of = PHAsset::fetchAssetsInAssetCollection_options(&album, Some(&options));
                for j in 0..of.count() {
                    let id = of.objectAtIndex(j).localIdentifier().to_string();
                    let has = albums.entry(id).or_default();
                    if !has.contains(&name) {
                        has.push(name.clone());
                    }
                }
            });
        }
        let assets = PHAsset::fetchAssetsWithOptions(Some(&options));
        for i in 0..assets.count() {
            let on = autoreleasepool(|_| {
                let asset = assets.objectAtIndex(i);
                let mut t = thing(&asset);
                t.albums = albums
                    .remove(&asset.localIdentifier().to_string())
                    .unwrap_or_default();
                each(t)
            });
            if !on {
                return Err(Trouble::Stopped);
            }
        }
    }
    Ok(some)
}

fn thing(asset: &PHAsset) -> Thing {
    // SAFETY: plain properties of an asset PhotoKit gave.
    unsafe {
        let id = asset.localIdentifier().to_string();
        let place = asset
            .location()
            .map(|l| l.coordinate())
            .filter(|c| c.latitude.abs() <= 90.0 && c.longitude.abs() <= 180.0)
            .map(|c| (c.latitude, c.longitude));
        let files = PHAssetResource::assetResourcesForAsset(asset);
        let kinds: Vec<(PHAssetResourceType, String)> = files
            .iter()
            .map(|r| (r.r#type(), r.originalFilename().to_string()))
            .collect();
        let edited = kinds.iter().any(|(k, _)| {
            [
                PHAssetResourceType::FullSizePhoto,
                PHAssetResourceType::FullSizeVideo,
            ]
            .contains(k)
        });
        Thing {
            // (edited since: it's looked at again, and what's the same is kept once)
            key: format!("photos:{id}{}", if edited { " edited" } else { "" }),
            taken: asset
                .creationDate()
                .map(|d| d.timeIntervalSince1970().floor() as i64),
            favourite: asset.isFavorite(),
            hidden: asset.isHidden(),
            other: !matches!(
                asset.mediaType(),
                PHAssetMediaType::Image | PHAssetMediaType::Video
            ),
            gps: place,
            parts: parts(&id, &kinds, edited),
            ..Thing::default()
        }
    }
}

/// Which files of an asset are what. The one the person sees comes first.
fn parts(id: &str, kinds: &[(PHAssetResourceType, String)], edited: bool) -> Vec<Part> {
    use PHAssetResourceType as K;
    let own = kinds
        .iter()
        .find(|(k, _)| [K::Photo, K::Video, K::Audio].contains(k))
        .or(kinds.first())
        .map(|(_, n)| split(n).0.to_string())
        .unwrap_or_default();
    let mut out: Vec<Part> = kinds
        .iter()
        .enumerate()
        .filter_map(|(n, (kind, name))| {
            let role = match *kind {
                K::FullSizePhoto | K::FullSizeVideo => Role::Main,
                K::Photo | K::Video | K::Audio if !edited => Role::Main,
                K::Photo | K::Video | K::Audio => Role::Before,
                K::FullSizePairedVideo => Role::Live,
                K::PairedVideo if !edited => Role::Live,
                K::PairedVideo => Role::Before,
                K::AlternatePhoto => Role::Raw,
                // (what an edit was, for Photos alone, and small stand-ins)
                _ => return None,
            };
            // Photos calls every edited picture FullSizeRender
            let ext = split(name).1;
            Some(Part {
                role,
                name: if ext.is_empty() {
                    own.clone()
                } else {
                    format!("{own}.{ext}")
                },
                size: None,
                from: From::Photos(id.to_string(), n),
                unsure: false,
            })
        })
        .collect();
    out.sort_by_key(|p| p.role != Role::Main);
    out
}

enum Step {
    At(f64),
    End(Option<String>),
}

/// One file of an asset written to `to`, from this Mac or from iCloud. `each` hears how much has come.
pub fn fetch(id: &str, n: usize, to: &Path, each: &dyn Fn(f64) -> bool) -> Result<(), Trouble> {
    allowed()?;
    let out = File::create(to).map_err(|e| cannot_write(&e))?;
    let out = Arc::new(Mutex::new((out, None::<std::io::Error>)));
    let (tell, told) = channel::<Step>();
    autoreleasepool(|_| {
        // SAFETY: the index is checked against the array; the blocks only touch a mutex and channels, so any thread
        // may run them, and PhotoKit keeps its own copies for as long as it needs them.
        unsafe {
            let ids = NSArray::from_retained_slice(&[NSString::from_str(id)]);
            let found = PHAsset::fetchAssetsWithLocalIdentifiers_options(&ids, Some(&everything()));
            if found.count() == 0 {
                return Err(Trouble::This("it isn't in Photos any more".into()));
            }
            let files = PHAssetResource::assetResourcesForAsset(&found.objectAtIndex(0));
            if n >= files.count() {
                return Err(Trouble::This("it isn't in Photos any more".into()));
            }
            let options = PHAssetResourceRequestOptions::new();
            options.setNetworkAccessAllowed(true);
            let far: Sender<Step> = tell.clone();
            let progress = RcBlock::new(move |at: f64| {
                let _ = far.send(Step::At(at));
            });
            options.setProgressHandler(RcBlock::as_ptr(&progress));
            let file = Arc::clone(&out);
            let data = RcBlock::new(move |d: NonNull<NSData>| {
                if let Ok(mut f) = file.lock()
                    && f.1.is_none()
                    && let Err(e) = f.0.write_all(&d.as_ref().to_vec())
                {
                    f.1 = Some(e);
                }
            });
            let end = RcBlock::new(move |e: *mut NSError| {
                let _ = tell.send(Step::End(
                    e.as_ref().map(|e| e.localizedDescription().to_string()),
                ));
            });
            PHAssetResourceManager::defaultManager()
                .requestDataForAssetResource_options_dataReceivedHandler_completionHandler(
                    &files.objectAtIndex(n),
                    Some(&options),
                    &data,
                    &end,
                );
        }
        Ok(())
    })?;
    loop {
        match told.recv() {
            Ok(Step::At(at)) => {
                if !each(at) {
                    return Err(Trouble::Stopped);
                }
            }
            Ok(Step::End(Some(e))) => {
                return Err(Trouble::This(format!("iCloud didn't send it: {e}")));
            }
            Ok(Step::End(None)) => break,
            Err(_) => return Err(Trouble::This("Photos stopped before it was sent".into())),
        }
    }
    let mut f = out
        .lock()
        .map_err(|_| Trouble::This("it couldn't be written".into()))?;
    if let Some(e) = f.1.take() {
        return Err(cannot_write(&e));
    }
    f.0.sync_all().map_err(|e| cannot_write(&e))
}
