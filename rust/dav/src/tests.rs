use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use crate::accounts::{self, Ask};
use crate::client::{Auth, Client, Error, Put, Service};

/// What was asked: the method, the path, the heads in lower case, and the body.
type Asked = (String, String, String, String);

/// A server that answers with what `f` says: (status, more heads, body).
fn server(
    f: impl Fn(&Asked) -> (u16, String, String) + Send + 'static,
) -> (String, Arc<Mutex<Vec<Asked>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let log = Arc::new(Mutex::new(Vec::new()));
    let kept = log.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut first = String::new();
            r.read_line(&mut first).unwrap();
            let (mut heads, mut len) = (String::new(), 0);
            loop {
                let mut l = String::new();
                r.read_line(&mut l).unwrap();
                if l.trim().is_empty() {
                    break;
                }
                let l = l.to_lowercase();
                if let Some(n) = l.strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
                heads.push_str(&l);
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let mut w = first.split_whitespace();
            let a = (
                w.next().unwrap_or("").to_string(),
                w.next().unwrap_or("").to_string(),
                heads,
                String::from_utf8(body).unwrap(),
            );
            let (status, more, text) = f(&a);
            kept.lock().unwrap().push(a);
            write!(
                s,
                "HTTP/1.1 {status} X\r\n{more}content-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            )
            .unwrap();
        }
    });
    (url, log)
}

fn multi(inner: &str) -> (u16, String, String) {
    (
        207,
        String::new(),
        format!(r#"<?xml version="1.0"?><D:multistatus xmlns:D="DAV:">{inner}</D:multistatus>"#),
    )
}

fn one(href: &str, props: &str) -> String {
    format!(
        "<D:response><D:href>{href}</D:href><D:propstat><D:prop>{props}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat><D:propstat><D:prop><D:getctag/></D:prop><D:status>HTTP/1.1 404 Not Found</D:status></D:propstat></D:response>"
    )
}

fn ada() -> Auth {
    Auth::Basic {
        user: "ada".into(),
        password: "hunter2".into(),
    }
}

#[test]
fn finds_calendars_through_redirects_and_the_principal() {
    let (url, log) = server(|a| {
        match a.1.as_str() {
        "/.well-known/caldav" => (301, "location: /dav/\r\n".into(), String::new()),
        "/dav/" => multi(&one(
            "/dav/",
            "<D:current-user-principal><D:href>/me/</D:href></D:current-user-principal>",
        )),
        "/me/" => multi(&one(
            "/me/",
            "<X:calendar-home-set xmlns:X=\"urn:ietf:params:xml:ns:caldav\"><D:href>/cal/</D:href></X:calendar-home-set><c:calendar-user-address-set xmlns:c=\"c\"><D:href>mailto:Ada@Example.com</D:href><D:href>/me/</D:href></c:calendar-user-address-set>",
        )),
        "/cal/" => multi(&[
            one("/cal/", "<D:resourcetype><D:collection/></D:resourcetype>"),
            one("/cal/work/", "<D:resourcetype><D:collection/><c:calendar xmlns:c=\"c\"/></D:resourcetype><D:displayname>Work &amp; more</D:displayname><a:calendar-color xmlns:a=\"a\">#FF2968FF</a:calendar-color><D:sync-token>t1</D:sync-token><c:supported-calendar-component-set xmlns:c=\"c\"><c:comp name=\"VEVENT\"/></c:supported-calendar-component-set>"),
            one("/cal/shared/", "<D:resourcetype><D:collection/><c:calendar xmlns:c=\"c\"/></D:resourcetype><D:current-user-privilege-set><D:privilege><D:read/></D:privilege></D:current-user-privilege-set>"),
        ].concat()),
        _ => (404, String::new(), String::new()),
    }
    });
    let f = Client::new(&url, ada())
        .unwrap()
        .find(Service::Calendars)
        .unwrap();
    assert_eq!(f.me, ["ada@example.com"]);
    assert_eq!(f.home, format!("{url}/cal/"));
    let [work, shared] = &f.collections[..] else {
        panic!("{:?}", f.collections)
    };
    assert_eq!(
        (work.name.as_str(), work.colour.as_str(), work.writable),
        ("Work & more", "#ff2968", true)
    );
    assert_eq!(work.takes, ["VEVENT"]);
    assert_eq!(
        (shared.name.as_str(), shared.writable, &shared.token),
        ("shared", false, &None)
    );
    let log = log.lock().unwrap();
    // (`ada:hunter2`; the log's heads are in lower case)
    assert!(log.iter().all(|a| a.2.contains("authorization: basic ")));
}

#[test]
fn a_password_stays_with_its_server() {
    let (other, seen) = server(|_| (200, String::new(), String::new()));
    let to = other.replace("127.0.0.1", "localhost");
    let (url, _) = server(move |_| (302, format!("location: {to}/x\r\n"), String::new()));
    let e = Client::new(&url, ada())
        .unwrap()
        .find(Service::Calendars)
        .unwrap_err();
    assert!(e.to_string().contains("localhost"), "{e}");
    assert!(seen.lock().unwrap().is_empty());
    // over the internet, only where nobody can listen in
    assert!(Client::new("http://dav.example.com", ada()).is_err());
    assert!(Client::new("http://192.168.1.5:5232", ada()).is_ok());
    assert!(Client::new("dav.example.com", ada()).is_ok());
    assert!(Client::new("", ada()).is_err());
}

#[test]
fn what_changed_and_when_the_token_is_too_old() {
    let (url, log) = server(|a| {
        if a.0 == "PROPFIND" {
            return multi(
                &[
                    one("/c/", "<D:resourcetype><D:collection/></D:resourcetype>"),
                    one("/c/a%20b.ics", "<D:getetag>\"1\"</D:getetag>"),
                ]
                .concat(),
            );
        }
        if a.3.contains(">old<") {
            return (
                403,
                String::new(),
                "<D:error xmlns:D=\"DAV:\"><D:valid-sync-token/></D:error>".into(),
            );
        }
        if a.3.contains("sync-token></") {
            return (501, String::new(), String::new());
        }
        let part = if a.3.contains(">t1<") {
            "<D:response><D:href>/c/</D:href><D:status>HTTP/1.1 507 Insufficient Storage</D:status></D:response><D:sync-token>t2</D:sync-token>".to_string()
        } else {
            "<D:response><D:href>/c/gone.ics</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response><D:sync-token>t3</D:sync-token>".to_string()
        };
        multi(&format!(
            "{}{part}",
            one("/c/new.ics", "<D:getetag>\"2\"</D:getetag>")
        ))
    });
    let c = Client::new(&url, ada()).unwrap();
    let col = format!("{url}/c/");
    let got = c.changes(&col, Some("t1")).unwrap();
    assert!(!got.whole);
    assert_eq!(got.changed, [("/c/new.ics".into(), "\"2\"".into())]);
    assert_eq!(got.gone, ["/c/gone.ics"]);
    assert_eq!(got.token.as_deref(), Some("t3"));
    let all = c.changes(&col, Some("old")).unwrap();
    assert!(all.whole && all.token.is_none());
    assert_eq!(all.changed, [("/c/a%20b.ics".into(), "\"1\"".into())]);
    assert_eq!(log.lock().unwrap().len(), 5);
}

#[test]
fn reads_and_writes() {
    let (url, _) = server(|a| match a.0.as_str() {
        "REPORT" => multi(&format!(
            "{}<D:response><D:href>/b/2.vcf</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>",
            one(
                "/b/1.vcf",
                "<D:getetag>\"1\"</D:getetag><C:address-data xmlns:C=\"C\">BEGIN:VCARD&#13;\nFN:Ada &lt;3 &#x1F600;&#13;\nEND:VCARD</C:address-data>"
            )
        )),
        "PUT" if a.2.contains("if-none-match: *") => (201, "etag: \"9\"\r\n".into(), String::new()),
        "PUT" if a.2.contains("if-match: \"weak\"") => {
            (204, "etag: W/\"9\"\r\n".into(), String::new())
        }
        "PUT" => (412, String::new(), String::new()),
        "DELETE" if a.1 == "/b/no.vcf" => (403, String::new(), String::new()),
        "DELETE" => (404, String::new(), String::new()),
        _ => (503, String::new(), String::new()),
    });
    let c = Client::new(&url, ada()).unwrap();
    let col = format!("{url}/b/");
    let got = c
        .get(
            Service::Contacts,
            &col,
            &["/b/1.vcf".into(), "/b/2.vcf".into()],
        )
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(
        got[0].text,
        "BEGIN:VCARD\r\nFN:Ada <3 \u{1F600}\r\nEND:VCARD"
    );
    let p = c.path(&col, "a b.vcf").unwrap();
    assert_eq!(p, "/b/a%20b.vcf");
    let put = |how| c.put(Service::Contacts, &p, "x", how);
    assert_eq!(put(Put::New).unwrap().as_deref(), Some("\"9\""));
    assert_eq!(put(Put::Over("\"weak\"")).unwrap(), None);
    assert_eq!(put(Put::Over("\"1\"")).unwrap_err(), Error::Changed);
    assert!(c.delete("/b/1.vcf", "\"1\"").is_ok());
    assert!(matches!(
        c.delete("/b/no.vcf", "\"1\""),
        Err(Error::Refused(_))
    ));
    assert!(matches!(c.one("/b/1.vcf"), Err(Error::Offline(_))));
    let away = Client::new("http://127.0.0.1:1", ada()).unwrap();
    assert!(matches!(
        away.find(Service::Contacts),
        Err(Error::Offline(_))
    ));
}

#[test]
fn one_account_for_both() {
    let (url, _) = server(|a| {
        if !a.2.contains("basic ywrhomh1bnrlcji=") {
            return (401, "www-authenticate: Basic\r\n".into(), String::new());
        }
        multi(
            &[
                one("/", "<D:resourcetype><D:collection/></D:resourcetype>"),
                one(
                    "/c/",
                    "<D:resourcetype><c:calendar xmlns:c=\"c\"/></D:resourcetype>",
                ),
                one(
                    "/b/",
                    "<D:resourcetype><c:addressbook xmlns:c=\"c\"/></D:resourcetype>",
                ),
            ]
            .concat(),
        )
    });
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let ask = |password: &str| Ask {
        kind: "other".into(),
        user: "ada".into(),
        url: url.clone(),
        password: password.into(),
        ..Ask::default()
    };
    let e = accounts::connect(h, &ask("wrong"), Service::Calendars).unwrap_err();
    assert!(matches!(e, Error::SignIn(_)));
    assert!(accounts::list(h).is_empty());
    let (a, f) = accounts::connect(h, &ask("hunter2"), Service::Calendars).unwrap();
    assert_eq!(f.collections.len(), 1);
    // the password isn't asked for again
    let (b, _) = accounts::connect(h, &ask(""), Service::Contacts).unwrap();
    assert_eq!(a.id, b.id);
    let kept = std::fs::read_to_string(h.join(accounts::FILE)).unwrap();
    assert!(!kept.contains("hunter2"));
    assert!(!b.json().to_string().contains("hunter2"));
    let c = accounts::client(h, &b, Service::Contacts).unwrap();
    assert_eq!(
        c.collections(Service::Contacts, &b.contacts).unwrap().len(),
        1
    );
    accounts::note(h, &a.id, "x");
    assert_eq!(accounts::get(h, &a.id).unwrap().error, "x");
    accounts::forget(h, &a.id, Service::Calendars).unwrap();
    assert!(accounts::get(h, &a.id).unwrap().uses(Service::Contacts));
    accounts::forget(h, &a.id, Service::Contacts).unwrap();
    assert!(accounts::list(h).is_empty());
    assert!(!fusion_signin::has_secret(h, &a.secret()));
}

/// Against a real server: `FUSION_DAV_REAL="http://127.0.0.1:5232 user password"` (rust/tools/dav_real.sh). It needs a
/// calendar and an address book there.
#[test]
fn a_real_server() {
    let Ok(said) = std::env::var("FUSION_DAV_REAL") else {
        return;
    };
    let w: Vec<&str> = said.split_whitespace().collect();
    let auth = Auth::Basic {
        user: w[1].into(),
        password: w[2].into(),
    };
    let c = Client::new(w[0], auth).unwrap();
    for (s, first, second) in [
        (
            Service::Calendars,
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//x//EN\r\nBEGIN:VEVENT\r\nUID:one\r\nDTSTAMP:20270101T000000Z\r\nDTSTART:20270101T090000Z\r\nDTEND:20270101T100000Z\r\nSUMMARY:Tea & <cake>\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            "Tea later",
        ),
        (
            Service::Contacts,
            "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:one\r\nFN:Tea & <cake>\r\nN:Tea;;;;\r\nEND:VCARD\r\n",
            "Tea later",
        ),
    ] {
        let f = c.find(s).unwrap();
        let col = &f.collections[0];
        assert!(col.writable, "{col:?}");
        let was = c.changes(&col.url, None).unwrap();
        assert!(was.whole);
        let p = c.path(&col.url, &format!("one{}", s.ends())).unwrap();
        c.put(s, &p, first, Put::New).unwrap();
        assert_eq!(c.put(s, &p, first, Put::New).unwrap_err(), Error::Changed);
        let now = c.changes(&col.url, was.token.as_deref()).unwrap();
        assert_eq!(now.whole, was.token.is_none());
        assert_eq!(now.changed.len(), 1, "{now:?}");
        let got = c.get(s, &col.url, &[now.changed[0].0.clone()]).unwrap();
        assert!(got[0].text.contains("Tea & <cake>"), "{got:?}");
        assert_eq!(got[0].etag, now.changed[0].1);
        let text = got[0].text.replace("Tea & <cake>", second);
        c.put(s, &p, &text, Put::Over(&got[0].etag)).unwrap();
        assert_eq!(
            c.put(s, &p, &text, Put::Over(&got[0].etag)).unwrap_err(),
            Error::Changed
        );
        let new = c.one(&p).unwrap();
        assert!(new.text.contains(second));
        assert_eq!(c.delete(&p, &got[0].etag).unwrap_err(), Error::Changed);
        c.delete(&p, &new.etag).unwrap();
        let end = c.changes(&col.url, now.token.as_deref()).unwrap();
        assert!(end.whole || end.gone.len() == 1, "{end:?}");
        assert!(end.changed.is_empty());
    }
}
