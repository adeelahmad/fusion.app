//! Port types: what travels along an edge, and which input takes which output. The same table is what
//! the canvas checks a connection against (`GET /api/flows/types`, from [`PortType::table`]).
//!
//! A type is written by its name (`Image`, `TextBlocks`) or as `List<T>`; that spelling is what plugin
//! manifests and the steps' descriptions use, and it is part of the flow format (a one-way door).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PortType {
    Resource,
    File,
    Audio,
    Video,
    Image,
    Sequence,
    Document,
    Email,
    Mailbox,
    WebPage,
    Pcm,
    Spans,
    Scenes,
    FrameSet,
    Pages,
    Transcript,
    Speakers,
    Voiceprints,
    Tags,
    Facts,
    Text,
    TextBlocks,
    Detections,
    Embedding,
    Entities,
    Selection,
    Passages,
    Examples,
    DatasetVersion,
    Collection,
    Answer,
    Prompt,
    Json,
    Signal,
    List(Box<PortType>),
    Any,
}

/// Every type but `List<T>`, in the plan's order.
pub const SCALARS: [PortType; 35] = [
    PortType::Resource,
    PortType::File,
    PortType::Audio,
    PortType::Video,
    PortType::Image,
    PortType::Sequence,
    PortType::Document,
    PortType::Email,
    PortType::Mailbox,
    PortType::WebPage,
    PortType::Pcm,
    PortType::Spans,
    PortType::Scenes,
    PortType::FrameSet,
    PortType::Pages,
    PortType::Transcript,
    PortType::Speakers,
    PortType::Voiceprints,
    PortType::Tags,
    PortType::Facts,
    PortType::Text,
    PortType::TextBlocks,
    PortType::Detections,
    PortType::Embedding,
    PortType::Entities,
    PortType::Selection,
    PortType::Passages,
    PortType::Examples,
    PortType::DatasetVersion,
    PortType::Collection,
    PortType::Answer,
    PortType::Prompt,
    PortType::Json,
    PortType::Signal,
    PortType::Any,
];

impl PortType {
    fn scalar_name(&self) -> &'static str {
        match self {
            PortType::Resource => "Resource",
            PortType::File => "File",
            PortType::Audio => "Audio",
            PortType::Video => "Video",
            PortType::Image => "Image",
            PortType::Sequence => "Sequence",
            PortType::Document => "Document",
            PortType::Email => "Email",
            PortType::Mailbox => "Mailbox",
            PortType::WebPage => "WebPage",
            PortType::Pcm => "Pcm",
            PortType::Spans => "Spans",
            PortType::Scenes => "Scenes",
            PortType::FrameSet => "FrameSet",
            PortType::Pages => "Pages",
            PortType::Transcript => "Transcript",
            PortType::Speakers => "Speakers",
            PortType::Voiceprints => "Voiceprints",
            PortType::Tags => "Tags",
            PortType::Facts => "Facts",
            PortType::Text => "Text",
            PortType::TextBlocks => "TextBlocks",
            PortType::Detections => "Detections",
            PortType::Embedding => "Embedding",
            PortType::Entities => "Entities",
            PortType::Selection => "Selection",
            PortType::Passages => "Passages",
            PortType::Examples => "Examples",
            PortType::DatasetVersion => "DatasetVersion",
            PortType::Collection => "Collection",
            PortType::Answer => "Answer",
            PortType::Prompt => "Prompt",
            PortType::Json => "Json",
            PortType::Signal => "Signal",
            PortType::Any => "Any",
            PortType::List(_) => "List",
        }
    }

    /// `List<T>` of this type.
    pub fn list(self) -> PortType {
        PortType::List(Box::new(self))
    }

    /// A catalogued thing: a resource of any kind, or of one kind.
    pub fn is_resource(&self) -> bool {
        matches!(
            self,
            PortType::Resource
                | PortType::Audio
                | PortType::Video
                | PortType::Image
                | PortType::Sequence
                | PortType::Document
                | PortType::Email
                | PortType::Mailbox
                | PortType::WebPage
        )
    }

    /// The type a port bound to the resource itself carries for a resource of `kind` (the `resources.kind`
    /// values; archive, other and anything unknown are plain resources).
    pub fn for_kind(kind: &str) -> PortType {
        match kind.to_ascii_lowercase().as_str() {
            "audio" => PortType::Audio,
            "video" => PortType::Video,
            "image" => PortType::Image,
            "sequence" => PortType::Sequence,
            "document" => PortType::Document,
            "email" => PortType::Email,
            "mailbox" => PortType::Mailbox,
            "webpage" => PortType::WebPage,
            _ => PortType::Resource,
        }
    }

    /// What one element of this type is, when a step maps over it in shards (`map_over`): a list's
    /// items, a frame set's or a sequence's frames, a document's page images, a mailbox's messages.
    pub fn element(&self) -> Option<PortType> {
        match self {
            PortType::List(t) => Some((**t).clone()),
            PortType::FrameSet | PortType::Sequence | PortType::Pages => Some(PortType::Image),
            PortType::Mailbox => Some(PortType::Email),
            _ => None,
        }
    }

    /// Whether an input of this type takes an output of type `from`:
    /// - the same type; `Any` either way (an `Any` output is checked when it runs);
    /// - `Signal` and `Json` take anything (a pulse; generic data);
    /// - `Resource` takes a resource of any kind, and a port of one kind takes a `Resource` (the kind is
    ///   checked when it runs); `File` takes any resource (its file); `Audio` takes `Video` (its sound);
    /// - `Text` takes `Transcript`, `Answer`, `Prompt` and `TextBlocks`; `Prompt` takes `Text`;
    /// - `List<T>` takes `List<U>` or a single `U` when `T` takes `U` (several edges may end there).
    pub fn accepts(&self, from: &PortType) -> bool {
        use PortType as T;
        if self == from || matches!(self, T::Any) || matches!(from, T::Any) {
            return true;
        }
        match (self, from) {
            (T::Signal | T::Json, _) => true,
            (T::List(t), T::List(u)) => t.accepts(u),
            (T::List(t), u) => t.accepts(u),
            (T::Resource, u) => u.is_resource(),
            (t, T::Resource) if t.is_resource() => true,
            (T::File, u) => u.is_resource(),
            (T::Audio, T::Video) => true,
            (T::Text, T::Transcript | T::Answer | T::Prompt | T::TextBlocks) => true,
            (T::Prompt, T::Text) => true,
            _ => false,
        }
    }

    /// Whether an input of this type, mapped over in shards, takes `from`: directly, or one element of it.
    pub fn accepts_mapped(&self, from: &PortType) -> bool {
        self.accepts(from) || from.element().is_some_and(|e| self.accepts(&e))
    }

    /// The table the canvas refuses connections with (`GET /api/flows/types`).
    pub fn table() -> Value {
        let types: Vec<Value> = SCALARS
            .iter()
            .map(|t| {
                let accepts: Vec<String> = SCALARS
                    .iter()
                    .filter(|f| t.accepts(f))
                    .map(|f| f.to_string())
                    .collect();
                json!({
                    "name": t.to_string(),
                    "resource": t.is_resource(),
                    "accepts": accepts,
                    "element": t.element().map(|e| e.to_string()),
                })
            })
            .collect();
        json!({
            "types": types,
            "list": "List<T> takes List<U>, or a single U, when T takes U; several edges may end at a List input",
            "mapped": "an input a step maps over (map_over) also takes a type whose element it takes",
        })
    }
}

impl fmt::Display for PortType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PortType::List(t) => write!(f, "List<{t}>"),
            other => f.write_str(other.scalar_name()),
        }
    }
}

impl FromStr for PortType {
    type Err = String;

    /// `Image`, `List<Image>`, `List<List<Text>>`; names match without regard to case.
    fn from_str(s: &str) -> Result<PortType, String> {
        let t = s.trim();
        if let Some(inner) = t
            .strip_suffix('>')
            .and_then(|x| x.strip_prefix("List<").or_else(|| x.strip_prefix("list<")))
        {
            return Ok(PortType::List(Box::new(inner.parse()?)));
        }
        SCALARS
            .iter()
            .find(|p| p.scalar_name().eq_ignore_ascii_case(t))
            .cloned()
            .ok_or_else(|| format!("unknown port type `{t}`"))
    }
}

impl Serialize for PortType {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for PortType {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<PortType, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// One input or output of a step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Port {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: PortType,
    /// An input that may be empty (the node still runs); always false for outputs.
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub doc: String,
}

impl Port {
    pub fn new(name: &str, ty: PortType) -> Port {
        Port {
            name: name.to_string(),
            ty,
            optional: false,
            doc: String::new(),
        }
    }

    pub fn optional(mut self) -> Port {
        self.optional = true;
        self
    }

    pub fn doc(mut self, doc: &str) -> Port {
        self.doc = doc.to_string();
        self
    }

    /// A port that several edges may end at.
    pub fn is_list(&self) -> bool {
        matches!(self.ty, PortType::List(_))
    }
}

#[cfg(test)]
mod tests {
    use super::PortType as T;
    use super::*;

    #[test]
    fn names_round_trip() {
        for t in SCALARS.iter() {
            assert_eq!(t.to_string().parse::<PortType>(), Ok(t.clone()));
        }
        let nested = T::Image.list().list();
        assert_eq!(nested.to_string(), "List<List<Image>>");
        assert_eq!("List<List<Image>>".parse::<PortType>(), Ok(nested));
        assert_eq!("text".parse::<PortType>(), Ok(T::Text));
        assert!("Picture".parse::<PortType>().is_err());
        assert!("List<Picture>".parse::<PortType>().is_err());
        assert_eq!(
            serde_json::to_string(&T::WebPage.list()).unwrap(),
            "\"List<WebPage>\""
        );
    }

    #[test]
    fn the_table() {
        assert!(T::Resource.accepts(&T::Image));
        assert!(T::Image.accepts(&T::Resource));
        assert!(!T::Image.accepts(&T::Video));
        assert!(T::Audio.accepts(&T::Video));
        assert!(!T::Video.accepts(&T::Audio));
        assert!(T::File.accepts(&T::Document));
        assert!(!T::Resource.accepts(&T::File));
        assert!(T::Text.accepts(&T::Transcript));
        assert!(!T::Transcript.accepts(&T::Text));
        assert!(T::Signal.accepts(&T::Detections));
        assert!(T::Json.accepts(&T::Facts));
        assert!(!T::Facts.accepts(&T::Json));
        assert!(T::Facts.accepts(&T::Any));
        assert!(T::Text.list().accepts(&T::Text));
        assert!(T::Text.list().accepts(&T::Transcript.list()));
        assert!(!T::Text.accepts(&T::Text.list()));
        assert!(T::Image.accepts_mapped(&T::FrameSet));
        assert!(T::Image.accepts_mapped(&T::Image.list()));
        assert!(!T::Text.accepts_mapped(&T::FrameSet));
        let table = T::table();
        assert_eq!(table["types"].as_array().map(Vec::len), Some(35));
    }
}
