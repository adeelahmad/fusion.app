//! What a document is and what it says, by rules on this computer: no AI model, nothing to pay, nothing sent.
//!
//! A type is recognised by its words, those in its name counting more. Its fields are the labels it carries
//! ("Date of expiry: 4 March 2031") with the value beside or under them. The rules would rather leave a file alone
//! than bring up every letter that mentions a passport.

use std::sync::LazyLock;

use regex::Regex;

use crate::{dates, mrz};

/// A section papers are kept under, and what it's called. The owner may write any other.
pub const SECTIONS: [(&str, &str); 11] = [
    ("identity", "Identity"),
    ("health", "Health"),
    ("education", "Education"),
    ("home", "Home"),
    ("money", "Money and banking"),
    ("work", "Work"),
    ("travel", "Visas and travel"),
    ("vehicle", "Car"),
    ("legal", "Legal"),
    ("photos", "Photos and signature"),
    ("other", "Other"),
];

#[derive(Debug)]
pub struct Type {
    pub id: &'static str,
    pub name: &'static str,
    pub section: &'static str,
    /// Words and what each counts for; [`ENOUGH`] together make it this type.
    words: &'static [(&'static str, f64)],
    pub fields: &'static [&'static str],
    /// A newer one takes the older one's place (a passport), unlike a school report.
    pub renews: bool,
}

impl Type {
    /// The words that say most, for the owner to see what Fusion goes by.
    pub fn says(&self) -> Vec<&'static str> {
        self.words
            .iter()
            .filter(|(_, n)| *n >= 0.5)
            .map(|(w, _)| *w)
            .collect()
    }
}

/// What a type's words must add up to.
pub const ENOUGH: f64 = 1.0;
/// How much more a word counts in the file's name or an email's subject.
const IN_NAME: f64 = 2.0;

const ID: &[&str] = &[
    "name",
    "number",
    "born",
    "nationality",
    "issued",
    "expires",
    "issuer",
];

macro_rules! kind {
    ($id:literal, $name:literal, $section:literal, $renews:literal, $fields:expr, [$($w:literal $n:literal),* $(,)?]) => {
        Type { id: $id, name: $name, section: $section, renews: $renews, fields: $fields, words: &[$(($w, $n)),*] }
    };
}

pub const TYPES: &[Type] = &[
    kind!("visa", "Visa", "travel", true, &["name", "number", "issued", "expires", "nationality"],
        ["visa grant" 1.0, "visa granted" 1.0, "visa subclass" 0.8, "visa grant number" 0.6, "visa application" 0.7, "visa" 0.4, "residence permit" 1.0, "entry permit" 0.8]),
    kind!("passport", "Passport", "identity", true, ID,
        ["passport no" 0.6, "passport number" 0.5, "passport" 0.5, "place of birth" 0.3, "date of expiry" 0.2, "nationality" 0.2, "issuing authority" 0.2]),
    kind!("driving_licence", "Driving licence", "identity", true, &["name", "number", "born", "issued", "expires", "address"],
        ["driver licence" 1.0, "driver license" 1.0, "driver's licence" 1.0, "driver's license" 1.0, "driving licence" 1.0, "driving license" 1.0, "licence no" 0.3]),
    kind!("birth_certificate", "Birth certificate", "identity", false, &["name", "number", "born", "issued"],
        ["birth certificate" 1.0, "certificate of birth" 1.0, "registration of birth" 0.6, "registry of births" 0.7,
         "certificado de nacimiento" 1.0, "acta de nacimiento" 1.0, "acte de naissance" 1.0, "geburtsurkunde" 1.0, "certificato di nascita" 1.0, "certidão de nascimento" 1.0]),
    kind!("marriage_certificate", "Marriage certificate", "legal", false, &["name", "number", "issued"],
        ["marriage certificate" 1.0, "certificate of marriage" 1.0, "certificado de matrimonio" 1.0, "acta de matrimonio" 1.0, "acte de mariage" 1.0, "heiratsurkunde" 1.0, "nikah nama" 1.0, "nikahnama" 1.0]),
    kind!("citizenship", "Citizenship certificate", "identity", false, &["name", "number", "born", "issued"],
        ["citizenship certificate" 1.0, "certificate of citizenship" 1.0, "certificate of australian citizenship" 1.0, "certificate of naturalisation" 1.0, "certificate of naturalization" 1.0]),
    kind!("id_card", "ID card", "identity", true, ID,
        ["national identity card" 1.0, "identity card" 0.8, "id card" 0.7, "cnic" 0.8, "nicop" 0.8, "aadhaar" 0.9, "proof of age card" 1.0, "identity number" 0.5]),
    kind!("health_card", "Health card", "health", true, &["name", "number", "expires"],
        ["medicare card" 1.0, "medicare" 0.5, "health insurance card" 1.0, "ehic" 0.8, "valid to" 0.2]),
    kind!("vaccination", "Vaccination record", "health", false, &["name", "born", "vaccine", "given", "next_due", "issuer"],
        ["immunisation history" 1.0, "immunization record" 1.0, "immunisation record" 1.0, "vaccination record" 1.0, "vaccination certificate" 1.0, "vaccination card" 1.0, "vaccination" 0.5, "vaccine" 0.4, "immunisation" 0.5, "immunization" 0.5, "date given" 0.3, "dose" 0.2]),
    kind!("prescription", "Prescription", "health", false, &["name", "issued", "issuer"],
        ["prescription" 0.7, "repeats" 0.3, "dispense" 0.3, "prescriber" 0.4, "take one tablet" 0.4]),
    kind!("medical_report", "Medical report", "health", false, &["name", "born", "issued", "issuer"],
        ["medical report" 1.0, "pathology report" 1.0, "radiology report" 1.0, "discharge summary" 1.0, "blood test" 0.6, "test results" 0.4, "patient name" 0.5, "patient" 0.3, "diagnosis" 0.4, "specimen" 0.4, "referral letter" 0.8]),
    kind!("report_card", "School report", "education", false, &["name", "year", "term", "school", "issued"],
        ["report card" 1.0, "result card" 1.0, "school report" 1.0, "progress report" 0.5, "semester report" 0.8, "academic report" 0.9, "academic transcript" 1.0, "transcript of results" 0.8, "marks obtained" 0.7, "class teacher" 0.5, "year level" 0.3, "grade" 0.2, "student" 0.3, "attendance" 0.2, "term" 0.1, "naplan" 0.8]),
    kind!("diploma", "Certificate or degree", "education", false, &["name", "issued", "school"],
        ["certificate of completion" 1.0, "certificate of achievement" 1.0, "bachelor of" 0.6, "master of" 0.6, "diploma of" 0.7, "has been awarded" 0.4, "testamur" 1.0, "degree of" 0.4, "conferred" 0.4]),
    kind!("enrolment", "School enrolment", "education", false, &["name", "year", "school", "issued"],
        ["confirmation of enrolment" 1.0, "enrolment form" 0.9, "enrollment form" 0.9, "enrolment confirmation" 1.0, "school enrolment" 0.8, "offer of enrolment" 1.0]),
    kind!("lease", "Home lease", "home", true, &["name", "address", "starts", "expires", "amount", "issuer"],
        ["residential tenancy agreement" 1.0, "tenancy agreement" 1.0, "lease agreement" 1.0, "rental agreement" 1.0, "contrato de arrendamiento" 1.0, "contrat de location" 1.0, "mietvertrag" 1.0, "residential lease" 1.0, "tenant" 0.3, "landlord" 0.3, "rental provider" 0.3, "bond" 0.1, "lease" 0.3]),
    kind!("home_insurance", "Home insurance", "home", true, &["name", "number", "address", "starts", "expires", "issuer"],
        ["home insurance" 0.8, "period of insurance" 0.2, "contents insurance" 0.8, "renters insurance" 0.9, "certificate of insurance" 0.4, "policy schedule" 0.3, "policy number" 0.2]),
    kind!("vehicle_insurance", "Car insurance", "vehicle", true, &["name", "number", "plate", "starts", "expires", "issuer"],
        ["car insurance" 0.8, "motor insurance" 0.8, "vehicle insurance" 0.8, "comprehensive car" 0.6, "certificate of insurance" 0.3, "policy schedule" 0.2, "policy number" 0.2]),
    kind!("vehicle_registration", "Car registration", "vehicle", true, &["name", "plate", "expires", "amount"],
        ["vehicle registration" 1.0, "registration certificate" 0.6, "certificate of registration" 0.6, "registration renewal" 0.8, "registration number" 0.3, "vin" 0.3, "vehicle" 0.2]),
    kind!("travel_insurance", "Travel insurance", "travel", false, &["name", "number", "starts", "expires", "issuer"],
        ["travel insurance" 1.0]),
    kind!("booking", "Travel booking", "travel", false, &["name", "reference", "starts"],
        ["e-ticket" 0.9, "boarding pass" 1.0, "itinerary" 0.6, "booking reference" 0.4, "flight" 0.2, "departure" 0.2, "passenger" 0.3]),
    kind!("payslip", "Payslip", "work", false, &["name", "issued", "issuer", "amount"],
        ["payslip" 1.0, "pay slip" 1.0, "pay advice" 1.0, "gross pay" 0.4, "net pay" 0.5, "pay period" 0.4]),
    kind!("employment", "Work contract", "work", false, &["name", "starts", "issuer"],
        ["employment contract" 1.0, "contract of employment" 1.0, "employment agreement" 1.0, "offer of employment" 1.0, "letter of offer" 0.6]),
    kind!("resume", "Resume", "work", false, &["name"],
        ["curriculum vitae" 1.0, "resume" 0.5, "work experience" 0.5, "employment history" 0.5, "references available" 0.4, "skills" 0.1, "education" 0.1]),
    kind!("bank_statement", "Bank statement", "money", false, &["name", "account", "bsb", "iban", "issued", "issuer"],
        ["bank statement" 1.0, "statement of account" 0.7, "account statement" 0.8, "opening balance" 0.5, "closing balance" 0.5, "bsb" 0.2, "account number" 0.2]),
    kind!("tax", "Tax document", "money", false, &["name", "tax", "year", "issued", "amount"],
        ["notice of assessment" 1.0, "income tax return" 1.0, "tax return" 0.7, "tax file number" 0.6, "payment summary" 0.6, "income statement" 0.5, "p60" 0.6]),
    kind!("bill", "Bill", "money", false, &["name", "account", "issued", "due", "amount", "issuer"],
        ["electricity bill" 1.0, "gas bill" 1.0, "water bill" 1.0, "phone bill" 1.0, "rates notice" 1.0, "amount due" 0.5, "total due" 0.4, "due date" 0.4, "billing period" 0.5]),
    kind!("invoice", "Invoice", "money", false, &["name", "reference", "issued", "due", "amount", "issuer"],
        ["tax invoice" 1.0, "invoice number" 0.7, "invoice" 0.5, "bill to" 0.4, "subtotal" 0.2, "amount due" 0.2]),
    kind!("receipt", "Receipt", "money", false, &["name", "reference", "issued", "amount", "issuer"],
        ["official receipt" 1.0, "receipt number" 0.8, "receipt" 0.5, "amount paid" 0.5, "payment received" 0.6]),
    kind!("warranty", "Warranty", "home", false, &["name", "number", "issued", "expires"],
        ["warranty certificate" 1.0, "warranty card" 1.0, "warranty period" 0.6, "warranty" 0.4, "serial number" 0.3]),
    kind!("will", "Will or power of attorney", "legal", false, &["name", "issued"],
        ["last will and testament" 1.0, "power of attorney" 1.0, "enduring guardian" 0.8]),
];

pub fn type_of(id: &str) -> Option<&'static Type> {
    TYPES.iter().find(|t| t.id == id)
}

/// A field a document may carry: its key, what it's called, `text` / `date` / `id`, whether it's kept hidden, and the
/// labels it goes by.
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: &'static str,
    pub secret: bool,
    labels: &'static [&'static str],
}

macro_rules! field {
    ($key:literal, $label:literal, $kind:literal, $secret:literal, [$($l:literal),* $(,)?]) => {
        Field { key: $key, label: $label, kind: $kind, secret: $secret, labels: &[$($l),*] }
    };
}

pub const FIELDS: &[Field] = &[
    field!(
        "name",
        "Name on it",
        "text",
        false,
        [
            "name of student",
            "student's name",
            "student name",
            "student",
            "name of pupil",
            "pupil's name",
            "pupil name",
            "pupil",
            "name of patient",
            "patient's name",
            "patient name",
            "patient",
            "child's name",
            "name of child",
            "child",
            "full name",
            "name in full",
            "legal name",
            "account holder",
            "account name",
            "policy holder",
            "policyholder",
            "insured",
            "employee name",
            "employee",
            "passenger name",
            "passenger",
            "tenants",
            "tenant(s)",
            "tenant",
            "renter(s)",
            "renters",
            "renter",
            "lessee",
            "registered operator",
            "bill to",
            "billed to",
            "invoice to",
            "customer name",
            "customer",
            "applicant",
            "holder's name",
            "holder",
            "name",
            "nombre completo",
            "nombre",
            "nom et prénom",
            "nome"
        ]
    ),
    field!(
        "number",
        "Number",
        "id",
        true,
        [
            "passport no",
            "passport number",
            "document no",
            "document number",
            "licence no",
            "licence number",
            "license no",
            "license number",
            "card no",
            "card number",
            "identity number",
            "identity no",
            "id number",
            "id no",
            "cnic no",
            "cnic number",
            "cnic",
            "national id",
            "certificate no",
            "certificate number",
            "registration no",
            "registration number",
            "medicare number",
            "medicare no",
            "visa grant number",
            "visa number",
            "visa no",
            "policy number",
            "policy no",
            "member number",
            "serial number",
            "serial no"
        ]
    ),
    field!(
        "tax",
        "Tax number",
        "id",
        true,
        [
            "tax file number",
            "tax number",
            "tfn",
            "national insurance number",
            "social security number",
            "ssn",
            "ntn"
        ]
    ),
    field!(
        "account",
        "Account number",
        "id",
        true,
        ["account number", "account no", "acct no"]
    ),
    field!("bsb", "BSB", "id", true, ["bsb"]),
    field!("iban", "IBAN", "id", true, ["iban"]),
    field!(
        "born",
        "Date of birth",
        "date",
        false,
        [
            "date of birth",
            "birth date",
            "d.o.b",
            "dob",
            "born on",
            "born",
            "fecha de nacimiento",
            "date de naissance",
            "geburtsdatum",
            "data di nascita",
            "data de nascimento"
        ]
    ),
    field!(
        "nationality",
        "Nationality",
        "text",
        false,
        ["nationality", "citizenship"]
    ),
    field!(
        "issued",
        "Issued",
        "date",
        false,
        [
            "date of issue",
            "issue date",
            "issued on",
            "date issued",
            "issued",
            "invoice date",
            "statement date",
            "receipt date",
            "payment date",
            "pay date",
            "date awarded",
            "report date",
            "date"
        ]
    ),
    field!(
        "expires",
        "Expires",
        "date",
        false,
        [
            "date of expiry",
            "expiry date",
            "expiration date",
            "date of expiration",
            "valid until",
            "valid to",
            "valid thru",
            "expires on",
            "expires",
            "expiry",
            "lease end date",
            "end date",
            "ends on",
            "warranty until",
            "registration expires",
            "must not arrive after"
        ]
    ),
    field!(
        "starts",
        "Starts",
        "date",
        false,
        [
            "lease start date",
            "start date",
            "commencement date",
            "starts on",
            "commences on",
            "valid from",
            "effective from",
            "departure date",
            "departure"
        ]
    ),
    field!(
        "due",
        "Pay by",
        "date",
        false,
        ["due date", "payment due", "pay by", "due by"]
    ),
    field!(
        "given",
        "Given on",
        "date",
        false,
        [
            "date given",
            "date administered",
            "given on",
            "vaccination date"
        ]
    ),
    field!(
        "next_due",
        "Next one due",
        "date",
        false,
        ["next dose due", "next due", "next dose"]
    ),
    field!(
        "vaccine",
        "Vaccine",
        "text",
        false,
        ["vaccine name", "vaccine", "immunisation", "immunization"]
    ),
    field!(
        "issuer",
        "From",
        "text",
        false,
        [
            "issuing authority",
            "authority",
            "issued by",
            "clinic",
            "practice",
            "provider",
            "doctor",
            "prescriber",
            "landlord",
            "rental provider",
            "lessor",
            "employer",
            "insurer",
            "supplier",
            "seller"
        ]
    ),
    field!(
        "school",
        "School",
        "text",
        false,
        [
            "name of school",
            "school name",
            "school",
            "university",
            "college"
        ]
    ),
    field!(
        "year",
        "Year",
        "text",
        false,
        [
            "year level",
            "class",
            "grade level",
            "academic year",
            "financial year",
            "income year",
            "tax year"
        ]
    ),
    field!("term", "Term", "text", false, ["semester", "term"]),
    field!(
        "address",
        "Address",
        "text",
        false,
        [
            "address of premises",
            "property address",
            "rental address",
            "premises",
            "insured address",
            "property insured",
            "address",
            "property"
        ]
    ),
    field!(
        "plate",
        "Number plate",
        "text",
        false,
        [
            "number plate",
            "registration plate",
            "plate no",
            "rego",
            "registration number",
            "registration no"
        ]
    ),
    field!(
        "reference",
        "Reference",
        "text",
        false,
        [
            "invoice number",
            "invoice no",
            "receipt number",
            "receipt no",
            "booking reference",
            "booking ref",
            "reference number",
            "reference",
            "ref"
        ]
    ),
    field!(
        "amount",
        "Amount",
        "text",
        false,
        [
            "amount due",
            "total due",
            "total amount due",
            "balance due",
            "amount paid",
            "total paid",
            "weekly rent",
            "monthly rent",
            "rent",
            "net pay",
            "refund amount",
            "total"
        ]
    ),
];

pub fn field_of(key: &str) -> Option<&'static Field> {
    FIELDS.iter().find(|f| f.key == key)
}

/// A field read from a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub value: String,
    pub secret: bool,
    pub sure: bool,
}

/// What the rules make of a document.
#[derive(Debug, Clone)]
pub struct Read {
    pub kind: &'static Type,
    pub score: f64,
    /// Its words that said so, as they'd be read aloud.
    pub because: Vec<&'static str>,
    pub fields: Vec<Value>,
    /// The names on it, whose it is before anyone else it mentions.
    pub names: Vec<String>,
}

#[expect(
    clippy::expect_used,
    reason = "patterns made from the words above, tested"
)]
fn re(p: &str) -> Regex {
    Regex::new(p).expect("a pattern that compiles")
}

fn alternatives(words: &[&str]) -> String {
    let mut w: Vec<&str> = words.to_vec();
    // the longest first: "date of issue" before "date"
    w.sort_by_key(|x| std::cmp::Reverse(x.len()));
    w.iter()
        .map(|x| regex::escape(x).replace(' ', r"\s+").replace('\'', "['’]"))
        .collect::<Vec<_>>()
        .join("|")
}

/// Each field's label at the start of a line, then what follows it. A label may be given twice, in two languages
/// ("Date of expiry / Date d'expiration").
static LABELS: LazyLock<Vec<(&'static Field, Regex)>> =
    LazyLock::new(|| FIELDS.iter().map(|f| (f, re(&label(f.labels)))).collect());

/// A label at the start of a line, and what follows it.
fn label(words: &[&str]) -> String {
    format!(
        r"(?i)^\W{{0,3}}(?:{})(?:\s*/[^:\d]{{2,40}})?(?:\s*(?:\.?[:#=]|\.\s|\s[-–]\s)\s*|\s{{2,}}|\s*$|\s+)(.*)$",
        alternatives(words)
    )
}

/// Where the next label on the same line starts ("Name: Ann Lee  Date of birth: 4 May 2015").
static NEXT: LazyLock<Regex> = LazyLock::new(|| {
    let labels: Vec<&str> = FIELDS.iter().flat_map(|f| f.labels).copied().collect();
    re(&format!(
        r"\s{{3,}}|\t|\s\|\s|\s{{2,}}[A-Z][A-Za-z ]{{1,24}}:\s|(?i:\s+(?:{})\s?[:#]\s)",
        alternatives(&labels)
    ))
});
/// A label and its colon, nothing else: "End date:" isn't "End" and a "date:".
static WHOLE: LazyLock<Regex> = LazyLock::new(|| {
    let labels: Vec<&str> = FIELDS.iter().flat_map(|f| f.labels).copied().collect();
    re(&format!(
        r"(?i)^\W{{0,3}}(?:{})\s?[:#]\s?$",
        alternatives(&labels)
    ))
});
/// Where the next label starts, past the one the text starts with.
fn next(text: &str) -> Option<regex::Match<'_>> {
    NEXT.find_iter(text)
        .find(|m| !WHOLE.is_match(&text[..m.end()]))
}
static NUMBER: LazyLock<Regex> =
    LazyLock::new(|| re(r"^[A-Za-z]{0,4}[ -]?[0-9][0-9A-Za-z]*(?:[ ./-][0-9][0-9A-Za-z]*)*"));
static PUNCT: LazyLock<Regex> = LazyLock::new(|| re(r"[_\-–.]+"));

/// A number that identifies: at least four digits, and not a sentence.
pub(crate) fn number(text: &str) -> Option<String> {
    let t = text.trim();
    let m = NUMBER
        .find(t)?
        .as_str()
        .trim_end_matches(['.', '-', ' ', '/']);
    let digits = m.chars().filter(char::is_ascii_digit).count();
    ((4..=20).contains(&digits) && m.len() <= 40).then(|| m.to_string())
}

fn words(text: &str) -> Option<String> {
    let t = text
        .trim_matches(|c: char| c.is_whitespace() || ":-–|,;".contains(c))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let n = t.chars().count();
    ((2..=90).contains(&n) && t.chars().any(char::is_alphanumeric)).then_some(t)
}

/// A text up to the next label.
fn cut(text: &str) -> &str {
    next(text).map_or(text, |m| &text[..m.start()])
}

/// Whether a line is a label itself, so not the value of the one before it.
fn is_label(line: &str) -> bool {
    LABELS.iter().any(|(_, r)| {
        r.captures(line)
            .is_some_and(|c| c.get(1).is_none_or(|v| v.as_str().trim().is_empty()))
    })
}

fn read_value(kind: &str, text: &str) -> Option<(String, bool)> {
    match kind {
        "date" => dates::parse(text),
        "id" => number(text).map(|v| (v, true)),
        _ => words(text).map(|v| (v, true)),
    }
}

/// A label for a number further along its line: "Type P  Code NOR  Passport No. N4471830".
static ALONG: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    FIELDS
        .iter()
        .filter(|f| f.kind == "id")
        .map(|f| {
            let words = alternatives(f.labels);
            let r = re(&format!(r"(?i)\s(?:{words})\s*(?:[:#]|\.\s?|$)\s*(.*)$"));
            (f.key, r)
        })
        .collect()
});

/// A number whose label is further along its line, or at the end of the line above it, as a
/// passport's top row has it.
fn number_along(key: &str, lines: &[&str]) -> Option<(String, bool)> {
    let (_, r) = ALONG.iter().find(|(k, _)| *k == key)?;
    lines.iter().enumerate().find_map(|(i, l)| {
        let rest = r.captures(l)?.get(1)?.as_str().trim();
        let said = if rest.is_empty() {
            lines.get(i + 1)?.split_whitespace().next_back()?
        } else {
            rest
        };
        number(said).map(|v| (v, true))
    })
}

/// Money, as a receipt has it: "TOTAL  15.55" needs no colon.
static PRICE: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*(?:[$£€]|[A-Z]{3}\s)?\s?\d[\d,. ]*[.,]\d{2}\b"));

/// A field's value: beside its label, else on one of the next two lines.
fn value_of(kind: &str, r: &Regex, lines: &[&str]) -> Option<(String, bool)> {
    for (i, l) in lines.iter().enumerate() {
        let Some(c) = r.captures(l) else { continue };
        let rest = c.get(1).map_or("", |m| m.as_str());
        let beside = cut(rest);
        if !beside.trim().is_empty() {
            // a label with a sentence after it isn't a label ("Name the tenant shall...")
            let marked = l[..l.len() - rest.len()]
                .trim_end()
                .ends_with([':', '#', '=']);
            if (marked || kind != "text" || PRICE.is_match(beside))
                && let Some(v) = read_value(kind, beside)
            {
                return Some(v);
            }
            continue;
        }
        for below in lines.iter().skip(i + 1).take(2) {
            if is_label(below) {
                continue;
            }
            if let Some(v) = read_value(kind, cut(below)) {
                return Some(v);
            }
        }
    }
    None
}

static SURNAME: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^\s*(?:surname|last name|family name)(?:\s*/\s*\S+)?\s*:?\s*(.*)$"));
static GIVEN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^\s*(?:given names?|first names?|forenames?)(?:\s*/\s*\S+)?\s*:?\s*(.*)$")
});

/// The name on a passport or a card that keeps the surname and the given names apart.
fn name_in_two(lines: &[&str]) -> Option<String> {
    let said = |r: &Regex| {
        lines.iter().enumerate().find_map(|(k, l)| {
            let c = r.captures(l)?;
            let beside = c.get(1).map_or("", |m| m.as_str()).trim();
            let v = if beside.is_empty() {
                lines.get(k + 1).copied()?
            } else {
                beside
            };
            // ("Surname and given names" is a label of its own)
            let name = !is_label(v)
                && !SURNAME.is_match(v)
                && !GIVEN.is_match(v)
                && !v.to_lowercase().starts_with("and ")
                && v.chars().any(char::is_alphabetic)
                && v.chars()
                    .all(|c| c.is_alphabetic() || c.is_whitespace() || "-'’.".contains(c));
            if name { words(v) } else { None }
        })
    };
    let full = format!("{} {}", said(&GIVEN)?, said(&SURNAME)?);
    Some(crate::words::title_case(&full))
}

/// Every label on a line of its own: two columns become two lines.
fn lines_of(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut rest = l;
        while let Some(m) = next(rest) {
            let head = rest[..m.start()].trim();
            if !head.is_empty() {
                out.push(head.to_string());
            }
            // the separator may be the next label itself: keep it
            rest = rest[m.start()..].trim_start_matches(|c: char| c.is_whitespace() || c == '|');
            if out.len() > 4000 {
                return out;
            }
        }
        if !rest.is_empty() {
            out.push(rest.to_string());
        }
    }
    out
}

fn fold(text: &str) -> String {
    text.to_lowercase()
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `word` is in `text` as whole words.
pub(crate) fn has(text: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(i) = text.get(from..).and_then(|t| t.find(word)) {
        let (a, b) = (from + i, from + i + word.len());
        let before = text[..a].chars().next_back();
        let after = text[b..].chars().next();
        if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
            return true;
        }
        from = b;
    }
    false
}

/// A field a kind of document has: one of [`FIELDS`], or the owner's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Def {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub secret: bool,
}

/// The fields a type has as Fusion knows it.
pub fn defs(t: &Type) -> Vec<Def> {
    t.fields
        .iter()
        .filter_map(|k| field_of(k))
        .map(def)
        .collect()
}

pub fn def(f: &Field) -> Def {
    Def {
        key: f.key.into(),
        label: f.label.into(),
        kind: f.kind.into(),
        secret: f.secret,
    }
}

/// A document's fields, for the kind it is (`id`: a built-in type's, else the owner's).
pub fn fields(id: &str, defs: &[Def], text: &str, today: &str) -> Vec<Value> {
    let lines = lines_of(text);
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut out: Vec<Value> = Vec::new();
    for d in defs {
        let known = LABELS.iter().find(|(f, _)| f.key == d.key);
        // the owner's own word for it first
        let own = known
            .is_none_or(|(f, _)| f.label != d.label)
            .then(|| Regex::new(&label(&[d.label.as_str()])).ok())
            .flatten()
            .and_then(|r| value_of(&d.kind, &r, &lines));
        if let Some((value, sure)) = own
            .or_else(|| known.and_then(|(_, r)| value_of(&d.kind, r, &lines)))
            .or_else(|| number_along(&d.key, &lines))
        {
            out.push(made(d, value, sure));
        }
    }
    let has = |k: &str| defs.iter().find(|d| d.key == k);
    // "Period of insurance: from 1 March 2026 to 28 February 2027", which has no label for either day
    if let (Some(a), Some(b)) = (has("starts"), has("expires"))
        && !out.iter().any(|x| x.key == "expires")
        && let Some((from, to)) = span(text)
    {
        if !out.iter().any(|x| x.key == "starts") {
            out.push(made(a, from.0, from.1));
        }
        out.push(made(b, to.0, to.1));
    }
    // "between Harbour Lettings Ltd (the Landlord) and John Foo and Nora Bar (the Tenants)"
    for (key, r) in [("name", &*TENANTS), ("issuer", &*LANDLORD)] {
        if let Some(f) = has(key)
            && !out.iter().any(|x| x.key == key)
            && let Some(v) = party(text, r)
        {
            out.push(made(f, v, true));
        }
    }
    let t = type_of(id);
    let id_like = t.is_some_and(|t| t.section == "identity" || t.id == "visa");
    if id_like
        && !out.iter().any(|x| x.key == "name")
        && let (Some(v), Some(f)) = (name_in_two(&lines), has("name"))
    {
        out.push(made(f, v, true));
    }
    // the machine-readable lines are checked, so they win
    if matches!(id, "passport" | "id_card" | "visa")
        && let Some(m) = mrz::find(text, today)
    {
        let full = format!("{} {}", m.given, m.surname);
        for (key, v) in [
            ("number", Some(m.number)),
            ("name", Some(crate::words::title_case(full.trim()))),
            ("born", m.born),
            ("expires", m.expires),
        ] {
            let (Some(v), Some(f)) = (v.filter(|v| !v.is_empty()), has(key)) else {
                continue;
            };
            match out.iter_mut().find(|x| x.key == key) {
                Some(x) => (x.value, x.sure) = (v, true),
                None => out.push(made(f, v, true)),
            }
        }
    }
    // days that can't be: an expiry before the issue means one was read wrong
    let day = |k: &str| {
        out.iter()
            .find(|x| x.key == k)
            .and_then(|x| dates::number(&x.value))
    };
    if let (Some(a), Some(b)) = (day("issued"), day("expires"))
        && b < a
    {
        for x in &mut out {
            if x.key == "issued" || x.key == "expires" {
                x.sure = false;
            }
        }
    }
    out.sort_by_key(|x| defs.iter().position(|d| d.key == x.key));
    out
}

/// A day written out, or in numbers.
const DAY: &str = r"\d{1,2}(?:st|nd|rd|th)?\s+(?:of\s+)?\p{L}{3,9}\.?,?\s+\d{4}|\p{L}{3,9}\s+\d{1,2}(?:st|nd|rd|th)?,?\s+\d{4}|\d{4}-\d{1,2}-\d{1,2}|\d{1,2}[/.-]\d{1,2}[/.-]\d{2,4}";
static SPAN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?i)\b({DAY})\s*(?:(?:and\s+)?(?:to|until|till|through|ending(?:\s+on)?|ends(?:\s+on)?|expiring(?:\s+on)?)|[-–—])\s*({DAY})\b"
    ))
});
type Day = (String, bool);

/// The first two days a text says something runs between.
fn span(text: &str) -> Option<(Day, Day)> {
    let head: String = text.chars().take(6000).collect();
    SPAN.captures_iter(&head).find_map(|c| {
        let day = |i: usize| dates::parse(&c[i].split_whitespace().collect::<Vec<_>>().join(" "));
        let (a, b) = (day(1)?, day(2)?);
        (dates::number(&a.0)? < dates::number(&b.0)?).then_some((a, b))
    })
}

static TENANTS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)[(]\s*(?:the\s+|together,?\s+the\s+)?["“']?(?:tenants?|lessees?|renters?|employee|insured|policy\s?holders?)["”']?\s*[)]"#,
    )
});
static LANDLORD: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)[(]\s*(?:the\s+)?["“']?(?:landlord|lessor|rental\s+provider|employer|insurer)["”']?\s*[)]"#,
    )
});
static BETWEEN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)[):;]|\b(?:between|by|with|parties)\b"));

/// Who a contract says is "(the Tenant)": the names just before it.
fn party(text: &str, role: &Regex) -> Option<String> {
    let head: String = text.chars().take(6000).collect();
    let end = role.find(&head)?.start();
    let before = &head[..end];
    let from = BETWEEN.find_iter(before).last().map_or(0, |m| m.end());
    let said = before[from..]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let said = said
        .trim_start_matches("and ")
        .trim_matches(|c: char| c.is_whitespace() || ",.".contains(c));
    let named = said.chars().next().is_some_and(char::is_uppercase)
        && said.split_whitespace().count() <= 14
        && !said.chars().any(|c| c.is_ascii_digit());
    if named { words(said) } else { None }
}

fn made(f: &Def, value: String, sure: bool) -> Value {
    Value {
        key: f.key.clone(),
        label: f.label.clone(),
        kind: f.kind.clone(),
        value,
        secret: f.secret,
        sure,
    }
}

/// A file's name and the start of its words, as they're compared.
pub(crate) struct Folded {
    name: String,
    body: String,
}

impl Folded {
    pub(crate) fn new(name: &str, text: &str) -> Folded {
        let stem = name
            .rsplit_once('.')
            .map_or(name, |(a, b)| if b.len() <= 5 { a } else { name });
        let head: String = text.chars().take(6000).collect();
        Folded {
            name: fold(&PUNCT.replace_all(stem, " ")),
            body: fold(&head),
        }
    }

    /// What a word counts for here, more in the name; 0 when it isn't there.
    pub(crate) fn weigh(&self, word: &str, counts: f64) -> f64 {
        if has(&self.name, word) {
            counts * IN_NAME
        } else if has(&self.body, word) {
            counts
        } else {
            0.0
        }
    }
}

/// The type whose words fit best, among those `keep` lets through: its score and the words that said so.
pub(crate) fn best(
    said: &Folded,
    text: &str,
    today: &str,
    keep: &dyn Fn(&Type) -> bool,
) -> Option<(f64, &'static Type, Vec<&'static str>)> {
    let coded = mrz::find(text, today);
    let mut best: Option<(f64, &'static Type, Vec<&'static str>)> = None;
    for t in TYPES.iter().filter(|t| keep(t)) {
        let mut score = 0.0;
        let mut because = Vec::new();
        for (w, n) in t.words {
            let counts = said.weigh(w, *n);
            if counts > 0.0 {
                score += counts;
                because.push((*n, *w));
            }
        }
        if let Some(m) = &coded
            && matches!(
                (m.what, t.id),
                ('P', "passport") | ('V', "visa") | ('I', "id_card")
            )
        {
            score += 2.0;
        }
        if score >= ENOUGH && best.as_ref().is_none_or(|(b, _, _)| score > *b + 1e-9) {
            because.sort_by(|a, b| b.0.total_cmp(&a.0));
            best = Some((
                score,
                t,
                because.into_iter().map(|(_, w)| w).take(2).collect(),
            ));
        }
    }
    best
}

/// The names on a document, whose it is: a lease has a line for each tenant, so the field keeps the first and
/// everyone on it is here.
pub(crate) fn names_on(fields: &[Value], text: &str) -> Vec<String> {
    let mut on_it: Vec<String> = fields
        .iter()
        .filter(|f| f.key == "name")
        .map(|f| f.value.clone())
        .collect();
    if let Some((f, r)) = LABELS.iter().find(|(f, _)| f.key == "name")
        && !on_it.is_empty()
    {
        let lines = lines_of(text);
        for l in &lines {
            if let Some((v, _)) = value_of(f.kind, r, &[l.as_str()])
                && !on_it.contains(&v)
            {
                on_it.push(v);
            }
        }
    }
    on_it
        .iter()
        .flat_map(|v| v.split([',', '&', ';']).flat_map(|x| x.split(" and ")))
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

/// What a document is as Fusion knows it, by its name and its words; None when nothing says enough. With what the
/// owner changed: `setup::Setup::read`.
pub fn read(name: &str, text: &str, today: &str) -> Option<Read> {
    let (score, kind, because) = best(&Folded::new(name, text), text, today, &|_| true)?;
    let fields = fields(kind.id, &defs(kind), text, today);
    let names = names_on(&fields, text);
    Some(Read {
        kind,
        score,
        because,
        fields,
        names,
    })
}

/// The labels whose number is never sent to an AI service or a connected app, whatever document it's in.
static SECRETS: LazyLock<Regex> = LazyLock::new(|| {
    let labels = alternatives(&[
        "passport no",
        "passport number",
        "passport #",
        "licence no",
        "licence number",
        "license no",
        "license number",
        "driver licence",
        "driver license",
        "identity card number",
        "national id",
        "cnic no",
        "cnic number",
        "cnic",
        "medicare number",
        "medicare no",
        "medicare card number",
        "tax file number",
        "tax number",
        "tfn",
        "national insurance number",
        "social security number",
        "ssn",
        "visa grant number",
        "bank account number",
        "account number",
        "account no",
        "iban",
        "bsb",
    ]);
    re(&format!(
        r"(?i)\b(?:{labels})\b(?:\s*/[^:\d\n]{{2,40}})?[\s.:#=\-–]{{1,6}}(?:is\s+)?([A-Z]{{0,4}}[ -]?[0-9][0-9A-Z]*(?:[ .\-][0-9][0-9A-Z]*)*)"
    ))
});

/// Where a labelled number is in a text: byte ranges.
pub(crate) fn labelled(text: &str) -> Vec<std::ops::Range<usize>> {
    SECRETS
        .captures_iter(text)
        .filter_map(|c| c.get(1))
        .filter(|m| m.as_str().chars().filter(char::is_ascii_digit).count() >= 5)
        .map(|m| m.range())
        .collect()
}
