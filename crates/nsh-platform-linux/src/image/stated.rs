//! What an image states it takes decoded, read before GDK decodes it.
//!
//! GDK makes all the pixels a file states, without a limit, and gdk4 panics
//! when they are over what GDK can hold. So the size has to be the one GDK's
//! reader sees, and `imagesize` differs: it gives up on a JPEG libjpeg
//! reads, and takes another of a TIFF's widths than libtiff and another
//! line of a PNM than gdk-pixbuf. A file whose size cannot be told is not
//! decoded.

use gtk4::{gdk, glib};
use image::metadata::Orientation;
use nsh_core::image::Natural;

/// The most a still image takes decoded: at 4 bytes a pixel, over a photo
/// of 200 megapixels.
const MAX_BYTES: u64 = 1 << 30;

/// Decodes a still image with GDK if it passes [`check`]; any thread.
pub(crate) fn texture(bytes: &[u8]) -> Result<gdk::Texture, String> {
    check(bytes)?;
    gdk::Texture::from_bytes(&glib::Bytes::from(bytes)).map_err(|e| e.to_string())
}

/// Fails for an image that takes over [`MAX_BYTES`] decoded, or states no
/// size.
pub(super) fn check(bytes: &[u8]) -> Result<Orientation, String> {
    let (Stated(w, h, pixel), orientation) = header(bytes)
        .filter(|&(Stated(w, h, _), _)| w > 0 && h > 0)
        .ok_or("not an image whose size can be told")?;
    // Sides of 32 bits: their product fits.
    if (u64::from(w) * u64::from(h)).saturating_mul(pixel) > MAX_BYTES {
        return Err(format!("an image of {w} × {h} pixels is too large"));
    }
    Ok(orientation)
}

/// Width, height and the bytes a pixel takes in GDK's memory.
#[derive(Debug, PartialEq)]
struct Stated(u32, u32, u64);

/// Use the same header for the first decode bucket and Image.getSize.
pub(super) fn info_size(bytes: &[u8]) -> Option<Natural> {
    if bytes.starts_with(b"\xff\xd8") || bytes.starts_with(b"\x89PNG") {
        let (Stated(w, h, _), orientation) = header(bytes)?;
        return (w > 0 && h > 0).then(|| super::upright(w, h, orientation));
    }
    Some(match Natural::of(bytes)? {
        Natural::Pixels(w, h) => super::upright(w, h, webp_orientation(bytes)),
        vector => vector,
    })
}

fn header(bytes: &[u8]) -> Option<(Stated, Orientation)> {
    let mut orientation = Orientation::NoTransforms;
    let size = match bytes {
        [0x89, b'P', b'N', b'G', ..] => {
            orientation = png_orientation(bytes).unwrap_or(Orientation::NoTransforms);
            png(bytes)
        }
        [0xff, 0xd8, ..] => jpeg(bytes, &mut orientation),
        [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => tiff(bytes),
        [b'P', b'1'..=b'7', ..] => pnm(bytes),
        _ => match Natural::of(bytes)? {
            Natural::Pixels(w, h) => {
                orientation = webp_orientation(bytes);
                Some(Stated(w, h, 4))
            }
            Natural::Vector(size) => Some(Stated(
                size.width.0.ceil() as u32,
                size.height.0.ceil() as u32,
                4,
            )),
        },
    }?;
    Some((size, orientation))
}

/// Skip chunk payloads by length up to the image data. The decoder reads no
/// eXIf after it either.
fn png_orientation(bytes: &[u8]) -> Option<Orientation> {
    let mut chunks = bytes.get(33..)?; // signature and IHDR
    loop {
        let len = u32::from_be_bytes(*chunks.first_chunk()?) as usize;
        let data = chunks.get(8..)?;
        match &chunks[4..8] {
            b"eXIf" => return Orientation::from_exif_chunk(data.get(..len)?),
            b"IDAT" | b"IEND" => return None,
            _ => chunks = data.get(len..)?.get(4..)?, // CRC
        }
    }
}

/// Only extended WebP can carry EXIF. RIFF pads odd-sized chunks.
pub(super) fn webp_orientation(bytes: &[u8]) -> Orientation {
    fn exif(bytes: &[u8]) -> Option<&[u8]> {
        if !bytes.starts_with(b"RIFF")
            || bytes.get(8..16)? != b"WEBPVP8X"
            || bytes.get(20)? & 8 == 0
        {
            return None;
        }
        let mut chunks = &bytes[12..];
        loop {
            let len = u32::from_le_bytes(chunks.get(4..8)?.try_into().ok()?) as usize;
            let data = &chunks[8..];
            if &chunks[..4] == b"EXIF" {
                let exif = data.get(..len)?;
                return Some(exif.strip_prefix(b"Exif\0\0").unwrap_or(exif));
            }
            chunks = data.get(len..)?.get(len % 2..)?;
        }
    }
    exif(bytes)
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms)
}

/// The big-endian number of `len` bytes at `at`.
fn number(bytes: &[u8], at: usize, len: usize) -> Option<u32> {
    let field = bytes.get(at..at.checked_add(len)?)?;
    Some(field.iter().fold(0, |n, &b| n << 8 | u32::from(b)))
}

/// libpng wants the header chunk first.
fn png(bytes: &[u8]) -> Option<Stated> {
    (bytes.get(12..16)? == b"IHDR").then_some(())?;
    let pixel = if *bytes.get(24)? == 16 { 8 } else { 4 };
    Some(Stated(number(bytes, 16, 4)?, number(bytes, 20, 4)?, pixel))
}

/// Finds the frame header as libjpeg does: bytes before a marker are
/// skipped, a marker may start with any number of `FF`, and some have no
/// length.
fn jpeg(bytes: &[u8], orientation: &mut Orientation) -> Option<Stated> {
    let mut at = 2;
    loop {
        at += bytes.get(at..)?.iter().position(|&b| b == 0xff)?;
        at += bytes[at..].iter().position(|&b| b != 0xff)?;
        let marker = bytes[at];
        at += 1;
        match marker {
            // `FF 00` is no marker; TEM and RSTn stand alone.
            0x00 | 0x01 | 0xd0..=0xd7 => {}
            // The next image, the end, the scan: too late for a size.
            0xd8..=0xda => return None,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Some(Stated(
                    number(bytes, at + 5, 2)?,
                    number(bytes, at + 3, 2)?,
                    4,
                ));
            }
            _ => {
                let len = number(bytes, at, 2)?.max(2) as usize;
                if marker == 0xe1
                    && let Some(exif) = bytes.get(at + 2..at + len)?.strip_prefix(b"Exif\0\0")
                    && let Some(turn) = Orientation::from_exif_chunk(exif)
                {
                    *orientation = turn;
                }
                at += len;
            }
        }
    }
}

/// The largest width, height and samples its first directory states: of a
/// tag given twice, libtiff takes one and ignores the other.
fn tiff(bytes: &[u8]) -> Option<Stated> {
    let little = bytes[0] == b'I';
    let number = |at: u64, len: u64| {
        let at = usize::try_from(at).ok()?;
        let field = bytes.get(at..at.checked_add(len as usize)?)?;
        let push = |n: u64, &b: &u8| n << 8 | u64::from(b);
        Some(match little {
            true => field.iter().rev().fold(0, push),
            false => field.iter().fold(0, push),
        })
    };
    // A BigTIFF's offsets and counts are 8 bytes.
    let big = number(2, 2)? == 43;
    let (offset, count_len, entry_len) = if big { (8, 8, 20) } else { (4, 2, 12) };
    let directory = number(offset, offset)?;
    let (mut width, mut height, mut bits, mut samples) = (0, 0, 8, 1);
    // Ends with the file, whatever the count.
    for i in 0..number(directory, count_len)? {
        let entry = directory + count_len + i * entry_len;
        let largest = match number(entry, 2)? {
            256 => &mut width,
            257 => &mut height,
            258 => &mut bits,
            277 => &mut samples,
            _ => continue,
        };
        let len = match number(entry + 2, 2)? {
            1 | 6 => 1,
            3 | 8 => 2,
            4 | 9 => 4,
            16 | 17 => 8,
            _ => return None,
        };
        // The bits of each sample: libtiff wants them all the same.
        let count = number(entry + 4, offset)?;
        let mut value = entry + 4 + offset;
        if count.saturating_mul(len) > offset {
            value = number(value, offset)?;
        }
        *largest = number(value, len)?.max(*largest);
    }
    // GDK keeps 3 or 4 samples as they are, and makes RGBA of the rest.
    let pixel = bits.div_ceil(8).saturating_mul(samples).clamp(4, 16);
    Some(Stated(
        width.try_into().ok()?,
        height.try_into().ok()?,
        pixel,
    ))
}

/// The first two numbers of a PNM; a comment runs from a `#` to the end of
/// its line. A PAM (`P7`) names them instead.
fn pnm(bytes: &[u8]) -> Option<Stated> {
    let mut at = 2;
    let mut side = || {
        loop {
            match bytes.get(at)? {
                b'#' => {
                    at += bytes[at..]
                        .iter()
                        .position(|b| matches!(b, b'\n' | b'\r'))?
                }
                b if b.is_ascii_whitespace() => at += 1,
                _ => break,
            }
        }
        let rest = &bytes[at..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        at += digits;
        str::from_utf8(&rest[..digits]).ok()?.parse().ok()
    };
    // Up to 16 bits a sample.
    Some(Stated(side()?, side()?, 8))
}

#[cfg(test)]
mod tests {
    use gtk4::prelude::*;

    use super::*;

    fn stated(bytes: &[u8]) -> Option<Stated> {
        header(bytes).map(|(size, _)| size)
    }

    /// A JPEG's header of `w` × `h` pixels, `before` its frame header.
    fn jpeg_of(w: u16, h: u16, before: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xd8];
        bytes.extend(before);
        bytes.extend([0xff, 0xc0, 0, 17, 8]);
        bytes.extend(h.to_be_bytes());
        bytes.extend(w.to_be_bytes());
        bytes.extend([3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
        bytes
    }

    /// A little-endian TIFF's directory of LONGs.
    fn tiff_of(entries: &[(u16, u32)]) -> Vec<u8> {
        let mut bytes = b"II\x2a\0\x08\0\0\0".to_vec();
        bytes.extend((entries.len() as u16).to_le_bytes());
        for (tag, value) in entries {
            bytes.extend(tag.to_le_bytes());
            bytes.extend([4, 0, 1, 0, 0, 0]);
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend([0; 4]);
        bytes
    }

    #[test]
    fn a_jpeg_tells_its_size_as_libjpeg_reads_it() {
        for before in [
            &b""[..],
            // A segment, fill bytes, stray bytes, a marker with no length.
            b"\xff\xe0\0\x04ab",
            b"\xff\xff\xff",
            b"\0\x12",
            b"\xff\x01",
        ] {
            let bytes = jpeg_of(20_000, 30_000, before);
            assert_eq!(
                stated(&bytes),
                Some(Stated(20_000, 30_000, 4)),
                "{before:x?}"
            );
        }
        // Another image, a scan or nothing where the size should be.
        for before in [&b"\xff\xd8"[..], b"\xff\xda\0\x02", b"\xff\xe0\xff\xff"] {
            assert!(stated(&jpeg_of(8, 8, before)).is_none(), "{before:x?}");
        }
        assert!(stated(b"\xff\xd8\xff").is_none());
    }

    #[test]
    fn a_tiff_tells_the_largest_size_it_states() {
        assert_eq!(
            stated(&tiff_of(&[(256, 8), (257, 9)])),
            Some(Stated(8, 9, 4))
        );
        let twice = [(256, 50_000), (256, 1), (257, 50_000)];
        assert_eq!(stated(&tiff_of(&twice)), Some(Stated(50_000, 50_000, 4)));
        let late = [(256, 1), (257, 9), (256, 50_000)];
        assert_eq!(stated(&tiff_of(&late)), Some(Stated(50_000, 9, 4)));
        assert!(check(&tiff_of(&[(256, 8)])).is_err());
        assert!(stated(b"II\x2a\0\xff\xff\xff\xff").is_none());

        // A BigTIFF with big-endian SHORTs.
        let mut big = b"MM\0\x2b\0\x08\0\0\0\0\0\0\0\0\0\x10\0\0\0\0\0\0\0\x02".to_vec();
        for (tag, side) in [(0u8, 8u8), (1, 9)] {
            big.extend([
                1, tag, 0, 3, 0, 0, 0, 0, 0, 0, 0, 1, 0, side, 0, 0, 0, 0, 0, 0,
            ]);
        }
        assert_eq!(stated(&big), Some(Stated(8, 9, 4)));
    }

    #[test]
    fn deep_pixels_count_for_what_they_take() {
        // BitsPerSample, SamplesPerPixel.
        let float = [(256, 16_384), (257, 16_384), (258, 32), (277, 4)];
        assert_eq!(stated(&tiff_of(&float)), Some(Stated(16_384, 16_384, 16)));
        assert!(check(&tiff_of(&float)).is_err());
        assert!(check(&tiff_of(&float[..2])).is_ok());
        let png = |depth: u8| {
            let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x40\0\0\0\x40\0".to_vec();
            png.extend([depth, 6, 0, 0, 0]);
            check(&png)
        };
        assert!(png(8).is_ok());
        assert!(png(16).is_err());
    }

    #[test]
    fn gdk_decodes_the_size_told() {
        let pixels = image::RgbaImage::from_pixel(5, 3, image::Rgba([1, 2, 3, 255]));
        let small = super::super::texture(pixels.clone());
        let mut jpeg = Vec::new();
        image::DynamicImage::from(pixels)
            .into_rgb8()
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let before_frame = |bytes: &[u8]| [&jpeg[..2], bytes, &jpeg[2..]].concat();
        // Its first directory entry (the width) twice, 1 the second time.
        let tiff = small.save_to_tiff_bytes().to_vec();
        let directory = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
        let entries = u16::from_le_bytes([tiff[directory], tiff[directory + 1]]);
        let mut twice = tiff.clone();
        twice[4..8].copy_from_slice(&(tiff.len() as u32).to_le_bytes());
        twice.extend((entries + 1).to_le_bytes());
        let old = &tiff[directory + 2..][..entries as usize * 12 + 4];
        let width = old.chunks(12).position(|e| e[..2] == [0, 1]).unwrap() * 12;
        twice.extend(&old[..width + 12]);
        twice.extend(&old[width..width + 8]);
        twice.extend([1, 0, 0, 0]);
        twice.extend(&old[width + 12..]);
        for (name, bytes) in [
            ("JPEG", jpeg.clone()),
            ("JPEG with a fill byte", before_frame(b"\xff")),
            ("JPEG with a marker alone", before_frame(b"\xff\x01")),
            ("PNG", small.save_to_png_bytes().to_vec()),
            ("TIFF", tiff),
            ("TIFF with two widths", twice),
        ] {
            let Stated(w, h, _) = stated(&bytes).unwrap();
            assert_eq!((w, h), (5, 3), "{name}");
            let decoded = texture(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((decoded.width(), decoded.height()), (5, 3), "{name}");
        }
    }

    #[test]
    fn a_pnm_tells_its_size_past_its_comments() {
        let size = |bytes: &[u8]| stated(bytes).map(|Stated(w, h, _)| (w, h));
        assert_eq!(size(b"P6 5 3 255\n"), Some((5, 3)));
        assert_eq!(
            size(b"P6\n#\n17000 17000\n1 1\n255\n"),
            Some((17_000, 17_000))
        );
        assert_eq!(size(b"P4\n# 1 1\n# 2 2\n 5 # w\n 3\n"), Some((5, 3)));
        assert_eq!(size(b"P7\nWIDTH 5\nHEIGHT 3\n"), None);
        assert_eq!(size(b"P5 5"), None);
        assert_eq!(size(b"P5 99999999999 1"), None);
    }

    #[test]
    fn an_svg_or_no_image_is_checked_too() {
        let svg = |side: u32| {
            let side = format!("width=\"{side}\" height=\"{side}\"");
            format!("<svg xmlns=\"http://www.w3.org/2000/svg\" {side}/>")
        };
        assert!(check(svg(16).as_bytes()).is_ok());
        assert!(check(svg(17_000).as_bytes()).is_err());
        assert!(texture(b"not an image").is_err());
    }
}
