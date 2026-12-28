//! The Windows zone that both the device settings and local dates follow.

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
        Self::parse(&iana_name(&key[..len])?)
    }
}

/// The IANA name of the Windows zone `key` (`W. Europe Standard Time`:
/// `Europe/Berlin`), from the ICU Windows ships (`icu.dll` since Windows 10
/// 1903, `icuin.dll` before), loaded at run time so that apps start where
/// it is missing.
fn iana_name(key: &[u16]) -> Option<String> {
    type ToIana = unsafe extern "C" fn(*const u16, i32, *const u8, *mut u16, i32, *mut i32) -> i32;
    // Only the function is constant. The user can change the system zone.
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
