//! A video made ready to share or to work with (ADR-166): the arithmetic on its own, then each step over a video
//! ffmpeg makes here.

use std::path::{Path, PathBuf};
use std::process::Command;

use fusion_config::Result;
use fusion_flow::ResourceView;
use fusion_flow::step::{NewDerivative, StepOutputs, Values};
use serde_json::{Value, json};

use super::{Dir, Kept, dir, env_for, fail, fixture, os, run_step};
use crate::blur::{self, Hide};
use crate::clips::Seen;
use crate::making::{self, Cue, Look, Said, Words};

fn said(t0: f64, t1: f64, who: &str, text: &str) -> Said {
    Said {
        t0,
        t1,
        who: who.into(),
        text: text.into(),
        translation: String::new(),
    }
}

// ------------------------------------------------------------------------------------------------ on its own

#[test]
fn subtitles_people_can_read() {
    assert_eq!(making::pieces("one two three", 7), ["one two", "three"]);
    assert_eq!(making::pieces("abcdefghij", 4), ["abcd", "efgh", "ij"]);
    // no spaces between the words (Chinese, Japanese): cut where it must be, nothing lost
    assert_eq!(
        making::pieces("今日はいい天気", 3).concat(),
        "今日はいい天気"
    );
    let lines = [
        said(1.0, 3.0, "Amina", "Hello there everyone"),
        said(2.5, 4.0, "Amina", "and welcome"),
        said(5.0, 5.0, "Omar", "Hi"),
    ];
    let cues = making::cues_of(&lines, Words::Said, true, 84);
    assert_eq!(cues.len(), 3);
    assert_eq!(cues[0].text, "Amina: Hello there everyone");
    assert_eq!(cues[0].t1, 2.5, "the next line takes the screen");
    assert_eq!(cues[1].text, "and welcome", "a name only when it changes");
    assert_eq!(
        (cues[2].t0, cues[2].t1),
        (5.0, 5.5),
        "long enough to be read"
    );
    let mut both = said(0.0, 4.0, "", "aap kaise hain");
    both.translation = "how are you".into();
    assert_eq!(
        making::cues_of(&[both.clone()], Words::Both, false, 84)[0].text,
        "aap kaise hain\nhow are you"
    );
    assert_eq!(
        making::cues_of(&[both], Words::Translation, false, 84)[0].text,
        "how are you"
    );
    let file = making::srt(&cues);
    assert!(
        file.starts_with("1\n00:00:01,000 --> 00:00:02,500\nAmina: Hello there everyone\n\n2\n")
    );
    assert_eq!(making::read_subtitles(&file), cues, "read back as written");
}

#[test]
fn nothing_said_becomes_a_mark_of_the_subtitle_file() {
    let look = Look {
        size: 0.05,
        top: false,
        boxed: true,
    };
    let cue = Cue {
        t0: 0.0,
        t1: 1.0,
        text: "a {\\an8}\\N b\nc".into(),
    };
    let s = making::ass(&[cue], look, 1280, 720);
    assert!(s.contains("PlayResX: 1280"));
    assert!(s.ends_with("Dialogue: 0,0:00:00.00,0:00:01.00,Said,,0,0,0,,a (/an8)/N b\\Nc\n"));
}

#[test]
fn subtitle_files_of_other_makers() {
    let vtt = "WEBVTT\n\nNOTE made by hand\n\nintro\n00:01.000 --> 00:02.500 align:start\n<v Omar>Salaam &amp; hello</v>\n\n\
               00:00:03.000 --> 00:00:04.000\n{\\an8}Up here\n";
    let got = making::read_subtitles(vtt);
    assert_eq!(got.len(), 2);
    assert_eq!((got[0].t0, got[0].t1), (1.0, 2.5));
    assert_eq!(got[0].text, "Salaam & hello");
    assert_eq!(got[1].text, "Up here");
    assert!(making::read_subtitles("no times here --> at all").is_empty());
    let tracks = making::tracks_said(
        "Input #0, matroska\n  Stream #0:0: Video: h264\n  Stream #0:1(eng): Subtitle: subrip (default)\n  \
         Stream #0:2: Subtitle: hdmv_pgs_subtitle\nOutput #0, null\n  Stream #0:0: Subtitle: ass\n",
    );
    assert_eq!(
        tracks,
        [(0, "eng".to_string(), true), (1, String::new(), false)]
    );
}

#[test]
fn a_long_meeting_is_split_where_nobody_is_cut_off() {
    // two meetings in one recording, ten minutes of nothing between them; a line every 10 seconds
    let mut lines = Vec::new();
    for i in 0..180 {
        let t = f64::from(i) * 10.0;
        let word = if i < 90 {
            "budget invoices"
        } else {
            "garden roses"
        };
        lines.push(said(t, t + 8.0, "Amina", word));
    }
    for i in 0..60 {
        let t = 2400.0 + f64::from(i) * 10.0;
        lines.push(said(t, t + 8.0, "Omar", "school holidays"));
    }
    let parts = making::parts_of(&lines, Some(3010.0), 900.0, 180.0);
    assert_eq!(parts[0].start, 0.0);
    assert_eq!(parts.last().map(|p| p.end), Some(3010.0));
    for p in &parts {
        assert!(p.end > p.start, "{p:?}");
        assert!(
            !lines
                .iter()
                .any(|l| l.t0 < p.start - 0.01 && l.t1 > p.start + 0.01),
            "cut in the middle of a line: {p:?}"
        );
    }
    let second = parts.iter().find(|p| p.start > 1798.0);
    assert_eq!(
        second.map(|p| p.start),
        Some(2399.0),
        "the break is left out"
    );
    assert!(
        parts.iter().any(|p| p.end > 1798.0 && p.end < 1800.0),
        "{parts:?}"
    );
    // nothing said: even times
    let even = making::parts_of(&[], Some(3600.0), 1200.0, 180.0);
    assert_eq!(even.len(), 3);
    assert_eq!((even[1].start, even[1].end), (1200.0, 2400.0));
    assert!(making::parts_of(&[], None, 1200.0, 180.0).is_empty());
}

#[test]
fn a_size_to_fit_and_what_the_detectors_say() {
    assert!(making::bits_to_fit(25.0, 60.0).is_some_and(|b| b > 2_000_000));
    assert_eq!(making::bits_to_fit(1.0, 3600.0), None);
    let log = "[blackdetect @ 0x1] black_start:1 black_end:2.5 black_duration:1.5\n\
               [silencedetect @ 0x2] silence_start: -0.01\n[silencedetect @ 0x2] silence_end: 3.1 | silence_duration: 3.1\n\
               [silencedetect @ 0x2] silence_start: 8.5\n";
    assert_eq!(
        making::spans_said(log, "black_start:", "black_end:", Some(10.0)),
        [(1.0, 2.5)]
    );
    assert_eq!(
        making::spans_said(log, "silence_start:", "silence_end:", Some(10.0)),
        [(0.0, 3.1), (8.5, 10.0)],
        "still silent at the end"
    );
    let s = making::shape_said(
        "Input #0, mov\n  Duration: 00:01:00.00, start\n  Stream #0:0: Video: h264, yuv420p, 1920x1080, 30 fps\n  \
         Stream #0:1: Audio: aac\nOutput #0, rawvideo\n  Stream #0:0: Video: rawvideo (Y800 / 0x30303859), gray(pc), \
         1080x1920 [SAR 1:1 DAR 9:16], q=2-31, 200 kb/s, 29.97 fps, 29.97 tbn\n",
    );
    assert_eq!(
        s.map(|s| (s.width, s.height, s.fps, s.duration, s.sound)),
        Some((1080, 1920, 29.97, Some(60.0), true))
    );
    // what its colours mean: as said, or as players take them for its size
    let said = |pix: &str, size: &str| {
        making::shape_said(&format!(
            "  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), {pix}, {size}, 25 fps\nOutput #0, \
             rawvideo\n  Stream #0:0: Video: rawvideo, gray(pc), {size} [SAR 1:1], 25 fps\n"
        ))
        .map(|s| s.colours)
    };
    assert_eq!(
        said("yuv420p(progressive)", "640x360"),
        Some(["smpte170m"; 3])
    );
    assert_eq!(said("yuv420p(tv)", "1080x1920"), Some(["bt709"; 3]));
    assert_eq!(
        said("yuv420p(tv, bt709, progressive)", "640x360"),
        Some(["bt709"; 3])
    );
    assert_eq!(
        said("yuv420p10le(tv, bt2020nc/bt2020/smpte2084)", "3840x2160"),
        Some(["bt2020nc", "bt2020", "smpte2084"])
    );
}

#[test]
fn whats_hidden_cant_be_read_back() {
    // black and white stripes, a letter's strokes: hidden, every pixel is near the middle
    let mut plane: Vec<u8> = (0..64 * 32)
        .map(|i| if (i % 64) / 2 % 2 == 0 { 0 } else { 255 })
        .collect();
    let before = plane.clone();
    blur::hide(&mut plane, 64, (16, 8, 32, 16), 8, Hide::Blur, 16);
    for y in 0..32 {
        for x in 0..64 {
            let v = plane[y * 64 + x];
            if (16..48).contains(&x) && (8..24).contains(&y) {
                assert!((120..=135).contains(&v), "{x},{y}: {v}");
            } else {
                assert_eq!(v, before[y * 64 + x], "nothing outside it changes");
            }
        }
    }
    blur::hide(&mut plane, 64, (60, 30, 100, 100), 8, Hide::Solid, 16);
    assert_eq!(plane[31 * 64 + 63], 16, "past the edge is the edge");
    blur::hide(&mut plane, 64, (90, 90, 5, 5), 8, Hide::Blocks, 16);
}

#[test]
fn a_face_stays_hidden_between_looks() {
    let seen = |t: f64, x: f64| Seen {
        t,
        label: "face".into(),
        bbox: [x, 0.4, 0.1, 0.1],
    };
    // walking right; not seen from 1.0 to 2.0 (the head turned)
    let areas = blur::face_areas(
        &[seen(0.5, 0.1), seen(1.0, 0.15), seen(2.0, 0.2)],
        0.5,
        0.5,
        0.3,
    );
    assert_eq!(areas.len(), 1, "one face: {areas:?}");
    let a = &areas[0];
    assert_eq!((a.from, a.to), (0.0, 2.5));
    for (t, x) in [(0.1, 0.1), (0.75, 0.12), (1.5, 0.17), (2.4, 0.2)] {
        let b = a.at(t).unwrap_or_default();
        assert!(b[0] <= x && b[0] + b[2] >= x + 0.1, "{t}: {b:?}");
    }
    assert_eq!(a.at(2.6), None);
    let l = said(10.0, 20.0, "", "0123456789");
    assert_eq!(blur::private_times(&l, &[(2, 4)], 0.5), [(11.5, 14.5)]);
    assert_eq!(
        blur::joined(vec![(5.0, 6.0), (1.0, 2.0), (1.5, 3.0)]),
        [(1.0, 3.0), (5.0, 6.0)]
    );
}

#[test]
fn a_script_gets_its_times_from_what_is_heard() {
    use crate::listen::{aligned, text_lines, words_of};
    assert_eq!(
        words_of("Don’t STOP, 2 cafés!"),
        ["dont", "stop", "2", "cafés"]
    );
    assert_eq!(words_of("我们 go"), ["我", "们", "go"]);
    // the transcript misheard some words and has its own lines; the script has a line nobody says
    let heard = [
        said(1.0, 4.0, "", "good morning every one and welcome to"),
        said(4.0, 8.0, "", "the harbor meeting today we talk about boats"),
        said(20.0, 24.0, "", "thank you for coming and good night"),
    ];
    let script = text_lines(
        "Good morning, everyone, and welcome to the harbour meeting.\nToday we talk about boats.\n\n(They applaud.)\nThank you for coming, and good night!",
    );
    assert_eq!(script.len(), 4);
    let (lines, left_out, share) = aligned(&script, &heard);
    assert_eq!((lines.len(), left_out), (3, 1));
    assert!(share > 0.8, "{share}");
    assert_eq!(lines[0].text, script[0]);
    assert!((lines[0].t0 - 1.0).abs() < 0.2 && lines[0].t1 > 4.5 && lines[0].t1 < 6.0);
    assert!(lines[1].t0 >= lines[0].t1 && (lines[1].t1 - 8.0).abs() < 0.2);
    assert!((lines[2].t0 - 20.0).abs() < 0.2, "{:?}", lines[2]);
    // a paragraph is cut at its sentences
    let long = format!(
        "{} {}",
        "This is a sentence of some length.".repeat(3),
        "And one more here? ".repeat(6)
    );
    assert!(text_lines(&long).len() >= 6);
}

#[test]
fn loudness_and_the_two_sides_of_a_call() {
    use crate::listen::{call_text, loud_spans, measured, sides, tracks_said};
    let mut said_by = String::new();
    for i in 1..=100 {
        let m = if (40..60).contains(&i) { -8.0 } else { -24.5 };
        said_by.push_str(&format!(
            "[Parsed_ebur128_0 @ 0x1] t: {}  TARGET:-23 LUFS    M: {m} S: -24.0     I: -23.0 LUFS       LRA:   3.0 LU\n",
            f64::from(i) / 10.0
        ));
    }
    said_by.push_str("[Parsed_ebur128_0 @ 0x1] Summary:\n\n  Integrated loudness:\n    I:         -22.9 LUFS\n    Threshold: -33.0 LUFS\n\n  Loudness range:\n    LRA:         4.1 LU\n\n  True peak:\n    Peak:       -1.2 dBFS\n");
    let m = measured(&said_by);
    assert_eq!(
        (m.lufs, m.range, m.peak),
        (Some(-22.9), Some(4.1), Some(-1.2))
    );
    assert_eq!(m.moments.len(), 100);
    let loud = loud_spans(&m, 8.0, 0.5);
    assert!(
        loud.len() == 1 && (loud[0].0 - 3.75).abs() < 0.01 && loud[0].1 > 5.6,
        "{loud:?}"
    );

    assert_eq!(
        tracks_said(
            "  Stream #0:0: Audio: aac (LC), 48000 Hz, stereo, fltp\n  Stream #0:1(und): Audio: pcm_s16le, 8000 Hz, mono, s16\nOutput #0\n  Stream #0:0: Audio: x, mono"
        ),
        [2, 1]
    );
    // the first side talks from 1 to 3 s and leaks into the second 15 dB down; the second from 4 to 6 s
    let level = |from: usize, to: usize, leak: (usize, usize)| -> Vec<f64> {
        (0..160)
            .map(|i| match i {
                i if (from..to).contains(&i) => -20.0,
                i if (leak.0..leak.1).contains(&i) => -35.0,
                _ => -70.0,
            })
            .collect()
    };
    let (a, b) = (level(20, 60, (0, 0)), level(80, 120, (20, 60)));
    let Some([x, y]) = sides(&a, &b) else {
        panic!("it has two sides");
    };
    assert_eq!((x, y), (vec![(1.0, 3.0)], vec![(4.0, 6.0)]));
    assert!(sides(&a, &a).is_none(), "the same sound twice");
    let me = Some("Me".to_string());
    assert_eq!(
        call_text(&[
            (said(1.0, 2.0, "", "Hello?"), me.clone()),
            (said(2.0, 3.0, "", "Who is it?"), me),
            (said(3661.0, 3662.0, "", "Sam."), Some("Sam".into())),
        ]),
        "[0:00:01] Me:\nHello?\nWho is it?\n\n[1:01:01] Sam:\nSam.\n"
    );
}

// ------------------------------------------------------------------------------------------------ over a real video

/// Eight seconds, 320x240: a moving picture, then two seconds of black, with a tone that stops for the black.
fn film(ff: &str, out: &Path) -> Result<()> {
    let ok = Command::new(ff)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=10:duration=6",
        ])
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=c=black:size=320x240:rate=10:duration=2",
        ])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=6"])
        .args([
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1:a=0,format=yuv420p[v];[2:a]apad=whole_dur=8[a]",
        ])
        .args([
            "-map", "[v]", "-map", "[a]", "-c:v", "mpeg4", "-q:v", "2", "-g", "10",
        ])
        .args(["-metadata", "title=Secret place", "-c:a", "aac"])
        .arg(out)
        .status()
        .map_err(os)?;
    ok.success()
        .then_some(())
        .ok_or_else(|| fail("ffmpeg couldn't make the film"))
}

struct Film {
    d: Dir,
    env: fusion_flow::step::StepEnv,
    r: ResourceView,
    ff: String,
}

fn a_film(name: &str) -> Result<Option<Film>> {
    let Some(ff) = fusion_reads::tools::find("ffmpeg", "") else {
        return Ok(None);
    };
    let d = dir(name)?;
    let (_, api) = fixture(&d)?;
    let path = d.0.join("it's a [film], 1.mp4");
    film(&ff, &path)?;
    let r = ResourceView {
        id: 1,
        kind: "video".into(),
        path: Some(path.to_string_lossy().into_owned()),
        ..ResourceView::default()
    };
    Ok(Some(Film {
        env: env_for(&api, &d),
        d,
        r,
        ff,
    }))
}

impl Film {
    async fn run(&self, kind: &str, params: Value, inputs: Values) -> Result<StepOutputs> {
        let step = crate::making::steps()
            .into_iter()
            .chain(crate::blur::steps())
            .chain(crate::enlarge::steps())
            .chain(crate::listen::steps())
            .chain(crate::cut::steps())
            .find(|s| s.spec().kind == kind)
            .ok_or_else(|| fail(kind))?;
        run_step(&*step, &self.env, &self.r, params, inputs, &Kept::default())
            .await
            .map_err(|e| fail(format!("{kind}: {e}")))
    }

    /// What ffmpeg says of a file.
    fn said(&self, p: &Path) -> Result<String> {
        let o = Command::new(&self.ff)
            .args(["-nostdin", "-hide_banner", "-i"])
            .arg(p)
            .args(["-f", "null", "-"])
            .output()
            .map_err(os)?;
        Ok(String::from_utf8_lossy(&o.stderr).into_owned())
    }

    /// The picture at a time, as RGB.
    fn picture(&self, p: &Path, t: f64) -> Result<Vec<u8>> {
        let o = Command::new(&self.ff)
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-ss",
                &format!("{t}"),
                "-i",
            ])
            .arg(p)
            .args(["-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
            .output()
            .map_err(os)?;
        if o.stdout.len() != 320 * 240 * 3 {
            return Err(fail(format!("{} bytes of picture", o.stdout.len())));
        }
        Ok(o.stdout)
    }

    /// How loud it is over a stretch (dB).
    fn loud(&self, p: &Path, from: f64, long: f64) -> Result<f64> {
        let o = Command::new(&self.ff)
            .args([
                "-nostdin",
                "-hide_banner",
                "-ss",
                &format!("{from}"),
                "-t",
                &format!("{long}"),
                "-i",
            ])
            .arg(p)
            .args(["-vn", "-af", "volumedetect", "-f", "null", "-"])
            .output()
            .map_err(os)?;
        let s = String::from_utf8_lossy(&o.stderr).into_owned();
        s.split("mean_volume:")
            .nth(1)
            .and_then(|v| v.split_whitespace().next()?.parse().ok())
            .ok_or_else(|| fail(s))
    }
}

fn made<'a>(out: &'a StepOutputs, kind: &str) -> Result<(&'a NewDerivative, PathBuf)> {
    let d = out
        .derivatives
        .iter()
        .find(|d| d.kind == kind)
        .ok_or_else(|| fail(format!("no {kind}")))?;
    let f = d.file.clone().ok_or_else(|| fail("no file"))?;
    Ok((d, f))
}

/// The mean difference of two pictures inside a box and outside it.
fn differs(a: &[u8], b: &[u8], (x, y, w, h): (usize, usize, usize, usize)) -> (f64, f64) {
    let (mut inside, mut outside) = ((0u64, 0u64), (0u64, 0u64));
    for (i, (p, q)) in a.iter().zip(b).enumerate() {
        let (px, py) = (i / 3 % 320, i / 3 / 320);
        let s = if (x..x + w).contains(&px) && (y..y + h).contains(&py) {
            &mut inside
        } else {
            &mut outside
        };
        s.0 += u64::from(p.abs_diff(*q));
        s.1 += 1;
    }
    let mean = |s: (u64, u64)| s.0 as f64 / s.1.max(1) as f64;
    (mean(inside), mean(outside))
}

fn talk() -> Values {
    let mut v = Values::default();
    v.insert(
        "transcript".into(),
        json!({"language": "en", "lines": [
            {"t0": 0.5, "t1": 2.0, "speaker": "Amina", "text": "Hello, it's me", "translation": "Salaam"},
            {"t0": 2.0, "t1": 4.0, "text": "write to amina@example.com"}
        ]}),
    );
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn subtitles_on_a_video_and_read_back_off_it() -> Result<()> {
    let Some(f) = a_film("subs")? else {
        return Ok(());
    };
    let path = PathBuf::from(f.r.path.clone().unwrap_or_default());
    let out = f.run("video.add_subtitles", json!({}), talk()).await?;
    let (_, file) = made(&out, "subtitled")?;
    // words over the bottom of the picture while they're said, and nothing after
    let bottom = (20, 180, 280, 60);
    let (at, _) = differs(&f.picture(&path, 1.0)?, &f.picture(&file, 1.0)?, bottom);
    let (after, _) = differs(&f.picture(&path, 5.0)?, &f.picture(&file, 5.0)?, bottom);
    assert!(
        at > after * 3.0 && at > 5.0,
        "with words {at}, without {after}"
    );
    let (_, sub) = made(&out, "subtitles")?;
    let words = std::fs::read_to_string(sub).map_err(os)?;
    assert!(words.contains("write to amina@example.com"), "{words}");

    // as a track, made from the file as it is, then read back by the step that finds them
    let out = f
        .run(
            "video.add_subtitles",
            json!({"how": "track", "words": "both", "names": true}),
            talk(),
        )
        .await?;
    let (_, file) = made(&out, "subtitled")?;
    let kept = f.d.0.join("with-track.mp4");
    std::fs::copy(file, &kept).map_err(os)?;
    std::fs::write(
        f.d.0.join("with-track.ur.srt"),
        "1\n00:00:00,000 --> 00:00:01,000\nSalaam\n",
    )
    .map_err(os)?;
    std::fs::write(
        f.d.0.join("with-track.transcription.srt"),
        "1\n00:00:00,000 --> 00:00:01,000\nOurs\n",
    )
    .map_err(os)?;
    let g = Film {
        r: ResourceView {
            path: Some(kept.to_string_lossy().into_owned()),
            ..f.r.clone()
        },
        ..f
    };
    let found = g
        .run("video.subtitles", json!({}), Values::default())
        .await?;
    let v = &found.facts[0].data["subtitles"];
    assert_eq!(
        v[0],
        json!({"from": "with-track.ur.srt", "language": "ur", "lines": 1})
    );
    assert_eq!(v[1]["from"], "track 1");
    assert_eq!(v[1]["language"], "eng");
    assert_eq!(
        v.as_array().map(Vec::len),
        Some(2),
        "never Fusion's own: {v}"
    );
    assert!(
        found
            .texts
            .iter()
            .any(|t| t.text.contains("Amina: Hello, it's me\nSalaam"))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn split_converted_and_its_quiet_parts() -> Result<()> {
    let Some(f) = a_film("split")? else {
        return Ok(());
    };
    let mut scenes = Values::default();
    scenes.insert(
        "scenes".into(),
        json!([{"start": 0, "end": 3, "title": "Budget"}, {"start": 3, "end": 8}]),
    );
    for exact in [false, true] {
        let out = f
            .run("media.split", json!({"exact": exact}), scenes.clone())
            .await?;
        assert_eq!(out.derivatives.len(), 2);
        let keys: Vec<&str> = out.derivatives.iter().map(|d| d.key.as_str()).collect();
        assert_eq!(keys, ["part=001-of-002", "part=002-of-002"]);
        let titles: Vec<&Value> = out
            .derivatives
            .iter()
            .filter_map(|d| d.data.as_ref()?.get("title"))
            .collect();
        assert_eq!(titles, ["Budget", "Part 2"]);
        for (d, want) in out.derivatives.iter().zip([3.0, 5.0]) {
            let said = f.said(d.file.as_deref().ok_or_else(|| fail("no file"))?)?;
            let long = crate::clips::duration_said(&said).unwrap_or(0.0);
            assert!(
                (long - want).abs() < 0.35,
                "exact {exact}: {long} for {want}"
            );
            assert!(said.contains("Audio: "), "the sound comes with it");
        }
    }
    let out = f
        .run(
            "video.transcode",
            json!({"size": "480", "max_mb": 1}),
            Values::default(),
        )
        .await?;
    let (_, file) = made(&out, "converted")?;
    assert!(file.metadata().map_err(os)?.len() < 1_000_000);
    let said = f.said(&file)?;
    assert!(
        said.contains("yuv420p") && said.contains("320x240"),
        "never made larger: {said}"
    );
    let out = f
        .run(
            "video.upscale",
            json!({"scale": 4, "max_side": 640, "start": 1, "seconds": 2}),
            Values::default(),
        )
        .await?;
    let (d, file) = made(&out, "enlarged")?;
    let said = f.said(&file)?;
    let long = crate::clips::duration_said(&said).unwrap_or(0.0);
    assert!(
        said.contains("640x480") && (long - 2.0).abs() < 0.3,
        "{said}"
    );
    assert_eq!(
        d.data,
        Some(json!({"how": "quick", "width": 640, "height": 480, "start": 1.0, "end": 3.0}))
    );
    assert_eq!(crate::enlarge::size_to(1920, 1080, 4, 1280), (1920, 1080));
    let out = f
        .run(
            "video.transcode",
            json!({"keep": "sound"}),
            Values::default(),
        )
        .await?;
    assert!(!f.said(&made(&out, "sound")?.1)?.contains("Video: "));

    let out = f
        .run("video.cues", json!({"silent_s": 1}), Values::default())
        .await?;
    let cues = &out.facts[0].data["cues"];
    let near = |k: &str, want: f64| (cues[k].as_f64().unwrap_or(-1.0) - want).abs() < 0.4;
    assert!(
        near("black_s", 2.0) && near("silent_s", 2.0) && near("frozen_s", 0.0),
        "{cues}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_to_share_hides_faces_and_private_words() -> Result<()> {
    super::stand_in_models();
    let Some(f) = a_film("blur")? else {
        return Ok(());
    };
    let path = PathBuf::from(f.r.path.clone().unwrap_or_default());
    // (the text models are downloaded: not here)
    let out = f
        .run(
            "video.redact",
            json!({"text": "none", "how": "solid"}),
            talk(),
        )
        .await?;
    let (d, file) = made(&out, "redacted")?;
    let n = d.data.clone().unwrap_or_default();
    assert_eq!(
        (&n["faces"], &n["text"], &n["silenced"]),
        (&json!(1), &json!(0), &json!(1))
    );
    for t in [0.0, 1.3, 4.0] {
        let (inside, outside) =
            differs(&f.picture(&path, t)?, &f.picture(&file, t)?, (0, 0, 16, 16));
        assert!(
            inside > 40.0 && outside < 12.0,
            "at {t}: {inside} in the face, {outside} outside"
        );
    }
    let said = f.said(&file)?;
    assert!(
        !said.contains("Secret place"),
        "no metadata of the original's: {said}"
    );
    let long = crate::clips::duration_said(&said).unwrap_or(0.0);
    assert!((long - 8.0).abs() < 0.3, "{long}");
    // the address is silenced; what's said before and after isn't
    let (before, hidden, after) = (
        f.loud(&file, 0.5, 1.0)?,
        f.loud(&file, 3.0, 0.8)?,
        f.loud(&file, 4.8, 1.0)?,
    );
    assert!(
        before > -40.0 && after > -40.0 && hidden < -60.0,
        "{before} {hidden} {after}"
    );
    Ok(())
}

#[tokio::test]
async fn a_call_with_two_sides_and_how_loud_it_is() -> Result<()> {
    let Some(mut f) = a_film("a-call")? else {
        return Ok(());
    };
    // the film has one sound on one channel: not a call with two sides
    let no = f.run("audio.channels", json!({}), Values::default()).await;
    assert!(no.is_err_and(|e| e.message.contains("both sides have the same sound")));
    let call = f.d.0.join("call.wav");
    let ok = Command::new(&f.ff)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i"])
        .arg("aevalsrc='0.1*sin(2*PI*300*t)*between(t,1,3)|0.1*sin(2*PI*500*t)*between(t,4,6)+0.8*sin(2*PI*500*t)*between(t,7,8.5)':s=16000:d=10")
        .arg(&call)
        .status()
        .map_err(os)?;
    assert!(ok.success());
    f.r.kind = "audio".into();
    f.r.path = Some(call.to_string_lossy().into_owned());
    let mut said = Values::default();
    said.insert(
        "transcript".into(),
        json!({"lines": [{"t0": 1.0, "t1": 3.0, "text": "Hello?"}, {"t0": 4.0, "t1": 6.0, "text": "It's Sam."}]}),
    );
    let out = f
        .run(
            "audio.channels",
            json!({"left": "Me", "right": "Sam"}),
            said,
        )
        .await?;
    let (d, file) = made(&out, "call")?;
    assert_eq!(d.mime.as_deref(), Some("text/plain"));
    let text = std::fs::read_to_string(file).map_err(os)?;
    assert_eq!(text, "[0:00:01] Me:\nHello?\n\n[0:00:04] Sam:\nIt's Sam.\n");
    assert_eq!(
        out.derivatives.iter().filter(|d| d.kind == "pcm").count(),
        2
    );
    let out = f
        .run("audio.loudness", json!({}), Values::default())
        .await?;
    let (d, at) = (
        out.derivatives
            .first()
            .ok_or_else(|| fail("no loud part"))?,
        |k: &str, d: &NewDerivative| d.data.as_ref().and_then(|d| d["items"][0][k].as_f64()),
    );
    assert!(
        at("t0", d).is_some_and(|t| (6.8..7.4).contains(&t)),
        "{:?}",
        d.data
    );
    assert!(
        at("t1", d).is_some_and(|t| (8.2..8.9).contains(&t)),
        "{:?}",
        d.data
    );
    Ok(())
}

#[test]
fn lines_left_out_take_their_pause_with_them() {
    use crate::cut::kept;
    let lines = [
        said(1.0, 3.0, "Wren", "Hello."),
        said(3.5, 5.0, "Tom", "Um, one second."),
        said(5.5, 8.0, "Wren", "The budget is next."),
        said(20.0, 22.0, "Tom", "Right."),
    ];
    let end = 25.0;
    let near = |got: Vec<(f64, f64)>, want: &[(f64, f64)]| {
        assert_eq!(got.len(), want.len(), "{got:?} {want:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(
                (g.0 - w.0).abs() < 1e-6 && (g.1 - w.1).abs() < 1e-6,
                "{got:?} {want:?}"
            );
        }
    };
    // the line and the short pause after it go; what's left has the pause that was before it
    near(
        kept(&lines, &[(3.5, 5.0)], false, 0.0, end),
        &[(0.0, 3.5), (5.5, end)],
    );
    // two in a row, one stretch; a long pause after the last one stays
    near(
        kept(&lines, &[(3.5, 5.0), (5.5, 8.0)], false, 0.0, end),
        &[(0.0, 3.5), (8.0, end)],
    );
    // only the ones picked
    near(kept(&lines, &[(5.5, 8.0)], true, 0.0, end), &[(5.35, 8.15)]);
    // silences: at the start, between lines and at the end
    near(
        kept(&lines, &[], false, 1.0, end),
        &[(0.0, 8.5), (19.5, 23.0)],
    );
    near(
        kept(&lines, &[], false, 0.5, end),
        &[(0.5, 8.25), (19.75, 22.5)],
    );
    // the silence a line leaves behind is one silence
    near(
        kept(&lines, &[(5.5, 8.0)], false, 1.0, end),
        &[(0.0, 5.5), (19.5, 23.0)],
    );
    // somebody talking over the line that goes is kept whole
    let over = [
        said(0.0, 4.0, "Wren", "Long"),
        said(3.0, 5.0, "Tom", "Yes"),
        said(5.0, 6.0, "Wren", "So"),
    ];
    near(
        kept(&over, &[(3.0, 5.0)], false, 0.0, 6.0),
        &[(0.0, 4.0), (5.0, 6.0)],
    );
    // nothing picked, nothing cut
    near(kept(&lines, &[(9.0, 9.0)], false, 0.0, end), &[(0.0, end)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_cut_by_its_words_stays_together() -> Result<()> {
    let Some(f) = a_film("cut")? else {
        return Ok(());
    };
    // a line every half second; every other one goes, so there are many cuts to drift over
    let mut inputs = Values::default();
    let line = |i: u32| (f64::from(i) * 0.5, f64::from(i) * 0.5 + 0.5);
    let lines: Vec<Value> = (0..12)
        .map(|i| json!({"t0": line(i).0, "t1": line(i).1, "text": format!("Line {i}.")}))
        .collect();
    inputs.insert("transcript".into(), json!({"lines": lines}));
    let gone: Vec<Value> = (0..12)
        .filter(|i| i % 2 == 1)
        .map(|i| json!([line(i).0, line(i).1]))
        .collect();
    let out = f
        .run("media.cut", json!({"lines": gone}), inputs.clone())
        .await?;
    let d = &out.derivatives[0];
    assert_eq!(
        (d.kind.as_str(), d.mime.as_deref()),
        ("cut", Some("video/mp4"))
    );
    let file = d.file.as_deref().ok_or_else(|| fail("no file"))?;
    let long = crate::clips::duration_said(&f.said(file)?).unwrap_or(0.0);
    assert!(
        (long - 5.0).abs() < 0.15,
        "3 s of lines and the 2 s after them: {long}"
    );
    // what's at 2.7 s of the copy was at 5.2 s: the same picture
    let original = f.r.path.clone().ok_or_else(|| fail("no path"))?;
    let (was, is) = (f.picture(Path::new(&original), 5.2)?, f.picture(file, 2.7)?);
    let apart = was
        .iter()
        .zip(&is)
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum::<f64>()
        / was.len() as f64;
    assert!(apart < 8.0, "the picture is {apart} away");
    // nothing asked for, nothing found, nothing left: said plainly
    for (params, says) in [
        (json!({}), "nothing to cut"),
        (json!({"lines": [[5, 2]]}), "when it starts"),
        (
            json!({"lines": [[7.5, 7.6]], "keep": "these"}),
            "nothing would be left",
        ),
        (json!({"quiet_s": 60}), "nothing in it is cut"),
    ] {
        let e = f.run("media.cut", params, inputs.clone()).await.err();
        assert!(
            e.as_ref().is_some_and(|e| e.to_string().contains(says)),
            "{says}: {e:?}"
        );
    }
    Ok(())
}
