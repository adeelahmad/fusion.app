//! What the keyboard's pencil can do with your text (ADR-174): the tones and prompt templates that come with Fusion,
//! your own, which one a tap uses and which the menu lists. `<home>/writing.json` keeps only what you changed; a phone
//! keeps a copy ([`Shown`]) so that its menu opens at once.

use serde::{Deserialize, Serialize};

/// The file in Fusion's home, and its copy on a phone.
pub const FILE: &str = "writing.json";
/// What a tap on the pencil does until the owner picks another.
pub const DEFAULT: &str = "fix";
pub const MAX_NAME: usize = 40;
pub const MAX_ASK: usize = 1000;
/// The most templates of your own.
pub const MAX_OWN: usize = 60;
/// The longest text it works on, in characters.
pub const MAX_TEXT: usize = 6000;

/// Where one is on the menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Change,
    Tone,
    Template,
    #[default]
    Yours,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Yours, Group::Change, Group::Tone, Group::Template];

    pub fn title(self) -> &'static str {
        match self {
            Group::Change => "Improve",
            Group::Tone => "Tone",
            Group::Template => "Templates",
            Group::Yours => "Yours",
        }
    }
}

/// One thing to do with a text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Template {
    pub id: String,
    pub name: String,
    /// What the model is told to do.
    pub ask: String,
    pub group: Group,
    /// Left out of the keyboard's menu.
    pub hidden: bool,
}

/// `(id, name, what the model is told, where)`. An id is kept by phones and in `writing.json`: it never changes.
const BUILTIN: [(&str, &str, &str, Group); 16] = [
    (
        "fix",
        "Correct it",
        "Correct the spelling, grammar and punctuation. Change nothing else: keep the words, the tone and the line breaks.",
        Group::Change,
    ),
    (
        "clearer",
        "Clearer",
        "Say the same more clearly, in plain words and short sentences.",
        Group::Change,
    ),
    (
        "shorter",
        "Shorter",
        "Say the same in about half the words. Keep every name, date and number.",
        Group::Change,
    ),
    (
        "longer",
        "Fuller",
        "Say the same more fully, in complete sentences. Add no new facts.",
        Group::Change,
    ),
    (
        "friendly",
        "Friendly",
        "Rewrite it in a friendly, relaxed tone.",
        Group::Tone,
    ),
    (
        "formal",
        "Formal",
        "Rewrite it in a polite, professional tone.",
        Group::Tone,
    ),
    (
        "confident",
        "Confident",
        "Rewrite it in a confident tone: direct, without hedging.",
        Group::Tone,
    ),
    (
        "warm",
        "Warm",
        "Rewrite it in a warm, caring tone, as to someone close.",
        Group::Tone,
    ),
    (
        "funny",
        "Funny",
        "Rewrite it with light, kind humour.",
        Group::Tone,
    ),
    (
        "reply",
        "Reply to it",
        "This text is a message somebody sent me. Write my short reply to it. Where only I know the answer, leave a gap like [time].",
        Group::Template,
    ),
    (
        "email",
        "As an email",
        "Turn it into a complete email: a greeting, the message in short paragraphs, and a closing. Write no subject line.",
        Group::Template,
    ),
    (
        "list",
        "As a list",
        "Turn it into a short list, one point on each line, starting with a dash.",
        Group::Template,
    ),
    (
        "summary",
        "Sum it up",
        "Sum it up in one or two sentences.",
        Group::Template,
    ),
    (
        "no",
        "Say no kindly",
        "Turn it into a kind but clear message that says no.",
        Group::Template,
    ),
    (
        "english",
        "In English",
        "Translate it into natural English.",
        Group::Template,
    ),
    (
        "roman",
        "In English letters",
        "Write the same words, in the same language, in English letters (as people write Urdu, Hindi or Punjabi in chats). Don't translate.",
        Group::Template,
    ),
];

/// What the owner changed, as `writing.json` has it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Writing {
    /// "" until another is picked.
    pub tap: String,
    /// The ids of built-in ones left out of the menu.
    pub hidden: Vec<String>,
    pub own: Vec<Template>,
}

/// Everything there is, for a page or a phone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shown {
    /// The id a tap uses.
    pub tap: String,
    pub items: Vec<Template>,
}

impl Shown {
    pub fn get(&self, id: &str) -> Option<&Template> {
        self.items.iter().find(|t| t.id == id)
    }
}

fn tidy(s: &str, most: usize, what: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err(format!("Give it {what}."));
    }
    if s.chars().count() > most {
        return Err(format!(
            "That's too long: {what} has {most} letters at most."
        ));
    }
    Ok(s.to_string())
}

impl Writing {
    /// All of them, your own first.
    pub fn shown(&self) -> Shown {
        let own = self.own.iter().map(|t| Template {
            group: Group::Yours,
            ..t.clone()
        });
        let built = BUILTIN.iter().map(|(id, name, ask, group)| Template {
            id: (*id).into(),
            name: (*name).into(),
            ask: (*ask).into(),
            group: *group,
            hidden: self.hidden.iter().any(|h| h == id),
        });
        let items: Vec<Template> = own.chain(built).collect();
        let tap = if items.iter().any(|t| t.id == self.tap) {
            self.tap.clone()
        } else {
            DEFAULT.into()
        };
        Shown { tap, items }
    }

    /// Keep a template of the owner's: a new one, or `id` changed.
    pub fn keep(&mut self, id: &str, name: &str, ask: &str) -> Result<Template, String> {
        let ask = tidy(ask, MAX_ASK, "a prompt")?;
        // (one without a name goes by its first words)
        let name = if name.trim().is_empty() {
            let line = ask.split_whitespace().collect::<Vec<_>>().join(" ");
            if line.chars().count() > MAX_NAME {
                let cut: String = line.chars().take(MAX_NAME - 1).collect();
                format!("{}…", cut.trim_end())
            } else {
                line
            }
        } else {
            tidy(name, MAX_NAME, "a name")?
        };
        if BUILTIN.iter().any(|b| b.0 == id) {
            return Err("This one comes with Fusion. Make one of your own instead.".into());
        }
        if !crate::clean_id(id) {
            return Err("That isn't an id.".into());
        }
        if let Some(t) = self.own.iter_mut().find(|t| t.id == id) {
            (t.name, t.ask) = (name, ask);
            return Ok(t.clone());
        }
        if self.own.len() >= MAX_OWN {
            return Err(format!(
                "There are {MAX_OWN} templates of your own already. Delete one first."
            ));
        }
        let t = Template {
            id: id.into(),
            name,
            ask,
            ..Template::default()
        };
        self.own.push(t.clone());
        Ok(t)
    }

    /// Delete one of the owner's; false: there's none.
    pub fn delete(&mut self, id: &str) -> bool {
        let n = self.own.len();
        self.own.retain(|t| t.id != id);
        n != self.own.len()
    }

    /// On the keyboard's menu or not; false: there's no such template.
    pub fn show(&mut self, id: &str, on: bool) -> bool {
        if let Some(t) = self.own.iter_mut().find(|t| t.id == id) {
            t.hidden = !on;
            return true;
        }
        if !BUILTIN.iter().any(|b| b.0 == id) {
            return false;
        }
        self.hidden.retain(|h| h != id);
        if !on {
            self.hidden.push(id.into());
        }
        true
    }

    /// What a tap on the pencil does; false: there's no such template.
    pub fn use_for_tap(&mut self, id: &str) -> bool {
        let there = self.shown().get(id).is_some();
        if there {
            self.tap = id.into();
        }
        there
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_ones_are_there_until_hidden() {
        let mut w = Writing::default();
        let s = w.shown();
        assert_eq!((s.tap.as_str(), s.items.len()), ("fix", BUILTIN.len()));
        assert!(w.show("formal", false) && !w.show("nothing", false));
        assert!(w.shown().get("formal").is_some_and(|t| t.hidden));
        assert!(w.show("formal", true));
        assert_eq!(w.hidden, Vec::<String>::new());
        let mut ids: Vec<_> = BUILTIN.iter().map(|b| b.0).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), BUILTIN.len());
    }

    #[test]
    fn your_own_can_be_made_changed_and_used_for_the_tap() {
        let mut w = Writing::default();
        assert!(
            w.keep("fix", "Mine", "Do it").is_err(),
            "not over a built-in one"
        );
        assert!(w.keep("m1", "x", " ").is_err());
        assert!(w.keep("m1", "Mine", &"x".repeat(MAX_ASK + 1)).is_err());
        assert!(
            w.keep("m1", " To Mum ", "Write it in Roman Punjabi")
                .is_ok()
        );
        assert!(w.use_for_tap("m1") && !w.use_for_tap("m2"));
        let s = w.shown();
        assert_eq!((s.tap.as_str(), s.items[0].name.as_str()), ("m1", "To Mum"));
        assert!(w.keep("m1", "Mum", "Shorter").is_ok());
        assert_eq!(w.own.len(), 1);
        let kept: Writing = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(kept, w);
        assert!(w.delete("m1") && !w.delete("m1"));
        assert_eq!(w.shown().tap, "fix", "a deleted one isn't what a tap does");
    }
}
