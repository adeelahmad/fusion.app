# Bring your photos out of iCloud

**Capture › Photos from Apple** copies your whole photo library out of iCloud Photos into folders of your own: the
originals, edited versions, Live Photos, videos, dates, places, albums and favourites. They're plain files that open on
any computer, with or without Fusion. At the end it says whether anything is missing.

Fusion only reads. It never changes or deletes anything at Apple, and never turns iCloud Photos off. That's yours to do,
once you've checked.

## Two ways

| | Apple's download | The Photos app on a Mac |
|---|---|---|
| **Works on** | Any computer | A Mac with your library in Photos |
| **You wait for** | Apple, up to a week | The originals that are only in iCloud, which can take days |
| **Places** | Where the picture's own file says | Also the ones you added in Photos |
| **Edited pictures** | Whatever Apple sends | The edited one, and the original in **Before editing** |
| **Doesn't work with** | Advanced Data Protection on | A Mac whose Screen Time or work rules close Photos to apps |

Use one of them, or both: a file that's already here isn't kept twice.

### With Apple's download

1. Go to [privacy.apple.com](https://privacy.apple.com) and choose **Request a copy of your data**. Tick only **iCloud
   Photos**, and pick the largest file size.
2. Apple writes to you when it's ready. Download every file within 14 days, into one folder. You don't need to unzip
   them.
3. In Fusion, open **Capture › Photos from Apple** and press **Find it in Downloads**, or paste the folder.
4. Look at the numbers, choose where to put them, and press **Bring them over**.

Don't use Apple's “Transfer a copy” to Google Photos if you can avoid it: it leaves out Live Photos and the originals of
edited pictures.

### From the Photos app

1. Open the Fusion app itself, not a terminal.
2. Choose **From the Photos app on this Mac**, then **Bring them over**.
3. When macOS asks, choose **Allow Full Access**. It's the only kind that can read every picture.

## While it works

- Close the page, or press **Stop**. It goes on from there when you press **Carry on**. If the computer restarts, it goes
  on by itself the next time Fusion is open.
- Fusion looks at the free space first, and stops with 2 GB still free. Any disk will do, so an external one is fine.
- **Look for new ones** brings what was added since. It doesn't update albums or favourites of pictures that are
  already here.
- Hidden and recently deleted pictures stay behind unless you ask for them. They're counted either way.

## What you get

```text
Photos from Apple/
  2024/2024-07/IMG_0412.HEIC        the picture
  2024/2024-07/IMG_0412.HEIC.xmp    its albums, favourite, date and place, where its own file doesn't say
  Live Photo videos/                the moving part of Live Photos
  Before editing/                   what edited pictures were before
  RAW/                              the RAW beside a JPEG
  Hidden/  Recently deleted/        only when you asked
  Other files/                      anything else that was in the download
  What came over.jsonl              every file, its size and its SHA-256 checksum
  Not in the download.txt           what Apple lists and didn't send, if anything
```

An `.xmp` file is an open format that Lightroom, darktable and digiKam read too. A favourite is five stars.

In your library the pictures and videos show with their dates and places on the [Photos page](photos.md), and each album is a collection. The second
copies (Live Photo videos, originals of edits, RAW) and hidden pictures stay out of it.

## Before you turn off iCloud Photos

1. The page says **All … are here**. If not, it says what's missing and why.
2. Press **Check every file**: each one is read again and compared with its checksum.
3. Copy the folder to a second disk. One copy isn't a backup.

Then turn it off, or don't. Keeping both for a while costs nothing.

## What doesn't come

- **The names you gave faces.** Apple gives them to no app and leaves them out of the download. Name a person once in
  Fusion and it finds them in the rest ([faces](faces.md)).
- **Captions and keywords** from the Photos app, unless they're in the picture's own file.
- **Memories**, which Apple makes by itself. Their pictures come.

## With a command

```sh
fusion photos ~/Downloads/icloud --to /Volumes/Photos    # from Apple's download
fusion photos --from-photos-app                          # from the Photos app
fusion photos check --to /Volumes/Photos                 # read every file again
```

It ends with an error when anything is missing, so a script can tell. The command only makes the folder; add it under
**Capture › Watched folders** to see it in your library.

## What's not certain yet

Apple doesn't document what its download looks like. Fusion goes by what people report about it, and copies and counts
what it doesn't recognise rather than leave it out. It has been tested with invented libraries only, and the Photos app
way hasn't been run on a Mac yet. If a number looks wrong, keep your library at Apple and tell us.
