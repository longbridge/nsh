//! The cursors Windows has none of. For `vertical-text` the I-beam of the
//! user's scheme is turned a quarter turn. Turning theirs, rather than
//! shipping an image, keeps the color they chose. For `zoom-in` and
//! `zoom-out` a magnifier is drawn, for `grab` and `grabbing` a hand, and
//! for `cell` a thick plus. The system sizes its own cursors for each
//! display and for the pointer size of the accessibility settings but
//! shows an app's as it was made, so each is made at that size. Made on
//! first use, then kept for the thread.

use std::{cell::RefCell, ffi::c_void};

use windows::{
    Win32::{
        Foundation::HANDLE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC,
            CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetObjectW,
            HBITMAP, HGDIOBJ,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
        },
        UI::{
            HiDpi::GetSystemMetricsForDpi,
            WindowsAndMessaging::{
                CopyImage, CreateIconIndirect, DestroyCursor, GetIconInfo, HCURSOR, HICON,
                ICONINFO, IDC_IBEAM, IMAGE_CURSOR, LR_DEFAULTCOLOR, LR_LOADFROMFILE, LoadCursorW,
                LoadImageW, SM_CXCURSOR, SetCursor,
            },
        },
    },
    core::{PCWSTR, w},
};

/// A cursor made here.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Made {
    /// The I-beam on its side.
    VerticalText,
    /// A magnifier with a plus.
    ZoomIn,
    /// A magnifier with a minus.
    ZoomOut,
    /// An open hand.
    Grab,
    /// A closed hand.
    Grabbing,
    /// A thick plus for selecting cells.
    Cell,
}

/// What a cursor is made from.
#[derive(PartialEq)]
struct Source {
    /// The DPI of the window it is shown over.
    dpi: u32,
    /// The user's pointer size ([`base_size`]).
    base: u32,
    /// The user's I-beam ([`beam_file`]), which only vertical text is made
    /// from.
    file: Option<Vec<u16>>,
}

/// A cursor of a thread.
struct Kept {
    /// `None` when it could not be made. Not made again until it is out of
    /// date: the window asks on every mouse move.
    cursor: Option<HCURSOR>,
    from: Source,
    /// The image in the user's file may have changed since. The cursor is
    /// kept until the next one replaces it: one on show must not be destroyed.
    stale: bool,
}

thread_local! {
    /// By [`Made`].
    static KEPT: RefCell<[Option<Kept>; 6]> = const { RefCell::new([const { None }; 6]) };
}

/// Shows `made` at `dpi`. False when it could not be made.
pub(crate) fn set(made: Made, dpi: u32) -> bool {
    // Read each time, which takes microseconds: Windows sends no
    // `WM_SETTINGCHANGE` when the pointer goes back to its default size or
    // to a scheme that comes with Windows.
    let from = Source {
        dpi,
        base: base_size(),
        file: match made {
            Made::VerticalText => beam_file(),
            Made::ZoomIn | Made::ZoomOut | Made::Grab | Made::Grabbing | Made::Cell => None,
        },
    };
    KEPT.with_borrow_mut(|kept| {
        let last = &mut kept[made as usize];
        if let Some(kept) = last.as_ref().filter(|k| k.from == from && !k.stale) {
            if kept.cursor.is_some() {
                // SAFETY: a cursor of this thread's, destroyed only once replaced.
                unsafe { SetCursor(kept.cursor) };
            }
            return kept.cursor.is_some();
        }
        let cursor = make(made, &from);
        // SAFETY: as above. Without one the caller shows a system cursor
        // instead.
        unsafe { SetCursor(cursor) };
        let old = last.replace(Kept {
            cursor,
            from,
            stale: false,
        });
        if let Some(old) = old.and_then(|k| k.cursor) {
            // SAFETY: made by `make`, and no longer on show.
            let _ = unsafe { DestroyCursor(old) };
        }
        cursor.is_some()
    })
}

/// The user's cursors may have changed (`WM_SETTINGCHANGE`), in the same file
/// too: the next [`set`] of vertical text turns the I-beam again.
pub(crate) fn scheme_changed() {
    KEPT.with_borrow_mut(|kept| {
        if let Some(turned) = &mut kept[Made::VerticalText as usize] {
            turned.stale = true;
        }
    });
}

fn make(made: Made, from: &Source) -> Option<HCURSOR> {
    let side = shown_size(from.base, from.dpi);
    match made {
        Made::VerticalText => beam(from.file.as_deref(), side).and_then(|beam| {
            let turned = turned(beam);
            // SAFETY: made above, never shown.
            let _ = unsafe { DestroyCursor(beam) };
            turned
        }),
        Made::ZoomIn => create(&magnifier(side as usize, true)),
        Made::ZoomOut => create(&magnifier(side as usize, false)),
        Made::Grab => create(&hand(side as usize, false)),
        Made::Grabbing => create(&hand(side as usize, true)),
        Made::Cell => create(&cell(side as usize)),
    }
    .inspect_err(|e| log::warn!("the {made:?} cursor could not be made: {e}"))
    .ok()
}

/// A magnifier `side` pixels wide and high, with a plus or a minus in its
/// lens: black on white with a white edge, to show on any background. It
/// points with the middle of the lens.
fn magnifier(side: usize, plus: bool) -> Images {
    // In the units of a 32-pixel cursor.
    const CENTER: f32 = 11.5;
    const RADIUS: f32 = 6.5;
    const HANDLE: (f32, f32) = (17.0, 21.5);
    const EDGE: f32 = 1.0;

    draw(side, (CENTER, CENTER), |x, y| {
        let (dx, dy) = ((x - CENTER).abs(), (y - CENTER).abs());
        let lens = dx.hypot(dy) - RADIUS;
        // The handle runs down the diagonal: the nearest point of it.
        let along = ((x + y) / 2.0).clamp(HANDLE.0, HANDLE.1);
        let handle = (x - along).hypot(y - along) - 1.4;
        let bar = |along: f32, across: f32| (along - 3.0).max(across - 0.75);
        let mut sign = bar(dx, dy);
        if plus {
            sign = sign.min(bar(dy, dx));
        }
        (
            (lens.abs() - 0.75).min(handle).min(sign),
            (lens - 0.75).min(handle) - EDGE,
        )
    })
}

/// The fingers fold in over the palm. Both hands point with the same
/// spot on the palm so the wrist stays put when the hand closes.
fn hand(side: usize, closed: bool) -> Images {
    let tips = if closed {
        [(10.5, 10.5), (14.5, 9.5), (18.5, 10.5), (22.5, 11.5)]
    } else {
        [(7.5, 6.5), (13.5, 4.5), (19.5, 5.5), (25.5, 9.0)]
    };
    draw(side, (16.5, 17.5), |x, y| {
        // The distance to a finger with round ends, negative inside.
        let finger = |a: f32, b: f32, c: f32, d: f32, radius: f32| {
            let (dx, dy) = (c - a, d - b);
            let t = (((x - a) * dx + (y - b) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            (x - a - t * dx).hypot(y - b - t * dy) - radius
        };
        let mut fingers = f32::INFINITY;
        for (i, (a, b)) in tips.into_iter().enumerate() {
            let end = if closed { b + 3.0 } else { 15.5 };
            fingers = fingers.min(finger(a, b, 10.5 + 4.0 * i as f32, end, 2.0));
        }
        // Rounded palm and wrist.
        let dx = ((x - 16.5).abs() - 3.5).max(0.0);
        let mut palm = dx.hypot(((y - 17.5).abs() - 1.5).max(0.0)) - 4.5;
        let wrist = dx.hypot(((y - 22.5).abs() - 1.5).max(0.0)) - 1.5;
        let thumb = if closed {
            palm = palm.min(finger(8.3, 15.7, 11.2, 20.8, 2.2));
            finger(8.3, 15.7, 13.8, 14.7, 2.2)
        } else {
            finger(5.2, 15.2, 12.5, 21.3, 2.3)
        };
        let outline = palm.min(wrist).min(fingers).min(thumb);
        let mut ink = outline.abs();
        if closed {
            // The curled fingers show in front of the palm, the thumb
            // in front of the fingers, joined to the palm on the left.
            ink = ink
                .min(fingers.abs().max(-thumb))
                .min(thumb.abs().max(9.5 - x));
        }
        (ink - 0.7, outline - 1.45)
    })
}

/// A white plus outlined in black, with a white rim on dark backgrounds.
fn cell(side: usize) -> Images {
    draw(side, (16.0, 16.0), |x, y| {
        let (dx, dy) = ((x - 16.0).abs(), (y - 16.0).abs());
        // The longer distance runs along the arm, the shorter across it.
        let edge = (dx.max(dy) - 9.0).max(dx.min(dy) - 3.0);
        (edge.abs() - 1.0, edge - 2.0)
    })
}

/// In the units of a 32-pixel cursor, `shape` gives the signed distances
/// to the black ink and to the outer edge of the white backing.
fn draw(side: usize, hot: (f32, f32), shape: impl Fn(f32, f32) -> (f32, f32)) -> Images {
    let scale = side as f32 / 32.0;
    // How much of a pixel a shape covers whose edge is `distance` away.
    let cover = |distance: f32| (0.5 - distance * scale).clamp(0.0, 1.0);
    let color = (0..side * side)
        .map(|i| {
            let x = ((i % side) as f32 + 0.5) / scale;
            let y = ((i / side) as f32 + 0.5) / scale;
            let (ink, edge) = shape(x, y);
            let ink = cover(ink);
            let alpha = cover(edge);
            let gray = (255.0 * (1.0 - ink)).round() as u32;
            ((255.0 * alpha).round() as u32) << 24 | gray << 16 | gray << 8 | gray
        })
        .collect::<Vec<u32>>();
    Images {
        width: side,
        height: side,
        // Where the alpha is not used, what is mostly covered is drawn.
        mask: color
            .iter()
            .map(|c| if c >> 24 >= 128 { 0 } else { 0x00FF_FFFF })
            .collect(),
        color: Some(color),
        hot_spot: ((hot.0 * scale) as usize, (hot.1 * scale) as usize),
    }
}

/// The user's I-beam as the system shows it `side` pixels wide and high. The
/// caller owns it.
///
/// `LoadCursorW` answers with the 32-pixel image only, and `CopyImage`
/// stretches that one, while the system shows the other images it has. So
/// they are loaded from where the system has them: `file`, the null-terminated
/// path of the user's own, else user32.
fn beam(file: Option<&[u16]>, side: i32) -> windows::core::Result<HCURSOR> {
    /// The I-beam's images in user32, which has no name for them. Without
    /// them the 32-pixel image is stretched.
    const IBEAM_IMAGES: PCWSTR = PCWSTR(101 as *const u16);

    // SAFETY: a valid path or a resource of a module that stays loaded.
    let loaded = unsafe {
        match file {
            Some(path) => LoadImageW(
                None,
                PCWSTR(path.as_ptr()),
                IMAGE_CURSOR,
                side,
                side,
                LR_LOADFROMFILE,
            ),
            None => GetModuleHandleW(w!("user32.dll")).and_then(|user32| {
                LoadImageW(
                    Some(user32.into()),
                    IBEAM_IMAGES,
                    IMAGE_CURSOR,
                    side,
                    side,
                    LR_DEFAULTCOLOR,
                )
            }),
        }
    };
    let image = loaded.or_else(|_| {
        // SAFETY: a shared system cursor, only read.
        unsafe {
            let shared = LoadCursorW(None, IDC_IBEAM)?;
            CopyImage(HANDLE(shared.0), IMAGE_CURSOR, side, side, LR_DEFAULTCOLOR)
        }
    })?;
    Ok(HCURSOR(image.0))
}

/// The null-terminated path of the I-beam in the user's scheme or pointer
/// settings, `None` for the system's.
fn beam_file() -> Option<Vec<u16>> {
    let mut path = [0u16; 1024];
    let mut bytes = size_of_val(&path) as u32;
    // SAFETY: valid strings; the output holds the `bytes` given.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Cursors"),
            w!("IBeam"),
            RRF_RT_REG_SZ,
            None,
            Some(path.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    (read.is_ok() && path[0] != 0).then(|| path[..bytes as usize / 2].to_vec())
}

/// The side of the system's cursors at 100 %, in pixels: 32, or the size
/// chosen in the accessibility settings, which no documented call reports
/// (`SM_CXCURSOR` stays the same).
fn base_size() -> u32 {
    let mut size = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: valid strings; the output holds the `bytes` given.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Cursors"),
            w!("CursorBaseSize"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut size).cast()),
            Some(&mut bytes),
        )
    };
    // The settings offer 32 to 256.
    if read.is_ok() {
        size.clamp(32, 256)
    } else {
        32
    }
}

/// The side in pixels at which the system shows a cursor of `base` at `dpi`.
/// It grows in steps, not with the DPI: 32 pixels at 125 %, 64 at 250 %.
fn shown_size(base: u32, dpi: u32) -> i32 {
    // SAFETY: plain call.
    let side = unsafe { GetSystemMetricsForDpi(SM_CXCURSOR, dpi) };
    side * base as i32 / 32
}

/// A bitmap of ours, deleted with it.
struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: a bitmap this module owns, selected into no DC.
        let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
    }
}

/// The images of a cursor: `0x00RRGGBB` or BGRA pixels, from the top.
struct Images {
    width: usize,
    height: usize,
    /// What is kept of the screen (AND). Without `color`, the pixels that
    /// are drawn or inverted (XOR) follow below it.
    mask: Vec<u32>,
    color: Option<Vec<u32>>,
    hot_spot: (usize, usize),
}

/// `cursor` turned a quarter turn clockwise. The caller owns it.
fn turned(cursor: HCURSOR) -> windows::core::Result<HCURSOR> {
    let from = read(cursor)?;
    let turn = |pixels: &[u32]| quarter_turn(pixels, from.width, from.height);
    create(&Images {
        width: from.height,
        height: from.width,
        mask: from
            .mask
            .chunks_exact(from.width * from.height)
            .flat_map(turn)
            .collect(),
        color: from.color.as_deref().map(turn),
        hot_spot: (
            (from.height - 1).saturating_sub(from.hot_spot.1),
            from.hot_spot.0,
        ),
    })
}

/// `pixels` (`width` by `height`, by rows) turned clockwise.
fn quarter_turn(pixels: &[u32], width: usize, height: usize) -> Vec<u32> {
    (0..width)
        .flat_map(|x| (0..height).rev().map(move |y| pixels[y * width + x]))
        .collect()
}

fn read(cursor: HCURSOR) -> windows::core::Result<Images> {
    let mut info = ICONINFO::default();
    // SAFETY: a live cursor; the bitmaps it answers with are ours.
    unsafe { GetIconInfo(HICON(cursor.0), &mut info) }?;
    let mask = Bitmap(info.hbmMask);
    let color = (!info.hbmColor.is_invalid()).then(|| Bitmap(info.hbmColor));
    let (width, rows, mask) = pixels(&mask)?;
    let (height, color) = match &color {
        Some(color) => (rows, Some(pixels(color)?.2)),
        None => (rows / 2, None),
    };
    Ok(Images {
        width,
        height,
        mask,
        color,
        hot_spot: (info.xHotspot as usize, info.yHotspot as usize),
    })
}

/// A 32-bit bitmap's format, its rows from the top.
fn format(width: usize, height: usize) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The width, height and pixels of `bitmap`.
fn pixels(bitmap: &Bitmap) -> windows::core::Result<(usize, usize, Vec<u32>)> {
    let mut size = BITMAP::default();
    // SAFETY: a live bitmap; the output has the size given.
    let read = unsafe {
        GetObjectW(
            HGDIOBJ(bitmap.0.0),
            size_of::<BITMAP>() as i32,
            Some((&raw mut size).cast()),
        )
    };
    if read == 0 || size.bmWidth <= 0 || size.bmHeight <= 0 {
        return Err(windows::core::Error::from_thread());
    }
    let (width, height) = (size.bmWidth as usize, size.bmHeight as usize);
    let mut pixels = vec![0u32; width * height];
    // SAFETY: `pixels` holds the rows `format` describes; the DC is
    // released here.
    let rows = unsafe {
        let dc = CreateCompatibleDC(None);
        let rows = GetDIBits(
            dc,
            bitmap.0,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut format(width, height),
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(dc);
        rows
    };
    if rows as usize != height {
        return Err(windows::core::Error::from_thread());
    }
    Ok((width, height, pixels))
}

fn create(images: &Images) -> windows::core::Result<HCURSOR> {
    let mask = {
        // One bit a pixel, each row filling whole 16-bit words.
        let stride = images.width.div_ceil(16) * 2;
        let rows = images.mask.len() / images.width;
        let mut bits = vec![0u8; stride * rows];
        for (i, pixel) in images.mask.iter().enumerate() {
            if pixel & 0x00FF_FFFF != 0 {
                let (x, y) = (i % images.width, i / images.width);
                bits[y * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
        // SAFETY: `bits` has `rows` rows of the stride GDI expects.
        Bitmap(unsafe {
            CreateBitmap(
                images.width as i32,
                rows as i32,
                1,
                1,
                Some(bits.as_ptr().cast()),
            )
        })
    };
    let color = match &images.color {
        Some(pixels) => {
            let mut bits: *mut c_void = std::ptr::null_mut();
            // SAFETY: the section has the `width * height` pixels `pixels`
            // does, and nothing else uses it yet.
            unsafe {
                let bitmap = Bitmap(CreateDIBSection(
                    None,
                    &format(images.width, images.height),
                    DIB_RGB_COLORS,
                    &mut bits,
                    None,
                    0,
                )?);
                bits.cast::<u32>()
                    .copy_from_nonoverlapping(pixels.as_ptr(), pixels.len());
                Some(bitmap)
            }
        }
        None => None,
    };
    // SAFETY: live bitmaps, which the cursor copies.
    let icon = unsafe {
        CreateIconIndirect(&ICONINFO {
            fIcon: false.into(),
            xHotspot: images.hot_spot.0 as u32,
            yHotspot: images.hot_spot.1 as u32,
            hbmMask: mask.0,
            hbmColor: color.as_ref().map(|b| b.0).unwrap_or_default(),
        })
    }?;
    Ok(HCURSOR(icon.0))
}

#[cfg(test)]
mod tests {
    use windows::Win32::{
        Graphics::Gdi::{GdiFlush, SelectObject},
        UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, GetCursor},
    };

    use super::*;

    /// Asserts that `to` shows `from` turned clockwise, hot spot included.
    fn assert_turned(from: &Images, to: &Images) {
        assert_eq!((to.width, to.height), (from.height, from.width));
        assert_eq!(to.mask.len(), from.mask.len());
        assert_eq!(to.color.is_some(), from.color.is_some());
        let area = from.width * from.height;
        for y in 0..from.height {
            for x in 0..from.width {
                let old = y * from.width + x;
                let new = x * to.width + (to.width - 1 - y);
                for half in (0..from.mask.len()).step_by(area) {
                    assert_eq!(to.mask[half + new], from.mask[half + old], "mask {x}, {y}");
                }
                if let (Some(to), Some(from)) = (&to.color, &from.color) {
                    assert_eq!(to[new], from[old], "color {x}, {y}");
                }
            }
        }
        assert_eq!(
            to.hot_spot,
            (from.height - 1 - from.hot_spot.1, from.hot_spot.0)
        );
    }

    #[test]
    fn turns_clockwise() {
        // 1 2 3      4 1
        // 4 5 6  to  5 2
        //            6 3
        assert_eq!(quarter_turn(&[1, 2, 3, 4, 5, 6], 3, 2), [4, 1, 5, 2, 6, 3]);
    }

    #[test]
    fn vertical_text_is_the_system_beam_turned() {
        for side in [32, 48, 64, 72, 128] {
            let beam = beam(beam_file().as_deref(), side).unwrap();
            let cursor = turned(beam).unwrap();
            let images = read(cursor).unwrap();
            assert_turned(&read(beam).unwrap(), &images);
            assert_eq!(
                (images.width, images.height),
                (side as usize, side as usize)
            );
            for cursor in [beam, cursor] {
                // SAFETY: cursors made here, not on show.
                unsafe { DestroyCursor(cursor) }.unwrap();
            }
        }
    }

    #[test]
    fn sizes_follow_the_display_and_the_settings() {
        // What Windows 11 showed for its own I-beam.
        let sizes = [96, 120, 144, 168, 192, 240, 288].map(|dpi| shown_size(32, dpi));
        assert_eq!(sizes, [32, 32, 48, 48, 64, 64, 96]);
        assert_eq!(shown_size(48, 144), 72);
        assert_eq!(shown_size(64, 96), 64);
        assert_eq!(shown_size(64, 192), 128);
    }

    #[test]
    fn colored_beams_keep_their_colors() {
        // An accessibility scheme's cursors are colored, with alpha.
        let size = 32;
        let at = |x: usize, y: usize| (14..17).contains(&x) && (4..25).contains(&y);
        let points = || (0..size * size).map(|i| (i % size, i / size));
        let from = create(&Images {
            width: size,
            height: size,
            mask: points()
                .map(|(x, y)| if at(x, y) { 0 } else { 0x00FF_FFFF })
                .collect(),
            color: Some(
                points()
                    .map(|(x, y)| if at(x, y) { 0xFFFF_0000 | y as u32 } else { 0 })
                    .collect(),
            ),
            hot_spot: (15, 9),
        })
        .unwrap();
        let to = turned(from).unwrap();
        let images = read(to).unwrap();
        assert_turned(&read(from).unwrap(), &images);
        assert_eq!(images.hot_spot, (22, 15));
        assert_eq!(images.color.unwrap()[15 * size + (31 - 9)], 0xFFFF_0009);
        for cursor in [from, to] {
            // SAFETY: cursors made here, not on show.
            unsafe { DestroyCursor(cursor) }.unwrap();
        }
    }

    #[test]
    fn made_once_for_a_display_until_the_settings_change() {
        // SAFETY: reads this thread's cursor.
        let shown = || unsafe { GetCursor() };
        let width = |cursor| read(cursor).unwrap().width as i32;
        // SAFETY: a handle of this thread's, only queried.
        let gone = |cursor: HCURSOR| unsafe {
            GetIconInfo(HICON(cursor.0), &mut ICONINFO::default()).is_err()
        };
        assert!(set(Made::VerticalText, 96));
        let first = shown();
        assert!(set(Made::VerticalText, 96));
        assert_eq!(shown(), first);
        assert_eq!(width(first), shown_size(base_size(), 96));

        // Onto a display at 200 %.
        assert!(set(Made::VerticalText, 192));
        let second = shown();
        assert_eq!(width(second), shown_size(base_size(), 192));
        assert!(gone(first), "the replaced cursor leaked");

        scheme_changed();
        assert_eq!(shown(), second, "the one on show stays until replaced");
        assert!(set(Made::VerticalText, 192));
        assert!(KEPT.with_borrow(|k| {
            k[Made::VerticalText as usize]
                .as_ref()
                .is_some_and(|k| !k.stale && k.cursor == Some(shown()))
        }));
        assert!(gone(second), "the replaced cursor leaked");

        // Another size or scheme, which Windows may not tell.
        KEPT.with_borrow_mut(|k| k[Made::VerticalText as usize].as_mut().unwrap().from.base += 16);
        let third = shown();
        assert!(set(Made::VerticalText, 192));
        assert!(gone(third), "kept for the old size");
    }

    /// What `cursor` looks like over a plain `gray`.
    fn drawn(cursor: HCURSOR, side: usize, gray: u32) -> Vec<u32> {
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: the section has `side * side` pixels, read before it goes.
        unsafe {
            let bitmap = Bitmap(
                CreateDIBSection(
                    None,
                    &format(side, side),
                    DIB_RGB_COLORS,
                    &mut bits,
                    None,
                    0,
                )
                .unwrap(),
            );
            let bits = std::slice::from_raw_parts_mut(bits.cast::<u32>(), side * side);
            bits.fill(gray * 0x01_0101);
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, HGDIOBJ(bitmap.0.0));
            DrawIconEx(
                dc,
                0,
                0,
                HICON(cursor.0),
                side as i32,
                side as i32,
                0,
                None,
                DI_NORMAL,
            )
            .unwrap();
            let _ = GdiFlush();
            let pixels = bits.iter().map(|p| p & 0x00FF_FFFF).collect();
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            pixels
        }
    }

    #[test]
    fn magnifiers_show_on_any_background() {
        for side in [32usize, 48, 64, 96, 128] {
            for plus in [true, false] {
                let cursor = create(&magnifier(side, plus)).unwrap();
                let images = read(cursor).unwrap();
                assert_eq!((images.width, images.height), (side, side));
                let hot = side * 23 / 64;
                assert_eq!(images.hot_spot, (hot, hot));
                for gray in [0u32, 0x80, 0xFF] {
                    let shown = drawn(cursor, side, gray);
                    // In the units of a 32-pixel cursor.
                    let at = |x: f32, y: f32| {
                        let at = |v: f32| (v * side as f32 / 32.0) as usize;
                        shown[at(y) * side + at(x)] & 0xFF
                    };
                    assert_eq!(at(1.0, 1.0), gray, "the corner is clear");
                    assert_eq!(at(28.0, 28.0), gray, "the corner is clear");
                    assert!(at(9.6, 11.5) < 0x40, "the bar across");
                    let up = at(11.5, 9.6);
                    assert!(if plus { up < 0x40 } else { up > 0xC0 }, "the bar up: {up}");
                    assert!(at(8.6, 8.6) > 0xC0, "the lens is white");
                    assert!(at(19.0, 19.0) < 0x40, "the handle");
                    assert!(at(11.5, 3.9) > 0xA0, "the edge");
                }
                // SAFETY: a cursor made here, not on show.
                unsafe { DestroyCursor(cursor) }.unwrap();
            }
        }
    }

    #[test]
    fn grab_hands_close_around_the_same_hot_spot() {
        for side in [32usize, 48, 64, 96, 128] {
            for closed in [false, true] {
                let cursor = create(&hand(side, closed)).unwrap();
                let images = read(cursor).unwrap();
                assert_eq!((images.width, images.height), (side, side));
                assert_eq!(images.hot_spot, (side * 33 / 64, side * 35 / 64));
                for gray in [0u32, 0x80, 0xFF] {
                    let shown = drawn(cursor, side, gray);
                    let at = |x: f32, y: f32| {
                        let at = |v: f32| (v * side as f32 / 32.0) as usize;
                        shown[at(y) * side + at(x)] & 0xFF
                    };
                    assert_eq!(at(1.0, 1.0), gray);
                    assert!(at(16.5, 17.5) > 0xC0, "inside the palm");
                    assert!(at(16.5, 25.5) < 0x40, "the wrist");
                    if closed {
                        assert_eq!(at(13.5, 4.5), gray, "fingers tucked in");
                        assert!(at(14.5, 7.5) < 0x40, "top of the fist");
                        assert!(at(12.5, 15.0) > 0xC0, "thumb over the fingers");
                    } else {
                        assert!(at(13.5, 2.5) < 0x40, "middle fingertip");
                        assert!(at(13.5, 4.5) > 0xC0, "inside the finger");
                        assert!(at(5.2, 15.2) > 0xC0, "outstretched thumb");
                    }
                }
                // SAFETY: a cursor made here, not on show.
                unsafe { DestroyCursor(cursor) }.unwrap();
            }
        }
    }

    #[test]
    fn cell_cursor_points_with_the_center_of_a_thick_plus() {
        for side in [32usize, 48, 64, 96, 128] {
            let cursor = create(&cell(side)).unwrap();
            let images = read(cursor).unwrap();
            assert_eq!((images.width, images.height), (side, side));
            assert_eq!(images.hot_spot, (side / 2, side / 2));
            for gray in [0u32, 0x80, 0xFF] {
                let shown = drawn(cursor, side, gray);
                let at = |x: f32, y: f32| {
                    let at = |v: f32| (v * side as f32 / 32.0) as usize;
                    shown[at(y) * side + at(x)] & 0xFF
                };
                assert_eq!(at(16.0, 16.0), 0xFF);
                assert_eq!(at(9.0, 9.0), gray, "between the arms");
                for dir in [-1.0, 1.0] {
                    let arm = 16.0 + dir * 6.0;
                    let end = 16.0 + dir * 9.0;
                    assert_eq!(at(arm, 17.0), 0xFF);
                    assert_eq!(at(17.0, arm), 0xFF);
                    assert_eq!(at(end, 16.0), 0, "horizontal outline");
                    assert_eq!(at(16.0, end), 0, "vertical outline");
                }
                assert_eq!(at(26.5, 16.0), 0xFF, "white rim");
            }
            // SAFETY: a cursor made here, not on show.
            unsafe { DestroyCursor(cursor) }.unwrap();
        }
    }

    #[test]
    fn each_cursor_is_kept_beside_the_others() {
        // SAFETY: reads this thread's cursor.
        let shown = |made| {
            assert!(set(made, 96));
            unsafe { GetCursor() }
        };
        let all = [
            Made::ZoomIn,
            Made::ZoomOut,
            Made::VerticalText,
            Made::Grab,
            Made::Grabbing,
            Made::Cell,
        ];
        let first = all.map(shown);
        for (i, cursor) in first.iter().enumerate() {
            assert!(!first[..i].contains(cursor));
        }
        assert_eq!(all.map(shown), first);
    }
}
