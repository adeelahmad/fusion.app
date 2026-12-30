use crate::details::{self, Details};
use crate::store;
use crate::vcard::{self, Card};

/// As an iPhone writes them: groups, own labels, a year left out, a service, folded lines, lines Fusion doesn't know.
const APPLE: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nPRODID:-//Apple Inc.//iPhone OS 26.1//EN\r\nN:Rivers;Omar;J.;Dr.;\r\nFN:Dr. Omar J. Rivers\r\n\
NICKNAME:Omi\r\nORG:Harbour Clinic;Outpatients\r\nTITLE:Doctor\r\nEMAIL;type=INTERNET;type=HOME;type=pref:omar@example.com\r\n\
item1.EMAIL;type=INTERNET:omar@clinic.example\r\nitem1.X-ABLabel:On call\r\nTEL;type=CELL;type=VOICE;type=pref:+61 400 000 001\r\n\
item2.ADR;type=HOME:;;12 Tide St\\, Unit 4;Newport;VIC;3015;Australia\r\nitem2.X-ABADR:au\r\nitem3.URL;type=pref:https\\://omar.example\r\n\
item3.X-ABLabel:_$!<HomePage>!$_\r\nBDAY;X-APPLE-OMIT-YEAR=1604;VALUE=date:1604-04-03\r\nitem4.X-ABDATE;type=pref:2015-06-20\r\n\
item4.X-ABLabel:_$!<Anniversary>!$_\r\nitem5.X-ABRELATEDNAMES;type=pref:Lena Rivers\r\nitem5.X-ABLabel:_$!<Spouse>!$_\r\n\
IMPP;X-SERVICE-TYPE=Signal;type=pref:signal:omar.1\r\nNOTE:Met at the harbour.\\nLikes tea\\, not coffee.\r\nX-SOMETHING;ODD=\"a:b;c\":kept as it is\r\n\
KEY;ENCODING=b:QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVpBQkNERUZHSElKS0xNTk9QUVJTVFVW\r\n V1hZWg==\r\nCATEGORIES:Friends,Doctors\r\nUID:apple-1\r\nEND:VCARD\r\n";

fn one(s: &str) -> Card {
    let (mut c, bad) = vcard::read(s.as_bytes());
    assert_eq!((c.len(), bad), (1, 0));
    c.remove(0)
}

fn field<'a>(d: &'a Details, value: &str) -> &'a details::Field {
    d.fields
        .iter()
        .find(|f| f.value == value)
        .unwrap_or_else(|| panic!("no {value}: {:#?}", d.fields))
}

#[test]
fn an_iphones_card_is_read_whole() {
    let d = Details::of(&one(APPLE));
    assert_eq!(d.name, "Dr. Omar J. Rivers");
    assert_eq!(
        (
            d.prefix.as_str(),
            d.given.as_str(),
            d.middle.as_str(),
            d.family.as_str()
        ),
        ("Dr.", "Omar", "J.", "Rivers")
    );
    assert_eq!(
        (d.company.as_str(), d.department.as_str(), d.job.as_str()),
        ("Harbour Clinic", "Outpatients", "Doctor")
    );
    assert_eq!(d.birthday, "--04-03");
    assert_eq!(d.note, "Met at the harbour.\nLikes tea, not coffee.");
    assert_eq!(d.labels, ["Friends", "Doctors"]);
    assert!(!d.business);
    let f = |v: &str| {
        (
            field(&d, v).kind.clone(),
            field(&d, v).label.clone(),
            field(&d, v).first,
        )
    };
    assert_eq!(f("omar@example.com"), ("email".into(), "home".into(), true));
    assert_eq!(
        f("omar@clinic.example"),
        ("email".into(), "On call".into(), false)
    );
    assert_eq!(
        f("+61 400 000 001"),
        ("phone".into(), "mobile".into(), true)
    );
    assert_eq!(
        f("https://omar.example"),
        ("link".into(), "homepage".into(), true)
    );
    assert_eq!(f("2015-06-20"), ("date".into(), "anniversary".into(), true));
    assert_eq!(f("Lena Rivers"), ("relation".into(), "Spouse".into(), true));
    assert_eq!(f("omar.1"), ("chat".into(), "Signal".into(), true));
    let a = field(&d, "12 Tide St, Unit 4, Newport, VIC, 3015, Australia");
    assert_eq!((a.kind.as_str(), a.label.as_str()), ("address", "home"));
    assert_eq!(a.address.as_ref().unwrap().postcode, "3015");
}

#[test]
fn what_isnt_changed_goes_back_as_it_came() {
    let c = one(APPLE);
    assert!(c.same_as(&one(&c.text())));
    assert!(c.text().lines().all(|l| l.len() <= 76), "folded");
    // one number changed: every other line is the same
    let was = Details::of(&c);
    let mut to = was.clone();
    let n = to.fields.iter().position(|f| f.kind == "phone").unwrap();
    to.fields[n].value = "+61 400 000 002".into();
    let mut now = c.clone();
    details::apply(&mut now, &was, &to, true);
    let lines = |c: &Card| c.text().lines().map(str::to_string).collect::<Vec<_>>();
    let (a, b) = (lines(&c), lines(&now));
    let diff: Vec<_> = a.iter().zip(&b).filter(|(x, y)| x != y).collect();
    assert_eq!(
        diff,
        [(
            &"TEL;type=CELL;type=VOICE;type=pref:+61 400 000 001".to_string(),
            &"TEL;type=CELL;type=VOICE;type=pref:+61 400 000 002".to_string()
        )]
    );
    assert_eq!(a.len(), b.len());
}

#[test]
fn details_go_in_and_come_out() {
    let d: Details = serde_json::from_value(serde_json::json!({
        "name": "  Lena   Rivers ", "company": "Tide; Co", "birthday": "3 April 1990", "labels": ["Family", "family", ""], "note": "a, b\nc; d\\e",
        "fields": [
            {"kind": "email", "value": "lena@example.com", "label": "work"}, {"kind": "phone", "value": "0400 000 003", "label": "Boat"},
            {"kind": "address", "label": "other", "address": {"street": "1 Pier Rd\nFloor 2", "city": "Newport"}},
            {"kind": "date", "label": "anniversary", "value": "20 June"}, {"kind": "chat", "label": "Signal", "value": "lena.2"},
            {"kind": "link", "label": "", "value": "https://lena.example/a,b;c"}, {"kind": "phone", "value": "", "label": "home"}
        ]
    })).unwrap();
    let d = d.tidy().unwrap();
    assert_eq!(
        (d.given.as_str(), d.family.as_str(), d.birthday.as_str()),
        ("Lena", "Rivers", "1990-04-03")
    );
    assert_eq!(d.labels, ["Family"]);
    let c = details::card(&d);
    let back = Details::of(&one(&c.text()));
    let bare = |d: &Details| {
        let mut d = d.clone();
        d.fields.iter_mut().for_each(|f| f.ids.clear());
        d
    };
    assert_eq!(bare(&back), bare(&d));
    // each can be taken away again
    let mut to = back.clone();
    to.fields.clear();
    to.birthday.clear();
    to.labels.clear();
    to.note.clear();
    let mut c = one(&c.text());
    details::apply(&mut c, &back, &to, true);
    assert_eq!(bare(&Details::of(&c)), bare(&to));
    // what isn't right is said
    let bad = |v: serde_json::Value| {
        serde_json::from_value::<Details>(v)
            .unwrap()
            .tidy()
            .unwrap_err()
    };
    assert!(bad(serde_json::json!({})).starts_with("Give a name"));
    assert!(
        bad(serde_json::json!({"name": "A", "fields": [{"kind": "email", "value": "a b"}]}))
            .contains("isn’t an email address")
    );
    assert!(bad(serde_json::json!({"name": "A", "birthday": "tomorrow"})).contains("3 April"));
}

#[test]
fn a_label_of_your_own_becomes_a_usual_one_and_back() {
    let mut c = one(APPLE);
    let was = Details::of(&c);
    let mut to = was.clone();
    let on_call = to.fields.iter().position(|f| f.label == "On call").unwrap();
    to.fields[on_call].label = "work".into();
    let home = to
        .fields
        .iter()
        .position(|f| f.value == "omar@example.com")
        .unwrap();
    to.fields[home].label = "Boat".into();
    details::apply(&mut c, &was, &to, true);
    let d = Details::of(&one(&c.text()));
    assert_eq!(field(&d, "omar@clinic.example").label, "work");
    assert_eq!(
        (
            field(&d, "omar@example.com").label.as_str(),
            field(&d, "omar@example.com").first
        ),
        ("Boat", true)
    );
    assert!(!c.text().contains("On call"));
}

#[test]
fn other_ways_of_writing_a_card() {
    // version 4, with a year unknown, a picture in the address of itself, a number as an address
    let v4 = one(
        "BEGIN:VCARD\nVERSION:4.0\nFN:Ada Moss\nBDAY:--0403\nTEL;VALUE=uri;TYPE=\"voice,home\";PREF=1:tel:+61-3-0000-0001;ext=2\nPHOTO:data:image/png;base64,iVBORw0KGgo=\nKIND:individual\nEND:VCARD\n",
    );
    let d = Details::of(&v4);
    assert_eq!(
        (
            d.birthday.as_str(),
            d.fields[0].value.as_str(),
            d.fields[0].label.as_str(),
            d.fields[0].first
        ),
        ("--04-03", "+61-3-0000-0001", "home", true)
    );
    assert_eq!(store::photo(&v4).unwrap().0, "image/png");
    // version 2.1, letters written as their numbers
    let old = one(
        "BEGIN:VCARD\r\nVERSION:2.1\r\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:M=C3=BCller;J=C3=B6rg;;;\r\nFN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:J=C3=B6rg M=C3=BCller\r\nTEL;CELL:0400000005\r\nEND:VCARD\r\n",
    );
    let d = Details::of(&old);
    assert_eq!(
        (
            d.name.as_str(),
            d.family.as_str(),
            d.fields[0].label.as_str()
        ),
        ("Jörg Müller", "Müller", "mobile")
    );
    // UTF-16, a company, no name at all
    let wide: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(
            "BEGIN:VCARD\nVERSION:3.0\nN:;;;;\nORG:Tide Co\nTEL:1300 000 000\nEND:VCARD\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        )
        .collect();
    let d = Details::of(&vcard::read(&wide).0[0]);
    assert_eq!((d.name.as_str(), d.business), ("Tide Co", true));
    // a letter cut in two by a fold, and what isn't a card
    let (c, bad) = vcard::read(b"junk\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xC3\r\n \xAB Reed\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:3.0\r\nFN:Cut off");
    assert_eq!(
        (c.len(), bad, Details::of(&c[0]).name.as_str()),
        (1, 1, "Zoë Reed")
    );
    // a picture on the web isn't fetched, and one that's really something else isn't a picture
    assert!(
        store::photo(&one(
            "BEGIN:VCARD\nVERSION:3.0\nFN:A\nPHOTO;VALUE=uri:https://example.com/a.jpg\nEND:VCARD\n"
        ))
        .is_none()
    );
    assert!(
        store::photo(&one(
            "BEGIN:VCARD\nVERSION:3.0\nFN:A\nPHOTO;ENCODING=b:PHN2Zz48L3N2Zz4=\nEND:VCARD\n"
        ))
        .is_none()
    );
}

#[test]
fn two_changes_to_one_card_are_put_together() {
    let base = one(APPLE);
    let edit = |f: &dyn Fn(&mut Details)| {
        let mut c = base.clone();
        let was = Details::of(&c);
        let mut to = was.clone();
        f(&mut to);
        details::apply(&mut c, &was, &to, true);
        c
    };
    let mine = edit(&|d| {
        d.job = "Surgeon".into();
        d.fields.retain(|f| f.value != "omar@clinic.example");
        d.note = "Mine".into();
    });
    let theirs = edit(&|d| {
        d.nickname = "O".into();
        d.note = "Theirs".into();
        d.fields.push(details::Field {
            kind: "phone".into(),
            value: "0300000000".into(),
            label: "work".into(),
            ..Default::default()
        });
    });
    let d = Details::of(&vcard::merge(&base, &mine, &theirs));
    assert_eq!(
        (d.job.as_str(), d.nickname.as_str(), d.note.as_str()),
        ("Surgeon", "O", "Mine")
    );
    assert!(d.all("phone").any(|f| f.value == "0300000000"));
    assert!(!d.emails().contains(&"omar@clinic.example".to_string()));
    assert_eq!(d.fields.len(), Details::of(&base).fields.len());
}

#[test]
fn numbers_are_one_however_theyre_written() {
    let k = vcard::phone_key;
    assert_eq!(k("+61 400 000 001"), k("0400-000-001"));
    assert_eq!(k("tel:+61400000001;ext=5"), k("(0400) 000 001 x5"));
    assert_eq!(k("٠٤٠٠٠٠٠٠٠١"), k("0400000001"));
    assert_ne!(k("0400000001"), k("0400000002"));
}
