//! Tables out and back, without a catalogue.

use std::collections::HashMap;

use fusion_datasets::mask::MaskSpan;
use serde_json::{Value, json};

use crate::table::*;

/// A stand-in masker: phone-number-like runs of digits become `[PHONE]`; masks already there are listed.
pub fn mask(field: &str, text: &str) -> (String, Vec<MaskSpan>) {
    let re = regex_lite(text);
    let mut out = String::new();
    let mut spans = Vec::new();
    let mut at = 0;
    for (s, e) in re {
        out.push_str(&text[at..s]);
        let start = out.chars().count();
        out.push_str("[PHONE]");
        spans.push(MaskSpan {
            field: field.into(),
            start,
            end: start + 7,
            kind: "phone".into(),
            rule: "phone".into(),
            how: "redact".into(),
            mask: "[PHONE]".into(),
        });
        at = e;
    }
    out.push_str(&text[at..]);
    // masks already there
    let mut from = 0;
    while let Some(i) = out[from..].find("[PHONE]") {
        let b = from + i;
        let start = out[..b].chars().count();
        if !spans.iter().any(|s| s.start == start) {
            spans.push(MaskSpan {
                field: field.into(),
                start,
                end: start + 7,
                kind: "phone".into(),
                rule: "mask".into(),
                how: "phone".into(),
                mask: "[PHONE]".into(),
            });
        }
        from = b + 7;
    }
    spans.sort_by_key(|s| s.start);
    (out, spans)
}

/// Runs of 8 or more digits and spaces starting with 0 (byte ranges).
fn regex_lite(t: &str) -> Vec<(usize, usize)> {
    let b = t.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'0' && (i == 0 || !b[i - 1].is_ascii_digit()) {
            let mut j = i;
            let mut digits = 0;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b' ') {
                if b[j].is_ascii_digit() {
                    digits += 1;
                }
                j += 1;
            }
            while j > i && b[j - 1] == b' ' {
                j -= 1;
            }
            if digits >= 8 {
                out.push((i, j));
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

pub fn member(digest: &str, input: &str, output: &str, data: Value) -> Member {
    let (output, pii) = mask("output", output);
    Member {
        digest: digest.into(),
        kind: "pair".into(),
        split: "train".into(),
        state: "kept".into(),
        input: input.into(),
        output,
        data: data.as_object().cloned().unwrap_or_default(),
        pii,
    }
}

fn originals(ms: &[Member]) -> HashMap<String, Member> {
    ms.iter().map(|m| (m.digest.clone(), m.clone())).collect()
}

#[test]
fn a_version_goes_out_and_comes_back_the_same() {
    let ms = vec![
        member(
            "aa",
            "Who has the quote?",
            "Call 0412 345 678.",
            json!({"score": 80, "topic": "work", "context": {"lines": [1, 2]}, "ok": true}),
        ),
        member(
            "bb",
            "Multi\nline, \"quoted\"",
            "Answer, with a comma",
            json!({"score": 55.5, "topic": "tech"}),
        ),
    ];
    let csv = to_csv(&ms).unwrap();
    let header = csv.lines().next().unwrap();
    assert_eq!(
        header,
        "row,kind,split,state,input,output,data.score,data.topic,data.ok,data"
    );
    let back = from_csv(&csv, &originals(&ms)).unwrap();
    assert_eq!(back.len(), 2);
    for (e, m) in back.iter().zip(&ms) {
        assert_eq!(e.from.as_deref(), Some(m.digest.as_str()));
        assert_eq!(e.input, m.input);
        assert_eq!(e.output, m.output);
        assert_eq!(e.data, m.data, "types come back as they were");
        let (row, fresh) = rebuild(e, Some(m), &mask);
        assert_eq!(fresh, 0);
        assert_eq!(
            row.digest(),
            m.row().digest(),
            "an untouched row is the same row"
        );
    }
}

#[test]
fn an_edit_is_masked_again_and_masks_already_there_are_kept() {
    let ms = vec![member(
        "aa",
        "Who has the quote?",
        "Call 0412 345 678.",
        json!({"topic": "work"}),
    )];
    let csv = to_csv(&ms).unwrap();
    // the owner typed a number back in, and changed the topic
    let edited = csv
        .replace("Call [PHONE].", "Call [PHONE] or 0398 765 432 now.")
        .replace(",work,", ",Work and tech,");
    let back = from_csv(&edited, &originals(&ms)).unwrap();
    let (row, fresh) = rebuild(&back[0], Some(&ms[0]), &mask);
    assert_eq!(fresh, 1, "one new mask");
    assert_eq!(row.output, "Call [PHONE] or [PHONE] now.");
    assert!(!row.output.contains("0398"));
    let outs: Vec<&MaskSpan> = row.pii.iter().filter(|s| s.field == "output").collect();
    assert_eq!(outs.len(), 2, "{:?}", row.pii);
    assert_eq!(row.data["topic"], "Work and tech");
    assert_eq!(row.input, "Who has the quote?");
}

#[test]
fn lines_added_removed_and_bad_ones() {
    let ms = vec![member("aa", "Q1", "A1", json!({}))];
    let csv = to_csv(&ms).unwrap();
    // a new line without a row, and a column the owner added
    let more = format!("{}\n,pair,test,,Q2,A2 0412 345 678,", csv.trim_end());
    let back = from_csv(&more, &originals(&ms)).unwrap();
    assert_eq!(back[1].from, None);
    assert_eq!(back[1].state, "kept");
    assert_eq!(back[1].split, "test");
    let (row, fresh) = rebuild(&back[1], None, &mask);
    assert_eq!((row.output.as_str(), fresh), ("A2 [PHONE]", 1));

    let added =
        csv.replacen("row,kind", "row,kind,note", 1)
            .replacen(",pair,", ",pair,check this,", 1);
    let back = from_csv(&added, &originals(&ms)).unwrap();
    assert_eq!(back[0].data.get("note"), Some(&json!("check this")));

    let bad_split = csv.replace(",train,", ",holdout,");
    assert!(
        from_csv(&bad_split, &originals(&ms))
            .unwrap_err()
            .contains("holdout")
    );
    let no_output = "row,kind,input\naa,pair,Q1\n";
    assert!(
        from_csv(no_output, &originals(&ms))
            .unwrap_err()
            .contains("input and output")
    );
    let new_no_kind = format!("{}\n,,train,,Q,A,", csv.trim_end());
    assert!(
        from_csv(&new_no_kind, &originals(&ms))
            .unwrap_err()
            .contains("kind")
    );
}

#[test]
fn rows_from_a_script() {
    let ms = vec![member("aa", "Q1", "A1", json!({"score": 3}))];
    let rows = vec![
        json!({"row": "aa", "output": "A1 fixed"}),
        json!({"kind": "pair", "input": "Q2", "output": "A2", "split": "validation"}),
        json!({"row": "zz", "kind": "pair", "input": "Q3", "output": "A3", "state": "dropped"}),
    ];
    let back = from_json(&rows, &originals(&ms)).unwrap();
    assert_eq!(back[0].from.as_deref(), Some("aa"));
    assert_eq!(back[0].input, "Q1", "missing fields come from the row");
    assert_eq!(back[0].data["score"], 3);
    assert_eq!(back[1].split, "validation");
    assert_eq!(back[2].from, None, "a row that isn't the version's is new");
    assert_eq!(back[2].state, "dropped");
    assert!(from_json(&[json!({"input": "x"})], &originals(&ms)).is_err());
    assert!(from_json(&[json!("x")], &originals(&ms)).is_err());
}
