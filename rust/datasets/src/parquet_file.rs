//! Exports as Parquet: a column each for `id`, `split`, `kind`, `input` and `output` (text), and `data`, `pii` and
//! `source` (JSON as text: what's in them differs from row to row, so no column of theirs would hold them all).
//! Rows with pictures get an `image` column holding each picture itself, in the shape Hugging Face's viewer and
//! `datasets` library show as a picture (`{bytes, path}`), so the file is whole without the `images` folder.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use parquet::data_type::{ByteArray, ByteArrayType};
use parquet::errors::ParquetError;
use parquet::file::metadata::KeyValue;
use parquet::file::properties::WriterProperties;
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::file::writer::{SerializedFileWriter, SerializedRowGroupWriter};
use parquet::record::RowAccessor;
use parquet::schema::parser::parse_message_type;
use serde_json::{Map, Value, json};

use crate::export::{Exporter, image_of};

/// Text columns, in order; the last three hold JSON.
const TEXTS: [&str; 5] = ["id", "split", "kind", "input", "output"];
const JSONS: [&str; 3] = ["data", "pii", "source"];
/// Rows written at a time: fewer when they hold pictures.
const GROUP: usize = 10_000;
const PICTURES: usize = 100;

pub struct Parquet;

fn told(e: ParquetError) -> String {
    format!("Parquet: {e}")
}

fn schema(pictures: bool) -> String {
    let mut out = String::from("message row {\n");
    for c in TEXTS {
        out.push_str(&format!("  REQUIRED BYTE_ARRAY {c} (UTF8);\n"));
    }
    for c in JSONS {
        out.push_str(&format!("  REQUIRED BYTE_ARRAY {c} (UTF8);\n"));
    }
    if pictures {
        out.push_str(
            "  OPTIONAL GROUP image {\n    OPTIONAL BYTE_ARRAY bytes;\n    OPTIONAL BYTE_ARRAY path (UTF8);\n  }\n",
        );
    }
    out.push_str("}\n");
    out
}

/// What Hugging Face's `datasets` reads to know the columns.
fn features(pictures: bool) -> String {
    let mut f = Map::new();
    for c in TEXTS.iter().chain(&JSONS) {
        f.insert((*c).into(), json!({"dtype": "string", "_type": "Value"}));
    }
    if pictures {
        f.insert("image".into(), json!({"_type": "Image"}));
    }
    json!({"info": {"features": f}}).to_string()
}

/// One column of a row group; `levels` when some rows have nothing in it.
fn column<W: Write + Send>(
    group: &mut SerializedRowGroupWriter<'_, W>,
    values: &[ByteArray],
    levels: Option<&[i16]>,
) -> Result<(), ParquetError> {
    let mut c = group
        .next_column()?
        .ok_or_else(|| ParquetError::General("a column is missing".into()))?;
    c.typed::<ByteArrayType>()
        .write_batch(values, levels, None)?;
    c.close()
}

impl Exporter for Parquet {
    fn format(&self) -> &'static str {
        "parquet"
    }

    fn title(&self) -> &'static str {
        "Parquet"
    }

    fn extension(&self) -> &'static str {
        "parquet"
    }

    fn write(
        &self,
        rows: &[Value],
        dir: &Path,
        out: &mut (dyn Write + Send),
    ) -> Result<(), String> {
        let pictures = rows.iter().any(|r| image_of(r).is_some());
        let schema = Arc::new(parse_message_type(&schema(pictures)).map_err(told)?);
        let props = WriterProperties::builder()
            .set_compression(parquet::basic::Compression::SNAPPY)
            .set_key_value_metadata(Some(vec![KeyValue::new(
                "huggingface".to_string(),
                features(pictures),
            )]))
            .build();
        let mut file = SerializedFileWriter::new(out, schema, Arc::new(props)).map_err(told)?;
        for some in rows.chunks(if pictures { PICTURES } else { GROUP }) {
            let mut group = file.next_row_group().map_err(told)?;
            for c in TEXTS {
                let v: Vec<ByteArray> = some
                    .iter()
                    .map(|r| r[c].as_str().unwrap_or("").into())
                    .collect();
                column(&mut group, &v, None).map_err(told)?;
            }
            for c in JSONS {
                let v: Vec<ByteArray> = some
                    .iter()
                    .map(|r| r[c].to_string().into_bytes().into())
                    .collect();
                column(&mut group, &v, None).map_err(told)?;
            }
            if pictures {
                let (mut bytes, mut paths, mut levels) = (Vec::new(), Vec::new(), Vec::new());
                for r in some {
                    // 2: the group and its field are there; 0: the row has no picture
                    match image_of(r) {
                        Some(name) => {
                            let b = fusion_crypt::door::read(dir.join(name))
                                .map_err(|e| format!("can't read the picture {name}: {e}"))?;
                            bytes.push(ByteArray::from(b));
                            paths.push(ByteArray::from(name));
                            levels.push(2);
                        }
                        None => levels.push(0),
                    }
                }
                column(&mut group, &bytes, Some(&levels)).map_err(told)?;
                column(&mut group, &paths, Some(&levels)).map_err(told)?;
            }
            group.close().map_err(told)?;
        }
        file.close().map_err(told)?;
        Ok(())
    }

    fn read(&self, path: &Path) -> Result<Vec<Value>, String> {
        let file = fusion_crypt::door::read(path)
            .map_err(|e| format!("can't read {}: {e}", path.display()))?;
        let reader = SerializedFileReader::new(bytes::Bytes::from(file)).map_err(told)?;
        // the pictures stay in the file: `data` names them
        let columns = parse_message_type(&schema(false)).map_err(told)?;
        let mut out = Vec::new();
        for row in reader.get_row_iter(Some(columns)).map_err(told)? {
            let row = row.map_err(told)?;
            let mut o = Map::new();
            for (i, c) in TEXTS.iter().enumerate() {
                o.insert((*c).into(), json!(row.get_string(i).map_err(told)?));
            }
            for (i, c) in JSONS.iter().enumerate() {
                let text = row.get_string(TEXTS.len() + i).map_err(told)?;
                let v: Value = serde_json::from_str(text)
                    .map_err(|e| format!("{}: a row's {c}: {e}", path.display()))?;
                o.insert((*c).into(), v);
            }
            out.push(Value::Object(o));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_pictures_come_back() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("fusion-parquet-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("images")).map_err(|e| e.to_string())?;
        let name = format!("images/{}.jpg", "a".repeat(64));
        let picture = b"\xff\xd8 not much of a picture".to_vec();
        std::fs::write(dir.join(&name), &picture).map_err(|e| e.to_string())?;
        let rows = [
            json!({"id": "1", "split": "train", "kind": "pair", "input": "Où est la gare ?", "output": "Là.",
                   "data": {"n": 1.5, "list": [1, null]}, "pii": [], "source": [{"resource": 3}]}),
            json!({"id": "2", "split": "train", "kind": "frame", "input": "", "output": "a door",
                   "data": {"image": name}, "pii": [], "source": [{}]}),
        ];
        for (rows, columns) in [(&rows[..1], 8), (&rows[..], 10)] {
            let file = dir.join(format!("train-{columns}.parquet"));
            let mut out = Vec::new();
            Parquet.write(rows, &dir, &mut out)?;
            std::fs::write(&file, &out).map_err(|e| e.to_string())?;
            assert_eq!(Parquet.read(&file)?, rows);
            let mut again = Vec::new();
            Parquet.write(rows, &dir, &mut again)?;
            assert_eq!(out, again, "the same rows give the same bytes");
            let f = std::fs::File::open(&file).map_err(|e| e.to_string())?;
            let r = SerializedFileReader::new(f).map_err(told)?;
            assert_eq!(
                r.metadata().file_metadata().schema_descr().num_columns(),
                columns
            );
            if columns == 10 {
                assert!(
                    out.windows(picture.len()).any(|w| w == picture),
                    "the picture itself is in the file"
                );
                let kv = r.metadata().file_metadata().key_value_metadata();
                assert!(kv.is_some_and(|kv| kv.iter().any(|k| k.key == "huggingface"
                    && k.value.as_deref().is_some_and(|v| v.contains("Image")))));
            }
        }
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())
    }
}
