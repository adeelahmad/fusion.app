//! Foods people must leave alone, by the other names they go by and the dishes they're usually in. Common knowledge,
//! written here so that it's the same on every computer: what's only usually so is said as such.

pub struct Food {
    pub name: &'static str,
    /// What people say they're allergic to.
    said: &'static [&'static str],
    /// Words that are it, on a list or a recipe.
    is: &'static [&'static str],
    /// Dishes that usually have it.
    usually: &'static [&'static str],
}

macro_rules! food {
    ($name:literal, [$($s:literal),*], [$($i:literal),*], [$($u:literal),*]) => {
        Food { name: $name, said: &[$($s),*], is: &[$($i),*], usually: &[$($u),*] }
    };
}

/// The narrower ones first: "peanuts" isn't "nuts".
pub const FOODS: &[Food] = &[
    food!(
        "peanuts",
        ["peanut", "groundnut"],
        ["peanut", "groundnut"],
        ["satay", "pad thai"]
    ),
    food!(
        "walnuts",
        ["walnut"],
        ["walnut"],
        ["carrot cake", "brownies", "waldorf salad", "baklava"]
    ),
    food!(
        "almonds",
        ["almond"],
        ["almond", "marzipan", "frangipane"],
        ["macarons", "bakewell"]
    ),
    food!(
        "hazelnuts",
        ["hazelnut"],
        ["hazelnut", "nutella", "praline"],
        []
    ),
    food!("cashews", ["cashew"], ["cashew"], ["korma"]),
    food!("pistachios", ["pistachio"], ["pistachio"], ["baklava"]),
    food!("coconut", ["coconut"], ["coconut"], ["thai curry", "laksa"]),
    food!(
        "nuts",
        ["nut", "tree nut"],
        [
            "nut",
            "walnut",
            "almond",
            "hazelnut",
            "cashew",
            "pistachio",
            "pecan",
            "marzipan",
            "nutella",
            "praline"
        ],
        ["baklava", "brownies", "pesto", "carrot cake", "korma"]
    ),
    food!(
        "sesame",
        ["sesame", "tahini"],
        ["sesame", "tahini"],
        ["hummus", "houmous", "halva", "falafel"]
    ),
    food!(
        "eggs",
        ["egg"],
        ["egg", "mayonnaise", "mayo", "meringue"],
        ["cake", "quiche", "pancakes", "omelette"]
    ),
    food!(
        "milk",
        ["milk", "dairy", "lactose"],
        [
            "milk", "butter", "cream", "cheese", "yoghurt", "yogurt", "ghee", "paneer"
        ],
        ["ice cream", "custard", "pizza", "lasagne", "raita", "kheer"]
    ),
    food!(
        "gluten",
        ["gluten", "wheat"],
        [
            "flour", "wheat", "bread", "pasta", "couscous", "semolina", "barley"
        ],
        [
            "cake", "pizza", "biscuits", "pastry", "naan", "roti", "samosas"
        ]
    ),
    food!(
        "shellfish",
        ["shellfish", "prawn", "shrimp", "crab", "lobster"],
        [
            "prawn", "shrimp", "crab", "lobster", "mussel", "scallop", "oyster", "clam"
        ],
        ["paella"]
    ),
    food!(
        "fish",
        ["fish"],
        [
            "fish",
            "salmon",
            "tuna",
            "cod",
            "anchovy",
            "anchovies",
            "haddock"
        ],
        ["caesar salad", "sushi"]
    ),
    food!(
        "soya",
        ["soy", "soya"],
        ["soy", "soya", "tofu", "edamame", "miso"],
        []
    ),
    food!(
        "strawberries",
        ["strawberry", "strawberries"],
        ["strawberry", "strawberries"],
        ["eton mess"]
    ),
    food!("kiwi", ["kiwi"], ["kiwi"], ["pavlova"]),
    food!("mustard", ["mustard"], ["mustard"], ["piccalilli"]),
    food!(
        "celery",
        ["celery"],
        ["celery", "celeriac"],
        ["waldorf salad"]
    ),
    food!(
        "pork",
        ["pork", "bacon", "ham"],
        ["pork", "bacon", "ham", "chorizo", "pancetta", "gammon"],
        ["carbonara"]
    ),
    food!(
        "beef",
        ["beef"],
        ["beef", "steak", "brisket"],
        ["bolognese"]
    ),
    food!(
        "meat",
        ["meat"],
        [
            "beef", "lamb", "pork", "chicken", "bacon", "ham", "turkey", "mince", "sausage"
        ],
        ["bolognese"]
    ),
];

/// Whether a text has a word or words, one or many ("walnut" is in "chopped walnuts"), as whole words.
pub fn has(text: &str, word: &str) -> bool {
    let t = text.to_lowercase();
    let mut from = 0;
    while let Some(i) = t.get(from..).and_then(|x| x.find(word)) {
        let (a, b) = (from + i, from + i + word.len());
        let before = t[..a].chars().next_back();
        let rest = &t[b..];
        let rest = rest
            .strip_prefix("es")
            .or(rest.strip_prefix('s'))
            .unwrap_or(rest);
        if !before.is_some_and(char::is_alphanumeric)
            && (!rest.chars().next().is_some_and(char::is_alphanumeric)
                || !t[b..].chars().next().is_some_and(char::is_alphanumeric))
        {
            return true;
        }
        from = b;
    }
    false
}

/// The foods named in what someone can't have. "Peanuts and shellfish": both; "tree nuts": nuts.
pub fn named(what: &str) -> Vec<&'static Food> {
    let mut out: Vec<&Food> = FOODS
        .iter()
        .filter(|f| f.said.iter().any(|w| has(what, w)))
        .collect();
    // "coconut" and "nut" are told apart by whole words already; "prawns" is shellfish once
    out.dedup_by_key(|f| f.name);
    out
}

pub fn food(name: &str) -> Option<&'static Food> {
    FOODS.iter().find(|f| f.name == name)
}

/// "No walnuts", "nut free", "without egg": the line says it isn't in there.
fn without(line: &str, word: &str) -> bool {
    let l = line.to_lowercase();
    [
        "no ",
        "without ",
        "not ",
        "avoid ",
        "allergic to ",
        "instead of ",
    ]
    .iter()
    .any(|n| l.contains(&format!("{n}{word}")) || l.contains(&format!("{n}any {word}")))
        || l.contains(&format!("{word} free"))
        || l.contains(&format!("{word}-free"))
        || l.contains(&format!("{word}s free"))
}

impl Food {
    /// The word on this line that is the food.
    pub fn on(&self, line: &str) -> Option<&'static str> {
        self.is
            .iter()
            .copied()
            .find(|w| has(line, w) && !without(line, w))
    }

    /// The dish on this line that usually has it.
    pub fn usually_in(&self, line: &str) -> Option<&'static str> {
        self.usually.iter().copied().find(|w| {
            has(line, w) && !without(line, w) && !self.is.iter().any(|i| without(line, i))
        })
    }
}
