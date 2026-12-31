//! Any picture as frames (`image.decode`, ported in part from anytopdf's `importers/image_file.rs`):
//!
//! - what the `image` crate reads (JPEG, PNG, WebP, BMP), turned upright by its EXIF orientation;
//! - every page of a TIFF and every frame of a GIF (up to a limit);
//! - a camera RAW's embedded preview ([`crate::raw`]);
//! - HEIC and HEIF in-process ([`crate::heif`]; ImageIO on a Mac), and AVIF through FFmpeg (the pinned one, fetched
//!   on first use).

use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use image::{DynamicImage, ImageDecoder, ImageFormat};

use crate::{Error, Result, raw};

/// How a picture was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Read in-process by the `image` crate (or the `tiff` crate for a TIFF's pages).
    Image,
    /// A camera RAW's embedded preview.
    RawPreview,
    /// Read in-process by [`crate::heif`] (HEIC and HEIF anywhere but on a Mac).
    Heif,
    /// Converted by FFmpeg (AVIF, and a HEIC the reader above couldn't take).
    Ffmpeg,
    /// Read by macOS's ImageIO (HEIC, HEIF, AVIF on a Mac).
    ImageIo,
}

impl How {
    pub fn id(self) -> &'static str {
        match self {
            How::Image => "image",
            How::RawPreview => "raw-preview",
            How::Heif => "heif",
            How::Ffmpeg => "ffmpeg",
            How::ImageIo => "imageio",
        }
    }
}

/// A picture's frames: one for most, every page or frame (up to the limit) for TIFF and GIF.
pub struct Frames {
    pub frames: Vec<DynamicImage>,
    /// How many the file has (more than `frames` when the limit cut them).
    pub total: usize,
    pub how: How,
    /// `jpeg`, `png`, `tiff`, `gif`, `webp`, `bmp`, `raw`, `heif`.
    pub format: &'static str,
}

#[derive(Debug, Clone)]
pub struct Options {
    /// Most frames kept (at least 1).
    pub max_frames: usize,
    /// FFmpeg, for AVIF (None: those can't be opened).
    pub ffmpeg: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            max_frames: 1,
            ffmpeg: None,
        }
    }
}

/// FFmpeg gets this long for one picture.
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(120);

/// The `ftyp` brands of HEIF pictures (HEIC, HEIF, AVIF), which the `image` crate here doesn't read.
const HEIF_BRANDS: &[&[u8; 4]] = &[
    b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"mif1", b"msf1", b"avif", b"avis",
];

fn read_head(path: &Path) -> Result<Vec<u8>> {
    let mut head = Vec::with_capacity(64);
    std::fs::File::open(path)
        .map_err(|e| Error::io(format!("can't open {}: {e}", path.display())))?
        .take(64)
        .read_to_end(&mut head)
        .map_err(|e| Error::io(format!("can't read {}: {e}", path.display())))?;
    Ok(head)
}

/// Whether the bytes start an HEIF picture (HEIC, HEIF, AVIF).
pub fn is_heif(head: &[u8]) -> bool {
    head.get(4..8) == Some(b"ftyp")
        && head
            .get(8..12)
            .is_some_and(|brand| HEIF_BRANDS.iter().any(|b| b.as_slice() == brand))
}

/// Whether the bytes start an AVIF picture, which only macOS and FFmpeg read here.
fn is_avif(head: &[u8]) -> bool {
    is_heif(head) && matches!(head.get(8..12), Some(b"avif" | b"avis"))
}

/// Whether a picture needs FFmpeg to be opened (never on macOS, whose ImageIO reads HEIC and AVIF).
pub fn needs_ffmpeg(path: &Path) -> bool {
    !cfg!(target_os = "macos") && read_head(path).is_ok_and(|h| is_avif(&h))
}

/// The picture's first frame.
pub fn first(path: &Path, ffmpeg: Option<&Path>) -> Result<DynamicImage> {
    let opts = Options {
        max_frames: 1,
        ffmpeg: ffmpeg.map(Path::to_path_buf),
    };
    open(path, &opts)?
        .frames
        .into_iter()
        .next()
        .ok_or_else(|| Error::unreadable("the picture has no frames"))
}

/// Opens a picture as its frames.
pub fn open(path: &Path, opts: &Options) -> Result<Frames> {
    let limit = opts.max_frames.max(1);
    let head = read_head(path)?;
    if is_heif(&head) {
        #[cfg(target_os = "macos")]
        let read = Some((crate::imageio::read(path), How::ImageIo));
        #[cfg(not(target_os = "macos"))]
        let read = (!is_avif(&head)).then(|| (crate::heif::read(path), How::Heif));
        let tried = match read {
            Some((Ok(img), how)) => {
                return Ok(Frames {
                    frames: vec![img],
                    total: 1,
                    how,
                    format: "heif",
                });
            }
            Some((Err(e), _)) => Some(e),
            None => None,
        };
        let Some(exe) = opts.ffmpeg.as_deref() else {
            return Err(tried.unwrap_or_else(|| {
                Error::needs("AVIF pictures are opened with FFmpeg, which isn't here yet")
            }));
        };
        let img = through_ffmpeg(exe, path)?;
        return Ok(Frames {
            frames: vec![img],
            total: 1,
            how: How::Ffmpeg,
            format: "heif",
        });
    }
    if raw::is_raw(path) {
        let (img, _) = raw::preview(path)?;
        return Ok(Frames {
            frames: vec![img],
            total: 1,
            how: How::RawPreview,
            format: "raw",
        });
    }
    let reader = image::ImageReader::open(path)
        .map_err(|e| Error::io(format!("can't open {}: {e}", path.display())))?
        .with_guessed_format()
        .map_err(|e| Error::io(format!("can't read {}: {e}", path.display())))?;
    let format = reader.format();
    let name = format.map_or("unknown", format_name);
    match format {
        Some(ImageFormat::Tiff) => {
            let total = tiff_ifd_count(path).unwrap_or(1).max(1);
            let frames = tiff_pages(path, limit)?;
            Ok(Frames {
                total: total.max(frames.len()),
                frames,
                how: How::Image,
                format: name,
            })
        }
        Some(ImageFormat::Gif) => {
            let (frames, total) = gif_frames(path, limit)?;
            Ok(Frames {
                frames,
                total,
                how: How::Image,
                format: name,
            })
        }
        Some(_) => {
            let mut decoder = reader
                .into_decoder()
                .map_err(|e| Error::unreadable(format!("this picture can't be read: {e}")))?;
            let orientation = decoder.orientation().ok();
            let mut img = DynamicImage::from_decoder(decoder)
                .map_err(|e| Error::unreadable(format!("this picture can't be read: {e}")))?;
            if let Some(o) = orientation {
                img.apply_orientation(o);
            }
            Ok(Frames {
                frames: vec![img],
                total: 1,
                how: How::Image,
                format: name,
            })
        }
        None => Err(Error::unreadable(
            "this file isn't a picture Fusion can read (JPEG, PNG, WebP, BMP, TIFF, GIF, HEIC or camera RAW)",
        )),
    }
}

fn format_name(f: ImageFormat) -> &'static str {
    match f {
        ImageFormat::Jpeg => "jpeg",
        ImageFormat::Png => "png",
        ImageFormat::Gif => "gif",
        ImageFormat::WebP => "webp",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        _ => "other",
    }
}

/// How many pages (IFDs) a TIFF has.
fn tiff_ifd_count(path: &Path) -> Option<usize> {
    let data = std::fs::read(path).ok()?;
    let le = match data.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| {
        let b: [u8; 2] = data.get(o..o + 2)?.try_into().ok()?;
        Some(if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let u32_at = |o: usize| {
        let b: [u8; 4] = data.get(o..o + 4)?.try_into().ok()?;
        Some(if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    let mut offset = u32_at(4)? as usize;
    let mut count = 0;
    while offset != 0 && count < 4096 {
        let entries = u16_at(offset)? as usize;
        count += 1;
        offset = u32_at(offset + 2 + entries * 12)? as usize;
    }
    Some(count)
}

fn tiff_page(
    decoder: &mut tiff::decoder::Decoder<BufReader<std::fs::File>>,
) -> Result<DynamicImage> {
    use tiff::ColorType;
    use tiff::decoder::DecodingResult;
    let bad = |e: tiff::TiffError| Error::unreadable(format!("this TIFF page can't be read: {e}"));
    let (w, h) = decoder.dimensions().map_err(bad)?;
    let color = decoder.colortype().map_err(bad)?;
    let data = match decoder.read_image().map_err(bad)? {
        DecodingResult::U8(v) => v,
        DecodingResult::U16(v) => v.into_iter().map(|x| (x >> 8) as u8).collect(),
        _ => return Err(Error::unreadable("this TIFF's sample type isn't supported")),
    };
    let wrong = || Error::unreadable("a TIFF page's pixels don't match its size");
    Ok(match color {
        ColorType::Gray(8 | 16) => {
            DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, data).ok_or_else(wrong)?)
        }
        ColorType::GrayA(8 | 16) => DynamicImage::ImageLumaA8(
            image::GrayAlphaImage::from_raw(w, h, data).ok_or_else(wrong)?,
        ),
        ColorType::RGB(8 | 16) => {
            DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, data).ok_or_else(wrong)?)
        }
        ColorType::RGBA(8 | 16) => {
            DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, data).ok_or_else(wrong)?)
        }
        other => {
            return Err(Error::unreadable(format!(
                "this TIFF's colour type ({other:?}) isn't supported"
            )));
        }
    })
}

/// A TIFF's pages, up to `limit`; a page after the first that can't be read ends the list.
fn tiff_pages(path: &Path, limit: usize) -> Result<Vec<DynamicImage>> {
    let file = std::fs::File::open(path)
        .map_err(|e| Error::io(format!("can't open {}: {e}", path.display())))?;
    let mut decoder = tiff::decoder::Decoder::new(BufReader::new(file))
        .map_err(|e| Error::unreadable(format!("this TIFF can't be read: {e}")))?;
    let mut pages = Vec::new();
    loop {
        match tiff_page(&mut decoder) {
            Ok(img) => pages.push(img),
            Err(e) if pages.is_empty() => {
                // (a TIFF the tiff crate can't take, such as a 1-bit fax page, may still open in the image crate)
                return image::open(path).map(|img| vec![img]).map_err(|_| e);
            }
            Err(_) => break,
        }
        if pages.len() >= limit || !decoder.more_images() || decoder.next_image().is_err() {
            break;
        }
    }
    Ok(pages)
}

/// A GIF's frames up to `limit`, and how many it has.
fn gif_frames(path: &Path, limit: usize) -> Result<(Vec<DynamicImage>, usize)> {
    use image::AnimationDecoder;
    let open = || -> Result<image::codecs::gif::GifDecoder<BufReader<std::fs::File>>> {
        let file = std::fs::File::open(path)
            .map_err(|e| Error::io(format!("can't open {}: {e}", path.display())))?;
        image::codecs::gif::GifDecoder::new(BufReader::new(file))
            .map_err(|e| Error::unreadable(format!("this GIF can't be read: {e}")))
    };
    let mut frames = Vec::new();
    for frame in open()?.into_frames().take(limit) {
        match frame {
            Ok(f) => frames.push(DynamicImage::ImageRgba8(f.into_buffer())),
            Err(e) if frames.is_empty() => {
                return Err(Error::unreadable(format!("this GIF can't be read: {e}")));
            }
            Err(_) => break,
        }
    }
    let total = if frames.len() < limit {
        frames.len()
    } else {
        open()?.into_frames().count()
    };
    let n = frames.len();
    Ok((frames, total.max(n)))
}

/// The first picture of an HEIF file, as FFmpeg turns it into PNG on its output.
fn through_ffmpeg(exe: &Path, path: &Path) -> Result<DynamicImage> {
    let mut child = Command::new(exe)
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::needs(format!("FFmpeg can't be started: {e}")))?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut bytes);
        }
        bytes
    });
    let err_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_end(&mut bytes);
        }
        bytes
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() > FFMPEG_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::io("FFmpeg took over 2 minutes on this picture"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(Error::io(format!("FFmpeg: {e}"))),
        }
    };
    let bytes = reader.join().unwrap_or_default();
    let said = String::from_utf8_lossy(&err_reader.join().unwrap_or_default())
        .trim()
        .to_string();
    if !status.success() || bytes.is_empty() {
        let why = if said.is_empty() {
            format!("FFmpeg ended with {status}")
        } else {
            said
        };
        return Err(Error::unreadable(format!(
            "FFmpeg couldn't open this HEIC/HEIF picture ({why}). HEIC photos need FFmpeg 7.1 or newer."
        )));
    }
    image::load_from_memory_with_format(&bytes, ImageFormat::Png)
        .map_err(|e| Error::unreadable(format!("FFmpeg's picture can't be read: {e}")))
}

/// Writes a frame as a file a browser shows: JPEG (quality 90) when it has no transparency, else PNG. Returns
/// the MIME type.
pub fn save_viewable(img: &DynamicImage, to: &Path) -> Result<&'static str> {
    let keep_alpha = img.color().has_alpha() && has_transparency(img);
    let file = std::fs::File::create(to)
        .map_err(|e| Error::io(format!("can't write {}: {e}", to.display())))?;
    let mut w = std::io::BufWriter::new(file);
    if keep_alpha {
        img.write_to(&mut w, ImageFormat::Png)
            .map_err(|e| Error::io(format!("can't write {}: {e}", to.display())))?;
        Ok("image/png")
    } else {
        let rgb = DynamicImage::ImageRgb8(img.to_rgb8());
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, 90);
        rgb.write_with_encoder(enc)
            .map_err(|e| Error::io(format!("can't write {}: {e}", to.display())))?;
        Ok("image/jpeg")
    }
}

/// A picture's bytes as a small JPEG, upright, at most `side` pixels a side. None: it isn't a kind read here without
/// help (AVIF anywhere but on a Mac), so whoever asked shows the picture as it is.
pub fn small(bytes: &[u8], side: u32) -> Option<Vec<u8>> {
    let (img, icc) = shown(bytes, side)?;
    jpeg(&img, 80, icc)
}

/// The part of a picture a box is about (x, y, width, height, each in 0..1): a square around it with a little to
/// spare, no larger than the picture, as [`small`] gives a whole one.
pub fn near(bytes: &[u8], [x, y, w, h]: [f32; 4], side: u32) -> Option<Vec<u8>> {
    let (img, icc) = shown(bytes, 4096)?;
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let most = iw.min(ih);
    let square = ((w * iw).max(h * ih) * 1.5).max(60.0).min(most);
    let left = ((x + w / 2.0) * iw - square / 2.0).clamp(0.0, iw - square);
    let top = ((y + h / 2.0) * ih - square / 2.0).clamp(0.0, ih - square);
    let part = img.crop_imm(left as u32, top as u32, square as u32, square as u32);
    jpeg(&fit(part, side), 80, icc)
}

/// A picture as a JPEG with the colour profile it was made with; what's see-through stands on white.
pub fn jpeg(img: &DynamicImage, quality: u8, icc: Option<Vec<u8>>) -> Option<Vec<u8>> {
    use image::ImageEncoder as _;
    let flat = if img.color().has_alpha() {
        let mut flat = image::RgbImage::from_pixel(img.width(), img.height(), image::Rgb([255; 3]));
        for (to, from) in flat.pixels_mut().zip(img.to_rgba8().pixels()) {
            let a = u32::from(from.0[3]);
            for (t, f) in to.0.iter_mut().zip(from.0) {
                *t = ((u32::from(f) * a + 255 * (255 - a)) / 255) as u8;
            }
        }
        flat
    } else {
        img.to_rgb8()
    };
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    if let Some(icc) = icc.filter(|p| rgb_profile(p)) {
        // (a profile that can't be kept costs a little colour, not the picture)
        let _ = enc.set_icc_profile(icc);
    }
    flat.write_with_encoder(enc).ok()?;
    Some(out)
}

/// Whether a colour profile is for RGB pixels, which is all that's written here (not a scanner's grey or a printer's
/// CMYK).
fn rgb_profile(icc: &[u8]) -> bool {
    icc.get(16..20) == Some(b"RGB ")
}

/// A picture upright and at most `side` pixels a side, with the colour profile its pixels are in (None: sRGB).
pub type Shown = (DynamicImage, Option<Vec<u8>>);

/// Scaled down to `side` pixels a side; never up.
pub fn fit(img: DynamicImage, side: u32) -> DynamicImage {
    if img.width().max(img.height()) > side {
        img.thumbnail(side, side)
    } else {
        img
    }
}

/// A picture's bytes, upright and at most `side` pixels a side. None: it isn't a kind read here without help (camera
/// RAW, AVIF anywhere but on a Mac), or it's damaged; [`first`] says which.
pub fn shown(bytes: &[u8], side: u32) -> Option<Shown> {
    use image::ImageDecoder as _;
    if is_heif(bytes) {
        #[cfg(target_os = "macos")]
        return crate::imageio::shown(bytes, i64::from(side).min(crate::imageio::MAX_SIDE))
            .map(|img| (img, None));
        #[cfg(not(target_os = "macos"))]
        return if is_avif(bytes) {
            None
        } else {
            crate::heif::shown(bytes, side)
        };
    }
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let turned = decoder.orientation().ok()?;
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = fit(DynamicImage::from_decoder(decoder).ok()?, side);
    img.apply_orientation(turned);
    Some((img, icc))
}

fn has_transparency(img: &DynamicImage) -> bool {
    img.to_rgba8().pixels().any(|p| p.0[3] < 255)
}

/// The file name a saved frame gets (`frame-0003.jpg`).
pub fn frame_name(i: usize, mime: &str) -> String {
    let ext = if mime == "image/png" { "png" } else { "jpg" };
    format!("frame-{i:04}.{ext}")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh folder under the temp folder (TMPDIR; the gates point it away from /tmp).
    pub(crate) fn scratch(name: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "fusion-images-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn solid(w: u32, h: u32, c: [u8; 3]) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, Rgb(c)))
    }

    #[test]
    fn a_small_copy_is_a_jpeg_and_a_strange_file_is_left_alone() {
        let mut png = Vec::new();
        solid(900, 300, [200, 10, 10])
            .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let out = image::load_from_memory(&small(&png, 300).unwrap()).unwrap();
        assert_eq!((out.width(), out.height()), (300, 100));
        assert!(small(b"not a picture", 300).is_none());
    }

    /// A small box near an edge comes back as a square of its own, the box in it whole.
    #[test]
    fn near_shows_the_part_that_is_asked_about() {
        let mut img = RgbImage::from_pixel(1000, 600, Rgb([10, 10, 200]));
        for (x, y) in (900..1000).flat_map(|x| (0..100).map(move |y| (x, y))) {
            img.put_pixel(x, y, Rgb([200, 10, 10]));
        }
        let mut png = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let at = [0.9, 0.0, 0.1, 100.0 / 600.0];
        let out = image::load_from_memory(&near(&png, at, 480).unwrap())
            .unwrap()
            .to_rgb8();
        assert_eq!((out.width(), out.height()), (150, 150));
        assert!(out.get_pixel(100, 40).0[0] > 150, "the box");
        assert!(out.get_pixel(10, 140).0[2] > 150, "what's around it");
        // (a box as large as the picture gives all that a square holds)
        let all = image::load_from_memory(&near(&png, [0.0, 0.0, 1.0, 1.0], 480).unwrap());
        assert_eq!(all.unwrap().width(), 480);
    }

    #[test]
    fn plain_pictures_open_in_process() {
        let dir = scratch("plain");
        let p = dir.join("red.png");
        solid(30, 20, [200, 10, 10]).save(&p).unwrap();
        let f = open(&p, &Options::default()).unwrap();
        assert_eq!(
            (f.how, f.format, f.total, f.frames.len()),
            (How::Image, "png", 1, 1)
        );
        assert_eq!(f.frames[0].width(), 30);
        // a picture with a misleading name opens by its bytes
        let q = dir.join("photo.dat");
        std::fs::copy(&p, &q).unwrap();
        assert_eq!(first(&q, None).unwrap().height(), 20);
        let junk = dir.join("notes.jpg");
        std::fs::write(&junk, b"not a picture at all, just words").unwrap();
        assert_eq!(
            open(&junk, &Options::default()).err().map(|e| e.kind),
            Some(crate::ErrorKind::Unreadable)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_gif_frame_and_tiff_page_up_to_the_limit() {
        use image::codecs::gif::GifEncoder;
        let dir = scratch("frames");
        let gif = dir.join("anim.gif");
        {
            let mut enc = GifEncoder::new(std::fs::File::create(&gif).unwrap());
            for c in [[255u8, 0, 0], [0, 255, 0], [0, 0, 255]] {
                let buf = RgbaImage::from_pixel(8, 8, Rgba([c[0], c[1], c[2], 255]));
                enc.encode_frame(image::Frame::new(buf)).unwrap();
            }
        }
        let all = open(
            &gif,
            &Options {
                max_frames: 10,
                ffmpeg: None,
            },
        )
        .unwrap();
        assert_eq!((all.frames.len(), all.total, all.format), (3, 3, "gif"));
        assert!(all.frames[1].to_rgb8().get_pixel(4, 4)[1] > 200);
        let two = open(
            &gif,
            &Options {
                max_frames: 2,
                ffmpeg: None,
            },
        )
        .unwrap();
        assert_eq!((two.frames.len(), two.total), (2, 3));

        // a two-page TIFF (written with the tiff crate)
        let tif = dir.join("pages.tif");
        {
            let mut enc =
                tiff::encoder::TiffEncoder::new(std::fs::File::create(&tif).unwrap()).unwrap();
            for v in [10u8, 240] {
                enc.write_image::<tiff::encoder::colortype::RGB8>(4, 3, &[v; 4 * 3 * 3])
                    .unwrap();
            }
        }
        let pages = open(
            &tif,
            &Options {
                max_frames: 10,
                ffmpeg: None,
            },
        )
        .unwrap();
        assert_eq!(
            (pages.frames.len(), pages.total, pages.format),
            (2, 2, "tiff")
        );
        assert!(pages.frames[1].to_rgb8().get_pixel(1, 1)[0] > 200);
        assert_eq!(first(&tif, None).unwrap().to_rgb8().get_pixel(0, 0)[0], 10);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn heif_is_told_by_its_brand_and_only_avif_needs_ffmpeg() {
        let dir = scratch("heif");
        let p = dir.join("IMG_0001.HEIC");
        let mut bytes = vec![0, 0, 0, 24];
        bytes.extend(b"ftypheic\0\0\0\0mif1heic");
        bytes.extend([0u8; 64]);
        std::fs::write(&p, &bytes).unwrap();
        assert!(!needs_ffmpeg(&p));
        // it was tried here and has no picture in it
        let e = open(&p, &Options::default()).err().unwrap();
        assert_eq!(e.kind, crate::ErrorKind::Unreadable);
        let q = dir.join("a.avif");
        bytes.splice(8..12, *b"avif");
        std::fs::write(&q, &bytes).unwrap();
        assert_eq!(needs_ffmpeg(&q), !cfg!(target_os = "macos"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_small_copy_keeps_the_colour_profile_it_was_made_with() {
        use image::{ImageDecoder as _, ImageEncoder as _};
        let mut icc = vec![0u8; 128];
        icc[16..20].copy_from_slice(b"RGB ");
        let mut wide = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut wide, 90);
        enc.set_icc_profile(icc.clone()).unwrap();
        solid(64, 32, [250, 20, 20])
            .to_rgb8()
            .write_with_encoder(enc)
            .unwrap();
        let out = small(&wide, 16).unwrap();
        let mut d = image::ImageReader::new(std::io::Cursor::new(out))
            .with_guessed_format()
            .unwrap()
            .into_decoder()
            .unwrap();
        assert_eq!(d.dimensions(), (16, 8));
        assert_eq!(d.icc_profile().unwrap(), Some(icc));
    }

    #[test]
    fn exif_orientation_is_applied() {
        // a 4x2 JPEG whose EXIF says "rotate 90 CW" (orientation 6) opens as 2x4
        let dir = scratch("orient");
        let p = dir.join("turned.jpg");
        let mut jpeg = Vec::new();
        solid(4, 2, [100, 100, 100])
            .write_to(&mut std::io::Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(
            &p,
            crate::fixtures::with_exif(&jpeg, &crate::fixtures::orientation_6()),
        )
        .unwrap();
        let img = first(&p, None).unwrap();
        assert_eq!((img.width(), img.height()), (2, 4));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn frames_save_as_jpeg_unless_transparent() {
        let dir = scratch("save");
        let a = dir.join("a");
        assert_eq!(
            save_viewable(&solid(5, 5, [1, 2, 3]), &a).unwrap(),
            "image/jpeg"
        );
        let clear = DynamicImage::ImageRgba8(RgbaImage::from_pixel(5, 5, Rgba([0, 0, 0, 0])));
        assert_eq!(save_viewable(&clear, &dir.join("b")).unwrap(), "image/png");
        assert_eq!(frame_name(3, "image/png"), "frame-0003.png");
        assert_eq!(frame_name(0, "image/jpeg"), "frame-0000.jpg");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
