//! Camera RAW photos (CR2, CR3, NEF, ARW, DNG, RAF, ORF, RW2, PEF, ...), ported from anytopdf's
//! `importers/camera_raw.rs`.
//!
//! Almost every RAW file carries a camera-rendered JPEG preview, usually at full sensor resolution. It is found
//! in-process with a format-blind JPEG scan, so no codec or outside program is needed. Developing the sensor data
//! of a RAW without a preview is left for later (plan P10: "developing a RAW that has no preview: later").

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder};

use crate::{Error, Result};

/// RAW extensions claimed without a recognisable signature. Generic `.raw`
/// is only claimed when the bytes match a known RAW layout.
const RAW_EXTENSIONS: &[&str] = &[
    "3fr", "ari", "arw", "bay", "cap", "cr2", "cr3", "crw", "dcr", "dcs", "dng", "drf", "eip",
    "erf", "fff", "gpr", "iiq", "k25", "kdc", "mdc", "mef", "mos", "mrw", "nef", "nrw", "orf",
    "pef", "ptx", "pxn", "raf", "rw2", "rwl", "rwz", "sr2", "srf", "srw", "x3f",
];

/// Largest RAW file read into memory for preview extraction.
const MAX_RAW_BYTES: u64 = 512 * 1024 * 1024;
const TAG_ORIENTATION: u16 = 0x0112;
const TAG_DNG_VERSION: u16 = 0xc612;

/// Container layout recognised from the first bytes of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Signature {
    /// Plain TIFF header: CR2, NEF, ARW, DNG, PEF, SRW, 3FR, ...
    Tiff,
    /// TIFF variants with their own magic number.
    Orf,
    Rw2,
    /// ISO base media file with the `crx ` brand.
    Cr3,
    Raf,
    Crw,
    Mrw,
    X3f,
}

impl Signature {
    fn sniff(head: &[u8]) -> Option<Self> {
        let at = |range: std::ops::Range<usize>| head.get(range);
        match head.get(..4)? {
            b"II*\0" | b"MM\0*" => return Some(Self::Tiff),
            b"IIRO" | b"IIRS" | b"MMOR" => return Some(Self::Orf),
            b"IIU\0" => return Some(Self::Rw2),
            b"\0MRM" => return Some(Self::Mrw),
            b"FOVb" => return Some(Self::X3f),
            _ => {}
        }
        if at(4..8) == Some(b"ftyp") && at(8..12) == Some(b"crx ") {
            Some(Self::Cr3)
        } else if head.starts_with(b"FUJIFILMCCD-RAW") {
            Some(Self::Raf)
        } else if at(6..14) == Some(b"HEAPCCDR") {
            Some(Self::Crw)
        } else {
            None
        }
    }

    /// Whether the bytes alone identify a RAW photo, without the extension.
    fn is_raw_specific(self) -> bool {
        self != Self::Tiff
    }
}

fn read_head(path: &Path, len: u64) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    File::open(path)
        .ok()?
        .take(len)
        .read_to_end(&mut head)
        .ok()?;
    Some(head)
}

/// Minimal TIFF directory reader for the tags this importer needs.
struct Tiff<'a> {
    data: &'a [u8],
    le: bool,
}

impl<'a> Tiff<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let le = match data.get(..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        Some(Self { data, le })
    }

    fn u16(&self, offset: usize) -> Option<u16> {
        let b: [u8; 2] = self.data.get(offset..offset + 2)?.try_into().ok()?;
        Some(if self.le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    fn u32(&self, offset: usize) -> Option<u32> {
        let b: [u8; 4] = self.data.get(offset..offset + 4)?.try_into().ok()?;
        Some(if self.le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    /// Finds `tag` in IFD0 and returns its entry offset.
    fn ifd0_entry(&self, tag: u16) -> Option<usize> {
        let ifd = self.u32(4)? as usize;
        let count = self.u16(ifd)? as usize;
        (0..count.min(1024))
            .map(|i| ifd + 2 + i * 12)
            .find(|&entry| self.u16(entry) == Some(tag))
    }

    /// The IFD0 orientation as an EXIF value (1 to 8).
    fn orientation(&self) -> Option<u8> {
        let entry = self.ifd0_entry(TAG_ORIENTATION)?;
        u8::try_from(self.u16(entry + 8)?).ok()
    }

    fn is_dng(&self) -> bool {
        self.ifd0_entry(TAG_DNG_VERSION).is_some()
    }
}

/// Orientation recorded by the RAW container. CR3 keeps its TIFF IFD0 in a
/// `CMT1` box; RAF previews carry their own EXIF, read when decoding.
fn container_orientation(data: &[u8], signature: Signature) -> Option<u8> {
    let tiff = match signature {
        Signature::Tiff | Signature::Orf | Signature::Rw2 => data,
        Signature::Cr3 => {
            let window = &data[..data.len().min(1 << 20)];
            let at = window.windows(4).position(|w| w == b"CMT1")?;
            data.get(at + 4..)?
        }
        _ => return None,
    };
    Tiff::new(tiff)?
        .orientation()
        .filter(|o| (1..=8).contains(o))
}

/// A baseline or progressive JPEG found inside the RAW container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct JpegSpan {
    start: usize,
    end: usize,
    width: u32,
    height: u32,
}

impl JpegSpan {
    fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// Walks one JPEG's marker structure from its SOI and returns its extent and
/// frame size. Lossless (SOF3) streams, which hold RAW sensor data rather than
/// a picture, and arithmetic-coded or hierarchical frames are rejected.
fn parse_jpeg(data: &[u8], start: usize) -> Option<JpegSpan> {
    let mut pos = start + 2;
    let mut size = None;
    loop {
        if *data.get(pos)? != 0xff {
            return None;
        }
        while *data.get(pos)? == 0xff {
            pos += 1;
        }
        let marker = *data.get(pos)?;
        pos += 1;
        match marker {
            0xd9 => {
                let (width, height) = size?;
                return Some(JpegSpan {
                    start,
                    end: pos,
                    width,
                    height,
                });
            }
            0x01 | 0xd0..=0xd7 => continue,
            0xd8 => return None,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([*data.get(pos)?, *data.get(pos + 1)?]));
        if len < 2 {
            return None;
        }
        match marker {
            0xc0..=0xc2 => {
                let height = u16::from_be_bytes([*data.get(pos + 3)?, *data.get(pos + 4)?]);
                let width = u16::from_be_bytes([*data.get(pos + 5)?, *data.get(pos + 6)?]);
                if width == 0 || height == 0 {
                    return None;
                }
                size = Some((u32::from(width), u32::from(height)));
            }
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return None,
            _ => {}
        }
        pos += len;
        if marker == 0xda {
            size?;
            // Entropy-coded data runs to the next marker that is not a stuffed
            // byte or a restart marker.
            loop {
                let next = pos + data.get(pos..)?.iter().position(|&b| b == 0xff)?;
                match *data.get(next + 1)? {
                    0x00 | 0xd0..=0xd7 | 0xff => pos = next + 1,
                    _ => {
                        pos = next;
                        break;
                    }
                }
            }
        }
    }
}

/// Every decodable-looking JPEG in the file, outermost streams only.
fn find_jpegs(data: &[u8]) -> Vec<JpegSpan> {
    let mut spans = Vec::new();
    let mut pos = 0;
    while let Some(found) = data
        .get(pos..)
        .and_then(|rest| rest.windows(3).position(|w| w == [0xff, 0xd8, 0xff]))
    {
        let start = pos + found;
        match parse_jpeg(data, start) {
            Some(span) => {
                spans.push(span);
                pos = span.end;
            }
            None => pos = start + 1,
        }
    }
    spans
}

/// The largest embedded preview that decodes, with orientation applied.
fn decode_preview(data: &[u8], signature: Signature) -> Option<(DynamicImage, JpegSpan)> {
    let mut spans = find_jpegs(data);
    spans.sort_by_key(|s| std::cmp::Reverse(s.area()));
    let container = container_orientation(data, signature).and_then(Orientation::from_exif);
    spans.into_iter().find_map(|span| {
        let bytes = &data[span.start..span.end];
        let mut decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes)).ok()?;
        let own = decoder.orientation().ok();
        let mut image = DynamicImage::from_decoder(decoder).ok()?;
        image.apply_orientation(container.or(own).unwrap_or(Orientation::NoTransforms));
        Some((image, span))
    })
}

/// Whether a file is a camera RAW: a RAW-only signature, or a TIFF layout with a RAW extension or a DNG version
/// tag (plain TIFFs aren't).
pub fn is_raw(path: &Path) -> bool {
    let head = read_head(path, 64 * 1024).unwrap_or_default();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let known_ext = RAW_EXTENSIONS.contains(&ext.as_str()) || ext == "raw";
    match Signature::sniff(&head) {
        Some(sig) if sig.is_raw_specific() || known_ext => true,
        Some(Signature::Tiff) => Tiff::new(&head).is_some_and(|t| t.is_dng()),
        _ => false,
    }
}

/// What the preview was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
}

/// The largest embedded preview of a RAW file, turned upright.
pub fn preview(path: &Path) -> Result<(DynamicImage, Preview)> {
    let size = std::fs::metadata(path)
        .map_err(|e| Error::io(format!("can't read {}: {e}", path.display())))?
        .len();
    if size > MAX_RAW_BYTES {
        return Err(Error::unreadable(format!(
            "this RAW file is {} MB; RAW previews are read from files up to {} MB",
            size >> 20,
            MAX_RAW_BYTES >> 20
        )));
    }
    let data = std::fs::read(path)
        .map_err(|e| Error::io(format!("can't read {}: {e}", path.display())))?;
    let signature = Signature::sniff(&data).unwrap_or(Signature::Tiff);
    let (img, span) = decode_preview(&data, signature).ok_or_else(|| {
        Error::unreadable(
            "this RAW photo has no embedded preview; developing RAW sensor data isn't built yet",
        )
    })?;
    Ok((
        img,
        Preview {
            width: span.width,
            height: span.height,
        },
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    pub(crate) fn jpeg(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
        let img = RgbImage::from_pixel(width, height, Rgb(color));
        let mut out = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Jpeg)
            .unwrap();
        out
    }

    /// Little-endian TIFF with one IFD0 holding `entries` (tag, type SHORT, value).
    pub(crate) fn tiff_header(entries: &[(u16, u16)]) -> Vec<u8> {
        let mut out = b"II*\0".to_vec();
        out.extend(8u32.to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        for &(tag, value) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(3u16.to_le_bytes());
            out.extend(1u32.to_le_bytes());
            out.extend(u32::from(value).to_le_bytes());
        }
        out.extend(0u32.to_le_bytes());
        out
    }

    /// A lossless-JPEG (SOF3) stream like the sensor data in CR2 and DNG files.
    fn lossless_stream(width: u16, height: u16) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8, 0xff, 0xc3, 0, 11, 14];
        out.extend(height.to_be_bytes());
        out.extend(width.to_be_bytes());
        out.extend([1, 1, 0x11, 0]);
        out.extend([0xff, 0xda, 0, 8, 1, 1, 0, 1, 0, 0]);
        out.extend([0x12; 64]);
        out.extend([0xff, 0xd9]);
        out
    }

    /// A TIFF-based RAW: header, sensor data, thumbnail and full preview.
    pub(crate) fn fake_nef(orientation: u16) -> Vec<u8> {
        let mut data = tiff_header(&[(TAG_ORIENTATION, orientation)]);
        data.extend(lossless_stream(6000, 4000));
        data.extend(jpeg(16, 12, [10, 10, 200]));
        data.extend([0u8; 37]);
        data.extend(jpeg(64, 48, [200, 30, 30]));
        data
    }

    #[test]
    fn preview_scan_picks_the_largest_picture_and_skips_lossless_sensor_data() {
        let data = fake_nef(1);
        let spans = find_jpegs(&data);
        assert_eq!(
            spans
                .iter()
                .map(|s| (s.width, s.height))
                .collect::<Vec<_>>(),
            [(16, 12), (64, 48)]
        );
        let (image, span) = decode_preview(&data, Signature::Tiff).unwrap();
        assert_eq!((image.width(), image.height(), span.width), (64, 48, 64));
        let px = image.to_rgb8().get_pixel(32, 24).0;
        assert!(px[0] > 150 && px[2] < 80, "{px:?}");
    }

    #[test]
    fn cr3_orientation_comes_from_its_cmt1_box() {
        let mut data = vec![0, 0, 0, 24];
        data.extend(b"ftypcrx \0\0\0\x01crx isom");
        data.extend([0, 0, 0, 40]);
        data.extend(b"CMT1");
        data.extend(tiff_header(&[(TAG_ORIENTATION, 8)]));
        data.extend(jpeg(40, 20, [0, 200, 0]));
        assert_eq!(Signature::sniff(&data), Some(Signature::Cr3));
        let (image, _) = decode_preview(&data, Signature::Cr3).unwrap();
        assert_eq!((image.width(), image.height()), (20, 40));
    }

    #[test]
    fn previews_turn_upright_and_raws_are_told_from_plain_tiffs() {
        let dir = crate::decode::tests::scratch("raw");
        let nef = dir.join("DSC_0001.NEF");
        std::fs::write(&nef, fake_nef(6)).unwrap();
        assert!(is_raw(&nef));
        let (img, p) = preview(&nef).unwrap();
        assert_eq!((img.width(), img.height()), (48, 64));
        assert_eq!((p.width, p.height), (64, 48));

        let dng = dir.join("download");
        std::fs::write(&dng, tiff_header(&[(TAG_DNG_VERSION, 1)])).unwrap();
        assert!(is_raw(&dng));
        let tif = dir.join("scan.tif");
        std::fs::write(&tif, tiff_header(&[(TAG_ORIENTATION, 1)])).unwrap();
        assert!(!is_raw(&tif));

        let empty = dir.join("empty.nef");
        let mut data = tiff_header(&[(TAG_ORIENTATION, 1)]);
        data.extend(lossless_stream(100, 100));
        std::fs::write(&empty, data).unwrap();
        let err = preview(&empty).unwrap_err();
        assert!(err.message.contains("no embedded preview"), "{err}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
