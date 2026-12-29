//! Image header inspection (`imagesize`), which [`super::Natural::of`],
//! [`crate::picker::image_size`], and [`crate::picker::sniff`] read without
//! decoding pixels. Native targets link `imagesize` directly; with the
//! `imagesize-gate` feature (used by `nsh-platform-web`), the runtime gets
//! the reader from a gate ([`set_reader`]) so apps that neither show images
//! nor read picked or dropped files leave `imagesize` out of their main
//! Wasm module.

use std::cell::Cell;

/// Reads an image's `(width, height)` in pixels from its encoded header
/// ([`read_size`]).
pub type ReadSize = fn(&[u8]) -> Option<(u32, u32)>;

/// Reads the MIME type of an image from its encoded header ([`sniff`]).
pub type Sniff = fn(&[u8]) -> Option<&'static str>;

/// The reader a runtime starts with: linked on every target unless
/// `imagesize-gate` leaves it to a gate. Under `cfg(test)`, unit tests keep
/// the linked default so `cargo test -p nsh-core --features imagesize-gate`
/// exercises existing image/picker tests while `header::tests` verifies the
/// uninstalled (`None`) state explicitly.
#[cfg(not(all(feature = "imagesize-gate", not(test))))]
const LINKED_SIZE: Option<ReadSize> = Some(read_size);
#[cfg(all(feature = "imagesize-gate", not(test)))]
const LINKED_SIZE: Option<ReadSize> = None;

#[cfg(not(all(feature = "imagesize-gate", not(test))))]
const LINKED_SNIFF: Option<Sniff> = Some(sniff);
#[cfg(all(feature = "imagesize-gate", not(test)))]
const LINKED_SNIFF: Option<Sniff> = None;

crate::pooled_thread_local! {
    /// The image size reader this runtime has ([`LINKED_SIZE`], or what
    /// [`set_reader`] set).
    static SIZE_READER: Cell<Option<ReadSize>> = const { Cell::new(LINKED_SIZE) };
    /// The image MIME sniffer this runtime has ([`LINKED_SNIFF`], or what
    /// [`set_reader`] set).
    static SNIFF_READER: Cell<Option<Sniff>> = const { Cell::new(LINKED_SNIFF) };
}

/// Sets the image header readers for this runtime: `nsh-platform-web`'s
/// `nsh_feature_imagesize` gate calls this so `imagesize` is linked only
/// when an app uses images, pickers, or file drop.
pub fn set_reader(size: ReadSize, sniff: Sniff) {
    SIZE_READER.with(|r| r.set(Some(size)));
    SNIFF_READER.with(|r| r.set(Some(sniff)));
}

/// Reads an image's `(width, height)` in pixels from its header using
/// `imagesize`. Passed to [`set_reader`] by the web gate.
pub fn read_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(b"BM") {
        return bmp_size(bytes);
    }
    let size = imagesize::blob_size(bytes).ok()?;
    Some((
        u32::try_from(size.width).ok()?,
        u32::try_from(size.height).ok()?,
    ))
}

/// A BMP's size: `imagesize` reads the height of one stored from the top
/// down (negative) as billions, and the 16-bit sides of an OS/2 one as one
/// number.
fn bmp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let at = |i: usize| Some(i32::from_le_bytes(*bytes.get(i..)?.first_chunk()?));
    let half = |i: usize| Some(u16::from_le_bytes(*bytes.get(i..)?.first_chunk()?).into());
    if at(14)? == 12 {
        return Some((half(18)?, half(20)?));
    }
    Some((at(18)?.unsigned_abs(), at(22)?.unsigned_abs()))
}

/// Sniffs the MIME type of an image from its header using `imagesize`.
/// Passed to [`set_reader`] by the web gate.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    use imagesize::{Compression, ImageType};
    /// The brands of an image whose codec `imagesize` does not tell: those
    /// of any codec, then AVC's, VVC's and EVC's.
    const IMAGE_BRANDS: [&[u8]; 12] = [
        b"mif1", b"msf1", b"mif2", b"miaf", b"avci", b"avcs", b"vvic", b"vvis", b"evbi", b"evbs",
        b"evmi", b"evms",
    ];
    Some(match imagesize::image_type(bytes).ok()? {
        ImageType::Jpeg => "image/jpeg",
        ImageType::Png => "image/png",
        ImageType::Gif => "image/gif",
        ImageType::Webp => "image/webp",
        ImageType::Heif(Compression::Av1) => "image/avif",
        // `imagesize` takes every ISO media file for an image: a movie too.
        ImageType::Heif(Compression::Unknown)
            if !bytes.get(8..12).is_some_and(|b| IMAGE_BRANDS.contains(&b)) =>
        {
            return None;
        }
        ImageType::Heif(_) => "image/heic",
        ImageType::Tiff => "image/tiff",
        ImageType::Bmp => "image/bmp",
        _ => return None,
    })
}

/// Calls the installed size reader, if any.
pub(crate) fn blob_size(bytes: &[u8]) -> Option<(u32, u32)> {
    SIZE_READER.with(Cell::get)?(bytes)
}

/// Whether the EXIF of a JPEG, PNG or WebP turns it a quarter (orientations 5
/// to 8). Payloads are skipped by length, up to the image data.
pub(crate) fn sideways(bytes: &[u8]) -> bool {
    let exif = match bytes {
        [0xff, 0xd8, ..] => jpeg_exif(bytes),
        [0x89, b'P', b'N', b'G', ..] => png_exif(bytes),
        [b'R', b'I', b'F', b'F', ..] => webp_exif(bytes),
        _ => None,
    };
    matches!(exif.and_then(orientation), Some(5..=8))
}

fn jpeg_exif(bytes: &[u8]) -> Option<&[u8]> {
    let mut at = 2;
    loop {
        // Any bytes before a marker, which starts with any number of FF.
        at += bytes.get(at..)?.iter().position(|&b| b == 0xff)?;
        at += bytes.get(at..)?.iter().position(|&b| b != 0xff)?;
        let marker = bytes[at];
        at += 1;
        match marker {
            0 | 1 | 0xd0..=0xd8 => continue,
            // The frame, the scan or the end: EXIF comes before.
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf | 0xd9 | 0xda => return None,
            _ => {}
        }
        let len = u16::from_be_bytes(*bytes.get(at..)?.first_chunk()?).max(2) as usize;
        if marker == 0xe1
            && let Some(exif) = bytes.get(at + 2..at + len)?.strip_prefix(b"Exif\0\0")
        {
            return Some(exif);
        }
        at += len;
    }
}

fn png_exif(bytes: &[u8]) -> Option<&[u8]> {
    let mut chunks = bytes.get(33..)?; // The signature and IHDR.
    loop {
        let len = u32::from_be_bytes(*chunks.first_chunk()?) as usize;
        let data = chunks.get(8..)?;
        match &chunks[4..8] {
            b"eXIf" => return data.get(..len),
            b"IDAT" | b"IEND" => return None,
            _ => chunks = data.get(len..)?.get(4..)?, // CRC
        }
    }
}

/// Only an extended WebP says it has EXIF. Odd chunks are padded.
fn webp_exif(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.get(8..16)? != b"WEBPVP8X" || bytes.get(20)? & 8 == 0 {
        return None;
    }
    let mut chunks = &bytes[12..];
    loop {
        let len = u32::from_le_bytes(*chunks.get(4..)?.first_chunk()?) as usize;
        let data = &chunks[8..];
        if &chunks[..4] == b"EXIF" {
            let exif = data.get(..len)?;
            return Some(exif.strip_prefix(b"Exif\0\0").unwrap_or(exif));
        }
        chunks = data.get(len..)?.get(len % 2..)?;
    }
}

/// The orientation tag (0x0112) of the first directory of `exif`, a TIFF.
fn orientation(exif: &[u8]) -> Option<u16> {
    let little = match exif.get(..4)? {
        b"II\x2a\0" => true,
        b"MM\0\x2a" => false,
        _ => return None,
    };
    let half = |at: usize| {
        let b = *exif.get(at..)?.first_chunk()?;
        Some(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let first = *exif.get(4..)?.first_chunk()?;
    let first = if little {
        u32::from_le_bytes(first)
    } else {
        u32::from_be_bytes(first)
    };
    let entries = (first as usize).checked_add(2)?;
    (0..half(first as usize)? as usize)
        .map(|i| entries + i * 12)
        .take_while(|&at| at < exif.len())
        .find(|&at| half(at) == Some(0x0112))
        .and_then(|at| half(at + 8))
}

/// Calls the installed MIME sniffer, if any.
pub(crate) fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    SNIFF_READER.with(Cell::get)?(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Reset;

    impl Drop for Reset {
        fn drop(&mut self) {
            SIZE_READER.with(|r| r.set(LINKED_SIZE));
            SNIFF_READER.with(|r| r.set(LINKED_SNIFF));
        }
    }

    // Minimal valid 2x3 PNG header (magic + IHDR).
    const PNG_2X3: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0,
        0, 2, 0, 0, 0, 3, 8, 6, 0, 0, 0,
    ];

    #[test]
    fn a_bmp_tells_its_size_in_every_layout() {
        let bmp = |header: u32, sides: &[u8]| {
            let mut bytes = b"BM\0\0\0\0\0\0\0\0\x36\0\0\0".to_vec();
            bytes.extend(header.to_le_bytes());
            bytes.extend(sides);
            bytes.extend([1, 0, 24, 0]);
            bytes
        };
        let sides = |w: i32, h: i32| [w.to_le_bytes(), h.to_le_bytes()].concat();
        assert_eq!(read_size(&bmp(40, &sides(800, 600))), Some((800, 600)));
        // Rows from the top down, and an OS/2 file's 16-bit sides.
        assert_eq!(read_size(&bmp(40, &sides(800, -600))), Some((800, 600)));
        assert_eq!(read_size(&bmp(12, &[32, 3, 88, 2])), Some((800, 600)));
        assert_eq!(read_size(b"BM"), None);
    }

    #[test]
    fn gate_slot_returns_none_until_installed_then_reads_headers() {
        let _reset = Reset;
        SIZE_READER.with(|r| r.set(None));
        SNIFF_READER.with(|r| r.set(None));
        assert_eq!(blob_size(PNG_2X3), None);
        assert_eq!(image_mime(PNG_2X3), None);

        set_reader(read_size, sniff);
        assert_eq!(blob_size(PNG_2X3), Some((2, 3)));
        assert_eq!(image_mime(PNG_2X3), Some("image/png"));
        assert_eq!(blob_size(b"not an image"), None);
        assert_eq!(image_mime(b"not an image"), None);
    }

    #[test]
    fn a_movie_is_no_image() {
        let file = |brand: &[u8; 4]| {
            let mut bytes = b"\0\0\0\x18ftyp".to_vec();
            bytes.extend(brand);
            bytes.extend(b"\0\0\0\0isommp42");
            bytes
        };
        for movie in [b"qt  ", b"mp42", b"isom", b"M4V ", b"3gp5"] {
            assert_eq!(sniff(&file(movie)), None);
        }
        assert_eq!(sniff(&file(b"heic")), Some("image/heic"));
        // Images whose codec `imagesize` does not tell.
        for image in [b"mif1", b"avci", b"vvic", b"evbi"] {
            assert_eq!(sniff(&file(image)), Some("image/heic"));
        }
        assert_eq!(sniff(&file(b"avif")), Some("image/avif"));
    }
}
