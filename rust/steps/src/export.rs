//! Exports as atomic nodes (ADR-087), from the owner's analysis scripts' JSON, XML and training-data outputs. Files
//! go under Fusion's home (`exports/<resource id>/`), never anywhere else:
//!
//! - `export.file` (output): whatever comes in (a node's results, facts, a transcript) written as JSON or XML.
//! - `export.boxes` (dataset): boxes found on a picture or on a video's frames as a training set, COCO JSON or YOLO
//!   text files, with copies of the pictures.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_flow::step::{Class, Inputs, NewFacts, Step, StepCtx, StepOutputs, StepSpec};
use fusion_flow::{FactSource, Port, PortType, Role, StepError};
use serde_json::{Value, json};

use crate::app_of;
use crate::meta::{blocking, file_of};

pub fn steps() -> Vec<Arc<dyn Step>> {
    vec![Arc::new(ExportFile::new()), Arc::new(ExportBoxes::new())]
}

/// A file name of letters, digits, `-`, `_` and `.` only (anything else `_`), never empty or hidden.
pub fn safe_name(s: &str) -> String {
    let n: String = s
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let n = n.trim_start_matches('.').to_string();
    if n.is_empty() { "export".into() } else { n }
}

/// The folder a resource's exports go in.
fn exports_dir(ctx: &StepCtx<'_>) -> Result<PathBuf, StepError> {
    let app = app_of(ctx.env).ok_or_else(|| StepError::crash("the step has no app"))?;
    Ok(fusion_reads::api::home(&app.api)
        .join("exports")
        .join(ctx.resource.id.to_string()))
}

// ------------------------------------------------------------------------------------------------ export.file

fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => o.push(c),
        }
    }
    o
}

/// An XML element name from a JSON key: letters, digits, `-`, `_`, `.`; never starting with a digit, `-`, `.` or
/// "xml".
pub fn xml_name(k: &str) -> String {
    let mut n: String = k
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if n.is_empty()
        || n.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.')
        || n.to_lowercase().starts_with("xml")
    {
        n.insert(0, '_');
    }
    n
}

fn xml_value(out: &mut String, name: &str, v: &Value, depth: usize) {
    let pad = "  ".repeat(depth);
    let tag = xml_name(name);
    match v {
        Value::Null => out.push_str(&format!("{pad}<{tag}/>\n")),
        Value::Object(m) => {
            out.push_str(&format!("{pad}<{tag}>\n"));
            for (k, v) in m {
                xml_value(out, k, v, depth + 1);
            }
            out.push_str(&format!("{pad}</{tag}>\n"));
        }
        Value::Array(a) => {
            out.push_str(&format!("{pad}<{tag}>\n"));
            for v in a {
                xml_value(out, "item", v, depth + 1);
            }
            out.push_str(&format!("{pad}</{tag}>\n"));
        }
        Value::String(s) => out.push_str(&format!("{pad}<{tag}>{}</{tag}>\n", xml_escape(s))),
        other => out.push_str(&format!("{pad}<{tag}>{other}</{tag}>\n")),
    }
}

/// JSON as XML: objects as elements named by their keys, arrays as `<item>` elements, text escaped; the root
/// `<fusion resource="…">`.
pub fn to_xml(v: &Value, resource: i64) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!("<fusion resource=\"{resource}\">\n"));
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                xml_value(&mut out, k, v, 1);
            }
        }
        other => xml_value(&mut out, "value", other, 1),
    }
    out.push_str("</fusion>\n");
    out
}

/// `export.file`: what comes in, as a JSON or XML file.
pub struct ExportFile {
    spec: StepSpec,
}

impl ExportFile {
    pub fn new() -> ExportFile {
        ExportFile {
            spec: StepSpec::new("export.file", 1, Class::Io)
                .title("Save as JSON or XML")
                .doc(
                    "Writes whatever comes in (a node's results, the facts, a transcript, a list of tracks) as a JSON \
                     or XML file in Fusion's home (exports/<resource>/<name>), for another program to read. Nothing \
                     leaves this computer.",
                )
                .group("output/files")
                .role(Role::Output)
                .memo(false)
                .input(Port::new("value", PortType::Any).doc("what to write"))
                .output(Port::new("file", PortType::File).doc("the file written"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "default": "report", "title": "Name"},
                        "format": {"type": "string", "enum": ["json", "xml"], "default": "json", "title": "As"}
                    }
                })),
        }
    }
}

impl Default for ExportFile {
    fn default() -> ExportFile {
        ExportFile::new()
    }
}

#[async_trait::async_trait]
impl Step for ExportFile {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let xml = ctx.params.get("format").and_then(Value::as_str) == Some("xml");
        let name = safe_name(
            ctx.params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("report"),
        );
        let value = inputs.get("value").cloned().unwrap_or(Value::Null);
        let dir = exports_dir(&ctx)?;
        let rid = ctx.resource.id;
        let file = dir.join(format!("{name}.{}", if xml { "xml" } else { "json" }));
        let to = file.clone();
        blocking(&ctx, move || {
            std::fs::create_dir_all(&dir)
                .map_err(|e| StepError::transient(format!("the exports folder: {e}")))?;
            let body = if xml {
                to_xml(&value, rid)
            } else {
                serde_json::to_string_pretty(&value).unwrap_or_default()
            };
            std::fs::write(&to, body)
                .map_err(|e| StepError::transient(format!("{}: {e}", to.display())))
        })
        .await?;
        Ok(StepOutputs::default().value("file", json!({"path": file.to_string_lossy()})))
    }
}

// ------------------------------------------------------------------------------------------------ export.boxes

/// A picture with its boxes, as `export.boxes` writes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Labelled {
    pub file: PathBuf,
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// `(label, [x, y, w, h])` as fractions.
    pub boxes: Vec<(String, [f64; 4])>,
}

/// The labels, sorted, each its class number (0..).
pub fn classes(pictures: &[Labelled]) -> Vec<String> {
    let mut l: Vec<String> = pictures
        .iter()
        .flat_map(|p| p.boxes.iter().map(|b| b.0.clone()))
        .collect();
    l.sort();
    l.dedup();
    l
}

/// COCO's detection format: images, categories (1..) and annotations with boxes in pixels `[x, y, w, h]`.
pub fn coco(pictures: &[Labelled]) -> Value {
    let cls = classes(pictures);
    let mut images = Vec::new();
    let mut anns = Vec::new();
    for (i, p) in pictures.iter().enumerate() {
        images
            .push(json!({"id": i + 1, "file_name": p.name, "width": p.width, "height": p.height}));
        for (label, b) in &p.boxes {
            let (w, h) = (f64::from(p.width), f64::from(p.height));
            let px = [b[0] * w, b[1] * h, b[2] * w, b[3] * h].map(|v| (v * 10.0).round() / 10.0);
            let cat = cls.iter().position(|c| c == label).map_or(0, |n| n + 1);
            anns.push(json!({"id": anns.len() + 1, "image_id": i + 1, "category_id": cat, "bbox": px,
                             "area": ((px[2] * px[3]) * 10.0).round() / 10.0, "iscrowd": 0, "segmentation": []}));
        }
    }
    let categories: Vec<Value> = cls
        .iter()
        .enumerate()
        .map(|(i, c)| json!({"id": i + 1, "name": c}))
        .collect();
    json!({"info": {"description": "Exported by Fusion"}, "images": images, "annotations": anns, "categories": categories})
}

/// One picture's YOLO label file: a line per box, `class cx cy w h` as fractions.
pub fn yolo_lines(p: &Labelled, cls: &[String]) -> String {
    let mut s = String::new();
    for (label, b) in &p.boxes {
        if let Some(c) = cls.iter().position(|x| x == label) {
            s.push_str(&format!(
                "{c} {:.6} {:.6} {:.6} {:.6}\n",
                b[0] + b[2] / 2.0,
                b[1] + b[3] / 2.0,
                b[2],
                b[3]
            ));
        }
    }
    s
}

/// Writes pictures and their boxes into `dir` as COCO (`images/`, `annotations.json`) or YOLO (`images/`,
/// `labels/`, `classes.txt`).
pub fn write_boxes(dir: &Path, pictures: &[Labelled], yolo: bool) -> Result<(), String> {
    let images = dir.join("images");
    std::fs::create_dir_all(&images).map_err(|e| e.to_string())?;
    for p in pictures {
        std::fs::copy(&p.file, images.join(&p.name))
            .map_err(|e| format!("{}: {e}", p.file.display()))?;
    }
    if yolo {
        let cls = classes(pictures);
        let labels = dir.join("labels");
        std::fs::create_dir_all(&labels).map_err(|e| e.to_string())?;
        for p in pictures {
            let stem = Path::new(&p.name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            std::fs::write(labels.join(format!("{stem}.txt")), yolo_lines(p, &cls))
                .map_err(|e| e.to_string())?;
        }
        std::fs::write(dir.join("classes.txt"), cls.join("\n") + "\n").map_err(|e| e.to_string())
    } else {
        let body = serde_json::to_string_pretty(&coco(pictures)).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("annotations.json"), body).map_err(|e| e.to_string())
    }
}

/// `export.boxes`: boxes as a training set.
pub struct ExportBoxes {
    spec: StepSpec,
}

impl ExportBoxes {
    pub fn new() -> ExportBoxes {
        ExportBoxes {
            spec: StepSpec::new("export.boxes", 1, Class::Io)
                .title("Export boxes for training")
                .doc(
                    "Writes the boxes found on a picture, or on a video's frames (from Objects, Find in picture, \
                     Faces, Barcodes), as a training set for a detector: COCO (annotations.json) or YOLO (a labels \
                     file a picture and classes.txt), with copies of the pictures, in Fusion's home \
                     (exports/<resource>/<name>).",
                )
                .group("datasets/export")
                .role(Role::Dataset)
                .input(Port::new("detections", PortType::Detections).doc("[{label, box, key?}]"))
                .output(Port::new("folder", PortType::File).doc("the folder written"))
                .output(Port::new("facts", PortType::Facts).doc("exported: {pictures, boxes, format}"))
                .params(json!({
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "default": "boxes", "title": "Name"},
                        "format": {"type": "string", "enum": ["coco", "yolo"], "default": "coco", "title": "As"},
                        "min_confidence": {"type": "number", "minimum": 0, "maximum": 1, "default": 0, "title": "At least this sure"}
                    }
                })),
        }
    }
}

impl Default for ExportBoxes {
    fn default() -> ExportBoxes {
        ExportBoxes::new()
    }
}

#[async_trait::async_trait]
impl Step for ExportBoxes {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let yolo = ctx.params.get("format").and_then(Value::as_str) == Some("yolo");
        let name = safe_name(
            ctx.params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("boxes"),
        );
        let min_conf = ctx
            .params
            .get("min_confidence")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let found = inputs
            .get("detections")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // boxes by the picture they were found on: a keyframe (its key), or the resource's own picture ("")
        let mut by: BTreeMap<String, (Option<f64>, Vec<(String, [f64; 4])>)> = BTreeMap::new();
        for d in &found {
            if d.get("confidence")
                .and_then(Value::as_f64)
                .is_some_and(|c| c < min_conf)
            {
                continue;
            }
            let boxes = crate::picture_ops::boxes_of(Some(&json!([d])));
            let key = d
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let e = by
                .entry(key)
                .or_insert((d.get("t").and_then(Value::as_f64), Vec::new()));
            e.1.extend(boxes);
        }
        let frames: Vec<Value> = by
            .iter()
            .filter(|(k, _)| !k.is_empty())
            .map(|(k, (t, _))| json!({"key": k, "t": t}))
            .collect();
        let mut files: BTreeMap<String, PathBuf> = crate::vision::keyframes(&ctx, &frames)?
            .into_iter()
            .map(|p| (p.key, p.file))
            .collect();
        if by.contains_key("")
            && let Some(f) = file_of(&ctx)
        {
            files.insert(String::new(), f);
        }
        let dir = exports_dir(&ctx)?.join(&name);
        let to = dir.clone();
        let (pictures, boxes) = blocking(&ctx, move || {
            let mut list = Vec::new();
            for (key, (_, boxes)) in by {
                let Some(file) = files.get(&key) else {
                    continue;
                };
                let Ok((width, height)) = fusion_images::image::image_dimensions(file) else {
                    log::warn!("export.boxes: {} can't be read", file.display());
                    continue;
                };
                let ext = file
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_else(|| "jpg".into());
                let stem = if key.is_empty() {
                    "picture".to_string()
                } else {
                    safe_name(&key.replace('=', "-"))
                };
                list.push(Labelled {
                    file: file.clone(),
                    name: format!("{stem}.{ext}"),
                    width,
                    height,
                    boxes,
                });
            }
            write_boxes(&to, &list, yolo)
                .map_err(|e| StepError::transient(format!("the export: {e}")))?;
            let n: usize = list.iter().map(|p| p.boxes.len()).sum();
            Ok((list.len(), n))
        })
        .await?;
        let facts = json!({"exported": {"pictures": pictures, "boxes": boxes, "format": if yolo { "yolo" } else { "coco" }}});
        let mut out = StepOutputs::default();
        out.facts.push(NewFacts {
            source: FactSource::Derived,
            data: facts.clone(),
            confidence: None,
        });
        Ok(out
            .value("folder", json!({"path": dir.to_string_lossy()}))
            .value("facts", facts))
    }
}
