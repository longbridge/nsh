//! An image's own size, read from its encoded bytes' header: of every
//! target, as layout sizes an unsized `data:` or blob image by it.

use crate::geometry::{Points, Size, size};

/// An image's own size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Natural {
    /// A bitmap's pixels.
    Pixels(u32, u32),
    /// An SVG's intrinsic size in points.
    Vector(Size<Points>),
}

impl Natural {
    /// Its size in points: a bitmap's pixels over its file name's
    /// `density` (one that is no valid file-name density means 1x, as it
    /// does in the name).
    pub fn points(self, density: f32) -> Size<Points> {
        match self {
            Natural::Pixels(w, h) => {
                let density = if crate::image::valid_density(density) {
                    density
                } else {
                    1.0
                };
                size(Points(w as f32 / density), Points(h as f32 / density))
            }
            Natural::Vector(points) => points,
        }
    }

    /// The natural size of the encoded `bytes` as shown, from their header (an
    /// SVG: parsed), when it can be read without decoding them. A photo stored
    /// sideways (EXIF orientations 5 to 8) has its sides swapped.
    pub fn of(bytes: &[u8]) -> Option<Natural> {
        #[cfg(feature = "svg")]
        if crate::svg::sniff(bytes) {
            return crate::svg::size(bytes).ok().map(Natural::Vector);
        }
        let (width, height) = crate::image::header::blob_size(bytes)?;
        let side = |n: u32| (n > 0).then_some(n);
        let (width, height) = (side(width)?, side(height)?);
        Some(if crate::image::header::sideways(bytes) {
            Natural::Pixels(height, width)
        } else {
            Natural::Pixels(width, height)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_stored_sideways_has_the_size_it_is_shown_at() {
        let exif = |turn: u8| {
            let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
            exif.extend([turn, 0, 0, 0, 0, 0, 0, 0]);
            exif
        };
        // Headers of 4 × 2 pixels, with the EXIF before or after the PNG's data.
        let jpeg = |turn| {
            let mut bytes = b"\xff\xd8\xff\xe1\0\x22Exif\0\0".to_vec();
            bytes.extend(exif(turn));
            bytes.extend(b"\xff\xc0\0\x0b\x08\0\x02\0\x04\x01\x01\x11\0");
            bytes
        };
        let png = |turn, late: bool| {
            let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x04\0\0\0\x02".to_vec();
            bytes.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
            if late {
                bytes.extend(b"\0\0\0\0IDAT\0\0\0\0");
            }
            bytes.extend(b"\0\0\0\x1aeXIf");
            bytes.extend(exif(turn));
            bytes.extend([0; 4]);
            bytes
        };
        let webp = |turn| {
            let mut bytes = b"RIFF\x34\0\0\0WEBPVP8X\x0a\0\0\0\x08\0\0\0".to_vec();
            bytes.extend(b"\x03\0\0\x01\0\0EXIF\x1a\0\0\0");
            bytes.extend(exif(turn));
            bytes
        };
        let (stored, turned) = (Natural::Pixels(4, 2), Natural::Pixels(2, 4));
        for turn in 0..=9 {
            let shown = if (5..=8).contains(&turn) {
                turned
            } else {
                stored
            };
            for bytes in [jpeg(turn), png(turn, false), webp(turn)] {
                assert_eq!(Natural::of(&bytes), Some(shown), "{turn} {bytes:x?}");
                for end in 0..bytes.len() {
                    let _ = Natural::of(&bytes[..end]); // Cut short: no panic.
                }
            }
            assert_eq!(Natural::of(&png(turn, true)), Some(stored));
        }
    }

    #[test]
    fn an_invalid_density_argument_means_one_x() {
        for density in [0.0, -2.0, f32::NAN, f32::INFINITY, 1e-30] {
            assert_eq!(
                Natural::Pixels(100, 50).points(density),
                size(Points(100.0), Points(50.0)),
                "density {density}"
            );
        }
    }

    #[test]
    fn bitmap_points_are_finite_at_file_name_densities() {
        for suffix in [
            "0.5",
            "1.5",
            "2",
            "2.5",
            "3",
            "0",
            "inf",
            "1e40",
            "1e-45",
            "0.000000000000000000000000000001",
        ] {
            let density = crate::image::density(&format!("asset:/logo@{suffix}x.png"));
            let points = Natural::Pixels(u32::MAX, u32::MAX).points(density);
            assert!(
                points.width.0.is_finite() && points.height.0.is_finite(),
                "@{suffix}x at density {density}: {points:?}"
            );
        }
    }
}
