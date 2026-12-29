//! On an invented library: drawn pictures, made-up names, and Apple's file layout as people describe it.

use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use sha1::{Digest, Sha1};
use zip::write::SimpleFileOptions;

use crate::bring::{Folder, Going, LIST, MISSING, Report, Want};
use crate::export::Export;
use crate::{Fetch, From, Part, Role, Thing, Trouble, safe_name, when};

type Any = Result<(), Box<dyn std::error::Error>>;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> std::io::Result<Dir> {
        let d = std::env::temp_dir().join(format!("fusion-photos-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d)?;
        Ok(Dir(d))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A JPEG's shape with an EXIF date and time zone: nothing to look at, enough to read.
fn jpeg(taken: Option<&str>, what: &str) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8];
    if let Some(t) = taken {
        let mut tiff: Vec<u8> = b"II*\0\x08\0\0\0".to_vec();
        // IFD0: one entry, the EXIF IFD at 26
        tiff.extend(1u16.to_le_bytes());
        tiff.extend([0x69, 0x87, 4, 0, 1, 0, 0, 0, 26, 0, 0, 0]);
        tiff.extend(0u32.to_le_bytes());
        // EXIF: DateTimeOriginal at 44
        tiff.extend(1u16.to_le_bytes());
        tiff.extend([0x03, 0x90, 2, 0, 20, 0, 0, 0, 44, 0, 0, 0]);
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(t.as_bytes());
        tiff.push(0);
        let len = u16::try_from(tiff.len() + 8).unwrap_or(0);
        out.extend([0xff, 0xe1]);
        out.extend(len.to_be_bytes());
        out.extend(b"Exif\0\0");
        out.extend(tiff);
    }
    out.extend([0xff, 0xfe]);
    out.extend(u16::try_from(what.len() + 2).unwrap_or(2).to_be_bytes());
    out.extend(what.as_bytes());
    out.extend([0xff, 0xda, 0, 2, 0, 0xff, 0xd9]);
    out
}

fn apple_sum(data: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(b"com.apple.XattrObjectSalt\0com.apple.DataObjectSalt\0");
    h.update(data);
    let mut b = vec![1u8];
    b.extend(h.finalize());
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn zip(files: &[(&str, &[u8])], stored: bool) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in files {
        let o = SimpleFileOptions::default().compression_method(if stored {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        });
        z.start_file(*name, o)?;
        z.write_all(data)?;
    }
    Ok(z.finish()?.into_inner())
}

const HEAD: &str =
    "imgName,fileChecksum,favorite,hidden,deleted,originalCreationDate,viewCount,importDate\n";

fn bring(
    to: &Path,
    from: &mut dyn Fetch,
    things: &[Thing],
    missing: &[String],
    want: Want,
) -> Result<Report, Trouble> {
    Folder::open(to)
        .map_err(|e| Trouble::End(e.to_string()))?
        .bring(things, missing, want, from, &|_| None, &mut |_| true)
}

fn names(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                walk(root, &e.path(), out);
            } else if let Ok(p) = e.path().strip_prefix(root) {
                out.push(p.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn a_whole_download() -> Any {
    let d = Dir::new("whole")?;
    let (beach, beach2, cake) = (
        jpeg(Some("2016:10:08 19:54:00"), "beach"),
        jpeg(
            Some("2019:01:02 09:00:00"),
            "another picture named the same",
        ),
        jpeg(None, "cake"),
    );
    let (scan, gone, secret) = (
        jpeg(Some("2021:03:03 10:00:00"), "a scan"),
        jpeg(None, "gone"),
        jpeg(None, "secret"),
    );
    let details1 = format!(
        "{HEAD}IMG_0001.JPG,{},yes,no,no,\"Saturday October 8,2016 5:54 PM GMT\",3,\"Sunday October 9,2016 1:00 AM GMT\"\n\
         CAKE.JPG,{},no,no,no,\"Monday May 4,2020 11:30 AM GMT\",0,\n\
         LOST.HEIC,AAAA,no,no,no,\"Monday May 4,2020 11:30 AM GMT\",0,\n",
        apple_sum(&beach),
        apple_sum(&cake)
    );
    let details2 = format!(
        "{HEAD}IMG_0001.JPG,,no,no,no,\"Wednesday January 2,2019 9:00 AM GMT\",0,\n\
         scan.jpg,,no,no,no,\"Friday June 12,1987 12:00 PM GMT\",0,\n\
         secret.jpg,,no,yes,no,\"Friday June 12,2020 12:00 PM GMT\",0,\n"
    );
    std::fs::write(
        d.0.join("iCloud Photos Part 1 of 3.zip"),
        zip(
            &[
                ("Photos/IMG_0001.JPG", &beach),
                ("Photos/IMG_0001.MOV", b"moving"),
                ("Photos/CAKE.JPG", &cake),
                ("Photos/Photo Details.csv", details1.as_bytes()),
                (
                    "Albums/Birthdays & more.csv",
                    b"Images\nCAKE.JPG\nscan.jpg\n",
                ),
                ("Albums/Which.csv", b"imgName\nIMG_0001.JPG\n"),
                ("Memories/On this day.csv", b"Images\nCAKE.JPG\n"),
                ("Recently Deleted/gone.jpg", &gone),
                ("Photos/notes.txt", b"hello"),
                ("__MACOSX/Photos/._CAKE.JPG", b"junk"),
            ],
            false,
        )?,
    )?;
    // the second inside another zip, which is how some of them come
    let inner = zip(
        &[
            ("Photos/IMG_0001.JPG", &beach2),
            ("Photos/scan.jpg", &scan),
            ("Photos/copy of cake.jpg", &cake),
            ("Photos/secret.jpg", &secret),
            ("Photos/Photo Details-1.csv", details2.as_bytes()),
        ],
        false,
    )?;
    std::fs::write(
        d.0.join("more.zip"),
        zip(&[("iCloud Photos Part 3 of 3.zip", &inner)], true)?,
    )?;

    let (mut e, plan) = Export::open(std::slice::from_ref(&d.0))?;
    assert_eq!(plan.missing, ["LOST.HEIC"]);
    assert_eq!(plan.parts_missing, ["Part 2 of 3"]);
    assert_eq!((plan.listed, plan.albums, plan.undated_rows), (6, 2, 0));
    // (the one in the album's own zip)
    assert_eq!(plan.unsure, 0);

    let to = Dir::new("whole-out")?;
    let r = bring(&to.0, &mut e, &plan.things, &plan.missing, Want::default())?;
    assert_eq!(r.failed, []);
    assert_eq!((r.of, r.here, r.new, r.twice), (6, 6, 6, 1));
    assert_eq!((r.favourites, r.albums, r.others), (1, 2, 1));
    assert_eq!((r.left_hidden, r.left_deleted, r.missing), (1, 1, 1));
    assert_eq!(r.as_listed, 2);
    assert!(!r.whole());
    assert_eq!(
        names(&to.0),
        [
            "2016/2016-10/IMG_0001.JPG",
            "2016/2016-10/IMG_0001.JPG.xmp",
            "2019/2019-01/IMG_0001.JPG",
            "2020/2020-05/CAKE.JPG",
            "2020/2020-05/CAKE.JPG.xmp",
            // (the video beside a listed picture, itself on no list: one Live Photo)
            "Live Photo videos/2016/2016-10/IMG_0001.MOV",
            MISSING,
            "Other files/notes.txt",
            LIST,
            "1987/1987-06/scan.jpg",
            "1987/1987-06/scan.jpg.xmp",
        ]
        .map(String::from)
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
    );
    // what's in the files is what Apple sent
    assert_eq!(
        std::fs::read(to.0.join("2016/2016-10/IMG_0001.JPG"))?,
        beach
    );
    assert_eq!(
        std::fs::read(to.0.join("2019/2019-01/IMG_0001.JPG"))?,
        beach2
    );
    let cake_note = std::fs::read_to_string(to.0.join("2020/2020-05/CAKE.JPG.xmp"))?;
    assert!(cake_note.contains("<rdf:li>Birthdays &amp; more</rdf:li>"));
    assert!(cake_note.contains("2020-05-04T11:30:00"), "{cake_note}");
    assert!(!cake_note.contains("On this day"));
    // its own date is right, give or take a time zone: only what it doesn't say is noted
    let beach_note = std::fs::read_to_string(to.0.join("2016/2016-10/IMG_0001.JPG.xmp"))?;
    assert!(beach_note.contains("<xmp:Rating>5") && !beach_note.contains("DateCreated"));

    // again: nothing to do, the same numbers
    let r2 = bring(&to.0, &mut e, &plan.things, &plan.missing, Want::default())?;
    assert_eq!(
        Report {
            new: 0,
            ..r.clone()
        },
        r2
    );
    // with the hidden and the deleted
    let all = Want {
        hidden: true,
        deleted: true,
    };
    let r3 = bring(&to.0, &mut e, &plan.things, &plan.missing, all)?;
    assert_eq!((r3.of, r3.here, r3.new), (8, 8, 2));
    assert!(to.0.join("Hidden/2020/2020-06/secret.jpg").exists());
    assert!(to.0.join("Recently deleted/No date/gone.jpg").exists());

    // the same picture in sight and deleted: one of each
    let copies = [
        Thing {
            deleted: true,
            ..asset("x", &[(Role::Main, "X.HEIC")])
        },
        Thing {
            key: "again".into(),
            ..asset("x", &[(Role::Main, "X.HEIC")])
        },
    ];
    let two = Dir::new("whole-two")?;
    let mut from = Pretend {
        stop_at: Cell::new(100),
    };
    bring(&two.0, &mut from, &copies, &[], all)?;
    assert!(two.0.join("2020/2020-09/X.HEIC").exists());
    assert!(two.0.join("Recently deleted/2020/2020-09/X.HEIC").exists());

    // every file read again; one changed is told
    let f = Folder::open(&to.0)?;
    assert_eq!(f.check(&mut |_| true)?, (8, vec![]));
    std::fs::write(to.0.join("2020/2020-05/CAKE.JPG"), b"something else")?;
    assert_eq!(
        f.check(&mut |_| true)?,
        (7, vec!["2020/2020-05/CAKE.JPG".to_string()])
    );
    Ok(())
}

/// The same library unzipped, asked for again later: nothing comes twice.
#[test]
fn unzipped_and_again() -> Any {
    let d = Dir::new("unzipped")?;
    let (a, b) = (jpeg(Some("2020:01:01 10:00:00"), "a"), jpeg(None, "b"));
    std::fs::create_dir_all(d.0.join("Photos"))?;
    std::fs::write(d.0.join("Photos/a.jpg"), &a)?;
    std::fs::write(d.0.join("Photos/b.jpg"), &b)?;
    // no list, and it doesn't say it's the picture's: a video that only shares its name
    std::fs::write(d.0.join("Photos/a.mov"), b"somebody else's")?;
    let to = Dir::new("unzipped-out")?;
    let (mut e, plan) = Export::open(std::slice::from_ref(&d.0))?;
    let r = bring(&to.0, &mut e, &plan.things, &[], Want::default())?;
    assert_eq!((r.of, r.here, r.undated, r.whole()), (2, 2, 1, true));
    assert_eq!(
        std::fs::read(to.0.join("No date/a.mov"))?,
        b"somebody else's"
    );
    let before = names(&to.0);
    // a later copy, zipped, with the favourite Apple now lists
    let z = d.0.join("later.zip");
    let list = format!("{HEAD}b.jpg,,yes,no,no,\"Monday May 4,2020 11:30 AM GMT\",0,\n");
    std::fs::write(
        &z,
        zip(
            &[
                ("a.jpg", &a),
                ("b.jpg", &b),
                ("Photo Details.csv", list.as_bytes()),
            ],
            false,
        )?,
    )?;
    let (mut e, plan) = Export::open(&[z])?;
    let r = bring(&to.0, &mut e, &plan.things, &[], Want::default())?;
    assert_eq!((r.of, r.here, r.twice, r.favourites), (2, 2, 0, 1));
    let after = names(&to.0);
    assert_eq!(after.len(), before.len() + 1);
    assert!(after.contains(&"No date/b.jpg.xmp".to_string()));
    Ok(())
}

/// A Photos library made up: what each file holds is its name.
struct Pretend {
    stop_at: Cell<usize>,
}

impl Fetch for Pretend {
    fn fetch(
        &mut self,
        part: &Part,
        to: &Path,
        going: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), Trouble> {
        let From::Photos(id, n) = &part.from else {
            return Err(Trouble::This("no".into()));
        };
        if id == "cloud" {
            return Err(Trouble::This("iCloud didn't send it".into()));
        }
        std::fs::write(to, format!("{id} {n}")).map_err(|e| Trouble::End(e.to_string()))?;
        self.stop_at.set(self.stop_at.get().saturating_sub(1));
        if self.stop_at.get() == 0 || !going(1) {
            return Err(Trouble::Stopped);
        }
        Ok(())
    }
}

fn asset(id: &str, files: &[(Role, &str)]) -> Thing {
    Thing {
        key: format!("photos:{id}"),
        taken: Some(1_600_000_000),
        parts: files
            .iter()
            .enumerate()
            .map(|(n, (role, name))| Part {
                role: *role,
                name: (*name).into(),
                from: From::Photos(id.into(), n),
                ..Part::default()
            })
            .collect(),
        ..Thing::default()
    }
}

#[test]
fn stops_and_goes_on() -> Any {
    let things = [
        asset(
            "one",
            &[
                (Role::Main, "IMG_1.HEIC"),
                (Role::Live, "IMG_1.MOV"),
                (Role::Before, "IMG_1.HEIC"),
            ],
        ),
        asset(
            "two",
            &[(Role::Main, "IMG_1.HEIC"), (Role::Raw, "IMG_1.DNG")],
        ),
        asset("cloud", &[(Role::Main, "IMG_2.HEIC")]),
        // its RAW would share a name with the first one's own picture, not with its RAW
        asset("three", &[(Role::Main, "IMG_1.JPG")]),
    ];
    let to = Dir::new("stops")?;
    let mut from = Pretend {
        stop_at: Cell::new(2),
    };
    assert_eq!(
        bring(&to.0, &mut from, &things, &[], Want::default()),
        Err(Trouble::Stopped)
    );
    for _ in 0..3 {
        from.stop_at.set(3);
        let _ = bring(&to.0, &mut from, &things, &[], Want::default());
    }
    from.stop_at.set(100);
    let r = bring(&to.0, &mut from, &things, &[], Want::default())?;
    assert_eq!((r.of, r.here, r.live, r.before), (4, 3, 1, 1));
    assert_eq!(
        r.failed,
        [(
            "IMG_2.HEIC".to_string(),
            "iCloud didn't send it".to_string()
        )]
    );
    assert!(!r.whole());
    let have: Vec<String> = names(&to.0)
        .into_iter()
        .filter(|n| !n.ends_with(".xmp") && n != LIST)
        .collect();
    assert_eq!(
        have,
        [
            "2020/2020-09/IMG_1 (2).HEIC",
            "2020/2020-09/IMG_1.HEIC",
            "2020/2020-09/IMG_1.JPG",
            "Before editing/2020/2020-09/IMG_1.HEIC",
            "Live Photo videos/2020/2020-09/IMG_1.MOV",
            "RAW/2020/2020-09/IMG_1 (2).DNG",
        ]
    );
    Ok(())
}

/// The computer went off between the file and its line: the file is found and listed, not brought twice.
#[test]
fn cut_off_before_it_was_listed() -> Any {
    let things = [asset("one", &[(Role::Main, "A.HEIC")])];
    let to = Dir::new("cut")?;
    let mut from = Pretend {
        stop_at: Cell::new(100),
    };
    bring(&to.0, &mut from, &things, &[], Want::default())?;
    let list = to.0.join(LIST);
    let half = std::fs::read(&list)?;
    std::fs::write(&list, &half[..half.len() / 2])?;
    let r = bring(&to.0, &mut from, &things, &[], Want::default())?;
    assert_eq!((r.of, r.here, r.whole()), (1, 1, true));
    assert_eq!(
        names(&to.0),
        ["2020/2020-09/A.HEIC", "2020/2020-09/A.HEIC.xmp", LIST]
    );
    // a file somebody took away comes again
    std::fs::remove_file(to.0.join("2020/2020-09/A.HEIC"))?;
    let r = bring(&to.0, &mut from, &things, &[], Want::default())?;
    assert_eq!((r.here, r.new), (1, 1));
    Ok(())
}

#[test]
fn no_room() -> Any {
    let to = Dir::new("room")?;
    let mut from = Pretend {
        stop_at: Cell::new(100),
    };
    let r = Folder::open(&to.0)?.bring(
        &[asset("one", &[(Role::Main, "A.HEIC")])],
        &[],
        Want::default(),
        &mut from,
        &|_| Some(1000),
        &mut |_: &Going| true,
    );
    assert!(matches!(r, Err(Trouble::End(e)) if e.contains("Free some room")));
    Ok(())
}

#[test]
fn a_damaged_zip_says_so() -> Any {
    let d = Dir::new("damaged")?;
    let whole = zip(&[("a.jpg", &jpeg(None, "a"))], false)?;
    let p = d.0.join("Part 1 of 1.zip");
    std::fs::write(&p, &whole[..whole.len() / 2])?;
    let e = Export::open(&[p]).err().unwrap_or_default();
    assert!(e.contains("Download it again"), "{e}");
    Ok(())
}

#[test]
fn names_that_are_safe() {
    for (from, to) in [
        ("../../etc/passwd", "passwd"),
        ("a:b?.jpg", "a b.jpg"),
        (".hidden.jpg", "hidden.jpg"),
        ("", "Untitled"),
        ("CON.jpg", "CON_.jpg"),
        ("Geburtstag März.heic", "Geburtstag März.heic"),
    ] {
        assert_eq!(safe_name(from), to, "{from}");
    }
    assert!(safe_name(&format!("{}.jpg", "ä".repeat(400))).len() <= 200);
}

#[test]
fn apple_dates() {
    for t in [
        "Saturday October 8,2016 5:54 PM GMT",
        "Saturday October 8, 2016 5:54 PM GMT",
        "2016-10-08T17:54:00Z",
    ] {
        assert_eq!(
            when::apple(t).map(when::iso).as_deref(),
            Some("2016-10-08T17:54:00Z"),
            "{t}"
        );
    }
    assert_eq!(when::apple("some day"), None);
}

/// The helper's side of the pipe, played by a shell script.
#[cfg(unix)]
#[test]
fn photos_through_a_helper() -> Any {
    use crate::library::Photos;
    let d = Dir::new("helper")?;
    let script = r#"while read l; do case "$l" in
*list*) echo '{"thing":{"key":"photos:x","taken":1600000000,"parts":[{"role":"main","name":"X.HEIC","from":{"photos":["x",0]}}]}}'; echo '{"done":true,"some":true}';;
*'"x"'*) echo '{"at":0.5}'; f=$(echo "$l" | sed 's/.*"to":"\([^"]*\)".*/\1/'); printf hello > "$f"; echo '{"done":true}';;
*) exit 3;; esac; done"#;
    let mut p = Photos::new(move || {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", script]);
        c
    });
    let things = p.list(&mut |_| true)?;
    assert!(p.some);
    let r = bring(&d.0, &mut p, &things, &[], Want::default())?;
    assert_eq!((r.here, r.whole()), (1, true));
    assert_eq!(std::fs::read(d.0.join("2020/2020-09/X.HEIC"))?, b"hello");
    // macOS ended it
    let gone = Part {
        from: From::Photos("y".into(), 0),
        ..Part::default()
    };
    let e = p.fetch(&gone, &d.0.join("y"), &mut |_| true);
    assert!(matches!(e, Err(Trouble::End(m)) if m.contains("Allow Full Access")));
    Ok(())
}

/// Google's JSON for a picture.
fn google(title: &str, at: i64, more: &str) -> Vec<u8> {
    format!(
        r#"{{"title":"{title}","description":"","photoTakenTime":{{"timestamp":"{at}"}},
        "geoData":{{"latitude":0.0,"longitude":0.0}}{more}}}"#
    )
    .into_bytes()
}

#[test]
fn googles_download() -> Any {
    let d = Dir::new("takeout")?;
    let (summer, plain, live, moves, dark, long) = (
        jpeg(Some("2019:07:14 12:00:00"), "summer"),
        jpeg(None, "scan"),
        jpeg(None, "live"),
        jpeg(None, "live video"),
        jpeg(None, "edited"),
        jpeg(None, "long name"),
    );
    let twin = jpeg(None, "twin");
    let y19 = "Takeout/Google Photos/Photos from 2019";
    let album = "Takeout/Google Photos/Summer 2019";
    // a name Google cut at 47, and its JSON at 46
    let whole = "A very long name that somebody gave to a picture once.jpg";
    let cut = "A very long name that somebody gave to a pictur.jpg";
    let one = zip(
        &[
            (&format!("{y19}/IMG_1.jpg"), &summer),
            (
                &format!("{y19}/IMG_1.jpg.supplemental-metadata.json"),
                &google(
                    "IMG_1.jpg",
                    1_563_105_600,
                    r#","favorited":true,"people":[{"name":"John"}],"geoDataExif":{"latitude":52.37,"longitude":4.89}"#,
                ),
            ),
            (&format!("{y19}/IMG_1(1).jpg"), &twin),
            (
                &format!("{y19}/IMG_1.jpg.supplemental-metadata(1).json"),
                &google("IMG_1.jpg", 1_546_300_800, r#","archived":true"#),
            ),
            (&format!("{y19}/IMG_2.HEIC"), &live),
            (&format!("{y19}/IMG_2.MP4"), &moves),
            (&format!("{y19}/IMG_3.jpg"), &plain),
            (&format!("{y19}/IMG_3-edited.jpg"), &dark),
            (&format!("{y19}/{cut}"), &long),
            (
                &format!("{y19}/A very long name that somebody gave to a pictu.json"),
                &google(whole, 1_563_300_000, ""),
            ),
        ],
        false,
    )?;
    let two = zip(
        &[
            // told about in one zip, there in the other
            (
                &format!("{y19}/IMG_2.HEIC.supplemental-metada.json"),
                &google("IMG_2.HEIC", 1_563_200_000, ""),
            ),
            (
                &format!("{y19}/IMG_3.jpg.json"),
                &google(
                    "IMG_3.jpg",
                    1_563_210_000,
                    r#","description":"The old pier""#,
                )
                .into_iter()
                .collect::<Vec<_>>(),
            ),
            (
                &format!("{album}/metadata.json"),
                br#"{"title":"Summer 2019","access":"protected"}"#,
            ),
            (&format!("{album}/IMG_1.jpg"), &summer),
            (
                &format!("{album}/IMG_1.jpg.supplemental-metadata.json"),
                &google("IMG_1.jpg", 1_563_105_600, ""),
            ),
            (
                &format!("{y19}/gone.jpg.supplemental-metadata.json"),
                &google("gone.jpg", 1_563_105_601, ""),
            ),
            (
                &format!("{y19}/binned.jpg.supplemental-metadata.json"),
                &google("binned.jpg", 1_563_105_602, r#","trashed":true"#),
            ),
            (
                "Takeout/Google Photos/user-generated-memory-titles.json",
                b"{}",
            ),
            ("Takeout/Drive/holiday.jpg", &plain),
        ],
        false,
    )?;
    let from = d.0.join("in");
    std::fs::create_dir_all(&from)?;
    std::fs::write(from.join("takeout-20260101T101010Z-001.zip"), one)?;
    std::fs::write(from.join("takeout-20260101T101010Z-003.zip"), two)?;
    let (mut e, plan) = Export::open(&[from])?;
    assert!(plan.google);
    assert_eq!(plan.parts_missing, ["takeout-20260101T101010Z-002.zip"]);
    assert_eq!(plan.missing, ["gone.jpg"]);
    assert_eq!(plan.albums, 1);
    assert_eq!(plan.things.len(), 5, "{:#?}", plan.things);

    let to = d.0.join("out");
    let r = bring(&to, &mut e, &plan.things, &plan.missing, Want::default())?;
    assert_eq!((r.of, r.here, r.live, r.before), (5, 5, 1, 1), "{r:?}");
    assert_eq!((r.favourites, r.albums, r.undated), (1, 1, 0), "{r:?}");
    let all = names(&to);
    for n in [
        "2019/2019-07/IMG_1.jpg",
        "2019/2019-07/IMG_1.jpg.xmp",
        "2019/2019-01/IMG_1(1).jpg",
        "2019/2019-07/IMG_2.HEIC",
        "Live Photo videos/2019/2019-07/IMG_2.MP4",
        "2019/2019-07/IMG_3-edited.jpg",
        "2019/2019-07/A very long name that somebody gave to a picture once.jpg",
    ] {
        assert!(all.iter().any(|x| x == n), "{n} in {all:#?}");
    }
    let said = std::fs::read_to_string(to.join("2019/2019-07/IMG_1.jpg.xmp"))?;
    for w in ["John", "Summer 2019", "<xmp:Rating>5", "52,22.2"] {
        assert!(said.contains(w), "{w} in {said}");
    }
    let said = std::fs::read_to_string(to.join("2019/2019-07/IMG_3-edited.jpg.xmp"))?;
    assert!(said.contains("The old pier"), "{said}");
    let list = std::fs::read_to_string(to.join(LIST))?;
    assert!(list.contains(r#""archived":true"#), "{list}");
    // again: nothing new
    let r = bring(&to, &mut e, &plan.things, &plan.missing, Want::default())?;
    assert_eq!((r.new, r.here), (0, 5));
    Ok(())
}

#[test]
fn a_year_is_not_an_album() -> Any {
    let d = Dir::new("takeout-de")?;
    let from = d.0.join("Takeout/Google Fotos");
    for (dir, title) in [
        ("Fotos von 2020", "Fotos von 2020"),
        ("Paris 2019", "Paris 2019"),
    ] {
        let f = from.join(dir);
        std::fs::create_dir_all(&f)?;
        std::fs::write(
            f.join("Metadaten.json"),
            format!(r#"{{"title":"{title}"}}"#),
        )?;
        std::fs::write(f.join("a.jpg"), jpeg(None, title))?;
        std::fs::write(f.join("a.jpg.json"), google("a.jpg", 1_580_000_000, ""))?;
    }
    let (_, plan) = Export::open(&[d.0.join("Takeout")])?;
    assert!(plan.google);
    let mut albums: Vec<_> = plan.things.iter().flat_map(|t| t.albums.clone()).collect();
    albums.dedup();
    assert_eq!(albums, ["Paris 2019"]);
    Ok(())
}
