use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::json;
use zip::write::SimpleFileOptions;

use crate::bring::{Folder, Report, relative, safe};
use crate::files::Files;
use crate::{App, Trouble, md, notion, plain, when};

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let p = base.join(format!("fusion-notes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Home(p)
    }

    fn at(&self, p: &str) -> PathBuf {
        self.0.join(p)
    }

    fn read(&self, p: &str) -> String {
        std::fs::read_to_string(self.at(p))
            .unwrap_or_else(|e| panic!("{p}: {e}\n{:#?}", self.all()))
    }

    /// Everything brought, by path.
    fn all(&self) -> Vec<String> {
        fn walk(d: &Path, root: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    walk(&e.path(), root, out);
                } else {
                    let p = e
                        .path()
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    out.push(p.replace('\\', "/"));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.at("out"), &self.at("out"), &mut out);
        out.sort();
        out
    }

    fn bring(&self, given: &[&str]) -> Report {
        self.try_bring(given, &mut |_| true).unwrap()
    }

    fn try_bring(
        &self,
        given: &[&str],
        going: &mut dyn FnMut(&crate::bring::Going) -> bool,
    ) -> Result<Report, Trouble> {
        let given: Vec<PathBuf> = given.iter().map(|g| self.at(g)).collect();
        let mut f = Files::open(&given, &self.at("work"))?;
        let mut to = Folder::open(&self.at("out"), &self.at("notes.jsonl")).unwrap();
        let app = crate::sniff(&f)?;
        let known = to.list.lines.keys().cloned().collect();
        let (reader, plan) = crate::plan(&mut f, app, known)?;
        to.bring(&mut f, &*reader, &plan, &|_| Some(1 << 40), going)
    }

    fn line(&self, key: &str) -> crate::bring::Line {
        crate::bring::List::open(&self.at("notes.jsonl"))
            .unwrap()
            .lines[key]
            .clone()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn zipped(files: &[(&str, &[u8])], stored: bool) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let how = if stored {
        zip::CompressionMethod::Stored
    } else {
        zip::CompressionMethod::Deflated
    };
    let at = zip::DateTime::from_date_and_time(2024, 3, 5, 10, 20, 30).unwrap();
    let o = SimpleFileOptions::default()
        .compression_method(how)
        .last_modified_time(at);
    for (n, b) in files {
        z.start_file(*n, o).unwrap();
        z.write_all(b).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn html(t: &str) -> String {
    md::html(t, &mut |_, _| None)
}

#[test]
fn dates() {
    assert_eq!(
        when::iso(when::civil(2024, 2, 29, 1, 2, 3)),
        "2024-02-29T01:02:03Z"
    );
    assert_eq!(
        when::of_words("January 4, 2024 3:00 PM"),
        Some((when::civil(2024, 1, 4, 15, 0, 0), true))
    );
    assert_eq!(
        when::of_words("4 Jan 2024"),
        Some((when::civil(2024, 1, 4, 0, 0, 0), false))
    );
    assert_eq!(
        when::field("January 4, 2024 → January 6, 2024"),
        Some(json!(["2024-01-04", "2024-01-06"]))
    );
    assert_eq!(
        when::of_iso("2021-03-04T05_06_07Z"),
        Some(when::civil(2021, 3, 4, 5, 6, 7))
    );
    assert_eq!(
        when::of_iso("2021-03-04T05:00:00.000+02:00"),
        Some(when::civil(2021, 3, 4, 3, 0, 0))
    );
    for no in [
        "",
        "Marching",
        "12",
        "2024-13-40",
        "é2024-01-0",
        "Mayor 5 2020",
    ] {
        assert_eq!(when::of_words(no), None, "{no}");
    }
}

#[test]
fn words_of_html() {
    assert_eq!(
        html("<h2>Plan</h2><p>One <b>two </b><i>three</i><br>four</p>"),
        "## Plan\n\nOne **two** *three*  \nfour"
    );
    assert_eq!(
        html(
            "<ul><li>a<ul><li>b</li></ul></li><li>c</li></ul><ol start=3><li>x</li><li>y</li></ol>"
        ),
        "- a\n  - b\n- c\n\n3. x\n4. y"
    );
    // Notion's boxes, and Trilium's
    assert_eq!(
        html(
            r#"<ul class="to-do-list"><li><div class="checkbox checkbox-on"></div><span class="to-do-children-checked">Pack</span></li></ul>"#
        ),
        "- [x] Pack"
    );
    assert_eq!(
        html(
            r#"<ul class="todo-list"><li><label class="todo-list__label"><input type="checkbox" disabled><span>Book</span></label></li></ul>"#
        ),
        "- [ ] Book"
    );
    assert_eq!(
        html(
            "<table><tbody><tr><td>A</td><td>B|b</td></tr><tr><td><p>1</p><p>2</p></td><td></td></tr></tbody></table>"
        ),
        "| A | B\\|b |\n| --- | --- |\n| 1<br>2 |  |"
    );
    assert_eq!(
        html(r#"<pre><code class="language-text-x-python">if a:<br>  b = "`"</code></pre>"#),
        "```python\nif a:\n  b = \"`\"\n```"
    );
    assert_eq!(
        html("<p>2 * 3 [x] # not</p><p># hash</p><p>- dash</p><p>1. one</p><p>snake_case _x_</p>"),
        "2 \\* 3 \\[x\\] # not\n\n\\# hash\n\n\\- dash\n\n1\\. one\n\nsnake_case \\_x\\_"
    );
    assert_eq!(
        html(r#"<details><summary>More</summary><p>Inside</p></details>"#),
        "- More\n\n  Inside"
    );
    assert_eq!(
        html(
            r#"<figure class="callout"><div><span class="icon">💡</span></div><div>Mind the gap</div></figure>"#
        ),
        "> 💡 Mind the gap"
    );
    assert_eq!(
        html(r#"<a href="https://example.org/a (b)">see</a><img src="x y.png" alt="A dog">"#),
        "[see](https://example.org/a%20%28b%29)![A dog](x%20y.png)"
    );
    assert_eq!(html(r#"<span class="math-tex">\(x^2\)</span>"#), "$x^2$");
    // far down is still read, and doesn't run out of room
    let deep = format!("{}deep{}", "<div>".repeat(3_000), "</div>".repeat(3_000));
    assert_eq!(html(&deep), "deep");
}

#[test]
fn links_of_markdown() {
    let mut seen = Vec::new();
    let out = md::markdown(
        "[a](One%20two.md) ![p](<pic (1).png> \"T\") [![i](in.png)](out.md) `[no](x.md)` [[Wiki|words]] [e](https://e.org)",
        &mut |l, image| {
            seen.push((l.to_string(), image));
            (!l.starts_with("http")).then(|| "X".to_string())
        },
    );
    assert_eq!(
        out,
        "[a](X) ![p](X \"T\") [![i](in.png)](X) `[no](x.md)` [words](X) [e](https://e.org)"
            .replace("![i](in.png)", "![i](X)")
    );
    assert_eq!(seen.len(), 6);
    assert_eq!(
        md::asides("a\n<aside>\n💡 Mind\n\nthis\n</aside>\nb"),
        "a\n> 💡 Mind\n>\n> this\nb"
    );
}

#[test]
fn names() {
    assert_eq!(safe("a/b:c?"), "a b c");
    assert_eq!(safe("..."), "Untitled");
    assert_eq!(safe("con"), "con note");
    assert_eq!(relative("A/B", "A/C/d.md"), "../C/d.md");
    assert_eq!(relative("", "A/d.md"), "A/d.md");
    assert_eq!(relative("A", "A.md"), "../A.md");
    let id = "0123456789abcdef0123456789abcdef";
    assert_eq!(
        notion::id_of(&format!("Trip {id}_all")),
        ("Trip", Some(id.into()))
    );
    assert_eq!(notion::id_of("Trip"), ("Trip", None));
    assert_eq!(plain::root_name(&["Vault (2).zip".into()]), "Vault");
}

const META: &str = r#"{"formatVersion":2,"appVersion":"0.95.0","files":[{"isClone":false,"noteId":"root","notePath":["root"],"title":"root","type":"text","dirFileName":"root","children":[
 {"noteId":"trips","title":"Trips","type":"book","mime":"","dirFileName":"Trips","attributes":[{"type":"label","name":"area","value":"travel","isInheritable":true}],
  "children":[
   {"noteId":"lisbon","title":"Lisbon","type":"text","mime":"text/html","format":"html","dataFileName":"Lisbon.html","dirFileName":"Lisbon",
    "attributes":[{"type":"label","name":"packed","value":""},{"type":"label","name":"cost","value":"120"},{"type":"label","name":"iconClass","value":"bx bx-map"},
      {"type":"relation","name":"with","value":"harper"},{"type":"relation","name":"internalLink","value":"harper"},{"type":"label","name":"dateNote","value":"2023-05-06"}],
    "attachments":[{"attachmentId":"att1","title":"map.png","role":"image","mime":"image/png","dataFileName":"Lisbon_map.png"},
                   {"attachmentId":"att2","title":"ticket.pdf","role":"file","mime":"application/pdf","dataFileName":"Lisbon_ticket.pdf"}],
    "children":[{"noteId":"script","title":"Script","type":"code","mime":"text/x-python","dataFileName":"Script.py"}]},
   {"isClone":true,"noteId":"harper","title":"Harper","type":"text","format":"html","dataFileName":"Harper.clone.html"},
   {"noteId":"secret","title":"[protected]","type":"text","format":"html","dataFileName":"secret.html"}]},
 {"noteId":"people","title":"People","type":"text","format":"html","dataFileName":"People.html","dirFileName":"People","attributes":[{"type":"label","name":"label:cost","value":"promoted,single,number","isInheritable":true}],
  "children":[{"noteId":"harper","title":"Harper","type":"text","format":"html","dataFileName":"Harper.html"}]}
]},{"noImport":true,"dataFileName":"style.css"}]}"#;

fn trilium() -> Vec<u8> {
    let page = |t: &str, b: &str| {
        format!(
            "<html><head><title data-trilium-title>{t}</title></head><body><div class=\"content\"><h1 data-trilium-h1>{t}</h1><div class=\"ck-content\">{b}</div></div></body></html>"
        )
    };
    let lisbon = page(
        "Lisbon",
        r##"<h2>Day one</h2><p>With <a class="reference-link" href="../People/Harper.html">Harper</a> and <a href="#root/people/harper">again</a>.</p><img src="Lisbon_map.png"><section class="include-note" data-note-id="script">&nbsp;</section><p><a href="Gone.html">gone</a></p>"##,
    );
    zipped(
        &[
            ("!!!meta.json", META.as_bytes()),
            ("root/Trips/Lisbon.html", lisbon.as_bytes()),
            ("root/Trips/Lisbon_map.png", b"png"),
            ("root/Trips/Lisbon_ticket.pdf", b"%PDF"),
            ("root/Trips/Lisbon/Script.py", b"print(1)\n"),
            ("root/Trips/Harper.clone.html", b"clone"),
            ("root/Trips/secret.html", b""),
            ("root/People.html", page("People", "").as_bytes()),
            (
                "root/People/Harper.html",
                page("Harper", "<p>Plays the cello.</p>").as_bytes(),
            ),
        ],
        false,
    )
}

#[test]
fn trilium_whole() {
    let h = Home::new("trilium");
    std::fs::write(h.at("notes.trilium"), trilium()).unwrap();
    let r = h.bring(&["notes.trilium"]);
    assert_eq!(r.failed, []);
    assert_eq!((r.notes, r.files, r.new), (5, 2, 7), "{r:?}");
    assert_eq!(r.left.len(), 1, "{:?}", r.left);
    let t = h.read("out/Trips/Lisbon.md");
    assert!(t.starts_with("---\ntitle: \"Lisbon\"\ncreated: 2023-05-06T00:00:00Z\nupdated: 2024-03-05T10:20:30Z\ntags:\n- \"packed\"\nfields:\n"), "{t}");
    for has in [
        "\"cost\": 120",
        "\"area\": \"travel\"",
        "- **with:** [Harper](../People/Harper.md)",
        "## Day one",
        "With [Harper](../People/Harper.md) and [again](../People/Harper.md).",
        "![](Lisbon/map.png)",
        "[Script](Lisbon/Script.md)",
        "[gone](Gone.html)",
        "**Files**\n\n- [ticket.pdf](Lisbon/ticket.pdf)",
    ] {
        assert!(t.contains(has), "{has}\n{t}");
    }
    assert!(
        !t.contains("iconClass")
            && !t.contains("internalLink")
            && t.matches("# Lisbon").count() == 1,
        "{t}"
    );
    assert!(
        h.read("out/People/Harper.md")
            .contains("- **Also in:** [Trips](../Trips.md)")
    );
    assert!(
        h.read("out/Trips/Lisbon/Script.md")
            .contains("```python\nprint(1)\n```")
    );
    let l = h.line("trilium:script");
    assert_eq!(
        (l.folder.clone(), l.groups[0].name.as_str()),
        (vec!["Lisbon".to_string()], "Trips")
    );
    assert_eq!(h.line("trilium:lisbon").loose, ["Gone.html"]);
    // the same again: nothing to do, nothing twice
    let (before, list) = (h.all(), h.read("notes.jsonl"));
    let r = h.bring(&["notes.trilium"]);
    assert_eq!((r.new, r.changed, r.same), (0, 0, 7));
    assert_eq!((h.all(), h.read("notes.jsonl")), (before, list));
}

const TRIP: &str = "11111111111111111111111111111111";
const DB: &str = "22222222222222222222222222222222";
const ROW: &str = "33333333333333333333333333333333";
const FAR: &str = "44444444444444444444444444444444";

#[test]
fn notion_in_parts() {
    let h = Home::new("notion");
    let trip = format!(
        "# Trip plan\n\nSee [the far page](Trip%20plan/Far%20page%20{FAR}.md) and ![](Trip%20plan/photo.png)\n\n<aside>\n💡 Mind the tide\n</aside>\n\n- [ ] Pack\n\n[Bookings](Trip%20plan/Bookings%20{DB}.csv)\n"
    );
    let csv = "\u{feff}Name,Status,Cost,Paid,When,Tags,Trip,Created time\nFerry,Done,120,Yes,\"January 4, 2024\",\"sea, early\",Trip plan (../Trip%20plan%2011111111111111111111111111111111.md),\"January 2, 2024 9:00 AM\"\nHotel,Open,80.5,No,,,,\"January 3, 2024 9:00 AM\"\n";
    let row = format!(
        "# Ferry\n\nStatus: Done\nCost: 120\nPaid: Yes\nWhen: January 4, 2024\nTags: sea, early\nTrip: Trip plan (../../Trip%20plan%20{TRIP}.md)\nCreated time: January 2, 2024 9:00 AM\n\nLeaves at nine.\n"
    );
    let wrap = |p: &str| format!("Export-0a0a0a0a-0b0b-0c0c-0d0d-0e0e0e0e0e0e/{p}");
    let a = zipped(
        &[
            (&wrap(&format!("Trip plan {TRIP}.md")), trip.as_bytes()),
            (&wrap("Trip plan/photo.png"), b"png"),
            (
                &wrap(&format!("Trip plan/Bookings {DB}.csv")),
                csv.as_bytes(),
            ),
            (
                &wrap(&format!("Trip plan/Bookings {DB}_all.csv")),
                csv.as_bytes(),
            ),
            (
                &wrap(&format!("Trip plan/Bookings/Ferry {ROW}.md")),
                row.as_bytes(),
            ),
        ],
        false,
    );
    let b = zipped(
        &[(
            &wrap(&format!("Trip plan/Far page {FAR}.md")),
            b"# Far page\n\nHello",
        )],
        false,
    );
    // one kept as it is, one packed again; and the two of them in a zip
    let outer = zipped(&[("ExportBlock-x-Part-1.zip", &a)], true);
    std::fs::write(h.at("one.zip"), outer).unwrap();
    std::fs::write(
        h.at("two.zip"),
        zipped(&[("ExportBlock-x-Part-2.zip", &b)], false),
    )
    .unwrap();

    // a part alone first: its link waits for the other
    let r = h.bring(&["one.zip"]);
    assert_eq!(
        (r.failed.len(), r.notes, r.files, r.tables, r.loose),
        (0, 3, 1, 1, 1),
        "{r:?}"
    );
    assert_eq!(plain::quick(&h.at("one.zip")), Some(App::Notion));
    // the other part by itself, and its link is mended in the first; then both
    let r = h.bring(&["two.zip"]);
    assert_eq!((r.new, r.changed), (1, 1), "{r:?}");
    let r = h.bring(&["one.zip", "two.zip"]);
    assert_eq!((r.new, r.changed, r.loose), (0, 0, 0), "{r:?}");
    assert_eq!(
        h.all(),
        [
            "Trip plan/Bookings/Ferry.md",
            "Trip plan/Bookings.md",
            "Trip plan/Far page.md",
            "Trip plan/photo.png",
            "Trip plan.md"
        ]
        .map(String::from)
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
    );
    let t = h.read("out/Trip plan.md");
    for has in [
        "[the far page](Trip%20plan/Far%20page.md)",
        "![](Trip%20plan/photo.png)",
        "> 💡 Mind the tide",
        "- [ ] Pack",
        "[Bookings](Trip%20plan/Bookings.md)",
    ] {
        assert!(t.contains(has), "{has}\n{t}");
    }
    let t = h.read("out/Trip plan/Bookings/Ferry.md");
    for has in [
        "created: 2024-01-02T09:00:00Z",
        "tags:\n- \"sea\"\n- \"early\"",
        "\"Cost\": 120",
        "\"Paid\": true",
        "\"When\": \"2024-01-04\"",
        "- **Trip:** [Trip plan](../../Trip%20plan.md)",
        "Leaves at nine.",
    ] {
        assert!(t.contains(has), "{has}\n{t}");
    }
    assert!(!t.contains("Cost: 120\nPaid"), "{t}");
    let l = h.line(&format!("notion:{ROW}"));
    assert_eq!(l.about.types["Paid"], "boolean");
    assert_eq!(
        l.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
        ["Trip plan", "Bookings"]
    );
    assert_eq!(
        l.about
            .fields
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["Status", "Cost", "Paid", "When", "Tags", "Trip"]
    );
    assert!(
        h.read("out/Trip plan/Bookings.md")
            .contains("| [Ferry](Bookings/Ferry.md) | Done | 120 |"),
        "{}",
        h.read("out/Trip plan/Bookings.md")
    );
    assert!(
        std::fs::read_dir(h.at("work")).unwrap().next().is_none(),
        "unpacked parts are gone"
    );
}

#[test]
fn notion_as_html() {
    let h = Home::new("notion-html");
    let row = format!(
        r#"<html><head><title>Ferry</title></head><body><article id="{ROW}" class="page sans"><header><h1 class="page-title">Ferry</h1><p class="page-description"></p><table class="properties"><tbody>
<tr class="property-row property-row-status"><th><span class="icon property-icon"><svg></svg></span>Status</th><td><span class="status-value select-value-color-green"><div class="status-dot"></div>Done</span></td></tr>
<tr class="property-row property-row-multi_select"><th>Tags</th><td><span class="selected-value">sea</span><span class="selected-value">early</span></td></tr>
<tr class="property-row property-row-checkbox"><th>Paid</th><td><div class="checkbox checkbox-on"></div></td></tr>
<tr class="property-row property-row-relation"><th>Trip</th><td><a href="../../Trip%20plan%20{TRIP}.html"><span class="icon">✈️</span>Trip plan</a></td></tr>
<tr class="property-row property-row-last_edited_time"><th>Last edited time</th><td><time>@January 4, 2024 3:00 PM</time></td></tr>
</tbody></table></header><div class="page-body"><p>Leaves at nine. <a href="https://www.notion.so/Trip-plan-{TRIP}?pvs=21">Back</a></p></div></article></body></html>"#
    );
    let z = zipped(
        &[
            ("index.html", b"<html><body>Everything</body></html>"),
            (&format!("Trip plan {TRIP}.html"), format!(r#"<article><header><h1 class="page-title">Trip plan</h1></header><div class="page-body"><p>Go</p><a href="Trip%20plan%20{TRIP}/Bookings%20{DB}.html">Bookings</a></div></article>"#).as_bytes()),
            (&format!("Trip plan {TRIP}/Bookings {DB}.html"), format!(r#"<article><header><h1 class="page-title">Bookings</h1></header><div class="page-body"><table class="collection-content"><thead><tr><th>Name</th><th>Status</th></tr></thead><tbody><tr><td class="cell-title"><a href="Bookings%20{DB}/Ferry%20{ROW}.html">Ferry</a></td><td>Done</td></tr></tbody></table></div></article>"#).as_bytes()),
            (&format!("Trip plan {TRIP}/Bookings {DB}/Ferry {ROW}.html"), row.as_bytes()),
        ],
        false,
    );
    std::fs::write(h.at("Export-1.zip"), z).unwrap();
    assert_eq!(plain::quick(&h.at("Export-1.zip")), Some(App::Notion));
    let r = h.bring(&["Export-1.zip"]);
    assert_eq!((r.notes, r.failed.len(), r.loose), (3, 0, 0), "{r:?}");
    let t = h.read("out/Trip plan/Bookings/Ferry.md");
    for has in [
        "updated: 2024-01-04T15:00:00Z",
        "- **Status:** Done",
        "- **Paid:** Yes",
        "Trip plan](../../Trip%20plan.md)",
        "[Back](../../Trip%20plan.md)",
        "- \"early\"",
    ] {
        assert!(t.contains(has), "{has}\n{t}");
    }
    assert!(
        h.read("out/Trip plan/Bookings.md")
            .contains("| [Ferry](Bookings/Ferry.md) | Done |")
    );
}

#[test]
fn a_changed_note_stays_and_a_stop_goes_on() {
    let h = Home::new("stay");
    let v = |t: &str| {
        zipped(
            &[
                ("Vault/a.md", t.as_bytes()),
                (
                    "Vault/b.md",
                    b"---\ntags: [x, y]\nmood: 3\n---\nSee [[a]] and [[c#Part|see]]\n",
                ),
                ("Vault/in/c.md", b"# Cee\nwords"),
            ],
            false,
        )
    };
    std::fs::write(h.at("Vault.zip"), v("one")).unwrap();
    let mut n = 0;
    let e = h.try_bring(&["Vault.zip"], &mut |_| {
        n += 1;
        n < 3
    });
    assert_eq!(e, Err(Trouble::Stopped));
    assert_eq!(h.all().len(), 1);
    let r = h.bring(&["Vault.zip"]);
    assert_eq!((r.new, r.same), (2, 1));
    assert_eq!(h.all(), ["Vault/a.md", "Vault/b.md", "Vault/in/c.md"]);
    let t = h.read("out/Vault/b.md");
    assert!(
        t.contains("See [a](a.md) and [see](in/c.md#Part)")
            && t.contains("- **mood:** 3")
            && t.contains("- \"y\""),
        "{t}"
    );
    // the person writes in one, and it changes in the app as well
    std::fs::write(h.at("out/Vault/a.md"), "mine").unwrap();
    std::fs::write(h.at("Vault.zip"), v("two")).unwrap();
    let r = h.bring(&["Vault.zip"]);
    assert_eq!((r.kept, r.changed, r.same), (1, 0, 2));
    assert_eq!(h.read("out/Vault/a.md"), "mine");
}

#[test]
fn apple_from_its_download() {
    let h = Home::new("icloud");
    let z = zipped(
        &[
            (
                "iCloud Notes/Notes/Garden/Garden-2021-03-04T05_06_07Z.txt",
                "Garden\nWater the beans\n◦ Buy seed".as_bytes(),
            ),
            ("iCloud Notes/Notes/Garden/plot.jpg", b"jpg"),
            (
                "iCloud Notes/Notes/Work/Standup/Standup.txt",
                b"Standup\nHello",
            ),
            ("iCloud Notes/Recently Deleted/Old/Old.txt", b"Old"),
        ],
        false,
    );
    std::fs::write(h.at("iCloud Notes.zip"), z).unwrap();
    let r = h.bring(&["iCloud Notes.zip"]);
    assert_eq!(
        (r.notes, r.files, r.left.len()),
        (2, 1, 1),
        "{r:?} {:#?}",
        h.all()
    );
    let t = h.read("out/Garden.md");
    assert!(
        t.contains("created: 2021-03-04T05:06:07Z")
            && t.contains("- [ ] Buy seed")
            && t.contains("[plot.jpg](Garden/plot.jpg)"),
        "{t}"
    );
    assert_eq!(
        h.line("apple:Work/Standup/Standup.txt").groups[0].name,
        "Work"
    );
}

#[cfg(unix)]
#[test]
fn apple_from_the_app() {
    use std::os::unix::fs::PermissionsExt as _;
    let h = Home::new("app");
    // stands for osascript: it answers as Notes would
    let fake = h.at("osascript");
    std::fs::write(
        &fake,
        r#"#!/bin/sh
cat > /dev/null
shift 3
if [ "$1" = list ]; then
  echo '[{"id":"x1","name":"Garden","folder":["iCloud","Home"],"created":1600000000000,"changed":1700000000000,"locked":false},{"id":"x2","name":"Safe","folder":["iCloud","Home"],"locked":true},{"id":"x3","name":"Gone","folder":["iCloud","Recently Deleted"]}]'
else
  dir=$2; shift 2; out=
  while [ $# -gt 1 ]; do
    printf '<div><h1>Garden</h1></div><div>Beans</div><object><table><tbody><tr><td><div>A</div></td><td><div>B</div></td></tr></tbody></table></object><img src="data:image/png;base64,cG5n">' > "$dir/$1.html"
    printf 'png' > "$dir/$1-0-pic.png"; printf 'pdf' > "$dir/$1-1-plan.pdf"
    out="$out,{\"n\":\"$1\",\"files\":[{\"name\":\"pic.png\",\"at\":\"$1-0-pic.png\"},{\"name\":\"plan.pdf\",\"at\":\"$1-1-plan.pdf\"}]}"
    shift 2
  done
  echo "[${out#,}]"
fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = crate::apple::Notes { program: fake };
    crate::apple::take(&app, &h.at("dump"), &mut |_, _| true).unwrap();
    let r = h.bring(&["dump"]);
    assert_eq!(
        (r.notes, r.files, r.left.len()),
        (1, 1, 2),
        "{r:?} {:#?}",
        h.all()
    );
    let t = h.read("out/Home/Garden.md");
    assert!(
        t.contains("| A | B |")
            && t.contains("[plan.pdf](Garden/plan.pdf)")
            && t.matches("Garden\n").count() == 1,
        "{t}"
    );
    assert!(
        t.contains("![](Garden/picture%20") && t.contains("created: 2020-09-13"),
        "{t}"
    );
    assert_eq!(h.all().len(), 3);
    crate::apple::take(&app, &h.at("dump"), &mut |_, _| true).unwrap();
    let r = h.bring(&["dump"]);
    assert_eq!((r.new, r.same, r.changed), (0, 2, 0), "{r:?}");
    assert_eq!(h.all().len(), 3);
}

#[test]
fn not_notes() {
    let h = Home::new("not");
    std::fs::write(h.at("a.zip"), zipped(&[("a.png", b"x")], false)).unwrap();
    assert!(
        matches!(h.try_bring(&["a.zip"], &mut |_| true), Err(Trouble::End(t)) if t.contains("no notes"))
    );
    std::fs::write(h.at("b.zip"), &trilium()[..200]).unwrap();
    assert!(
        matches!(h.try_bring(&["b.zip"], &mut |_| true), Err(Trouble::End(t)) if t.contains("download it again"))
    );
    let f = Files::open(
        &[{
            std::fs::write(h.at("c.zip"), trilium()).unwrap();
            h.at("c.zip")
        }],
        &h.at("w"),
    )
    .unwrap();
    assert_eq!(plain::sniff(&f), Some(App::Trilium));
    // nothing leads out of the folder
    std::fs::write(
        h.at("d.zip"),
        zipped(&[("../../x.md", b"hi"), ("/etc/y.md", b"ho")], false),
    )
    .unwrap();
    h.bring(&["d.zip"]);
    assert!(h.all().iter().all(|p| !p.contains("..")) && !h.at("../x.md").exists());
}
