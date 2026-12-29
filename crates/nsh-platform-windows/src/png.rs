//! PNG files of screen pixels, compressed quickly: what `onPaste` and
//! `Clipboard.readImage` give of a screenshot, which the app waits for.
//!
//! WIC's encoder takes a 4K screenshot (33 MB of pixels) about 200 ms, on one
//! thread, with no setting for less. Here the rows are cut in parts that are
//! compressed at the same time at the lowest level, which finds almost as much
//! in such pictures. The parts of the one stream a PNG file holds end on whole
//! bytes (a sync flush, as `pigz` does), so they go one after another.

use std::{num::NonZero, thread};

use flate2::{Compress, Compression, Crc, FlushCompress, Status};

/// Pixels as the screen has them: 4 bytes each (blue, green, red, and one that
/// says nothing), rows of `width` with nothing in between.
#[derive(Clone, Copy)]
pub(crate) struct Pixels<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) width: usize,
    pub(crate) height: usize,
    /// The last row comes first.
    pub(crate) bottom_up: bool,
}

/// The least a part has, in bytes of pixels: a small picture is not worth
/// another thread.
const PART: usize = 2 << 20;
/// The most parts at once.
const PARTS: usize = 8;
/// Rows filtered before they are compressed.
const ROWS: usize = 16;

/// `pixels` as an opaque PNG file. `None` if there are none, not as many as
/// their size says, or no thread to compress them on.
pub(crate) fn encode(pixels: Pixels<'_>) -> Option<Vec<u8>> {
    let cores = thread::available_parallelism().map_or(1, NonZero::get);
    encode_in(
        pixels,
        (pixels.bytes.len() / PART).clamp(1, cores.min(PARTS)),
    )
}

fn encode_in(pixels: Pixels<'_>, parts: usize) -> Option<Vec<u8>> {
    let (width, height) = (pixels.width, pixels.height);
    let size = width.checked_mul(4)?.checked_mul(height)?;
    if size == 0 || pixels.bytes.len() < size {
        return None;
    }
    let part = height.div_ceil(parts.max(1));
    let starts = (0..height).step_by(part);
    let compress = move |from: usize| compress(pixels, from, (from + part).min(height));
    let parts: Vec<Part> = if part == height {
        vec![compress(0)?]
    } else {
        thread::scope(|scope| {
            let threads: Vec<_> = starts
                .map(|from| {
                    let name = thread::Builder::new().name("nsh-png".into());
                    name.spawn_scoped(scope, move || compress(from)).ok()
                })
                .collect();
            let done = threads.into_iter().map(|t| t?.join().ok()?);
            done.collect::<Option<_>>()
        })?
    };

    // The zlib stream: its header, the parts, and the checksum of them all.
    let mut stream = vec![0x78, 0x01];
    let mut sum = Adler::default();
    for part in &parts {
        stream.extend_from_slice(&part.stream);
        sum.append(part.sum, part.len);
    }
    stream.extend_from_slice(&sum.value().to_be_bytes());

    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&u32::try_from(width).ok()?.to_be_bytes());
    header.extend_from_slice(&u32::try_from(height).ok()?.to_be_bytes());
    // 8 bits, RGB, and the only compression, filters and order there are.
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut file = Vec::with_capacity(stream.len() + 57);
    file.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    for (name, data) in [
        (b"IHDR", &header),
        (b"IDAT", &stream),
        (b"IEND", &Vec::new()),
    ] {
        chunk(&mut file, name, data)?;
    }
    Some(file)
}

fn chunk(file: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) -> Option<()> {
    file.extend_from_slice(&u32::try_from(data.len()).ok()?.to_be_bytes());
    let from = file.len();
    file.extend_from_slice(name);
    file.extend_from_slice(data);
    let mut crc = Crc::new();
    crc.update(file.get(from..)?);
    file.extend_from_slice(&crc.sum().to_be_bytes());
    Some(())
}

/// Some rows, compressed.
struct Part {
    stream: Vec<u8>,
    /// Of what was compressed, `len` bytes.
    sum: Adler,
    len: usize,
}

/// The rows `from..to` of `pixels`, as the part of the stream they are.
fn compress(pixels: Pixels<'_>, from: usize, to: usize) -> Option<Part> {
    let line = pixels.width * 4;
    let row = |y: usize| {
        let y = if pixels.bottom_up {
            pixels.height - 1 - y
        } else {
            y
        };
        let row = pixels.bytes.get(y * line..(y + 1) * line)?;
        Some(row.as_chunks::<4>().0)
    };
    let mut deflate = Compress::new(Compression::fast(), false);
    let mut stream = Vec::with_capacity((to - from) * line / 16 + 1024);
    let (mut sum, mut len) = (Adler::default(), 0);
    let mut filtered = Vec::with_capacity(ROWS * (pixels.width * 3 + 1));
    for first in (from..to).step_by(ROWS) {
        let last = (first + ROWS).min(to);
        filtered.clear();
        for y in first..last {
            // Each row less the one above it (the filter "Up"), in RGB.
            filtered.push(2);
            let row_y = row(y)?;
            match y.checked_sub(1) {
                None => filtered.extend(row_y.iter().flat_map(|&[b, g, r, _]| [r, g, b])),
                Some(above) => {
                    filtered.extend(
                        row_y
                            .iter()
                            .zip(row(above)?)
                            .flat_map(|(p, up)| [2, 1, 0].map(|i: usize| p[i].wrapping_sub(up[i]))),
                    );
                }
            }
        }
        sum.update(&filtered);
        len += filtered.len();
        let flush = if last < to {
            FlushCompress::None
        } else if to < pixels.height {
            FlushCompress::Sync
        } else {
            FlushCompress::Finish
        };
        deflate_all(&mut deflate, &filtered, flush, &mut stream)?;
    }
    Some(Part { stream, sum, len })
}

/// Compresses all of `data` onto `out`, and ends it as `flush` says.
fn deflate_all(
    deflate: &mut Compress,
    data: &[u8],
    flush: FlushCompress,
    out: &mut Vec<u8>,
) -> Option<()> {
    let start = deflate.total_in();
    loop {
        let taken = usize::try_from(deflate.total_in() - start).ok()?;
        let status = deflate.compress_vec(data.get(taken..)?, out, flush).ok()?;
        let all = usize::try_from(deflate.total_in() - start).ok()? == data.len();
        // With room left, nothing waits to be written.
        let written = match flush {
            FlushCompress::Finish => status == Status::StreamEnd,
            _ => all && out.len() < out.capacity(),
        };
        if written {
            return Some(());
        }
        out.reserve(out.capacity().max(4096));
    }
}

/// The checksum of a zlib stream (Adler-32).
#[derive(Clone, Copy)]
struct Adler {
    a: u32,
    b: u32,
}

impl Default for Adler {
    fn default() -> Self {
        Self { a: 1, b: 0 }
    }
}

impl Adler {
    const MOD: u32 = 65521;

    fn update(&mut self, data: &[u8]) {
        // As many as the sums hold with no division in between.
        for data in data.chunks(5552) {
            for &byte in data {
                self.a += u32::from(byte);
                self.b += self.a;
            }
            self.a %= Self::MOD;
            self.b %= Self::MOD;
        }
    }

    /// That of what it is of and the `len` bytes `next` is of.
    fn append(&mut self, next: Adler, len: usize) {
        let modulus = u64::from(Self::MOD);
        let (a, len) = (u64::from(self.a), len as u64 % modulus);
        // `next` started at 1, not at `a`: `a - 1` more in each of its bytes.
        let b = u64::from(self.b) + u64::from(next.b) + (a + modulus - 1) * len;
        self.b = (b % modulus) as u32;
        self.a = (self.a + next.a + Self::MOD - 1) % Self::MOD;
    }

    fn value(self) -> u32 {
        (self.b << 16) | self.a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any number of parts, of pictures of any shape, read back as the pixels
    /// they were made of, either way up.
    #[test]
    fn parts_read_back_as_the_picture() {
        let mut seed = 0x9E37_79B9u32;
        for (width, height) in [(1, 1), (3, 2), (1, 100), (700, 1), (65, 33), (640, 211)] {
            let bytes: Vec<u8> = (0..width * height * 4)
                .map(|i| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    // Flat, and noise that does not compress.
                    if i / 4 % width < width / 2 {
                        7
                    } else {
                        seed as u8
                    }
                })
                .collect();
            for (parts, bottom_up) in [(1, true), (1, false), (2, true), (3, false), (8, true)] {
                let pixels = Pixels {
                    bytes: &bytes,
                    width,
                    height,
                    bottom_up,
                };
                let file = encode_in(pixels, parts).expect("a file");
                let read = image::load_from_memory(&file).expect("a PNG file");
                assert_eq!(read.color(), image::ColorType::Rgb8);
                let read = read.into_rgb8();
                assert_eq!(read.dimensions(), (width as u32, height as u32));
                for (x, y, pixel) in read.enumerate_pixels() {
                    let y = y as usize;
                    let y = if bottom_up { height - 1 - y } else { y };
                    let at = (y * width + x as usize) * 4;
                    let [b, g, r] = [bytes[at], bytes[at + 1], bytes[at + 2]];
                    assert_eq!(
                        pixel.0,
                        [r, g, b],
                        "{width}x{height} in {parts} at {x}, {y}"
                    );
                }
            }
        }
    }

    #[test]
    fn pixels_that_are_not_there_make_no_file() {
        let of = |bytes, width, height| {
            encode(Pixels {
                bytes,
                width,
                height,
                bottom_up: true,
            })
        };
        assert!(of(&[0; 16], 2, 2).is_some());
        assert!(of(&[0; 15], 2, 2).is_none());
        assert!(of(&[], 0, 0).is_none());
        assert!(of(&[0; 16], usize::MAX, 2).is_none());
    }
}
