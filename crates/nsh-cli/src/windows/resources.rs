//! Windows resource directories for packaged runners and generated hosts.
//! The latter can be cross-built. Inspect only PE headers and directories,
//! and keep Cargo's hard link to the executable intact.

use std::{
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
};

use anyhow::{Context as _, ensure};

use super::{MANIFEST, MANIFEST_ID, RT_MANIFEST};

// The app can link a manifest at any numeric ID, in any language.
pub(super) const FALLBACK_NAME: &str = "NSH_WINDOWS_DEVELOPMENT_HOST_DEFAULT";
const HIGH_BIT: u32 = 1 << 31;

/// The neutral fallback linked by the generated Windows development host.
pub(crate) fn host_manifest_res() -> Vec<u8> {
    let name: Vec<_> = FALLBACK_NAME.encode_utf16().chain([0]).collect();
    manifest_res(&name, 0, MANIFEST)
}

/// A .res starts with an empty entry. Names are terminated UTF-16 strings
/// or ordinal pairs. The fixed fields after the name and the next entry
/// both start on DWORD boundaries.
pub(crate) fn manifest_res(name: &[u16], language: u16, manifest: &str) -> Vec<u8> {
    let mut res = Vec::new();
    for (kind, name, flags, lang, data) in [
        (0, &[0xffff, 0][..], 0, 0, ""),
        (RT_MANIFEST, name, 0x30, language, manifest),
    ] {
        let header = (12 + name.len() * 2).next_multiple_of(4) + 16;
        res.extend((data.len() as u32).to_le_bytes());
        res.extend((header as u32).to_le_bytes());
        for word in [0xffff, kind].iter().chain(name) {
            res.extend(word.to_le_bytes());
        }
        res.resize(res.len().next_multiple_of(4), 0);
        for word in [0, 0, flags, lang, 0, 0, 0, 0] {
            res.extend(word.to_le_bytes());
        }
        res.extend(data.as_bytes());
        res.resize(res.len().next_multiple_of(4), 0);
    }
    res
}

fn read_at<const N: usize>(file: &mut (impl Read + Seek), offset: u64) -> std::io::Result<[u8; N]> {
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = [0; N];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

fn dword(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

struct Resources {
    range: Range<u64>,
    rva: u32,
}

/// Translate the resource data directory's RVA through its section, limiting
/// directory offsets to the part backed by bytes in the file.
fn resources(file: &mut (impl Read + Seek)) -> anyhow::Result<Resources> {
    let dos = read_at::<64>(file, 0)?;
    ensure!(&dos[..2] == b"MZ", "missing DOS header");
    let pe = u64::from(dword(&dos, 0x3c));
    let header = read_at::<24>(file, pe)?;
    ensure!(&header[..4] == b"PE\0\0", "missing PE signature");
    let sections = word(&header, 6);
    let optional = pe + 24;
    let size = u64::from(word(&header, 20));
    let directories = match u16::from_le_bytes(read_at(file, optional)?) {
        0x10b => 96,
        0x20b => 112,
        _ => anyhow::bail!("unknown PE optional header"),
    };
    ensure!(size >= directories + 24, "short PE optional header");
    let data = read_at::<8>(file, optional + directories + 16)?;
    let rva = dword(&data, 0);
    if rva == 0 {
        return Ok(Resources { range: 0..0, rva });
    }
    let table = optional + size;
    file.seek(SeekFrom::Start(table))?;
    for _ in 0..sections {
        let mut section = [0; 40];
        file.read_exact(&mut section)?;
        let Some(offset) = rva.checked_sub(dword(&section, 12)) else {
            continue;
        };
        let raw_size = dword(&section, 16);
        if offset < raw_size {
            let start = u64::from(dword(&section, 20)) + u64::from(offset);
            ensure!(
                start >= table + 40 * u64::from(sections),
                "resource directory overlaps headers"
            );
            let len = dword(&data, 4).min(raw_size - offset);
            return Ok(Resources {
                range: start..start + u64::from(len),
                rva,
            });
        }
    }
    anyhow::bail!("missing PE resource section")
}

/// The named entries come first, followed by the numeric IDs.
struct Directory {
    offset: u64,
    named: usize,
    entries: Vec<[u8; 8]>,
}

impl Directory {
    fn ids(&self) -> &[[u8; 8]] {
        &self.entries[self.named..]
    }

    fn has_process_manifest(&self) -> bool {
        self.ids()
            .iter()
            .any(|e| dword(e, 0) == u32::from(MANIFEST_ID))
    }
}

fn subdirectory(entry: &[u8; 8]) -> anyhow::Result<u32> {
    let target = dword(entry, 4);
    ensure!(target & HIGH_BIT != 0, "expected a resource directory");
    Ok(target & !HIGH_BIT)
}

impl Resources {
    fn at(&self, relative: u32, len: usize) -> anyhow::Result<u64> {
        let offset = self.range.start + u64::from(relative);
        ensure!(
            offset + len as u64 <= self.range.end,
            "invalid resource offset"
        );
        Ok(offset)
    }

    fn directory(&self, file: &mut (impl Read + Seek), relative: u32) -> anyhow::Result<Directory> {
        let offset = self.at(relative, 16)?;
        let header = read_at::<16>(file, offset)?;
        let named = usize::from(word(&header, 12));
        let count = named + usize::from(word(&header, 14));
        self.at(relative, 16 + count * 8)?;
        let mut entries = vec![[0; 8]; count];
        file.read_exact(entries.as_flattened_mut())?;
        Ok(Directory {
            offset,
            named,
            entries,
        })
    }

    // PE resource names are length-prefixed, unlike the strings in a .res.
    fn fallback(&self, file: &mut File, names: &Directory) -> anyhow::Result<usize> {
        let mut found = None;
        for (i, entry) in names.entries[..names.named].iter().enumerate() {
            let name = dword(entry, 0);
            ensure!(name & HIGH_BIT != 0, "invalid resource name");
            let relative = name & !HIGH_BIT;
            let offset = self.at(relative, 2)?;
            let len = usize::from(u16::from_le_bytes(read_at(file, offset)?));
            self.at(relative, 2 + len * 2)?;
            if len != FALLBACK_NAME.len() {
                continue;
            }
            let bytes = read_at::<{ FALLBACK_NAME.len() * 2 }>(file, offset + 2)?;
            let (words, _) = bytes.as_chunks::<2>();
            if words
                .iter()
                .map(|&w| u16::from_le_bytes(w))
                .eq(FALLBACK_NAME.encode_utf16())
            {
                ensure!(found.is_none(), "duplicate fallback manifest");
                found = Some(i);
            }
        }
        let i = found.context("missing fallback manifest")?;
        // Renaming a resource moves all of its languages. Never move an
        // app's data if it happens to share the fallback's name.
        let langs = self.directory(file, subdirectory(&names.entries[i])?)?;
        ensure!(
            langs.named == 0 && langs.entries.len() == 1 && dword(&langs.entries[0], 0) == 0,
            "expected only the neutral fallback manifest"
        );
        let leaf = dword(&langs.entries[0], 4);
        ensure!(leaf & HIGH_BIT == 0, "invalid manifest data entry");
        let data = read_at::<16>(file, self.at(leaf, 16)?)?;
        let relative = dword(&data, 0)
            .checked_sub(self.rva)
            .context("invalid manifest RVA")?;
        ensure!(
            dword(&data, 4) as usize == MANIFEST.len()
                && read_at::<{ MANIFEST.len() }>(file, self.at(relative, MANIFEST.len())?)?
                    == MANIFEST.as_bytes(),
            "unexpected fallback manifest contents"
        );
        Ok(i)
    }
}

/// Root resource types for the package's icon, version and manifest checks.
pub(super) fn resource_types(bytes: &[u8]) -> Option<Vec<u16>> {
    let mut file = Cursor::new(bytes);
    let section = resources(&mut file).ok()?;
    if section.range.is_empty() {
        return Some(Vec::new());
    }
    let types = section.directory(&mut file, 0).ok()?;
    Some(types.ids().iter().map(|entry| word(entry, 0)).collect())
}

fn manifest_names(file: &mut File) -> anyhow::Result<(Resources, Directory)> {
    let section = resources(file)?;
    let types = section.directory(file, 0)?;
    let ty = types
        .ids()
        .iter()
        .find(|e| dword(*e, 0) == u32::from(RT_MANIFEST))
        .context("missing manifest resource")?;
    let names = section.directory(file, subdirectory(ty)?)?;
    Ok((section, names))
}

/// Select the linked fallback only if the app did not supply ID 1 in
/// any language. Changing the name leaves the data and RVA untouched.
pub(crate) fn ensure_host_manifest(exe: &Path) -> anyhow::Result<()> {
    select_manifest(exe).with_context(|| format!("check the manifest of {}", exe.display()))
}

fn select_manifest(exe: &Path) -> anyhow::Result<()> {
    // An unchanged host may still be running and open only for reading.
    let (_, names) = manifest_names(&mut File::open(exe)?)?;
    if names.has_process_manifest() {
        return Ok(());
    }
    // Cargo may have replaced the path. Only use offsets read from the
    // same handle we are about to write through.
    let mut file = File::options().read(true).write(true).open(exe)?;
    let (section, mut names) = manifest_names(&mut file)?;
    if names.has_process_manifest() {
        return Ok(());
    }
    let fallback = section.fallback(&mut file, &names)?;
    let named = names.named - 1;
    let ids = u16::try_from(names.ids().len() + 1).context("too many manifest IDs")?;
    let id = u32::from(MANIFEST_ID);
    // Keep later names and ID 0 ahead of ID 1, with their language pointers.
    let pos = named + names.ids().partition_point(|entry| dword(entry, 0) < id);
    names.entries[fallback][..4].copy_from_slice(&id.to_le_bytes());
    names.entries[fallback..=pos].rotate_left(1);

    // Write the counts and the affected prefix together. In the usual
    // single-name case the language pointer stays put: eight bytes total.
    let mut patch = Vec::with_capacity(4 + (pos + 1) * 8);
    patch.extend((named as u16).to_le_bytes());
    patch.extend(ids.to_le_bytes());
    patch.extend(names.entries[..=pos].as_flattened());
    if fallback == pos {
        patch.truncate(patch.len() - 4);
    }
    file.seek(SeekFrom::Start(names.offset + 12))?;
    file.write_all(&patch)?;
    Ok(())
}
