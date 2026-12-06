//! The look of the context menus (`TrackPopupMenuEx`): their items are
//! drawn here (`MFT_OWNERDRAW`), close to Windows 11's own menus (File
//! Explorer's): even padding on both sides, rounded highlights, shortcuts
//! in a secondary colour, a check/icon column only on levels that use it.
//! The system's menus would keep the check column and the submenu arrow's
//! on every level, an empty margin on each side of a text menu.
//!
//! Only the popups shown by [`crate::chrome::show_popup`] are drawn so:
//! the menu bar keeps its own drawing. Keyboard navigation, mnemonics and
//! accessibility stay the system's: the items keep their text, as
//! [`Item::label`] reads it back.

use std::cell::RefCell;

use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        AlphaBlend, BITMAP, BLENDFUNCTION, CreateCompatibleDC, CreateFontIndirectW,
        CreateSolidBrush, DT_CALCRECT, DT_CENTER, DT_HIDEPREFIX, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
        DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, ExcludeClipRect, FillRect,
        GetDC, GetObjectW, GetStockObject, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, LOGFONTW,
        NULL_PEN, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    },
    UI::{
        Controls::{
            DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_DISABLED, ODS_GRAYED, ODS_NOACCEL, ODS_SELECTED,
            ODT_MENU,
        },
        HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

/// The subclass of the menu's owner that answers `WM_MEASUREITEM` and
/// `WM_DRAWITEM` while the menu is tracked.
const SUBCLASS: usize = 0x4e53_4d44;

/// Marks an [`Item`] of ours: the owner may get other owner-drawn items.
const TAG: u32 = 0x4e53_4d49;

/// Sizes at 96 dpi.
const ROW: i32 = 32;
const SEPARATOR: i32 = 9;
const PAD: i32 = 12;
const INSET: i32 = 4;
const RADIUS: i32 = 4;
const GUTTER: i32 = 28;
const ICON: i32 = 16;
const ARROW: i32 = 20;
const GAP: i32 = 32;

/// An item drawn: what `WM_DRAWITEM` needs, its `dwItemData`.
struct Item {
    tag: u32,
    menu: HMENU,
    position: u32,
    /// The label with its `&` mnemonic, and the shortcut after the tab.
    label: Vec<u16>,
    shortcut: Vec<u16>,
    separator: bool,
    submenu: bool,
    /// Its level shows the check/icon column, a submenu arrow's.
    gutter: bool,
    arrows: bool,
}

/// The colours of the menu, light or dark.
#[derive(Clone, Copy)]
struct Colors {
    back: COLORREF,
    hover: COLORREF,
    text: COLORREF,
    secondary: COLORREF,
    disabled: COLORREF,
    line: COLORREF,
    border: COLORREF,
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

impl Colors {
    fn of(dark: bool) -> Self {
        if dark {
            Self {
                back: rgb(0x2c, 0x2c, 0x2c),
                hover: rgb(0x3d, 0x3d, 0x3d),
                text: rgb(0xff, 0xff, 0xff),
                secondary: rgb(0xa0, 0xa0, 0xa0),
                disabled: rgb(0x78, 0x78, 0x78),
                line: rgb(0x45, 0x45, 0x45),
                border: rgb(0x48, 0x48, 0x48),
            }
        } else {
            Self {
                back: rgb(0xf9, 0xf9, 0xf9),
                hover: rgb(0xea, 0xea, 0xea),
                text: rgb(0x1a, 0x1a, 0x1a),
                secondary: rgb(0x6b, 0x6b, 0x6b),
                disabled: rgb(0xa0, 0xa0, 0xa0),
                line: rgb(0xe0, 0xe0, 0xe0),
                border: rgb(0xd9, 0xd9, 0xd9),
            }
        }
    }
}

/// What the menu is drawn with while it is tracked.
struct Style {
    colors: Colors,
    dpi: u32,
    font: HFONT,
    glyphs: HFONT,
    arrow: HFONT,
    back: HBRUSH,
}

impl Style {
    fn px(&self, v: i32) -> i32 {
        (v * self.dpi as i32 + 48) / 96
    }
}

thread_local! {
    static STYLE: RefCell<Option<Style>> = const { RefCell::new(None) };
    /// The hook that styles the menu windows while the menu is tracked.
    static HOOK: std::cell::Cell<Option<HHOOK>> = const { std::cell::Cell::new(None) };
    /// Menu windows open without the class's legacy shadow, which is put
    /// back when the last closes (the menu bar's menus share the class).
    static UNSHADOWED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The menu made owner-drawn for one tracking; dropping it ends that.
pub(crate) struct Drawn {
    owner: HWND,
    // Boxed: the menu holds pointers to the items, which must not move.
    #[allow(clippy::vec_box)]
    _items: Vec<Box<Item>>,
}

impl Drop for Drawn {
    fn drop(&mut self) {
        // SAFETY: the subclass set in [`draw`], on this thread's window.
        unsafe {
            let _ = RemoveWindowSubclass(self.owner, Some(proc), SUBCLASS);
            if let Some(hook) = HOOK.with(|h| h.take()) {
                let _ = UnhookWindowsHookEx(hook);
            }
        }
        if let Some(style) = STYLE.with(|s| s.borrow_mut().take()) {
            // SAFETY: objects made in [`draw`], no longer selected.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(style.font.0));
                let _ = DeleteObject(HGDIOBJ(style.glyphs.0));
                let _ = DeleteObject(HGDIOBJ(style.arrow.0));
                let _ = DeleteObject(HGDIOBJ(style.back.0));
            }
        }
    }
}

/// Makes `menu` (a popup about to be tracked with `owner`) and its submenus
/// drawn as Windows 11's menus, dark or light. Keep the result until the
/// menu is destroyed.
pub(crate) fn draw(menu: HMENU, owner: HWND, dark: bool) -> Option<Drawn> {
    // One menu at a time (a second `TrackPopupMenuEx` fails anyway): a
    // popup asked for while one is tracked must not take its style.
    if STYLE.with(|s| s.borrow().is_some()) {
        return None;
    }
    // SAFETY: plain calls on this thread's window; the objects are deleted
    // when the result drops.
    let style = unsafe {
        let dpi = GetDpiForWindow(owner).max(96);
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let _ = SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some(&mut metrics as *mut _ as *mut _),
            0,
            dpi,
        );
        let font = CreateFontIndirectW(&metrics.lfMenuFont);
        let glyph_font = |size: i32| {
            let mut lf = LOGFONTW {
                lfHeight: -((size * dpi as i32 + 48) / 96),
                lfCharSet: windows::Win32::Graphics::Gdi::DEFAULT_CHARSET,
                // Grey antialiasing: ClearType colours a lone glyph's edges.
                lfQuality: windows::Win32::Graphics::Gdi::ANTIALIASED_QUALITY,
                ..Default::default()
            };
            let face: Vec<u16> = "Segoe MDL2 Assets".encode_utf16().collect();
            lf.lfFaceName[..face.len()].copy_from_slice(&face);
            CreateFontIndirectW(&lf)
        };
        let colors = Colors::of(dark);
        Style {
            colors,
            dpi,
            font,
            glyphs: glyph_font(14),
            arrow: glyph_font(10),
            back: CreateSolidBrush(colors.back),
        }
    };
    let back = style.back;
    STYLE.with(|s| *s.borrow_mut() = Some(style));
    let mut items = Vec::new();
    // SAFETY: a live menu of this thread; the items' data outlive it
    // (`Drawn` keeps them until after `DestroyMenu`).
    unsafe {
        convert(menu, back, &mut items);
        let _ = SetWindowSubclass(owner, Some(proc), SUBCLASS, 0);
        if let Ok(hook) = SetWindowsHookExW(
            WH_CALLWNDPROC,
            Some(frame_hook),
            None,
            windows::Win32::System::Threading::GetCurrentThreadId(),
        ) {
            HOOK.with(|h| h.set(Some(hook)));
        }
    }
    Some(Drawn {
        owner,
        _items: items,
    })
}

/// Styles each menu window (`#32768`) as it is created: Windows 11's
/// rounded corners and soft compositor shadow, with a thin border in the
/// menu's colours, instead of the legacy hard drop shadow (`CS_DROPSHADOW`,
/// a dark offset band at the right and bottom). Where the compositor can't
/// round the window (before Windows 11) the menu keeps the system's shadow.
unsafe extern "system" fn frame_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    use windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    // SAFETY: the system's `CWPSTRUCT` for this hook; the window is alive
    // while it gets the message.
    unsafe {
        if code >= 0 {
            let msg = &*(lparam.0 as *const CWPSTRUCT);
            if msg.message == WM_CREATE && is_menu_window(msg.hwnd) {
                // The frame in the menu's colours: the system's is a dark
                // grey line, harsh around a light menu.
                let _ = SetWindowSubclass(msg.hwnd, Some(frame_proc), SUBCLASS, 0);
                let corner = DWMWCP_ROUND;
                let rounded = DwmSetWindowAttribute(
                    msg.hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &corner as *const _ as *const _,
                    std::mem::size_of_val(&corner) as u32,
                )
                .is_ok();
                if rounded {
                    if let Some(line) = STYLE.with(|s| s.borrow().as_ref().map(|s| s.colors.border))
                    {
                        let _ = DwmSetWindowAttribute(
                            msg.hwnd,
                            DWMWA_BORDER_COLOR,
                            &line as *const _ as *const _,
                            std::mem::size_of::<COLORREF>() as u32,
                        );
                    }
                    // The class's style: every menu window of the process
                    // shares it; the compositor's shadow replaces it.
                    let style = GetClassLongPtrW(msg.hwnd, GCL_STYLE);
                    if style & CS_DROPSHADOW.0 as usize != 0 {
                        SetClassLongPtrW(
                            msg.hwnd,
                            GCL_STYLE,
                            (style & !(CS_DROPSHADOW.0 as usize)) as isize,
                        );
                        UNSHADOWED.with(|n| n.set(n.get() + 1));
                    } else if UNSHADOWED.with(|n| n.get()) > 0 {
                        UNSHADOWED.with(|n| n.set(n.get() + 1));
                    }
                }
            } else if msg.message == WM_DESTROY
                && is_menu_window(msg.hwnd)
                && UNSHADOWED.with(|n| n.get()) > 0
            {
                let left = UNSHADOWED.with(|n| {
                    n.set(n.get() - 1);
                    n.get()
                });
                if left == 0 {
                    let style = GetClassLongPtrW(msg.hwnd, GCL_STYLE);
                    SetClassLongPtrW(
                        msg.hwnd,
                        GCL_STYLE,
                        (style | CS_DROPSHADOW.0 as usize) as isize,
                    );
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

/// Paints a menu window's frame: a thin line in the menu's border colour,
/// the rest of the frame in its background.
unsafe extern "system" fn frame_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: this thread's live menu window; objects made here are
    // deleted here.
    unsafe {
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(frame_proc), SUBCLASS);
        } else if msg == WM_NCPAINT || msg == WM_PRINT {
            // The system paints the frame first (and the menu's fade-in
            // prints the window): the line goes over it.
            let r = DefSubclassProc(hwnd, msg, wparam, lparam);
            if msg == WM_NCPAINT {
                let dc = windows::Win32::Graphics::Gdi::GetWindowDC(Some(hwnd));
                if !dc.is_invalid() {
                    paint_frame(hwnd, dc);
                    ReleaseDC(Some(hwnd), dc);
                }
            } else if lparam.0 as u32 & PRF_NONCLIENT as u32 != 0 {
                paint_frame(hwnd, HDC(wparam.0 as _));
            }
            return r;
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

/// Paints the frame of `hwnd` (a menu window) on `dc`, its window's.
unsafe fn paint_frame(hwnd: HWND, dc: HDC) {
    let Some(colors) = STYLE.with(|s| s.borrow().as_ref().map(|s| s.colors)) else {
        return;
    };
    // SAFETY: a live window of this thread, a DC on it; the brushes are
    // deleted here.
    unsafe {
        let mut window = RECT::default();
        let _ = GetWindowRect(hwnd, &mut window);
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let mut origin = windows::Win32::Foundation::POINT::default();
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut origin);
        let (w, h) = (window.right - window.left, window.bottom - window.top);
        let (cx, cy) = (origin.x - window.left, origin.y - window.top);
        let saved = windows::Win32::Graphics::Gdi::SaveDC(dc);
        ExcludeClipRect(dc, cx, cy, cx + client.right, cy + client.bottom);
        let back = CreateSolidBrush(colors.back);
        let line = CreateSolidBrush(colors.border);
        let all = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        FillRect(dc, &all, back);
        windows::Win32::Graphics::Gdi::FrameRect(dc, &all, line);
        let _ = windows::Win32::Graphics::Gdi::RestoreDC(dc, saved);
        let _ = DeleteObject(HGDIOBJ(back.0));
        let _ = DeleteObject(HGDIOBJ(line.0));
    }
}

/// The window is a menu's (class `#32768`).
unsafe fn is_menu_window(hwnd: HWND) -> bool {
    let mut name = [0u16; 8];
    // SAFETY: a live window, a buffer of its length.
    let n = unsafe { GetClassNameW(hwnd, &mut name) } as usize;
    name[..n] == *"#32768".encode_utf16().collect::<Vec<_>>()
}

/// Makes the items of `menu` and of its submenus owner-drawn.
#[allow(clippy::vec_box)]
unsafe fn convert(menu: HMENU, back: HBRUSH, items: &mut Vec<Box<Item>>) {
    // SAFETY (whole function): queries and changes on a live menu.
    unsafe {
        let mut info = MENUINFO {
            cbSize: std::mem::size_of::<MENUINFO>() as u32,
            fMask: MIM_STYLE,
            ..Default::default()
        };
        let _ = GetMenuInfo(menu, &mut info);
        // `MNS_NOCHECK`, set when the level has no check or icon, says
        // whether the column shows; the system's column goes either way
        // (ours is drawn).
        let gutter = info.dwStyle.0 & MNS_NOCHECK.0 == 0;
        let set = MENUINFO {
            cbSize: std::mem::size_of::<MENUINFO>() as u32,
            fMask: MIM_STYLE | MIM_BACKGROUND,
            dwStyle: info.dwStyle | MNS_NOCHECK,
            hbrBack: back,
            ..Default::default()
        };
        let _ = SetMenuInfo(menu, &set);
        let count = GetMenuItemCount(Some(menu)).max(0) as u32;
        let mut level = Vec::new();
        for position in 0..count {
            // The text's length first, then the text.
            let mut size = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_STRING,
                ..Default::default()
            };
            if GetMenuItemInfoW(menu, position, true, &mut size).is_err() {
                continue;
            }
            let mut text = vec![0u16; size.cch as usize + 1];
            let mut info = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_STRING | MIIM_SUBMENU,
                dwTypeData: windows::core::PWSTR(text.as_mut_ptr()),
                cch: text.len() as u32,
                ..Default::default()
            };
            if GetMenuItemInfoW(menu, position, true, &mut info).is_err() {
                continue;
            }
            let separator = info.fType.0 & MFT_SEPARATOR.0 != 0;
            let all = &text[..(info.cch as usize).min(text.len() - 1)];
            let (label, shortcut) = match all.iter().position(|&c| c == '\t' as u16) {
                Some(tab) => (all[..tab].to_vec(), all[tab + 1..].to_vec()),
                None => (all.to_vec(), Vec::new()),
            };
            if !info.hSubMenu.is_invalid() {
                convert(info.hSubMenu, back, items);
            }
            level.push(Box::new(Item {
                tag: TAG,
                menu,
                position,
                label,
                shortcut,
                separator,
                submenu: !info.hSubMenu.is_invalid(),
                gutter,
                arrows: false,
            }));
        }
        let arrows = level.iter().any(|i| i.submenu);
        for mut item in level {
            item.arrows = arrows;
            // The text stays (keyboard mnemonics and screen readers read
            // it); the type adds `MFT_OWNERDRAW`.
            let info = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_DATA,
                fType: MFT_OWNERDRAW
                    | if item.separator {
                        MFT_SEPARATOR
                    } else {
                        MFT_STRING
                    },
                dwItemData: &*item as *const Item as usize,
                ..Default::default()
            };
            let _ = SetMenuItemInfoW(menu, item.position, true, &info);
            items.push(item);
        }
    }
}

/// The item of ours `data` points to, if it is one.
///
/// # Safety
/// `data` is an owner-drawn menu item's data while a [`Drawn`] lives.
unsafe fn item<'a>(data: usize) -> Option<&'a Item> {
    if data == 0 {
        return None;
    }
    // SAFETY: by the caller; only ours carry the tag at all.
    let item = unsafe { &*(data as *const Item) };
    (item.tag == TAG).then_some(item)
}

unsafe extern "system" fn proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: the system's structures for these messages; the items are
    // alive while the subclass is.
    unsafe {
        match msg {
            WM_MEASUREITEM => {
                let m = &mut *(lparam.0 as *mut MEASUREITEMSTRUCT);
                if m.CtlType == ODT_MENU
                    && let Some(item) = item(m.itemData)
                {
                    let (w, h) = measure(item);
                    m.itemWidth = w;
                    m.itemHeight = h;
                    return LRESULT(1);
                }
            }
            WM_DRAWITEM => {
                let d = &*(lparam.0 as *const DRAWITEMSTRUCT);
                if d.CtlType == ODT_MENU
                    && let Some(item) = item(d.itemData)
                {
                    paint(item, d);
                    return LRESULT(1);
                }
            }
            // Owner-drawn items get no mnemonics from the system: the
            // letter after `&` chooses its item, as in the system's menus.
            WM_MENUCHAR if (wparam.0 >> 16) as u32 & MF_POPUP.0 != 0 => {
                if let Some(r) = menu_char(HMENU(lparam.0 as _), wparam.0 as u16) {
                    return r;
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

/// The answer to `WM_MENUCHAR` for `key` in `menu`: the item whose
/// mnemonic it is, chosen when it is the only one, else selected.
unsafe fn menu_char(menu: HMENU, key: u16) -> Option<LRESULT> {
    let lower = |c: u16| {
        char::from_u32(c as u32)
            .map(|c| c.to_lowercase().next().unwrap_or(c) as u32)
            .unwrap_or(c as u32)
    };
    let key = lower(key);
    // SAFETY: a live menu whose items' data are ours while it shows.
    let count = unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32;
    let mut found = Vec::new();
    for position in 0..count {
        let mut info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_DATA | MIIM_STATE,
            ..Default::default()
        };
        // SAFETY: as above.
        unsafe {
            if GetMenuItemInfoW(menu, position, true, &mut info).is_err() {
                continue;
            }
        }
        // SAFETY: as above.
        let Some(item) = (unsafe { item(info.dwItemData) }) else {
            continue;
        };
        if info.fState.0 & MFS_DISABLED.0 != 0 {
            continue;
        }
        if mnemonic(&item.label).is_some_and(|m| lower(m) == key) {
            found.push(position);
        }
    }
    let first = *found.first()?;
    let action = if found.len() == 1 {
        MNC_EXECUTE
    } else {
        MNC_SELECT
    };
    Some(LRESULT(((action as isize) << 16) | first as isize))
}

/// The mnemonic of `label`: the character after a single `&`.
fn mnemonic(label: &[u16]) -> Option<u16> {
    let mut i = 0;
    while i + 1 < label.len() {
        if label[i] == '&' as u16 {
            if label[i + 1] != '&' as u16 {
                return Some(label[i + 1]);
            }
            i += 1;
        }
        i += 1;
    }
    None
}

/// The width of `text` in `font`, in pixels.
unsafe fn text_width(dc: HDC, font: HFONT, text: &[u16], prefix: bool) -> i32 {
    if text.is_empty() {
        return 0;
    }
    // SAFETY: a screen DC of this thread.
    unsafe {
        let old = SelectObject(dc, HGDIOBJ(font.0));
        let mut r = RECT::default();
        let mut buf = text.to_vec();
        DrawTextW(
            dc,
            &mut buf,
            &mut r,
            DT_CALCRECT | DT_SINGLELINE | if prefix { DT_LEFT } else { DT_NOPREFIX },
        );
        SelectObject(dc, old);
        r.right - r.left
    }
}

fn measure(item: &Item) -> (u32, u32) {
    STYLE.with(|s| {
        let s = s.borrow();
        let Some(s) = s.as_ref() else { return (0, 0) };
        if item.separator {
            return (0, s.px(SEPARATOR) as u32);
        }
        // SAFETY: the screen DC, released here.
        let width = unsafe {
            let dc = GetDC(None);
            let label = text_width(dc, s.font, &item.label, true);
            let shortcut = text_width(dc, s.font, &item.shortcut, false);
            ReleaseDC(None, dc);
            s.px(INSET + PAD)
                + if item.gutter { s.px(GUTTER) } else { 0 }
                + label
                + if shortcut > 0 {
                    s.px(GAP) + shortcut
                } else {
                    0
                }
                + if item.arrows { s.px(ARROW) } else { 0 }
                + s.px(PAD + INSET)
        };
        (width.max(0) as u32, s.px(ROW) as u32)
    })
}

/// The icon bitmap set on the item ([`crate::chrome`]'s `load_icons`), if
/// any.
unsafe fn icon_of(item: &Item) -> Option<HBITMAP> {
    let mut info = MENUITEMINFOW {
        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_BITMAP,
        ..Default::default()
    };
    // SAFETY: a live menu.
    unsafe { GetMenuItemInfoW(item.menu, item.position, true, &mut info).ok()? };
    // The `HBMMENU_*` values are small numbers, not bitmaps.
    (info.hbmpItem.0 as usize > 16).then_some(info.hbmpItem)
}

unsafe fn paint(item: &Item, d: &DRAWITEMSTRUCT) {
    STYLE.with(|s| {
        let s = s.borrow();
        let Some(s) = s.as_ref() else { return };
        let dc = d.hDC;
        let mut r = d.rcItem;
        // SAFETY: the DC the system gave for this item.
        unsafe {
            FillRect(dc, &r, s.back);
            if item.separator {
                let y = (r.top + r.bottom) / 2;
                let line = CreateSolidBrush(s.colors.line);
                let l = RECT {
                    left: r.left + s.px(INSET + PAD / 2),
                    right: r.right - s.px(INSET + PAD / 2),
                    top: y,
                    bottom: y + s.px(1).max(1),
                };
                FillRect(dc, &l, line);
                let _ = DeleteObject(HGDIOBJ(line.0));
                let _ = ExcludeClipRect(dc, r.left, r.top, r.right, r.bottom);
                return;
            }
            let state = d.itemState;
            let disabled = state.0 & (ODS_GRAYED.0 | ODS_DISABLED.0) != 0;
            if state.0 & ODS_SELECTED.0 != 0 && !disabled {
                let brush = CreateSolidBrush(s.colors.hover);
                let pen = GetStockObject(NULL_PEN);
                let old_brush = SelectObject(dc, HGDIOBJ(brush.0));
                let old_pen = SelectObject(dc, pen);
                let inset = s.px(INSET);
                let radius = s.px(RADIUS) * 2;
                // `RoundRect` leaves out the right and bottom edges.
                let _ = RoundRect(
                    dc,
                    r.left + inset,
                    r.top + s.px(2),
                    r.right - inset + 1,
                    r.bottom - s.px(2) + 1,
                    radius,
                    radius,
                );
                SelectObject(dc, old_pen);
                SelectObject(dc, old_brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
            }
            SetBkMode(dc, TRANSPARENT);
            let text = if disabled {
                s.colors.disabled
            } else {
                s.colors.text
            };
            let secondary = if disabled {
                s.colors.disabled
            } else {
                s.colors.secondary
            };
            r.left += s.px(INSET + PAD);
            r.right -= s.px(INSET + PAD);
            if item.gutter {
                let column = RECT {
                    left: r.left,
                    right: r.left + s.px(ICON),
                    ..r
                };
                if let Some(bitmap) = icon_of(item) {
                    draw_bitmap(dc, bitmap, &column, s.px(ICON));
                } else if state.0 & windows::Win32::UI::Controls::ODS_CHECKED.0 != 0 {
                    let old = SelectObject(dc, HGDIOBJ(s.glyphs.0));
                    SetTextColor(dc, text);
                    let mut c = column;
                    let mut glyph = [0xE73Eu16];
                    DrawTextW(
                        dc,
                        &mut glyph,
                        &mut c,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    SelectObject(dc, old);
                }
                r.left += s.px(GUTTER);
            }
            let old = SelectObject(dc, HGDIOBJ(s.font.0));
            if item.arrows {
                let arrow = RECT {
                    left: r.right - s.px(ARROW) + s.px(8),
                    ..r
                };
                if item.submenu {
                    SelectObject(dc, HGDIOBJ(s.arrow.0));
                    SetTextColor(dc, secondary);
                    let mut a = arrow;
                    let mut glyph = [0xE76Cu16];
                    DrawTextW(
                        dc,
                        &mut glyph,
                        &mut a,
                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                    SelectObject(dc, HGDIOBJ(s.font.0));
                }
                r.right -= s.px(ARROW);
            }
            if !item.shortcut.is_empty() {
                SetTextColor(dc, secondary);
                let mut c = r;
                let mut buf = item.shortcut.clone();
                DrawTextW(
                    dc,
                    &mut buf,
                    &mut c,
                    DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
            SetTextColor(dc, text);
            let mut c = r;
            let mut buf = item.label.clone();
            let mut format = DT_LEFT | DT_VCENTER | DT_SINGLELINE;
            if state.0 & ODS_NOACCEL.0 != 0 {
                format |= DT_HIDEPREFIX;
            }
            DrawTextW(dc, &mut buf, &mut c, format);
            SelectObject(dc, old);
            // The system draws a submenu's arrow after this: kept out.
            let _ = ExcludeClipRect(
                dc,
                d.rcItem.left,
                d.rcItem.top,
                d.rcItem.right,
                d.rcItem.bottom,
            );
        }
    });
}

/// Draws `bitmap` (premultiplied 32-bit, `icon_bitmap`'s) centred in
/// `area` at `side` pixels.
unsafe fn draw_bitmap(dc: HDC, bitmap: HBITMAP, area: &RECT, side: i32) {
    // SAFETY: a bitmap of ours, selected into a DC made and deleted here.
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(
            HGDIOBJ(bitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut info as *mut _ as *mut _),
        ) == 0
        {
            return;
        }
        let memory = CreateCompatibleDC(Some(dc));
        let old = SelectObject(memory, HGDIOBJ(bitmap.0));
        let x = area.left + (area.right - area.left - side) / 2;
        let y = area.top + (area.bottom - area.top - side) / 2;
        let _ = AlphaBlend(
            dc,
            x,
            y,
            side,
            side,
            memory,
            0,
            0,
            info.bmWidth,
            info.bmHeight.abs(),
            BLENDFUNCTION {
                BlendOp: 0,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: 1,
            },
        );
        SelectObject(memory, old);
        let _ = DeleteDC(memory);
    }
}

#[cfg(test)]
mod tests {
    use super::mnemonic;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn mnemonic_is_the_letter_after_a_single_ampersand() {
        assert_eq!(mnemonic(&w("&Copy")), Some('C' as u16));
        assert_eq!(mnemonic(&w("Save &As")), Some('A' as u16));
        assert_eq!(mnemonic(&w("R&&D")), None);
        assert_eq!(mnemonic(&w("R&&D &Notes")), Some('N' as u16));
        assert_eq!(mnemonic(&w("Plain")), None);
        assert_eq!(mnemonic(&w("Trailing&")), None);
    }
}
