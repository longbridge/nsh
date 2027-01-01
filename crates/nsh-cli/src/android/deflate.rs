//! The native libraries of a package, deflated by libdeflate: they are most
//! of an APK's download, and a package of several ABIs gets them about 2%
//! smaller than zlib's level 9 makes them. What it writes is plain DEFLATE.

use std::{borrow::Cow, io::Cursor};

use anyhow::Context as _;
use zip::ZipArchive;

/// The level for `libraries`, those of each ABI.
///
/// Level 10, the first that searches for the smallest encoding, takes about
/// 1.7 times as long as zlib's level 9. The ABIs compress at the same time,
/// so while the largest holds at most 60% of the bytes, as NSH's own do, a
/// package takes no longer than it did one ABI after the other. Else (one
/// ABI, or an app's library for one of them) level 9 is as small as zlib's
/// and takes half the time. The level follows the libraries, not the
/// machine's cores, so that a package comes out the same everywhere.
fn level(libraries: &[Libraries<'_>]) -> i32 {
    let sizes = libraries
        .iter()
        .map(|files| files.iter().map(|(_, contents)| contents.len()).sum());
    let (largest, total) = sizes.fold((0, 0), |(largest, total): (usize, usize), size| {
        (largest.max(size), total + size)
    });
    if largest * 5 <= total * 3 { 10 } else { 9 }
}

/// The native libraries of an ABI: name in the package, contents.
pub(super) type Libraries<'a> = Vec<(String, Cow<'a, [u8]>)>;

/// Deflates `libraries`, those of each ABI, one thread to an ABI. Returns
/// them in the order given, each as an archive of that one entry, which
/// [`zip::ZipWriter::raw_copy_file`] copies as it is: the `zip` crate has no
/// other way in for compressed data.
pub(super) fn deflate_libraries(
    libraries: &[Libraries<'_>],
) -> anyhow::Result<Vec<ZipArchive<Cursor<Vec<u8>>>>> {
    let level = level(libraries);
    let deflated = std::thread::scope(|scope| {
        let threads: Vec<_> = libraries
            .iter()
            .map(|files| {
                scope.spawn(move || {
                    files
                        .iter()
                        .map(|(name, contents)| {
                            archive(name, contents, level)
                                .with_context(|| format!("deflate {name}"))
                        })
                        .collect::<anyhow::Result<Vec<_>>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("a compression thread panicked"))
            .collect::<anyhow::Result<Vec<_>>>()
    })?;
    Ok(deflated.into_iter().flatten().collect())
}

/// A ZIP archive whose one entry is `name`, `contents` deflated at `level`,
/// with the attributes [`zip::ZipWriter::start_file`] gives a file on Unix.
fn archive(name: &str, contents: &[u8], level: i32) -> anyhow::Result<ZipArchive<Cursor<Vec<u8>>>> {
    /// Deflated, and 1980-01-01 00:00, the earliest time a ZIP holds: a
    /// package does not say when it was built.
    const METHOD_AND_TIME: [u8; 6] = [8, 0, 0, 0, 0x21, 0];
    /// The flag of a name in UTF-8.
    const UTF8: u16 = 1 << 11;
    /// Unix, `rw-r--r--` of a regular file.
    const ATTRIBUTES: u32 = 0o100_644 << 16;

    let level = libdeflater::CompressionLvl::new(level)
        .map_err(|error| anyhow::anyhow!("libdeflate level {level}: {error:?}"))?;
    let mut compressor = libdeflater::Compressor::new(level);
    let start = 30 + name.len();
    let mut out = vec![0; start + compressor.deflate_compress_bound(contents.len())];
    let compressed = compressor.deflate_compress(contents, &mut out[start..])?;
    out.truncate(start + compressed);

    // What both headers of the entry have in common (APPNOTE 4.3.7, 4.3.12).
    let flags = if name.is_ascii() { 0 } else { UTF8 };
    let mut common = flags.to_le_bytes().to_vec();
    common.extend(METHOD_AND_TIME);
    common.extend(libdeflater::crc32(contents).to_le_bytes());
    common.extend(u32::try_from(compressed)?.to_le_bytes());
    common.extend(u32::try_from(contents.len())?.to_le_bytes());
    common.extend(u16::try_from(name.len())?.to_le_bytes());
    common.extend([0; 2]);

    let mut local = b"PK\x03\x04\x14\0".to_vec();
    local.extend(&common);
    local.extend(name.as_bytes());
    out[..start].copy_from_slice(&local);

    let directory = u32::try_from(out.len())?;
    out.extend(b"PK\x01\x02\x14\x03\x14\0");
    out.extend(&common);
    // No comment, disk 0, no internal attributes, the entry at offset 0.
    out.extend([0; 6]);
    out.extend(ATTRIBUTES.to_le_bytes());
    out.extend([0; 4]);
    out.extend(name.as_bytes());
    let directory_len = u32::try_from(out.len())? - directory;

    out.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
    out.extend(directory_len.to_le_bytes());
    out.extend(directory.to_le_bytes());
    out.extend([0; 2]);
    Ok(ZipArchive::new(Cursor::new(out))?)
}

#[cfg(test)]
mod tests {
    use std::{
        borrow::Cow,
        io::{Cursor, Read as _, Write as _},
    };

    use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

    /// Machine code of a kind: repeats at varying distances, and noise.
    fn code(len: usize, seed: u32) -> Vec<u8> {
        let mut state = seed | 1;
        let mut out: Vec<u8> = Vec::with_capacity(len + 16);
        while out.len() < len {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let back = (state >> 8) as usize % 5000 + 16;
            if state >> 30 != 0 && out.len() > back {
                let from = out.len() - back;
                out.extend_from_within(from..from + 12);
            } else {
                out.extend(state.to_le_bytes());
            }
        }
        out.truncate(len);
        out
    }

    /// The bytes of a package with `files`, written by zlib's level 9.
    fn zlib(files: &[(String, Cow<'_, [u8]>)]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(9));
        for (name, contents) in files {
            zip.start_file(name.as_str(), options).unwrap();
            zip.write_all(contents).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn libraries_read_back_as_the_zip_crate_writes_them() {
        let abi = |abi: &str, seed| {
            vec![
                (format!("lib/{abi}/libnsh.so"), code(300_000, seed).into()),
                (format!("lib/{abi}/libémpty.so"), Cow::default()),
                // Longer deflated than it is.
                (format!("lib/{abi}/libtiny.so"), vec![7].into()),
            ]
        };
        let both = [abi("arm64-v8a", 1), abi("armeabi-v7a", 2)];
        for libraries in [&both[..1], &both[..]] {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            for mut archive in super::deflate_libraries(libraries).unwrap() {
                zip.raw_copy_file(archive.by_index_raw(0).unwrap()).unwrap();
            }
            let bytes = zip.finish().unwrap().into_inner();
            let files = libraries.concat();
            let expected = zlib(&files);
            assert!(bytes.len() < expected.len());

            let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
            let mut expected = ZipArchive::new(Cursor::new(expected)).unwrap();
            assert_eq!(archive.len(), files.len());
            for (i, (name, contents)) in files.iter().enumerate() {
                let mut file = archive.by_index(i).unwrap();
                let like = expected.by_index(i).unwrap();
                assert_eq!(file.name().unwrap(), name.as_str());
                assert_eq!(file.compression(), like.compression());
                assert_eq!(file.crc32(), like.crc32());
                // Not the other's: the `zip` crate writes DOS on Windows.
                assert_eq!(file.unix_mode(), Some(0o100_644));
                assert_eq!(file.last_modified(), like.last_modified());
                let mut read = Vec::new();
                file.read_to_end(&mut read).unwrap();
                assert_eq!(read, contents.as_ref());
            }
        }
    }

    #[test]
    fn abis_of_about_the_same_size_search_longer() {
        let library = |len| vec![("lib/x/libnsh.so".to_owned(), code(len, 3).into())];
        let size = |others: &[usize]| {
            let mut libraries = vec![library(300_000)];
            libraries.extend(others.iter().map(|len| library(*len)));
            let mut archives = super::deflate_libraries(&libraries).unwrap();
            archives[0].by_index_raw(0).unwrap().compressed_size()
        };
        let alone = size(&[]);
        assert!(size(&[200_000]) < alone);
        assert_eq!(size(&[100_000]), alone, "the largest alone takes longer");
    }
}
