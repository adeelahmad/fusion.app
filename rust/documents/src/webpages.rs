//! A saved web page's HTML, whichever way it was saved: as it is, inside an `.mhtml` (Chrome and Edge's "Single file")
//! or inside Safari's `.webarchive`. Where it came from is put at its top as browsers do, for `markup::html`.

use crate::plain::decode;
use crate::read::ReadError;

/// The page's HTML. `ext`: the file's, lower case.
pub fn html_of(raw: &[u8], ext: &str) -> Result<String, ReadError> {
    match ext {
        "mhtml" | "mht" => mhtml(raw),
        "webarchive" => webarchive(raw),
        _ => Ok(decode(raw).0),
    }
}

fn from(url: Option<&str>, html: &str) -> String {
    match url.filter(|u| u.starts_with("http")) {
        Some(u) => crate::markup::saved_note(u) + html,
        None => html.to_string(),
    }
}

fn mhtml(raw: &[u8]) -> Result<String, ReadError> {
    let broken = || ReadError::broken("this saved page (.mhtml) has no page in it");
    let m = mail_parser::MessageParser::default()
        .parse(raw)
        .ok_or_else(broken)?;
    let html = m
        .parts
        .iter()
        .find_map(|p| match &p.body {
            mail_parser::PartType::Html(h) => Some(h.as_ref()),
            _ => None,
        })
        .ok_or_else(broken)?;
    let url = m
        .header_raw("Snapshot-Content-Location")
        .or_else(|| m.header_raw("Content-Location"))
        .map(|u| u.split_whitespace().collect::<String>());
    Ok(from(url.as_deref(), html))
}

fn webarchive(raw: &[u8]) -> Result<String, ReadError> {
    let broken = || ReadError::broken("this Safari page (.webarchive) has no page in it");
    let v = plist::Value::from_reader(std::io::Cursor::new(raw)).map_err(|_| broken())?;
    let main = v
        .as_dictionary()
        .and_then(|d| d.get("WebMainResource"))
        .and_then(plist::Value::as_dictionary)
        .ok_or_else(broken)?;
    let data = main
        .get("WebResourceData")
        .and_then(plist::Value::as_data)
        .ok_or_else(broken)?;
    let named = main
        .get("WebResourceTextEncodingName")
        .and_then(plist::Value::as_string)
        .and_then(|n| encoding_rs::Encoding::for_label(n.as_bytes()));
    let html = match named {
        Some(e) => e.decode(data).0.into_owned(),
        None => decode(data).0,
    };
    let url = main.get("WebResourceURL").and_then(plist::Value::as_string);
    Ok(from(url, &html))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn one_page_saved_three_ways() {
        let mht = b"From: <Saved by Blink>\r\nSnapshot-Content-Location: https://example.com/a\r\nSubject: A\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/related; type=\"text/html\"; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/html\r\n\
Content-Transfer-Encoding: quoted-printable\r\nContent-Location: https://example.com/a\r\n\r\n<title>A</title><p>caf=C3=A9</p>\r\n--b--\r\n";
        let mut main = plist::Dictionary::new();
        main.insert(
            "WebResourceData".into(),
            plist::Value::Data("<title>A</title><p>caf\u{e9}</p>".as_bytes().to_vec()),
        );
        main.insert("WebResourceURL".into(), "https://example.com/a".into());
        main.insert("WebResourceTextEncodingName".into(), "UTF-8".into());
        let mut top = plist::Dictionary::new();
        top.insert("WebMainResource".into(), plist::Value::Dictionary(main));
        let mut arch = Vec::new();
        plist::Value::Dictionary(top)
            .to_writer_binary(&mut arch)
            .unwrap();
        let own =
            crate::markup::saved_note("https://example.com/a") + "<title>A</title><p>caf\u{e9}</p>";
        for (raw, ext) in [
            (&mht[..], "mhtml"),
            (&arch[..], "webarchive"),
            (own.as_bytes(), "html"),
        ] {
            let d = crate::markup::html(&html_of(raw, ext).unwrap());
            assert_eq!(d.meta.title.as_deref(), Some("A"), "{ext}");
            assert_eq!(d.meta.extra["url"], json!("https://example.com/a"), "{ext}");
            assert_eq!(d.text(), "caf\u{e9}", "{ext}");
        }
    }
}
