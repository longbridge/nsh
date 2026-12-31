//! The `versionName` of a built APK, read from its compiled
//! `AndroidManifest.xml` without the Android SDK.

use std::io::{Cursor, Read as _};

use anyhow::Context as _;

const STRING_POOL: u16 = 0x0001;
const RESOURCE_MAP: u16 = 0x0180;
const START_ELEMENT: u16 = 0x0102;
/// `android:versionName`'s resource id.
const VERSION_NAME: u32 = 0x0101_021c;
/// A value that is an index in the string pool.
const TYPE_STRING: u8 = 0x03;
/// The string pool's flag for UTF-8, UTF-16 without it.
const UTF8: u32 = 1 << 8;
/// Far more than a manifest takes.
const MANIFEST_LIMIT: u64 = 16 << 20;

/// The `versionName` of `apk`. `None` when it has none, or one that is not
/// plain text (a reference to a string resource). An error: not an APK.
pub(crate) fn version_name(apk: &[u8]) -> anyhow::Result<Option<String>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(apk)).context("not an APK")?;
    let entry = archive
        .by_name("AndroidManifest.xml")
        .context("not an APK: no AndroidManifest.xml")?;
    let mut manifest = Vec::new();
    entry
        .take(MANIFEST_LIMIT)
        .read_to_end(&mut manifest)
        .context("read AndroidManifest.xml")?;
    Ok(manifest_version_name(&manifest))
}

/// The `versionName` of the root element of a compiled manifest.
fn manifest_version_name(xml: &[u8]) -> Option<String> {
    let mut pool: &[u8] = &[];
    let mut ids: &[u8] = &[];
    let mut at = usize::from(u16_at(xml, 2)?);
    loop {
        let size = usize::try_from(u32_at(xml, at.checked_add(4)?)?).ok()?;
        let chunk = xml.get(at..at.checked_add(size.max(8))?)?;
        let header = usize::from(u16_at(chunk, 2)?);
        match u16_at(chunk, 0)? {
            STRING_POOL => pool = chunk,
            RESOURCE_MAP => ids = chunk.get(header..)?,
            // The first element is `<manifest>`.
            START_ELEMENT => return root_version_name(chunk.get(header..)?, ids, pool),
            _ => {}
        }
        at += chunk.len();
    }
}

fn root_version_name(element: &[u8], ids: &[u8], pool: &[u8]) -> Option<String> {
    let start = usize::from(u16_at(element, 8)?);
    let size = usize::from(u16_at(element, 10)?);
    let count = usize::from(u16_at(element, 12)?);
    (0..count).find_map(|i| {
        let attribute = element.get(start + i * size..)?;
        // Its name's index in the pool is also its id's in the map.
        let name = usize::try_from(u32_at(attribute, 4)?).ok()?;
        if u32_at(ids, name.checked_mul(4)?)? != VERSION_NAME || *attribute.get(15)? != TYPE_STRING
        {
            return None;
        }
        string(pool, usize::try_from(u32_at(attribute, 16)?).ok()?)
    })
}

/// The string at `index` of a string pool chunk.
fn string(pool: &[u8], index: usize) -> Option<String> {
    if index >= usize::try_from(u32_at(pool, 8)?).ok()? {
        return None;
    }
    let header = usize::from(u16_at(pool, 2)?);
    let strings = usize::try_from(u32_at(pool, 20)?).ok()?;
    let offset = u32_at(pool, header.checked_add(index.checked_mul(4)?)?)?;
    let text = pool.get(strings.checked_add(usize::try_from(offset).ok()?)?..)?;
    if u32_at(pool, 16)? & UTF8 != 0 {
        // Its length in UTF-16, then in bytes; each takes two bytes when
        // the first has its high bit set.
        let length = |at: usize| -> Option<(usize, usize)> {
            let first = usize::from(*text.get(at)?);
            if first & 0x80 == 0 {
                return Some((first, at + 1));
            }
            Some((
                (first & 0x7f) << 8 | usize::from(*text.get(at + 1)?),
                at + 2,
            ))
        };
        let (_, at) = length(0)?;
        let (bytes, at) = length(at)?;
        return String::from_utf8(text.get(at..at + bytes)?.to_vec()).ok();
    }
    let first = u16_at(text, 0)?;
    let (units, at): (usize, usize) = if first & 0x8000 == 0 {
        (usize::from(first), 2)
    } else {
        (
            usize::from(first & 0x7fff) << 16 | usize::from(u16_at(text, 2)?),
            4,
        )
    };
    let units = text
        .get(at..at.checked_add(units.checked_mul(2)?)?)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect::<Vec<_>>();
    String::from_utf16(&units).ok()
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let bytes = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write as _;

    use super::*;

    fn chunk(kind: u16, header: &[u8], body: &[u8]) -> Vec<u8> {
        let mut chunk = kind.to_le_bytes().to_vec();
        chunk.extend(((8 + header.len()) as u16).to_le_bytes());
        chunk.extend(((8 + header.len() + body.len()) as u32).to_le_bytes());
        chunk.extend(header);
        chunk.extend(body);
        chunk
    }

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    /// `length` in units of `bits`, in two of them when it does not fit one.
    fn length(length: usize, bits: u32) -> Vec<usize> {
        let high = 1 << (bits - 1);
        if length < high {
            vec![length]
        } else {
            vec![length >> bits | high, length & ((1 << bits) - 1)]
        }
    }

    /// A compiled `<manifest package android:versionCode android:versionName>`,
    /// the last one's value of `kind`. `package` has no resource id.
    fn manifest(version: &str, utf8: bool, kind: u8) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut offsets = Vec::new();
        for text in ["versionCode", "versionName", "package", "manifest", version] {
            offsets.push(strings.len() as u32);
            if utf8 {
                for count in [text.encode_utf16().count(), text.len()] {
                    strings.extend(length(count, 8).iter().map(|unit| *unit as u8));
                }
                strings.extend(text.as_bytes());
                strings.push(0);
            } else {
                for unit in length(text.encode_utf16().count(), 16) {
                    strings.extend((unit as u16).to_le_bytes());
                }
                strings.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
                strings.extend([0, 0]);
            }
        }
        let flags = if utf8 { UTF8 } else { 0 };
        let mut body = words(&offsets);
        body.extend(strings);
        let pool = chunk(STRING_POOL, &words(&[5, 0, flags, 28 + 20, 0]), &body);
        let ids = chunk(RESOURCE_MAP, &[], &words(&[0x0101_021b, VERSION_NAME]));
        // No namespace, the name; 20-byte attributes from byte 20, three of them.
        let mut element = words(&[u32::MAX, 3, 20 << 16 | 20, 3, 0]);
        let string = u32::from(TYPE_STRING) << 24 | 8;
        element.extend(words(&[u32::MAX, 2, 3, string, 3]));
        element.extend(words(&[u32::MAX, 0, u32::MAX, 0x10 << 24 | 8, 7]));
        element.extend(words(&[u32::MAX, 1, 4, u32::from(kind) << 24 | 8, 4]));
        let root = chunk(START_ELEMENT, &words(&[1, u32::MAX]), &element);
        chunk(0x0003, &[], &[pool, ids, root].concat())
    }

    /// An APK with nothing but a manifest of this `versionName`.
    pub(crate) fn apk(version: &str) -> Vec<u8> {
        zipped(
            "AndroidManifest.xml",
            &manifest(version, false, TYPE_STRING),
        )
    }

    fn zipped(name: &str, bytes: &[u8]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn an_apk_tells_its_version_name() {
        assert_eq!(
            version_name(&apk("1.3.0-beta.1")).unwrap().as_deref(),
            Some("1.3.0-beta.1")
        );
        for utf8 in [true, false] {
            for version in ["1.3 测试", &"测".repeat(200), &"1".repeat(0x8001)] {
                if utf8 && version.len() > 0x7fff {
                    continue;
                }
                assert_eq!(
                    manifest_version_name(&manifest(version, utf8, TYPE_STRING)).as_deref(),
                    Some(version)
                );
            }
        }
    }

    #[test]
    fn a_version_name_that_is_no_text_is_unknown() {
        assert_eq!(manifest_version_name(&manifest("x", true, 0x01)), None);
    }

    #[test]
    fn a_damaged_manifest_is_unknown() {
        for utf8 in [true, false] {
            let whole = manifest("1.3.0", utf8, TYPE_STRING);
            for end in 0..whole.len() {
                assert_eq!(manifest_version_name(&whole[..end]), None);
            }
            for at in 0..whole.len() {
                let mut damaged = whole.clone();
                damaged[at] = 0xff;
                let _ = manifest_version_name(&damaged);
            }
        }
    }

    #[test]
    fn a_file_that_is_no_apk_is_refused() {
        assert!(version_name(b"PK\x03\x04").is_err());
        assert!(version_name(&zipped("classes.dex", b"")).is_err());
    }
}
