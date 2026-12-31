//! The user's short date format (`localeSettings()`'s `shortDatePattern`).

use nsh_core::platform::DatePattern;
use objc2_foundation::{NSDateFormatter, NSDateFormatterStyle, NSLocale};

/// The user's short date format as an ICU pattern: `locale`'s short date
/// style from `NSDateFormatter`, which applies the user's Language & Region
/// date format override on iOS and macOS without reading `NSUserDefaults`
/// (an Apple required-reason API on iOS). `None` where the formatter does
/// not produce a supported pattern.
pub fn short_date_pattern(locale: &NSLocale) -> Option<DatePattern> {
    let formatter = NSDateFormatter::new();
    formatter.setLocale(Some(locale));
    formatter.setDateStyle(NSDateFormatterStyle::ShortStyle);
    formatter.setTimeStyle(NSDateFormatterStyle::NoStyle);
    DatePattern::parse(&formatter.dateFormat().to_string())
}

#[cfg(test)]
mod tests {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArgumentDomain, NSDictionary, NSString, NSUserDefaults, ns_string};

    use super::*;

    struct RestoreArgumentDomain {
        defaults: objc2::rc::Retained<NSUserDefaults>,
        previous: objc2::rc::Retained<NSDictionary<NSString, AnyObject>>,
    }

    impl Drop for RestoreArgumentDomain {
        fn drop(&mut self) {
            // SAFETY: immutable Foundation constant; `previous` came from
            // `volatileDomainForName(NSArgumentDomain)`.
            unsafe {
                self.defaults
                    .setVolatileDomain_forName(&self.previous, NSArgumentDomain);
            }
        }
    }

    #[test]
    fn short_date_pattern_uses_date_formatter_without_reading_user_defaults() {
        let defaults = NSUserDefaults::standardUserDefaults();
        // SAFETY: immutable Foundation constant.
        let previous = unsafe { defaults.volatileDomainForName(NSArgumentDomain) };
        let _restore = RestoreArgumentDomain {
            defaults: defaults.clone(),
            previous,
        };
        let pattern = NSString::from_str("y-MM-dd");
        let pattern_obj: &AnyObject = &pattern;
        let formats =
            NSDictionary::<NSString, AnyObject>::from_slices(&[ns_string!("1")], &[pattern_obj]);
        let formats_obj: &AnyObject = &formats;
        let domain = NSDictionary::<NSString, AnyObject>::from_slices(
            &[ns_string!("AppleICUDateFormatStrings")],
            &[formats_obj],
        );
        // SAFETY: immutable Foundation constant; property-list dictionary.
        unsafe {
            defaults.setVolatileDomain_forName(&domain, NSArgumentDomain);
        }

        let us = NSLocale::localeWithLocaleIdentifier(ns_string!("en_US"));
        assert_eq!(
            short_date_pattern(&us).as_ref().map(DatePattern::as_str),
            Some("M/d/yy")
        );
        let de = NSLocale::localeWithLocaleIdentifier(ns_string!("de_DE"));
        assert_eq!(
            short_date_pattern(&de).as_ref().map(DatePattern::as_str),
            Some("dd.MM.yy")
        );
    }
}
