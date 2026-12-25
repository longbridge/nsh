//! `cursor: vertical-text`: Windows has no system cursor for vertical
//! text, so the I-beam in use is turned a quarter turn. Turning the user's
//! own, rather than shipping an image, keeps the color and scheme they
//! chose. The system sizes its own cursors for each display and for the
//! pointer size of the accessibility settings but shows an app's as it was
//! made, so it is made at that size. Made on first use, then kept for the
//! thread.

use std::{cell::Cell, ffi::c_void};

use windows::{
    Win32::{
        Foundation::HANDLE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC,
            CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetObjectW,
            HBITMAP, HGDIOBJ,
        },
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        UI::WindowsAndMessaging::{
            CopyImage, CreateIconIndirect, DestroyCursor, GetIconInfo, HCURSOR, HICON, ICONINFO,
            IDC_IBEAM, IMAGE_CURSOR, LR_COPYFROMRESOURCE, LoadCursorW, SetCursor,
        },
    },
    core::w,
};

/// The turned I-beam of a thread.
#[derive(Clone, Copy)]
struct Turned {
    /// `None` when it could not be made. Not made again until it is out of
    /// date: the window asks on every mouse move.
    cursor: Option<HCURSOR>,
    /// The DPI it was made for.
    dpi: u32,
    /// The user's cursors may have changed since. Kept until the next one
    /// replaces it: a cursor on show must not be destroyed.
    stale: bool,
}

thread_local! {
    static TURNED: Cell<Option<Turned>> = const { Cell::new(None) };
}

/// Shows the I-beam for vertical text at `dpi`. False when it could not be
/// made.
pub(crate) fn set_vertical_text(dpi: u32) -> bool {
    let last = TURNED.get();
    let kept = last.filter(|t| t.dpi == dpi && !t.stale);
    let cursor = match kept {
        Some(turned) => turned.cursor,
        None => make(dpi),
    };
    if cursor.is_some() || kept.is_none() {
        // SAFETY: a cursor of this thread's, destroyed only once replaced.
        // Without one the caller shows a system cursor instead.
        unsafe { SetCursor(cursor) };
    }
    if kept.is_none() {
        TURNED.set(Some(Turned {
            cursor,
            dpi,
            stale: false,
        }));
        if let Some(old) = last.and_then(|t| t.cursor) {
            // SAFETY: made by `turned`, and no longer on show.
            let _ = unsafe { DestroyCursor(old) };
        }
    }
    cursor.is_some()
}

/// The user's cursors may have changed (`WM_SETTINGCHANGE`): the next
/// [`set_vertical_text`] turns the I-beam again.
pub(crate) fn scheme_changed() {
    TURNED.set(TURNED.get().map(|t| Turned { stale: true, ..t }));
}

fn make(dpi: u32) -> Option<HCURSOR> {
    // SAFETY: a shared system cursor, only read.
    unsafe { LoadCursorW(None, IDC_IBEAM) }
        .and_then(|beam| {
            let sized = sized(beam, shown_size(base_size(), dpi))?;
            let turned = turned(sized);
            // SAFETY: the copy made above, never shown.
            let _ = unsafe { DestroyCursor(sized) };
            turned
        })
        .inspect_err(|e| log::warn!("the cursor for vertical text could not be made: {e}"))
        .ok()
}

/// The side of the system's cursors at 100 %, in pixels: 32, or the size
/// chosen in the accessibility settings, which no documented call reports.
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

/// The side in pixels of a cursor of `base` at `dpi`.
fn shown_size(base: u32, dpi: u32) -> i32 {
    (base * dpi).div_ceil(96) as i32
}

/// A copy of the shared `cursor`, `side` pixels wide and high, from the
/// closest image its file has. The caller owns it.
fn sized(cursor: HCURSOR, side: i32) -> windows::core::Result<HCURSOR> {
    // SAFETY: a live cursor, only read.
    let copy = unsafe {
        CopyImage(
            HANDLE(cursor.0),
            IMAGE_CURSOR,
            side,
            side,
            LR_COPYFROMRESOURCE,
        )
    }?;
    Ok(HCURSOR(copy.0))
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
    use windows::Win32::UI::WindowsAndMessaging::GetCursor;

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
        // SAFETY: a shared system cursor.
        let beam = unsafe { LoadCursorW(None, IDC_IBEAM) }.unwrap();
        for side in [32, 48, 64] {
            let beam = sized(beam, side).unwrap();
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
        assert_eq!(shown_size(32, 96), 32);
        assert_eq!(shown_size(32, 144), 48);
        assert_eq!(shown_size(32, 192), 64);
        assert_eq!(shown_size(64, 120), 80);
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
        assert!(set_vertical_text(96));
        let first = shown();
        assert!(set_vertical_text(96));
        assert_eq!(shown(), first);
        assert_eq!(width(first), shown_size(base_size(), 96));

        // Onto a display at 200 %.
        assert!(set_vertical_text(192));
        let second = shown();
        assert_eq!(width(second), shown_size(base_size(), 192));
        assert!(gone(first), "the replaced cursor leaked");

        scheme_changed();
        assert_eq!(shown(), second, "the one on show stays until replaced");
        assert!(set_vertical_text(192));
        assert!(
            TURNED
                .get()
                .is_some_and(|t| !t.stale && t.cursor == Some(shown()))
        );
        assert!(gone(second), "the replaced cursor leaked");
    }
}
