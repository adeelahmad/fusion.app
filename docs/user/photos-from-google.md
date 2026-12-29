# Bring your photos out of Google Photos

**Capture › Photos from Google** copies everything in Google Photos into folders of your own: photos, videos, Live and
motion photos, edited versions, dates, places, captions, albums and favourites. They're plain files that open on any
computer, with or without Fusion. At the end it says whether anything is missing.

Fusion only reads what Google gave you. It never changes or deletes anything at Google.

## Steps

1. Go to [takeout.google.com](https://takeout.google.com), press **Deselect all**, then tick only **Google Photos**.
2. Press **Next step**, choose **.zip** and the largest size, and press **Create export**. Google writes to you when it's
   ready: minutes for a small library, days for a large one.
3. Download every file into one folder within 7 days. You don't need to unzip them.
4. In Fusion, open **Capture › Photos from Google** and press **Find it in Downloads**, or paste the folder.
5. Look at the numbers, choose where to put them, and press **Bring them over**.

You can close the page. If Fusion or the computer stops, it goes on by itself the next time Fusion is open.

## What Google's download is like, and what Fusion does about it

| In the download | In your folder |
|---|---|
| Dates and places are in a separate small file beside each photo, and often not in the photo | They're put back together: the photo shows on its right day and place |
| A photo in an album is there twice | It's kept once, and the album is a collection |
| Long names are cut short | The whole name is back |
| `IMG_1-edited.jpg` beside `IMG_1.jpg` | The edited one shows, the original is in **Before editing** |
| The moving part of a Live or motion photo is a separate video | It moves again on the [Photos page](photos.md) |
| Favourites and archived photos | Favourites, and put away |
| Photos in the bin or the locked folder | They stay behind unless you ask for them. They're counted either way |

Beside a photo Fusion writes an `.xmp` file when Google knew something the photo's own file doesn't say. Lightroom,
darktable and digiKam read it too.

## Before you delete anything at Google

1. The page says **All … are here**. If not, it says what's missing and why. A missing zip is named.
2. Press **Check every file**: each one is read again and compared with its checksum.
3. Copy the folder to a second disk. One copy isn't a backup.

## What doesn't come

- **Which face is whose.** Google gives the names of the people in a photo, not where their faces are. Fusion keeps those
  names in the `.xmp` file. Name a person once in Fusion and it finds them in the rest ([faces](faces.md)).
- **Shared albums of other people**, unless you saved their photos to your own library.
- **Comments, likes and Google's own creations** that you didn't save.

## With a command

```sh
fusion photos ~/Downloads/takeout-20260301T101010Z-001.zip --to /Volumes/Photos
```

## What's not certain yet

Google changes its download from time to time and doesn't document it. Fusion goes by what people report about it, and
copies and counts what it doesn't recognise rather than leave it out. It has been tested with invented libraries, not yet
with a real one. If a number looks wrong, keep your library at Google and tell us.
