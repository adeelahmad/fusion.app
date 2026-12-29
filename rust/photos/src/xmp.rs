//! What Apple or Google knew about a picture and its file doesn't say, as an `.xmp` beside it: the open format Lightroom,
//! darktable, digiKam and Fusion's own `meta.sidecar` read. The picture itself is never touched.

use serde::{Deserialize, Serialize};

/// What's written.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub favourite: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub albums: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gps: Option<(f64, f64)>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<String>,
    /// Kept off the main page of photos. No field of XMP says that: it's only on the list.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
}

impl Note {
    pub fn is_empty(&self) -> bool {
        *self == Note::default()
    }

    /// The same picture seen again: what the other says is added.
    pub fn add(&mut self, other: &Note) {
        self.favourite |= other.favourite;
        self.taken = self.taken.take().or_else(|| other.taken.clone());
        self.gps = self.gps.or(other.gps);
        for a in &other.albums {
            if !self.albums.contains(a) {
                self.albums.push(a.clone());
            }
        }
        self.archived |= other.archived;
        if self.description.is_empty() {
            self.description.clone_from(&other.description);
        }
        for p in &other.people {
            if !self.people.contains(p) {
                self.people.push(p.clone());
            }
        }
    }

    pub fn packet(&self) -> String {
        let mut out = String::from(
            "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" \
             x:xmptk=\"Fusion\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
             <rdf:Description rdf:about=\"\"\n    xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n    \
             xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n    xmlns:exif=\"http://ns.adobe.com/exif/1.0/\"\n    \
             xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n    \
             xmlns:Iptc4xmpExt=\"http://iptc.org/std/Iptc4xmpExt/2008-02-29/\">\n",
        );
        if let Some(t) = &self.taken {
            out.push_str(&format!(
                "   <photoshop:DateCreated>{}</photoshop:DateCreated>\n",
                escape(t)
            ));
        }
        if self.favourite {
            out.push_str("   <xmp:Rating>5</xmp:Rating>\n");
        }
        if let Some((lat, lon)) = self.gps {
            out.push_str(&format!(
                "   <exif:GPSLatitude>{}</exif:GPSLatitude>\n   <exif:GPSLongitude>{}</exif:GPSLongitude>\n",
                coordinate(lat, 'N', 'S'),
                coordinate(lon, 'E', 'W')
            ));
        }
        if !self.description.is_empty() {
            out.push_str(&format!(
                "   <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:description>\n",
                escape(&self.description)
            ));
        }
        if !self.people.is_empty() {
            out.push_str("   <Iptc4xmpExt:PersonInImage>\n    <rdf:Bag>\n");
            for p in &self.people {
                out.push_str(&format!("     <rdf:li>{}</rdf:li>\n", escape(p)));
            }
            out.push_str("    </rdf:Bag>\n   </Iptc4xmpExt:PersonInImage>\n");
        }
        if !self.albums.is_empty() {
            out.push_str("   <dc:subject>\n    <rdf:Bag>\n");
            for a in &self.albums {
                out.push_str(&format!("     <rdf:li>{}</rdf:li>\n", escape(a)));
            }
            out.push_str("    </rdf:Bag>\n   </dc:subject>\n");
        }
        out.push_str("  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>\n");
        out
    }
}

/// XMP's own way to write one: `37,48.600000S`.
fn coordinate(v: f64, plus: char, minus: char) -> String {
    let a = v.abs();
    let deg = a.trunc();
    format!(
        "{deg:.0},{:.6}{}",
        (a - deg) * 60.0,
        if v < 0.0 { minus } else { plus }
    )
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}
