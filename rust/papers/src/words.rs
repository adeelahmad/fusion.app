//! What people are to each other, in the owner's words. Each word stands for a relation the graph keeps (`parent_of`,
//! `partner_of`...), says which way it goes, and has a word for the other way, so one answer gives both directions.

/// A relationship word.
pub struct Word {
    pub word: &'static str,
    pub relation: &'static str,
    /// Whether the one the word names is the link's `src` ("mother": the mother is parent_of).
    pub src: bool,
    /// How many generations above the other the one it names is (a mother 1, a son -1); None: not family.
    pub up: Option<i64>,
    /// What the other is to them, said without guessing whether they're a son or a daughter.
    pub back: &'static str,
}

macro_rules! words {
    ($($w:literal $r:literal $src:literal $up:expr, $back:literal;)*) => {
        &[$(Word { word: $w, relation: $r, src: $src, up: $up, back: $back }),*]
    };
}

/// The words offered, in the order a list shows them; any other word is kept as written ("knows").
pub const WORDS: &[Word] = words! {
    "wife" "partner_of" true Some(0), "partner";
    "husband" "partner_of" true Some(0), "partner";
    "partner" "partner_of" true Some(0), "partner";
    "mother" "parent_of" true Some(1), "child";
    "father" "parent_of" true Some(1), "child";
    "parent" "parent_of" true Some(1), "child";
    "son" "parent_of" false Some(-1), "parent";
    "daughter" "parent_of" false Some(-1), "parent";
    "child" "parent_of" false Some(-1), "parent";
    "brother" "sibling_of" true Some(0), "sibling";
    "sister" "sibling_of" true Some(0), "sibling";
    "sibling" "sibling_of" true Some(0), "sibling";
    "grandmother" "grandparent_of" true Some(2), "grandchild";
    "grandfather" "grandparent_of" true Some(2), "grandchild";
    "grandparent" "grandparent_of" true Some(2), "grandchild";
    "grandson" "grandparent_of" false Some(-2), "grandparent";
    "granddaughter" "grandparent_of" false Some(-2), "grandparent";
    "grandchild" "grandparent_of" false Some(-2), "grandparent";
    "aunt" "relative_of" true Some(1), "niece or nephew";
    "uncle" "relative_of" true Some(1), "niece or nephew";
    "niece" "relative_of" true Some(-1), "aunt or uncle";
    "nephew" "relative_of" true Some(-1), "aunt or uncle";
    "cousin" "relative_of" true Some(0), "cousin";
    "mother-in-law" "relative_of" true Some(1), "child-in-law";
    "father-in-law" "relative_of" true Some(1), "child-in-law";
    "son-in-law" "relative_of" true Some(-1), "parent-in-law";
    "daughter-in-law" "relative_of" true Some(-1), "parent-in-law";
    "brother-in-law" "relative_of" true Some(0), "sibling-in-law";
    "sister-in-law" "relative_of" true Some(0), "sibling-in-law";
    "relative" "relative_of" true Some(0), "relative";
    "friend" "friend_of" true None, "friend";
    "colleague" "works_with" true None, "colleague";
    "manager" "works_with" true None, "report";
    "report" "works_with" true None, "manager";
    "neighbour" "knows" true None, "neighbour";
    "doctor" "knows" true None, "patient";
    "teacher" "knows" true None, "student";
    "student" "knows" true None, "teacher";
    "carer" "knows" true None, "person they care for";
    "landlord" "knows" true None, "tenant";
};

/// Other ways to write them, English and Roman Urdu.
const ALSO: &[(&str, &str)] = &[
    ("mum", "mother"),
    ("mom", "mother"),
    ("ammi", "mother"),
    ("maa", "mother"),
    ("stepmother", "mother"),
    ("dad", "father"),
    ("abbu", "father"),
    ("abba", "father"),
    ("stepfather", "father"),
    ("spouse", "partner"),
    ("fiancé", "partner"),
    ("fiancée", "partner"),
    ("girlfriend", "partner"),
    ("boyfriend", "partner"),
    ("biwi", "wife"),
    ("shohar", "husband"),
    ("beta", "son"),
    ("beti", "daughter"),
    ("kid", "child"),
    ("stepson", "son"),
    ("stepdaughter", "daughter"),
    ("bhai", "brother"),
    ("behen", "sister"),
    ("half-brother", "brother"),
    ("half-sister", "sister"),
    ("grandma", "grandmother"),
    ("nana", "grandparent"), // a grandfather in Urdu, a grandmother in English
    ("nani", "grandmother"),
    ("dadi", "grandmother"),
    ("grandpa", "grandfather"),
    ("dada", "grandfather"),
    ("khala", "aunt"),
    ("phupho", "aunt"),
    ("chachi", "aunt"),
    ("mami", "aunt"),
    ("auntie", "aunt"),
    ("chacha", "uncle"),
    ("mamu", "uncle"),
    ("bhabhi", "sister-in-law"),
    ("saas", "mother-in-law"),
    ("susar", "father-in-law"),
    ("dost", "friend"),
    ("coworker", "colleague"),
    ("co-worker", "colleague"),
    ("boss", "manager"),
    ("neighbor", "neighbour"),
    ("caregiver", "carer"),
];

/// A word as written, tidied; what it stands for, when it's one of those known.
pub fn known(word: &str) -> Option<&'static Word> {
    let w = tidy(word);
    let w = ALSO
        .iter()
        .find(|(a, _)| *a == w)
        .map_or(w.as_str(), |(_, b)| *b);
    WORDS.iter().find(|x| x.word == w)
}

pub fn tidy(word: &str) -> String {
    word.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The relations a family tree draws.
pub fn is_family(relation: &str) -> bool {
    matches!(
        relation,
        "parent_of" | "partner_of" | "sibling_of" | "grandparent_of" | "relative_of"
    )
}

/// What one end of a relation is to the other when nobody said a word for it.
pub fn neutral(relation: &str, src: bool) -> String {
    match (relation, src) {
        ("parent_of", true) => "parent",
        ("parent_of", false) => "child",
        ("grandparent_of", true) => "grandparent",
        ("grandparent_of", false) => "grandchild",
        ("partner_of", _) => "partner",
        ("sibling_of", _) => "sibling",
        ("relative_of", _) => "relative",
        ("friend_of", _) => "friend",
        ("works_with", _) => "colleague",
        _ => return "knows each other".into(),
    }
    .into()
}

/// A relation as the ontology describes it, made the first time it's used.
pub fn definition(relation: &str) -> &'static str {
    match relation {
        "parent_of" => "Someone is the parent of someone.",
        "partner_of" => "Two people are married or partners.",
        "sibling_of" => "Two people are brothers or sisters.",
        "grandparent_of" => "Someone is the grandparent of someone.",
        "relative_of" => "Two people are related another way: an aunt, a cousin, an in-law.",
        "friend_of" => "Two people are friends.",
        "works_with" => "Two people work together.",
        _ => "Two people know each other.",
    }
}

/// "KHAN" as "Khan": names in capitals, as cards print them.
pub fn title_case(text: &str) -> String {
    text.split_whitespace()
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or(String::new(), |f| {
                f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}
