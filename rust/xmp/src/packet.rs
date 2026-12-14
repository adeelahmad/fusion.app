//! The XMP packet: Fusion's record as RDF/XML, and merged into a packet a file already has.
//!
//! A file's own XMP is never thrown away. Fusion's part is one `rdf:Description` between two comments
//! (`<!--fusion:begin-->`, `<!--fusion:end-->`) added before `</rdf:RDF>`; archiving the file again swaps only that
//! part. Standard properties (dc:subject for tags, Iptc4xmpExt:PersonInImage for people, xmpMM:DocumentID and
//! xmpMM:DerivedFrom for lineage) are added only where the file doesn't already have them, so the file's own values
//! stay; Fusion's namespace always carries the whole record (ADR-120).

use std::fmt::Write as _;

/// Fusion's XMP namespace (ADR-120). A one-way door: archived files carry it for good.
pub const NS: &str = "https://fusion.app.adeelahmad.net/ns/archive/1.0/";
/// The prefix Fusion writes its namespace with.
pub const PREFIX: &str = "fusion";

const BEGIN: &str = "<!--fusion:begin-->";
const END: &str = "<!--fusion:end-->";
const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const NS_DC: &str = "http://purl.org/dc/elements/1.1/";
const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
const NS_MM: &str = "http://ns.adobe.com/xap/1.0/mm/";
const NS_REF: &str = "http://ns.adobe.com/xap/1.0/sType/ResourceRef#";
const NS_IPTC_EXT: &str = "http://iptc.org/std/Iptc4xmpExt/2008-02-29/";

/// A person the file is linked to: the one person record (a `voices` row), and how (voice, face, tagged).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person {
    pub id: i64,
    pub name: String,
    pub how: String,
}

/// A home (PARA project, area or resource) or a collection the file is filed in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub id: i64,
    pub name: String,
    /// project | area | resource for a home; empty for a collection.
    pub kind: String,
}

/// What Fusion knows about an archived file, written into its copy.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record {
    /// The resource's id in the catalogue (`x<id>` in Fusion's links) and its 16-hex uid.
    pub resource_id: Option<i64>,
    pub resource_uid: Option<String>,
    /// The recording's id (`media.id`) when it is one.
    pub media_id: Option<i64>,
    /// audio | video | image | document | email | ...
    pub kind: String,
    /// found | part | imported | made
    pub origin: Option<String>,
    /// The resource this one came out of (an attachment's message, a page's document).
    pub parent_uid: Option<String>,
    /// Where the original is on the owner's machine, and its name.
    pub original_path: String,
    pub original_name: String,
    /// The original's size and SHA-256, measured while the copy was made.
    pub original_size: Option<u64>,
    pub original_sha256: Option<String>,
    /// Fusion's quick key (size and first and last 64 KiB).
    pub content_key: Option<String>,
    pub title: Option<String>,
    /// When the original was made, ISO 8601.
    pub dated: Option<String>,
    /// When this copy was written, ISO 8601, and by which Fusion.
    pub archived_at: String,
    pub tool: String,
    pub tags: Vec<String>,
    pub people: Vec<Person>,
    pub homes: Vec<Place>,
    pub collections: Vec<Place>,
}

/// Text made safe for XML content and attribute values.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // characters XML 1.0 doesn't allow are left out
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// A time in seconds since 1970 as ISO 8601 in UTC (`2026-12-14T11:24:32Z`).
pub fn iso_utc(secs: f64) -> String {
    let t = secs.floor() as i64;
    let days = t.div_euclid(86_400);
    let rem = t.rem_euclid(86_400);
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn prop(out: &mut String, name: &str, value: &str) {
    if !value.is_empty() {
        let _ = writeln!(out, "   <{name}>{}</{name}>", escape(value));
    }
}

fn bag(out: &mut String, name: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    let _ = writeln!(out, "   <{name}>\n    <rdf:Bag>");
    for i in items {
        let _ = writeln!(out, "     <rdf:li>{}</rdf:li>", escape(i));
    }
    let _ = writeln!(out, "    </rdf:Bag>\n   </{name}>");
}

/// A bag of structures: each item's fields as `fusion:<field>`.
fn struct_bag(out: &mut String, name: &str, items: &[Vec<(&str, String)>]) {
    if items.is_empty() {
        return;
    }
    let _ = writeln!(out, "   <{name}>\n    <rdf:Bag>");
    for fields in items {
        let _ = writeln!(out, "     <rdf:li rdf:parseType=\"Resource\">");
        for (k, v) in fields {
            if !v.is_empty() {
                let _ = writeln!(out, "      <{PREFIX}:{k}>{}</{PREFIX}:{k}>", escape(v));
            }
        }
        let _ = writeln!(out, "     </rdf:li>");
    }
    let _ = writeln!(out, "    </rdf:Bag>\n   </{name}>");
}

/// Which standard properties to write (false: the file already has its own).
#[derive(Clone, Copy)]
struct Standard {
    subject: bool,
    people: bool,
    document_id: bool,
    derived_from: bool,
    metadata_date: bool,
    creator_tool: bool,
    title: bool,
}

impl Standard {
    const ALL: Standard = Standard {
        subject: true,
        people: true,
        document_id: true,
        derived_from: true,
        metadata_date: true,
        creator_tool: true,
        title: true,
    };

    /// The standard properties a file's own XMP doesn't have yet.
    fn missing_in(xmp: &str) -> Standard {
        let has = |p: &str| xmp.contains(&format!("<{p}")) || xmp.contains(&format!("{p}=\""));
        Standard {
            subject: !has("dc:subject"),
            people: !has("Iptc4xmpExt:PersonInImage"),
            document_id: !has("xmpMM:DocumentID"),
            derived_from: !has("xmpMM:DerivedFrom"),
            metadata_date: !has("xmp:MetadataDate"),
            creator_tool: !has("xmp:CreatorTool"),
            title: !has("dc:title"),
        }
    }
}

/// Fusion's `rdf:Description`, between its markers.
fn description(rec: &Record, std: Standard) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "  {BEGIN}");
    let _ = writeln!(
        out,
        "  <rdf:Description rdf:about=\"\" xmlns:{PREFIX}=\"{NS}\" xmlns:dc=\"{NS_DC}\" xmlns:xmp=\"{NS_XMP}\" \
         xmlns:xmpMM=\"{NS_MM}\" xmlns:stRef=\"{NS_REF}\" xmlns:Iptc4xmpExt=\"{NS_IPTC_EXT}\">"
    );
    let num = |v: Option<i64>| v.map(|n| n.to_string()).unwrap_or_default();
    let opt = |v: &Option<String>| v.clone().unwrap_or_default();
    prop(&mut out, "fusion:resourceId", &num(rec.resource_id));
    prop(&mut out, "fusion:resourceUid", &opt(&rec.resource_uid));
    prop(&mut out, "fusion:mediaId", &num(rec.media_id));
    prop(&mut out, "fusion:kind", &rec.kind);
    prop(&mut out, "fusion:origin", &opt(&rec.origin));
    prop(&mut out, "fusion:parentUid", &opt(&rec.parent_uid));
    prop(&mut out, "fusion:originalPath", &rec.original_path);
    prop(&mut out, "fusion:originalName", &rec.original_name);
    prop(
        &mut out,
        "fusion:originalSize",
        &rec.original_size.map(|n| n.to_string()).unwrap_or_default(),
    );
    prop(
        &mut out,
        "fusion:originalSha256",
        &opt(&rec.original_sha256),
    );
    prop(&mut out, "fusion:contentKey", &opt(&rec.content_key));
    prop(&mut out, "fusion:dated", &opt(&rec.dated));
    prop(&mut out, "fusion:archivedAt", &rec.archived_at);
    prop(&mut out, "fusion:archivedBy", &rec.tool);
    bag(&mut out, "fusion:tags", &rec.tags);
    let people: Vec<Vec<(&str, String)>> = rec
        .people
        .iter()
        .map(|p| {
            vec![
                ("personId", p.id.to_string()),
                ("name", p.name.clone()),
                ("how", p.how.clone()),
            ]
        })
        .collect();
    struct_bag(&mut out, "fusion:people", &people);
    let homes: Vec<Vec<(&str, String)>> = rec
        .homes
        .iter()
        .map(|h| {
            vec![
                ("homeId", h.id.to_string()),
                ("name", h.name.clone()),
                ("homeKind", h.kind.clone()),
            ]
        })
        .collect();
    struct_bag(&mut out, "fusion:homes", &homes);
    let groups: Vec<Vec<(&str, String)>> = rec
        .collections
        .iter()
        .map(|c| vec![("collectionId", c.id.to_string()), ("name", c.name.clone())])
        .collect();
    struct_bag(&mut out, "fusion:collections", &groups);
    // standard properties other programs read (Lightroom, Photos, Finder, exiftool), where the file has none
    if std.subject {
        bag(&mut out, "dc:subject", &rec.tags);
    }
    if std.people {
        let mut names: Vec<String> = Vec::new();
        for p in &rec.people {
            if !p.name.is_empty() && !names.contains(&p.name) {
                names.push(p.name.clone());
            }
        }
        bag(&mut out, "Iptc4xmpExt:PersonInImage", &names);
    }
    if std.title
        && let Some(t) = rec.title.as_ref().filter(|t| !t.is_empty())
    {
        let _ = writeln!(
            out,
            "   <dc:title>\n    <rdf:Alt>\n     <rdf:li xml:lang=\"x-default\">{}</rdf:li>\n    </rdf:Alt>\n   </dc:title>",
            escape(t)
        );
    }
    if std.document_id
        && let Some(uid) = rec.resource_uid.as_ref()
    {
        prop(&mut out, "xmpMM:DocumentID", &format!("fusion:{uid}"));
    }
    if std.derived_from && !rec.original_path.is_empty() {
        let _ = writeln!(out, "   <xmpMM:DerivedFrom rdf:parseType=\"Resource\">");
        let _ = writeln!(
            out,
            "    <stRef:filePath>{}</stRef:filePath>",
            escape(&rec.original_path)
        );
        if let Some(uid) = rec.resource_uid.as_ref() {
            let _ = writeln!(
                out,
                "    <stRef:documentID>fusion:{}</stRef:documentID>",
                escape(uid)
            );
        }
        let _ = writeln!(out, "   </xmpMM:DerivedFrom>");
    }
    if std.metadata_date {
        prop(&mut out, "xmp:MetadataDate", &rec.archived_at);
    }
    if std.creator_tool {
        prop(&mut out, "xmp:CreatorTool", &rec.tool);
    }
    let _ = writeln!(out, "  </rdf:Description>");
    let _ = writeln!(out, "  {END}");
    out
}

/// Room left in a packet so a program can edit it in place later (the XMP spec suggests 2 KiB or more).
const PADDING: usize = 2048;

fn wrap(inner: &str, pad: usize) -> String {
    let mut out = String::with_capacity(inner.len() + pad + 200);
    out.push_str("<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n");
    out.push_str(inner);
    if !inner.ends_with('\n') {
        out.push('\n');
    }
    for _ in 0..pad / 64 {
        out.push_str(&" ".repeat(63));
        out.push('\n');
    }
    out.push_str("<?xpacket end=\"w\"?>");
    out
}

/// Fusion's record as a packet of its own (a file with no XMP, or a sidecar).
pub fn packet(rec: &Record) -> String {
    packet_padded(rec, PADDING)
}

fn packet_padded(rec: &Record, pad: usize) -> String {
    let inner = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"{}\">\n <rdf:RDF xmlns:rdf=\"{NS_RDF}\">\n{} </rdf:RDF>\n</x:xmpmeta>\n",
        escape(&rec.tool),
        description(rec, Standard::ALL)
    );
    wrap(&inner, pad)
}

/// A file's own packet with Fusion's earlier part taken out.
fn without_fusion(xmp: &str) -> String {
    let mut out = xmp.to_string();
    while let (Some(a), Some(b)) = (out.find(BEGIN), out.find(END)) {
        if b < a {
            break;
        }
        let mut start = a;
        // the indent before the marker goes too
        while start > 0 && out.as_bytes()[start - 1] == b' ' {
            start -= 1;
        }
        let mut end = b + END.len();
        if out.as_bytes().get(end) == Some(&b'\n') {
            end += 1;
        }
        out.replace_range(start..end, "");
    }
    out
}

/// The XMP inside a packet: from `<x:xmpmeta` (or `<rdf:RDF` when there's no wrapper) to its end.
fn body(xmp: &str) -> Option<&str> {
    if let (Some(a), Some(b)) = (xmp.find("<x:xmpmeta"), xmp.rfind("</x:xmpmeta>")) {
        return (a < b).then(|| &xmp[a..b + "</x:xmpmeta>".len()]);
    }
    let a = xmp.find("<rdf:RDF")?;
    let b = xmp.rfind("</rdf:RDF>")?;
    (a < b).then(|| &xmp[a..b + "</rdf:RDF>".len()])
}

/// Fusion's record merged into a file's own packet: the file's XMP kept as it is, Fusion's part (re)placed before
/// `</rdf:RDF>`. None when the file's XMP isn't a packet Fusion can add to (then a sidecar carries Fusion's part).
pub fn merge(existing: Option<&str>, rec: &Record) -> Option<String> {
    merge_padded(existing, rec, PADDING)
}

/// As `merge`, with `pad` bytes of room (JPEG's segment limit leaves less room for it).
pub fn merge_padded(existing: Option<&str>, rec: &Record, pad: usize) -> Option<String> {
    let Some(old) = existing.filter(|x| !x.trim().is_empty()) else {
        return Some(packet_padded(rec, pad));
    };
    let old = without_fusion(old);
    let inner = body(&old)?;
    let close = inner.rfind("</rdf:RDF>")?;
    let mut merged = String::with_capacity(inner.len() + 4096);
    merged.push_str(&inner[..close]);
    if !merged.ends_with('\n') {
        merged.push('\n');
    }
    merged.push_str(&description(rec, Standard::missing_in(inner)));
    merged.push(' ');
    merged.push_str(&inner[close..]);
    merged.push('\n');
    Some(wrap(&merged, pad))
}

/// The first XMP packet in some bytes (`<x:xmpmeta` … `</x:xmpmeta>`), as text.
pub fn find_packet(bytes: &[u8]) -> Option<String> {
    let start = find(bytes, b"<x:xmpmeta")?;
    let end = find(&bytes[start..], b"</x:xmpmeta>")? + start + b"</x:xmpmeta>".len();
    String::from_utf8(bytes[start..end].to_vec()).ok()
}

/// Every XMP packet in some bytes, in order.
pub fn find_packets(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(start) = find(&bytes[from..], b"<x:xmpmeta") {
        let start = from + start;
        let Some(end) = find(&bytes[start..], b"</x:xmpmeta>") else {
            break;
        };
        let end = start + end + b"</x:xmpmeta>".len();
        if let Ok(s) = String::from_utf8(bytes[start..end].to_vec()) {
            out.push(s);
        }
        from = end;
    }
    out
}

pub(crate) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// One `fusion:<name>` value from a packet (a simple property), for checks and the archive's own reads.
pub fn value(xmp: &str, name: &str) -> Option<String> {
    let open = format!("<{PREFIX}:{name}>");
    let close = format!("</{PREFIX}:{name}>");
    let a = xmp.find(&open)? + open.len();
    let b = xmp[a..].find(&close)? + a;
    Some(unescape(&xmp[a..b]))
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}
