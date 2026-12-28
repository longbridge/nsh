//! The Windows zone that both the device settings and local dates follow.

use std::cell::RefCell;

use windows_sys::{
    Win32::System::{
        LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        Time::{
            DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation, TIME_ZONE_ID_INVALID,
        },
    },
    core::{s, w},
};

use super::TimeZone;

impl TimeZone {
    /// The IANA name of the current Windows time zone, if available.
    /// The platform reports UTC as a fallback, but a JS host needs to
    /// distinguish an unknown zone from a machine actually in UTC.
    #[doc(hidden)]
    pub fn windows() -> Option<Self> {
        let mut info = DYNAMIC_TIME_ZONE_INFORMATION::default();
        // SAFETY: an out structure of the size the call writes.
        if unsafe { GetDynamicTimeZoneInformation(&mut info) } == TIME_ZONE_ID_INVALID {
            return None;
        }
        let key = &info.TimeZoneKeyName;
        let len = key.iter().position(|&c| c == 0).unwrap_or(key.len());
        zone_for(&key[..len], iana_name)
    }
}

/// Read the Windows setting on every call, but only ask ICU again when
/// the key changes. Each thread keeps one mapping, so a JS host and the
/// window thread never wait on each other.
fn zone_for(key: &[u16], lookup: impl FnOnce(&[u16]) -> Option<String>) -> Option<TimeZone> {
    struct Mapping {
        key: Box<[u16]>,
        zone: TimeZone,
    }
    crate::pooled_thread_local! {
        static LAST: RefCell<Option<Mapping>> = const { RefCell::new(None) };
    }
    LAST.with(|last| {
        if let Some(hit) = last.borrow().as_ref()
            && hit.key.as_ref() == key
        {
            return Some(hit.zone);
        }
        let zone = TimeZone::parse(&lookup(key)?)?;
        *last.borrow_mut() = Some(Mapping {
            key: key.into(),
            zone,
        });
        Some(zone)
    })
}

/// The IANA name of the Windows zone `key` (`W. Europe Standard Time`:
/// `Europe/Berlin`), from the ICU Windows ships (`icu.dll` since Windows 10
/// 1903, `icuin.dll` before), loaded at run time so that apps start where
/// it is missing.
fn iana_name(key: &[u16]) -> Option<String> {
    type ToIana = unsafe extern "C" fn(*const u16, i32, *const u8, *mut u16, i32, *mut i32) -> i32;
    // The ICU function is shared by all threads.
    static TO_IANA: std::sync::OnceLock<Option<ToIana>> = std::sync::OnceLock::new();
    let to_iana = (*TO_IANA.get_or_init(|| {
        // SAFETY: system libraries by name, from System32 only, kept
        // loaded for the process. The function has ICU's C signature above.
        unsafe {
            [w!("icu.dll"), w!("icuin.dll")]
                .into_iter()
                .map(|name| {
                    LoadLibraryExW(name, std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32)
                })
                .find(|module| !module.is_null())
                .and_then(|icu| GetProcAddress(icu, s!("ucal_getTimeZoneIDForWindowsID")))
                .map(|proc| std::mem::transmute::<_, ToIana>(proc))
        }
    }))?;
    let mut name = [0u16; 64];
    let mut status = 0i32;
    // SAFETY: `key` and `name` hold the lengths given; no region (ICU's
    // default mapping, `001`).
    let len = unsafe {
        to_iana(
            key.as_ptr(),
            key.len() as i32,
            std::ptr::null(),
            name.as_mut_ptr(),
            name.len() as i32,
            &mut status,
        )
    };
    // ICU's errors are positive codes, its warnings negative.
    if status > 0 || len <= 0 {
        return None;
    }
    String::from_utf16(name.get(..len as usize)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_successful_zone_is_reused() {
        let pacific: Vec<_> = "Pacific Standard Time".encode_utf16().collect();
        let japan: Vec<_> = "Tokyo Standard Time".encode_utf16().collect();
        let la = TimeZone::parse("America/Los_Angeles").unwrap();
        let tokyo = TimeZone::parse("Asia/Tokyo").unwrap();
        let cached = |_: &[u16]| unreachable!("the Windows key has not changed");
        assert_eq!(zone_for(&pacific, |_| Some(la.as_str().into())), Some(la));
        assert_eq!(zone_for(&pacific, cached), Some(la));
        // A failed lookup neither returns the old zone nor poisons the new key.
        assert_eq!(zone_for(&japan, |_| None), None);
        assert_eq!(zone_for(&pacific, cached), Some(la));
        assert_eq!(
            zone_for(&japan, |_| Some(tokyo.as_str().into())),
            Some(tokyo)
        );
        assert_eq!(zone_for(&japan, cached), Some(tokyo));
        assert_eq!(zone_for(&pacific, |_| None), None);
    }
}
