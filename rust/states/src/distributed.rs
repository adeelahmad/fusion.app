//! Distributed Map: a Map whose `ItemProcessor.ProcessorConfig.Mode` is `DISTRIBUTED`. Its items can come from an
//! `ItemReader` (`arn:aws:states:::s3:getObject` read as CSV, JSON or JSON Lines, or `s3:listObjectsV2`, or any Task
//! resource that gives a list or a file's text), go to the children in `ItemBatcher` batches, may fail up to
//! `ToleratedFailureCount`/`Percentage` without failing the Map, and are given back as `ResultWriter` says (its
//! `WriterConfig` alone, or written with `s3:putObject`). Here it runs on the machine like an inline Map with more
//! side by side ([`MOST_SIDE_BY_SIDE`]); `ExecutionType` (STANDARD or EXPRESS) is kept but runs the same.

use serde_json::{Map, Value, json};

use crate::AslError;
use crate::asl::{self, ResourceCheck, Secs};
use crate::error::names;

/// The most children a Distributed Map runs side by side (AWS allows 10,000; this is one machine).
pub const MOST_SIDE_BY_SIDE: usize = 1000;
/// The most items an `ItemReader` may give (AWS's limit is far higher; this keeps the saved place in reach).
pub const MOST_ITEMS: usize = 100_000;
/// The most pages `s3:listObjectsV2` is asked for.
pub const MOST_PAGES: usize = 1000;
/// `s3:getObject`.
pub const GET_OBJECT: &str = "arn:aws:states:::s3:getObject";
/// `s3:listObjectsV2`.
pub const LIST_OBJECTS: &str = "arn:aws:states:::s3:listObjectsV2";
/// `s3:putObject`.
pub const PUT_OBJECT: &str = "arn:aws:states:::s3:putObject";

#[derive(Clone, Debug, PartialEq)]
pub struct Distributed {
    /// `STANDARD` or `EXPRESS`.
    pub execution_type: String,
    pub reader: Option<Reader>,
    pub batcher: Option<Batcher>,
    pub writer: Option<Writer>,
    pub tolerated_count: Option<Secs>,
    pub tolerated_percent: Option<Secs>,
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputType {
    Csv,
    Json,
    Jsonl,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reader {
    pub resource: String,
    /// `Parameters` (JSONPath) or `Arguments` (JSONata).
    pub parameters: Option<Value>,
    pub input_type: Option<InputType>,
    /// `LOAD_AND_FLATTEN`: every listed object read and its items given in turn.
    pub load_and_flatten: bool,
    /// `CSVHeaders` when `CSVHeaderLocation` is `GIVEN`; none means the first row.
    pub csv_headers: Option<Vec<String>>,
    pub csv_delimiter: char,
    /// A JSON Pointer to the list in a JSON file.
    pub items_pointer: Option<String>,
    pub max_items: Option<Secs>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Batcher {
    pub max_items: Option<Secs>,
    pub max_bytes: Option<Secs>,
    pub batch_input: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Transformation {
    None,
    Compact,
    Flatten,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Writer {
    /// `s3:putObject` (or another Task resource), with its `Parameters`/`Arguments` (`Bucket`, `Prefix`).
    pub resource: Option<String>,
    pub parameters: Option<Value>,
    pub transformation: Transformation,
    pub jsonl: bool,
    /// `WriterConfig` was set.
    pub configured: bool,
}

/// Fields only a Distributed Map takes.
pub const FIELDS_JSONPATH: [&str; 8] = [
    "ItemReader",
    "ItemBatcher",
    "ResultWriter",
    "ToleratedFailurePercentage",
    "ToleratedFailurePercentagePath",
    "ToleratedFailureCount",
    "ToleratedFailureCountPath",
    "Label",
];
pub const FIELDS_JSONATA: [&str; 6] = [
    "ItemReader",
    "ItemBatcher",
    "ResultWriter",
    "ToleratedFailurePercentage",
    "ToleratedFailureCount",
    "Label",
];

/// Whether the Map's `ItemProcessor` runs in `DISTRIBUTED` mode, and its `ExecutionType`.
pub fn mode(o: &Map<String, Value>) -> Option<String> {
    let pc = o.get("ItemProcessor")?.get("ProcessorConfig")?;
    (pc.get("Mode").and_then(Value::as_str) == Some("DISTRIBUTED")).then(|| {
        pc.get("ExecutionType")
            .and_then(Value::as_str)
            .unwrap_or("STANDARD")
            .to_string()
    })
}

/// A number field (or its `…Path`, or a JSONata expression): 0 or more, at most `most`.
fn number(
    o: &Map<String, Value>,
    f: &str,
    at: &str,
    jsonata: bool,
    most: f64,
    problems: &mut Vec<String>,
) -> Option<Secs> {
    let fixed = |v: &Value, problems: &mut Vec<String>| match v
        .as_f64()
        .filter(|n| *n >= 0.0 && *n <= most && n.is_finite())
    {
        Some(n) => Some(Secs::Fixed(n)),
        None => {
            problems.push(format!("{at}.{f}: must be a number from 0 to {most}"));
            None
        }
    };
    if jsonata {
        match o.get(f)? {
            Value::String(t) if crate::jsonata::expr_of(t).is_some() => {
                crate::jsonata::check(&o[f], &format!("{at}.{f}"), &asl::BEFORE, problems);
                Some(Secs::Expr(o[f].clone()))
            }
            v => fixed(v, problems),
        }
    } else {
        match o.get(f) {
            Some(v) if !o.contains_key(&format!("{f}Path")) => fixed(v, problems),
            _ => asl::secs(o, f, at, problems),
        }
    }
}

/// `Parameters` (JSONPath, a template) or `Arguments` (JSONata).
fn arguments(
    o: &Map<String, Value>,
    at: &str,
    jsonata: bool,
    problems: &mut Vec<String>,
) -> Option<Value> {
    if jsonata {
        asl::jsonata_field(o, "Arguments", at, &asl::BEFORE, problems)
    } else {
        asl::template_field(o, "Parameters", at, problems)
    }
}

fn object<'a>(
    v: &'a Value,
    at: &str,
    problems: &mut Vec<String>,
) -> Option<&'a Map<String, Value>> {
    let o = v.as_object();
    if o.is_none() {
        problems.push(format!("{at}: must be an object"));
    }
    o
}

fn reader(
    v: &Value,
    at: &str,
    rc: ResourceCheck<'_>,
    jsonata: bool,
    problems: &mut Vec<String>,
) -> Option<Reader> {
    let o = object(v, at, problems)?;
    let args = if jsonata { "Arguments" } else { "Parameters" };
    asl::known(o, &["Resource", args, "ReaderConfig"], at, problems);
    let resource = match o.get("Resource").and_then(Value::as_str) {
        Some(r) => {
            if let Err(e) = rc(r) {
                problems.push(format!("{at}.Resource: {e}"));
            }
            r.to_string()
        }
        None => {
            problems.push(format!(
                "{at}.Resource: say where the items come from ({GET_OBJECT}, {LIST_OBJECTS} or a Task resource)"
            ));
            String::new()
        }
    };
    let parameters = arguments(o, at, jsonata, problems);
    let empty = Map::new();
    let rc_at = format!("{at}.ReaderConfig");
    let cfg = match o.get("ReaderConfig") {
        Some(c) => object(c, &rc_at, problems).unwrap_or(&empty),
        None => &empty,
    };
    let max_path = if jsonata { "MaxItems" } else { "MaxItemsPath" };
    asl::known(
        cfg,
        &[
            "InputType",
            "Transformation",
            "CSVHeaderLocation",
            "CSVHeaders",
            "CSVDelimiter",
            "ItemsPointer",
            "MaxItems",
            max_path,
            "ManifestType",
        ],
        &rc_at,
        problems,
    );
    let input_type = match cfg.get("InputType").and_then(Value::as_str) {
        None => None,
        Some("CSV") => Some(InputType::Csv),
        Some("JSON") => Some(InputType::Json),
        Some("JSONL") => Some(InputType::Jsonl),
        Some(t @ ("PARQUET" | "MANIFEST")) => {
            problems.push(format!(
                "{rc_at}.InputType: {t} files can't be read here yet; use CSV, JSON or JSONL"
            ));
            None
        }
        Some(t) => {
            problems.push(format!("{rc_at}.InputType: '{t}' (CSV, JSON or JSONL)"));
            None
        }
    };
    let load_and_flatten = match cfg.get("Transformation").and_then(Value::as_str) {
        None | Some("NONE") => false,
        Some("LOAD_AND_FLATTEN") => true,
        Some(t) => {
            problems.push(format!(
                "{rc_at}.Transformation: '{t}' (NONE or LOAD_AND_FLATTEN)"
            ));
            false
        }
    };
    if load_and_flatten && resource != LIST_OBJECTS {
        problems.push(format!(
            "{rc_at}.Transformation: LOAD_AND_FLATTEN goes with {LIST_OBJECTS}"
        ));
    }
    if (resource == GET_OBJECT || load_and_flatten)
        && input_type.is_none()
        && cfg.get("InputType").is_none()
    {
        problems.push(format!(
            "{rc_at}.InputType: say how the file is read (CSV, JSON or JSONL)"
        ));
    }
    let csv_headers = match cfg.get("CSVHeaderLocation").and_then(Value::as_str) {
        None | Some("FIRST_ROW") => {
            if cfg.contains_key("CSVHeaders") {
                problems.push(format!(
                    "{rc_at}.CSVHeaders: only with CSVHeaderLocation GIVEN"
                ));
            }
            None
        }
        Some("GIVEN") => match cfg.get("CSVHeaders").and_then(Value::as_array) {
            Some(a) if !a.is_empty() && a.iter().all(Value::is_string) => Some(
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
            ),
            _ => {
                problems.push(format!(
                    "{rc_at}.CSVHeaders: list the column names (CSVHeaderLocation is GIVEN)"
                ));
                None
            }
        },
        Some(t) => {
            problems.push(format!(
                "{rc_at}.CSVHeaderLocation: '{t}' (FIRST_ROW or GIVEN)"
            ));
            None
        }
    };
    let csv_delimiter = match cfg.get("CSVDelimiter").and_then(Value::as_str) {
        None | Some("COMMA") => ',',
        Some("PIPE") => '|',
        Some("SEMICOLON") => ';',
        Some("SPACE") => ' ',
        Some("TAB") => '\t',
        Some(t) => {
            problems.push(format!(
                "{rc_at}.CSVDelimiter: '{t}' (COMMA, PIPE, SEMICOLON, SPACE or TAB)"
            ));
            ','
        }
    };
    let items_pointer = match cfg.get("ItemsPointer") {
        None => None,
        Some(Value::String(p)) if p.is_empty() || p.starts_with('/') => {
            if input_type != Some(InputType::Json) {
                problems.push(format!("{rc_at}.ItemsPointer: only with InputType JSON"));
            }
            Some(p.clone())
        }
        Some(_) => {
            problems.push(format!(
                "{rc_at}.ItemsPointer: a JSON Pointer, such as /data/items"
            ));
            None
        }
    };
    let max_items = number(cfg, "MaxItems", &rc_at, jsonata, 100_000_000.0, problems);
    Some(Reader {
        resource,
        parameters,
        input_type,
        load_and_flatten,
        csv_headers,
        csv_delimiter,
        items_pointer,
        max_items,
    })
}

fn batcher(v: &Value, at: &str, jsonata: bool, problems: &mut Vec<String>) -> Option<Batcher> {
    let o = object(v, at, problems)?;
    let mut fields = vec!["MaxItemsPerBatch", "MaxInputBytesPerBatch", "BatchInput"];
    if !jsonata {
        fields.extend(["MaxItemsPerBatchPath", "MaxInputBytesPerBatchPath"]);
    }
    asl::known(o, &fields, at, problems);
    let max_items = number(o, "MaxItemsPerBatch", at, jsonata, 100_000_000.0, problems);
    let max_bytes = number(o, "MaxInputBytesPerBatch", at, jsonata, 262_144.0, problems);
    if max_items.is_none() && max_bytes.is_none() {
        problems.push(format!(
            "{at}: set MaxItemsPerBatch or MaxInputBytesPerBatch (or both)"
        ));
    }
    let batch_input = if jsonata {
        asl::jsonata_field(o, "BatchInput", at, &asl::BEFORE, problems)
    } else {
        asl::template_field(o, "BatchInput", at, problems)
    };
    Some(Batcher {
        max_items,
        max_bytes,
        batch_input,
    })
}

fn writer(
    v: &Value,
    at: &str,
    rc: ResourceCheck<'_>,
    jsonata: bool,
    problems: &mut Vec<String>,
) -> Option<Writer> {
    let o = object(v, at, problems)?;
    let args = if jsonata { "Arguments" } else { "Parameters" };
    asl::known(o, &["Resource", args, "WriterConfig"], at, problems);
    let resource = o.get("Resource").and_then(Value::as_str).map(|r| {
        if let Err(e) = rc(r) {
            problems.push(format!("{at}.Resource: {e}"));
        }
        r.to_string()
    });
    let parameters = arguments(o, at, jsonata, problems);
    if resource.is_some() != parameters.is_some() {
        problems.push(format!("{at}: set Resource and {args} together"));
    }
    let wc_at = format!("{at}.WriterConfig");
    let wc = o.get("WriterConfig");
    let configured = wc.is_some();
    if resource.is_none() && !configured {
        problems.push(format!(
            "{at}: set WriterConfig, or Resource and {args}, or all three"
        ));
    }
    let empty = Map::new();
    let wc = match wc {
        Some(w) => object(w, &wc_at, problems).unwrap_or(&empty),
        None => &empty,
    };
    asl::known(wc, &["Transformation", "OutputType"], &wc_at, problems);
    let transformation = match wc.get("Transformation").and_then(Value::as_str) {
        None if configured => Transformation::Compact,
        None => Transformation::None,
        Some("NONE") => Transformation::None,
        Some("COMPACT") => Transformation::Compact,
        Some("FLATTEN") => Transformation::Flatten,
        Some(t) => {
            problems.push(format!(
                "{wc_at}.Transformation: '{t}' (NONE, COMPACT or FLATTEN)"
            ));
            Transformation::None
        }
    };
    let jsonl = match wc.get("OutputType").and_then(Value::as_str) {
        None | Some("JSON") => false,
        Some("JSONL") => true,
        Some(t) => {
            problems.push(format!("{wc_at}.OutputType: '{t}' (JSON or JSONL)"));
            false
        }
    };
    Some(Writer {
        resource,
        parameters,
        transformation,
        jsonl,
        configured,
    })
}

/// A Label: at most 40 characters, none of the ones a Map Run's name can't hold.
fn label(o: &Map<String, Value>, at: &str, problems: &mut Vec<String>) -> Option<String> {
    let v = o.get("Label")?;
    let Some(t) = v.as_str() else {
        problems.push(format!("{at}.Label: must be a text"));
        return None;
    };
    let bad =
        |c: char| c.is_whitespace() || c.is_control() || "<>{}[]?*\"#%\\^|~`$&,;:/".contains(c);
    if t.is_empty() || t.chars().count() > 40 || t.chars().any(bad) {
        problems.push(format!(
            "{at}.Label: '{t}' must be 1 to 40 characters, without spaces or < > {{ }} [ ] ? * \" # % \\ ^ | ~ ` $ & , ; : /"
        ));
    }
    Some(t.to_string())
}

/// Reads a Map's Distributed fields (`execution_type` from [`mode`]); for a Map that isn't Distributed, names the
/// fields it can't take.
pub fn parse(
    o: &Map<String, Value>,
    at: &str,
    rc: ResourceCheck<'_>,
    jsonata: bool,
    execution_type: Option<String>,
    problems: &mut Vec<String>,
) -> Option<Box<Distributed>> {
    let Some(execution_type) = execution_type else {
        for f in if jsonata {
            &FIELDS_JSONATA[..5]
        } else {
            &FIELDS_JSONPATH[..7]
        } {
            if o.contains_key(*f) {
                problems.push(format!(
                    "{at}.{f}: only a Distributed Map takes it (set ItemProcessor.ProcessorConfig.Mode to DISTRIBUTED)"
                ));
            }
        }
        return None;
    };
    let reader = o
        .get("ItemReader")
        .and_then(|v| reader(v, &format!("{at}.ItemReader"), rc, jsonata, problems));
    if reader.is_some() && (o.contains_key("ItemsPath") || o.contains_key("Items")) {
        problems.push(format!(
            "{at}: the items come from ItemReader; leave out ItemsPath and Items"
        ));
    }
    let batcher = o
        .get("ItemBatcher")
        .and_then(|v| batcher(v, &format!("{at}.ItemBatcher"), jsonata, problems));
    let writer = o
        .get("ResultWriter")
        .and_then(|v| writer(v, &format!("{at}.ResultWriter"), rc, jsonata, problems));
    let tolerated_count = number(
        o,
        "ToleratedFailureCount",
        at,
        jsonata,
        100_000_000.0,
        problems,
    );
    let tolerated_percent = number(
        o,
        "ToleratedFailurePercentage",
        at,
        jsonata,
        100.0,
        problems,
    );
    Some(Box::new(Distributed {
        execution_type,
        reader,
        batcher,
        writer,
        tolerated_count,
        tolerated_percent,
        label: label(o, at, problems),
    }))
}

fn reader_failed(what: impl std::fmt::Display) -> AslError {
    AslError::new(names::ITEM_READER_FAILED, what.to_string())
}

/// The text of a file a reader was given: itself, or an object's `Body` (`body`), or a list already.
fn body(v: &Value) -> &Value {
    for k in ["Body", "body", "text", "content"] {
        if let Some(b) = v.get(k) {
            return b;
        }
    }
    v
}

/// One file's items, read as `ReaderConfig` says.
pub fn file_items(got: &Value, r: &Reader) -> Result<Vec<Value>, AslError> {
    let b = body(got);
    let text = match b {
        Value::String(t) => t.as_str(),
        Value::Array(a) if r.items_pointer.is_none() => return Ok(a.clone()),
        other => {
            let v = match &r.items_pointer {
                Some(p) => other.pointer(p).cloned().ok_or_else(|| {
                    reader_failed(format!("the file has nothing at ItemsPointer '{p}'"))
                })?,
                None => other.clone(),
            };
            return match v {
                Value::Array(a) => Ok(a),
                other => Err(reader_failed(format!(
                    "the file gave {}, not a list of items",
                    crate::run::kind_of(&other)
                ))),
            };
        }
    };
    match r.input_type.as_ref().unwrap_or(&InputType::Json) {
        InputType::Json => {
            let v: Value = serde_json::from_str(text)
                .map_err(|e| reader_failed(format!("the file isn't JSON: {e}")))?;
            let v = match &r.items_pointer {
                Some(p) => v.pointer(p).cloned().ok_or_else(|| {
                    reader_failed(format!("the file has nothing at ItemsPointer '{p}'"))
                })?,
                None => v,
            };
            match v {
                Value::Array(a) => Ok(a),
                other => Err(reader_failed(format!(
                    "the JSON file holds {}, not a list (set ItemsPointer to the list in it)",
                    crate::run::kind_of(&other)
                ))),
            }
        }
        InputType::Jsonl => text
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
            .map(|(i, l)| {
                serde_json::from_str(l)
                    .map_err(|e| reader_failed(format!("line {} isn't JSON: {e}", i + 1)))
            })
            .collect(),
        InputType::Csv => csv_items(text, r.csv_delimiter, r.csv_headers.as_deref()),
    }
}

/// CSV rows as objects of texts: quotes and `""` inside them, a backslash keeps the next character; a short row's
/// missing fields are "", a long row's extra fields are dropped (as AWS reads CSV).
pub fn csv_items(
    text: &str,
    delimiter: char,
    given: Option<&[String]>,
) -> Result<Vec<Value>, AslError> {
    let mut rows = csv_rows(text, delimiter)?.into_iter();
    let headers: Vec<String> = match given {
        Some(h) => h.to_vec(),
        None => rows.next().unwrap_or_default(),
    };
    if headers.is_empty() {
        return Err(reader_failed("the CSV file has no header row"));
    }
    Ok(rows
        .map(|row| {
            let mut o = Map::new();
            for (i, h) in headers.iter().enumerate() {
                o.insert(h.clone(), json!(row.get(i).cloned().unwrap_or_default()));
            }
            Value::Object(o)
        })
        .collect())
}

fn csv_rows(text: &str, delimiter: char) -> Result<Vec<Vec<String>>, AslError> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\\' => field.push(chars.next().unwrap_or('\\')),
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => {
                quoted = true;
                started = true;
            }
            '\\' => {
                field.push(chars.next().unwrap_or('\\'));
                started = true;
            }
            c if c == delimiter => {
                row.push(std::mem::take(&mut field));
                started = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                if started || !field.is_empty() {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                started = false;
            }
            c => {
                field.push(c);
                started = true;
            }
        }
    }
    if quoted {
        return Err(reader_failed("the CSV file ends inside a quoted field"));
    }
    if started || !field.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

/// `s3:listObjectsV2`'s objects as AWS gives them to a Distributed Map (`Etag`, `Key`, `LastModified`, `Size`,
/// `StorageClass`), from AWS's answer or the aws plugin's snake_case one; and the next page's token.
pub fn listing(got: &Value) -> (Vec<Value>, Option<String>) {
    let pick = |o: &Value, a: &str, b: &str| -> Value {
        o.get(a)
            .or_else(|| o.get(b))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let list = got
        .get("Contents")
        .or_else(|| got.get("contents"))
        .or_else(|| got.get("objects"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let items = list
        .iter()
        .map(|o| {
            let mut it = json!({
                "Etag": pick(o, "ETag", "e_tag"),
                "Key": pick(o, "Key", "key"),
                "LastModified": pick(o, "LastModified", "last_modified"),
                "Size": pick(o, "Size", "size"),
                "StorageClass": pick(o, "StorageClass", "storage_class"),
            });
            if it["Etag"].is_null()
                && let Some(e) = o.get("Etag")
            {
                it["Etag"] = e.clone();
            }
            it
        })
        .collect();
    let more = pick(got, "IsTruncated", "is_truncated") == json!(true);
    let token = pick(got, "NextContinuationToken", "next_continuation_token");
    (
        items,
        token
            .as_str()
            .filter(|t| more && !t.is_empty())
            .map(str::to_string),
    )
}

/// Items in batches of at most `max_items`, and at most `max_bytes` of JSON each (an item bigger than that goes
/// alone).
pub fn batches(
    items: Vec<Value>,
    max_items: Option<usize>,
    max_bytes: Option<usize>,
) -> Vec<Vec<Value>> {
    let mut out: Vec<Vec<Value>> = Vec::new();
    let mut cur: Vec<Value> = Vec::new();
    let mut bytes = 2usize;
    for it in items {
        let size = serde_json::to_string(&it).map_or(0, |s| s.len()) + 1;
        let full_n = max_items.is_some_and(|n| cur.len() >= n.max(1));
        let full_b = max_bytes.is_some_and(|b| !cur.is_empty() && bytes + size > b);
        if full_n || full_b {
            out.push(std::mem::take(&mut cur));
            bytes = 2;
        }
        bytes += size;
        cur.push(it);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// One child's result as `ResultWriter` keeps it (`NONE`): its input, output or error, and status.
pub fn entry(name: &str, input: &Value, r: &Result<Value, AslError>, prefix: &str) -> Value {
    let text = |v: &Value| serde_json::to_string(v).unwrap_or_default();
    let mut e = json!({
        "ExecutionArn": format!("{prefix}:{name}"),
        "Input": text(input),
        "InputDetails": {"Included": true},
        "Name": name,
    });
    match r {
        Ok(v) => {
            e["Output"] = json!(text(v));
            e["OutputDetails"] = json!({"Included": true});
            e["Status"] = json!("SUCCEEDED");
        }
        Err(err) => {
            e["Error"] = json!(err.error);
            e["Cause"] = json!(err.cause);
            e["Status"] = json!("FAILED");
        }
    }
    e
}

/// The children's results as `Transformation` gives them: `NONE` the entries, `COMPACT` the outputs, `FLATTEN` the
/// outputs with lists spread out. A failed child stays its entry.
pub fn transform(
    entries: &[Value],
    results: &[Result<Value, AslError>],
    t: &Transformation,
) -> Vec<Value> {
    let mut out = Vec::new();
    for (e, r) in entries.iter().zip(results) {
        match (t, r) {
            (Transformation::None, _) | (_, Err(_)) => out.push(e.clone()),
            (Transformation::Compact, Ok(v)) => out.push(v.clone()),
            (Transformation::Flatten, Ok(Value::Array(a))) => out.extend(a.iter().cloned()),
            (Transformation::Flatten, Ok(v)) => out.push(v.clone()),
        }
    }
    out
}

/// A list as a file's text: a JSON array, or JSON Lines.
pub fn file_text(list: &[Value], jsonl: bool) -> String {
    if jsonl {
        list.iter()
            .map(|v| serde_json::to_string(v).unwrap_or_default() + "\n")
            .collect()
    } else {
        serde_json::to_string(list).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_as_aws_reads_it() {
        let rows = csv_items(
            "a,b,c\n1,\"x, \"\"y\"\"\",3\n4\n5,6,7,8\r\n\"multi\nline\",q\\,r,\n",
            ',',
            None,
        )
        .unwrap_or_default();
        assert_eq!(
            rows,
            vec![
                json!({"a": "1", "b": "x, \"y\"", "c": "3"}),
                json!({"a": "4", "b": "", "c": ""}),
                json!({"a": "5", "b": "6", "c": "7"}),
                json!({"a": "multi\nline", "b": "q,r", "c": ""}),
            ]
        );
        let given = csv_items("1|2\n", '|', Some(&["x".into(), "y".into()])).unwrap_or_default();
        assert_eq!(given, vec![json!({"x": "1", "y": "2"})]);
        assert!(csv_items("a\n\"open", ',', None).is_err());
    }

    #[test]
    fn batches_by_count_and_bytes() {
        let items: Vec<Value> = (0..5).map(|i| json!(i)).collect();
        assert_eq!(batches(items.clone(), Some(2), None).len(), 3);
        // "[0,1]" is 5 bytes: two items fit in 6, a third doesn't
        let b = batches(items, None, Some(6));
        assert_eq!(
            b,
            vec![
                vec![json!(0), json!(1)],
                vec![json!(2), json!(3)],
                vec![json!(4)]
            ]
        );
    }

    #[test]
    fn listings_from_aws_and_the_plugin() {
        let (a, t) = listing(
            &json!({"Contents": [{"Key": "k", "Size": 1, "ETag": "\"e\""}],
            "IsTruncated": true, "NextContinuationToken": "n"}),
        );
        assert_eq!(a[0]["Key"], "k");
        assert_eq!(a[0]["Etag"], "\"e\"");
        assert_eq!(t.as_deref(), Some("n"));
        let (b, t) = listing(&json!({"contents": [{"key": "p", "size": 2, "e_tag": "f"}]}));
        assert_eq!(b[0]["Key"], "p");
        assert_eq!(b[0]["Etag"], "f");
        assert_eq!(t, None);
    }
}
