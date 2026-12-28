//! Masking's precision and recall on a corpus of invented sentences (no real data: every name, number and address
//! below is made up, the card and IBAN numbers are the networks' and registries' published test numbers, the TFNs and
//! ABNs were made to pass their checksums). Each `{type:text}` is a span that must be found as that type; everything
//! else must be left alone. The thresholds are asserted; `cargo test -- --nocapture corpus` prints the table.

use std::collections::BTreeMap;

use crate::mask::{self, Names, PiiType};

/// The graph's names for the corpus (invented).
pub fn names() -> Names {
    let mut n = Names::new();
    let people: &[(&str, &[&str])] = &[
        ("Priya Raman", &["Priya"]),
        ("Tom Okafor", &["Tommy"]),
        ("Mei Lin Chen", &[]),
        ("Mark Ellis", &["Mark"]),
        ("Will Turner", &["Will"]),
        ("Beta", &[]),
        ("Sana Qureshi", &[]),
    ];
    for (name, aliases) in people {
        let key = format!("kg:{}", mask::name_words(name));
        n.add(name, PiiType::Person, &key, "graph.person");
        for a in *aliases {
            n.add(a, PiiType::Person, &key, "graph.person");
        }
    }
    for p in ["Fitzroy", "Lahore", "Brunswick East"] {
        n.add(
            p,
            PiiType::Place,
            &format!("kg:{}", mask::name_words(p)),
            "graph.place",
        );
    }
    for o in ["Northwind Traders", "Acme Robotics"] {
        n.add(
            o,
            PiiType::Org,
            &format!("kg:{}", mask::name_words(o)),
            "graph.org",
        );
    }
    n.add("Jun", PiiType::Person, "voice:jun", "voice");
    n.add("Sam Carter", PiiType::Person, "owner:sam carter", "owner");
    n
}

pub const CORPUS: &[&str] = &[
    // names the graph knows
    "{person:Priya Raman} reviewed the pull request this morning.",
    "Ask {person:Priya} whether the deploy is done.",
    "I told {person:Tommy} the GPU budget is gone.",
    "The design doc is with {person:Mei Lin Chen} until Friday.",
    "Send the notes to {person:Tom Okafor} and {person:Sana Qureshi}.",
    "{person:Mark Ellis} owns the data pipeline.",
    "Yesterday {person:Mark} said the cluster was fine.",
    "We met {person:Will Turner} at the conference.",
    "I asked {person:Will} about the schema.",
    "{person:Beta}, come and look at this.",
    "The office in {place:Fitzroy} has the new servers.",
    "She moved from {place:Lahore} to {place:Brunswick East}.",
    "{org:Northwind Traders} sent the invoice.",
    "We signed with {org:Acme Robotics} last quarter.",
    "{person:Sam Carter} will present the roadmap.",
    "{person:Jun}'s laptop needs the VPN profile.",
    "then {person:priya} said the release slipped and {person:tom okafor} agreed",
    "Ping {person:PRIYA RAMAN} in the channel.",
    "Me: ask {person:Priya} about the migration plan.",
    "Other 2: {person:Priya}'s team runs the {place:Fitzroy} lab.",
    // e-mail addresses
    "Mail it to {email:priya.raman@example.com} please.",
    "Contact {email:tom+work@northwind.example} or {email:ops@acme-robotics.example}.",
    "my email is {email:sam dot carter at example dot com} if you need it",
    "Write to {email:zoë@exämple.de} for the German team.",
    // phone numbers
    "Call me on {phone:0412 345 678} after lunch.",
    "My mobile is {phone:0412345678}.",
    "From overseas dial {phone:+61 412 345 678}.",
    "The office line is {phone:(03) 9123 4567}.",
    "Or {phone:03 9123 4567} during business hours.",
    "International: {phone:+61 3 9123 4567}.",
    "The help desk is {phone:1300 123 456} and {phone:1800 555 019}.",
    "London office {phone:+44 20 7946 0958}.",
    "New York: {phone:+1 (212) 555-0100} or {phone:212-555-0100}.",
    "My cousin in Karachi is on {phone:+92 300 1234567}.",
    "The Bangalore team is on {phone:+91 98765 43210}.",
    "Her number is {phone:0300 1234567} in {place:Lahore}.",
    "Sara's is {phone:0321-1234567} now.",
    "Text {phone:03451234567} tonight.",
    "The school is {phone:042 35761234}.",
    "Ring {phone:020 7946 0958} about the roof.",
    "My UK mobile is {phone:07700 900123}.",
    "Leeds is {phone:0113 496 0123}.",
    // cards (published test numbers)
    "The card is {card:4111 1111 1111 1111}, expiry next year.",
    "Charge {card:5555-5555-5555-4444} for the licences.",
    "Amex {card:3782 822463 10005} was declined.",
    "Use {card:4012888888881881} for the test purchase.",
    "Discover {card:6011 1111 1111 1117} works too.",
    "The spare is {card:5105 1051 0510 5100} until March.",
    // IBANs (the registry's examples)
    "Pay into {iban:GB82 WEST 1234 5698 7654 32} by Friday.",
    "The German account is {iban:DE89 3704 0044 0532 0130 00}.",
    "For Pakistan use {iban:PK36 SCBL 0000 0011 2345 6702}.",
    "Dutch IBAN {iban:NL91ABNA0417164300} (no spaces).",
    // TFNs and ABNs
    "My TFN is {tfn:876 543 001}.",
    "tax file number {tfn:459599005}",
    "Invoice from ABN {abn:51 824 753 556}.",
    "Their business number is {abn:53004085616}.",
    "Supplier {abn:53 004 085 616} is registered.",
    // secrets in URLs
    "Clone https://{secret:sam:hunter2}@git.example.com/team/repo.git first.",
    "The feed is https://api.example.com/v1/items?token={secret:abc123def456}&limit=5",
    "Connect with postgres://{secret:admin:s3cr3t}@db.internal:5432/app today.",
    "Reset link: https://example.com/reset?code={secret:7GH2KQ}.",
    // street addresses
    "The office is at {address:12 Queen Street} in the city.",
    "Deliver to {address:Level 3, 55 Elizabeth Street} by noon.",
    "Their shop is {address:4/120 Collins St} near the station.",
    "Send cheques to {address:PO Box 1234} please.",
    "I parked near {address:7 Smith Rd} yesterday.",
    // nothing to mask
    "We shipped version 2.3.14 of the beta release.",
    "Build 4111 failed on the arm runners.",
    "The meeting is at 10:30 on 2024-04-15 in room 4.02.",
    "The contractor quoted twelve lakh for the kitchen.",
    "That card number 1234 5678 9012 3456 is fake.",
    "GB00 WEST 1234 5698 7654 32 is not a real account.",
    "Reference 123 456 789 is wrong.",
    "The ABN 51 824 753 557 failed validation.",
    "Call extension 4421 for the lab.",
    "Order 123456789012 shipped on Monday.",
    "Order 0123 4567 8901 23 shipped on Tuesday.",
    "Ticket 00012345678 is closed.",
    "The router is at 192.168.1.10 on the lab network.",
    "See https://example.com/docs?page=2 for details.",
    "Clone ssh://git@github.com/team/repo.git as usual.",
    "It costs $1,200.50 a month.",
    "Will you merge the branch tonight?",
    "I will mark the ticket done and hope for the best.",
    "Mark the ticket done before standup.",
    "The beta testers loved it.",
    "Fitzroyal Hotel is not the suburb.",
    "We hit 100 percent uptime in May.",
    "ISO 8601 dates like 2024-04-15T10:30:00Z are fine.",
    "The 3 big servers in rack 12 run Linux.",
    "We have 1300 users and 1800 sessions.",
    "Ports 8080 and 5432 are open.",
    "Invoice INV0412345678 is paid.",
    "The build id is AB4111111111111111 today.",
];

/// A corpus line: its text, and the spans to find (type, byte start, byte end).
pub fn parse(line: &str) -> (String, Vec<(String, usize, usize)>) {
    let mut text = String::new();
    let mut want = Vec::new();
    let mut rest = line;
    while let Some(open) = rest.find('{') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('}').unwrap_or(after.len());
        let inner = &after[..close];
        let (kind, span) = inner.split_once(':').unwrap_or(("?", inner));
        let start = text.len();
        text.push_str(span);
        want.push((kind.to_string(), start, text.len()));
        rest = after.get(close + 1..).unwrap_or("");
    }
    text.push_str(rest);
    (text, want)
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Counts {
    pub tp: usize,
    pub fp: usize,
    pub fn_: usize,
}

impl Counts {
    pub fn precision(&self) -> f64 {
        if self.tp + self.fp == 0 {
            1.0
        } else {
            self.tp as f64 / (self.tp + self.fp) as f64
        }
    }

    pub fn recall(&self) -> f64 {
        if self.tp + self.fn_ == 0 {
            1.0
        } else {
            self.tp as f64 / (self.tp + self.fn_) as f64
        }
    }
}

/// Precision and recall by type over the corpus, and the misses (for the message when a threshold fails).
pub fn score() -> (BTreeMap<String, Counts>, Counts, Vec<String>) {
    let names = names();
    let mut by: BTreeMap<String, Counts> = BTreeMap::new();
    let mut all = Counts::default();
    let mut misses = Vec::new();
    for line in CORPUS {
        let (text, want) = parse(line);
        let got: Vec<(String, usize, usize)> = mask::find(&text, &names, &[])
            .into_iter()
            .filter(|f| !f.is_carried())
            .map(|f| (f.kind.word().to_string(), f.start, f.end))
            .collect();
        for g in &got {
            let c = by.entry(g.0.clone()).or_default();
            if want.contains(g) {
                c.tp += 1;
                all.tp += 1;
            } else {
                c.fp += 1;
                all.fp += 1;
                misses.push(format!("found {} {:?} in {text:?}", g.0, &text[g.1..g.2]));
            }
        }
        for w in &want {
            if !got.contains(w) {
                by.entry(w.0.clone()).or_default().fn_ += 1;
                all.fn_ += 1;
                misses.push(format!("missed {} {:?} in {text:?}", w.0, &text[w.1..w.2]));
            }
        }
    }
    (by, all, misses)
}

#[test]
fn corpus_precision_and_recall() {
    let (by, all, misses) = score();
    println!(
        "masking on the invented corpus ({} sentences):",
        CORPUS.len()
    );
    println!(
        "{:<8} {:>4} {:>4} {:>4} {:>9} {:>7}",
        "type", "tp", "fp", "fn", "precision", "recall"
    );
    for (k, c) in &by {
        println!(
            "{k:<8} {:>4} {:>4} {:>4} {:>9.3} {:>7.3}",
            c.tp,
            c.fp,
            c.fn_,
            c.precision(),
            c.recall()
        );
    }
    println!(
        "{:<8} {:>4} {:>4} {:>4} {:>9.3} {:>7.3}",
        "all",
        all.tp,
        all.fp,
        all.fn_,
        all.precision(),
        all.recall()
    );
    for m in &misses {
        println!("  {m}");
    }
    assert!(
        all.precision() >= 0.97,
        "precision {:.3}: {misses:#?}",
        all.precision()
    );
    assert!(
        all.recall() >= 0.95,
        "recall {:.3}: {misses:#?}",
        all.recall()
    );
    // the checksummed numbers: every one found, nothing else taken for one
    for k in ["card", "iban", "tfn", "abn", "email", "secret"] {
        let c = by.get(k).copied().unwrap_or_default();
        assert_eq!((c.fp, c.fn_), (0, 0), "{k}: {misses:#?}");
    }
    for k in ["person", "place", "org", "phone", "address"] {
        let c = by.get(k).copied().unwrap_or_default();
        assert!(
            c.precision() >= 0.95 && c.recall() >= 0.9,
            "{k}: {c:?} {misses:#?}"
        );
    }
}

#[test]
fn the_parser_reads_the_markup() {
    let (text, want) = parse("Call {phone:0412 345 678} or {email:a@b.example}.");
    assert_eq!(text, "Call 0412 345 678 or a@b.example.");
    assert_eq!(
        want,
        vec![("phone".into(), 5, 17), ("email".into(), 21, 32)]
    );
}
