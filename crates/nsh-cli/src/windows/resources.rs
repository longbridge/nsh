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

// ID 1 belongs to the app if it linked a process manifest of its own.
const FALLBACK_ID: u16 = 1000;

/// The neutral fallback linked by the generated Windows development host.
pub(crate) fn host_manifest_res() -> Vec<u8> {
    manifest_res(FALLBACK_ID, 0, MANIFEST)
}

/// A .res starts with an empty entry. Each entry has a 32-byte header
/// with ordinal type and name, then the data padded to a DWORD.
pub(crate) fn manifest_res(id: u16, language: u16, manifest: &str) -> Vec<u8> {
    let mut res = Vec::new();
    for (kind, name, flags, lang, data) in [
        (0, 0, 0, 0, ""),
        (RT_MANIFEST, id, 0x30, language, manifest),
    ] {
        res.extend((data.len() as u32).to_le_bytes());
        res.extend(32u32.to_le_bytes());
        for word in [0xffff, kind, 0xffff, name, 0, 0, flags, lang, 0, 0, 0, 0] {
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

/// Translate the resource data directory's RVA through its section, limiting
/// directory offsets to the part backed by bytes in the file.
fn resources(file: &mut (impl Read + Seek)) -> anyhow::Result<Range<u64>> {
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
        return Ok(0..0);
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
            return Ok(start..start + u64::from(len));
        }
    }
    anyhow::bail!("missing PE resource section")
}

/// Named entries precede the sorted numeric entries. The high bit of
/// the target offset distinguishes a subdirectory from a data entry.
fn ids(
    file: &mut (impl Read + Seek),
    section: &Range<u64>,
    offset: u32,
) -> anyhow::Result<(u64, Vec<[u8; 8]>)> {
    let dir = section.start + u64::from(offset);
    ensure!(dir + 16 <= section.end, "invalid resource directory");
    let header = read_at::<16>(file, dir)?;
    let start = dir + 16 + u64::from(word(&header, 12)) * 8;
    let count = word(&header, 14);
    ensure!(
        start + u64::from(count) * 8 <= section.end,
        "invalid resource count"
    );
    let mut entries = vec![[0; 8]; count as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(entries.as_flattened_mut())?;
    Ok((start, entries))
}

/// Root resource types for the package's icon, version and manifest checks.
pub(super) fn resource_types(bytes: &[u8]) -> Option<Vec<u16>> {
    let mut file = Cursor::new(bytes);
    let section = resources(&mut file).ok()?;
    if section.is_empty() {
        return Some(Vec::new());
    }
    let (_, types) = ids(&mut file, &section, 0).ok()?;
    Some(types.iter().map(|entry| word(entry, 0)).collect())
}

fn manifest_names(file: &mut File) -> anyhow::Result<(u64, Vec<[u8; 8]>)> {
    let section = resources(file)?;
    let (_, types) = ids(file, &section, 0)?;
    let ty = types
        .iter()
        .find(|e| dword(*e, 0) == u32::from(RT_MANIFEST))
        .context("missing manifest resource")?;
    let target = dword(ty, 4);
    ensure!(target & 0x8000_0000 != 0, "invalid manifest directory");
    ids(file, &section, target & 0x7fff_ffff)
}

/// Select the linked fallback only if the app did not supply ID 1 in
/// any language. Changing the name leaves the data and RVA untouched.
pub(crate) fn ensure_host_manifest(exe: &Path) -> anyhow::Result<()> {
    select_manifest(exe).with_context(|| format!("check the manifest of {}", exe.display()))
}

fn select_manifest(exe: &Path) -> anyhow::Result<()> {
    let id = u32::from(MANIFEST_ID);
    let present = |names: &[[u8; 8]]| names.iter().any(|e| dword(e, 0) == id);
    // An unchanged host may still be running and open only for reading.
    if present(&manifest_names(&mut File::open(exe)?)?.1) {
        return Ok(());
    }
    // Cargo may have replaced the path. Only use offsets read from the
    // same handle we are about to write through.
    let mut file = File::options().read(true).write(true).open(exe)?;
    let (start, mut names) = manifest_names(&mut file)?;
    if present(&names) {
        return Ok(());
    }
    let fallback = names
        .iter()
        .position(|e| dword(e, 0) == u32::from(FALLBACK_ID))
        .context("missing fallback manifest")?;
    let first = names[..fallback].partition_point(|e| dword(e, 0) < id);
    file.seek(SeekFrom::Start(start + first as u64 * 8))?;
    if first == fallback {
        file.write_all(&id.to_le_bytes())?;
    } else {
        // An app may also ship e.g. an isolation manifest at ID 2.
        // Keep those directory entries sorted and attached to their data.
        names[fallback][..4].copy_from_slice(&id.to_le_bytes());
        let changed = &mut names[first..=fallback];
        changed.rotate_right(1);
        file.write_all(changed.as_flattened())?;
    }
    Ok(())
}
