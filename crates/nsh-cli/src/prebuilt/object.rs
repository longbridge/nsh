//! What an nshm's prebuilt object may hold ([`super`]), read before any
//! linker sees it: a linker takes whatever file it is given (text as a
//! script, bitcode as code), lets a symbol of the object stand in for one of
//! the runner's without a word, and follows the instructions an object
//! carries. So the object must be a relocatable arm64 Mach-O file that
//! defines its entry for others, nothing else, and asks the linker for
//! nothing. What it says of itself must also be inside it (sections, names,
//! relocations): a linker takes that for granted.
//!
//! This keeps mistakes and smuggled link input out. It does not make the
//! code safe: once the app calls it, it may do what the app may.

/// What an object that passed ([`check`]) says of itself.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Object {
    /// The symbols it takes from elsewhere, sorted: each must be one of the
    /// system's ([`super::system`]).
    pub(crate) imports: Vec<String>,
    /// The sections whose code the system runs as the app starts, before the
    /// entry is called: C++'s static objects, Objective-C's categories.
    pub(crate) starts_by_itself: Vec<String>,
}

const MAGIC: u32 = 0xfeed_facf;
const ARM64: u32 = 0x0100_000c;
const RELOCATABLE: u32 = 1;

const SEGMENT: u32 = 0x19;
const SYMBOLS: u32 = 0x2;
const LINKER_OPTION: u32 = 0x2d;
const BUILD_VERSION: u32 = 0x32;
const MACOS: u32 = 1;
/// Load commands that only describe the object: the dynamic symbol table,
/// and the oldest macOS (its earlier form).
const DESCRIBING: &[u32] = &[0xb, 0x24];
/// Those that say where in the file a list is: function starts, data in code
/// and optimization hints.
const LISTS: &[u32] = &[0x26, 0x29, 0x2e];

/// The largest alignment a section may ask for, as a power of two.
const MOST_ALIGNED: u32 = 15;
/// Relocations: an address, one to subtract from the next one's, those that
/// take a number to add, and the one before them whose symbol is that number.
const ADDRESS: u32 = 0;
const SUBTRACTOR: u32 = 1;
const TAKE_ADDEND: &[u32] = &[2, 3, 4];
const ADDEND: u32 = 10;

/// A section, as the symbols and relocations refer to it.
struct Section {
    address: u64,
    size: u64,
    /// Where its relocations are in the file, and how many.
    relocations: (usize, usize),
}

/// Reads little-endian fields, `None` past the end.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn slice(self, at: usize, len: usize) -> Option<&'a [u8]> {
        self.0.get(at..at.checked_add(len)?)
    }

    fn u8(self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }

    fn u32(self, at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.slice(at, 4)?.try_into().ok()?))
    }

    fn u64(self, at: usize) -> Option<u64> {
        Some(u64::from_le_bytes(self.slice(at, 8)?.try_into().ok()?))
    }

    /// The text at `at` up to its NUL, which must be there.
    fn text(self, at: usize) -> Option<&'a str> {
        let rest = self.0.get(at..)?;
        std::str::from_utf8(&rest[..rest.iter().position(|b| *b == 0)?]).ok()
    }

    /// A name of up to 16 bytes, NUL padded.
    fn name(self, at: usize) -> Option<&'a str> {
        let name = self.slice(at, 16)?;
        let len = name.iter().position(|b| *b == 0).unwrap_or(16);
        std::str::from_utf8(&name[..len]).ok()
    }
}

/// Checks the object `bytes`, whose entry is the C function `entry`: what it
/// needs of the system, or why it is refused.
pub(crate) fn check(bytes: &[u8], entry: &str) -> Result<Object, String> {
    let file = Bytes(bytes);
    if file.u32(0) != Some(MAGIC) || file.u32(12) != Some(RELOCATABLE) {
        return Err("it is not a Mach-O object file".to_owned());
    }
    if file.u32(4) != Some(ARM64) {
        return Err("it is not for arm64".to_owned());
    }
    read(file, entry).unwrap_or_else(|| Err("the object file is damaged".to_owned()))
}

/// [`check`] past the header; `None` when a field is outside the file.
fn read(file: Bytes<'_>, entry: &str) -> Option<Result<Object, String>> {
    let mut object = Object::default();
    let mut table = None;
    let mut all: Option<Vec<Section>> = None;
    let mut at = 32_usize;
    for _ in 0..file.u32(16)? {
        let (command, size) = (file.u32(at)?, file.u32(at + 4)? as usize);
        // One of no size would be read for ever.
        if size < 8 {
            return None;
        }
        let command_bytes = Bytes(file.slice(at, size)?);
        match command {
            SEGMENT if all.is_none() => match sections(file, command_bytes, &mut object)? {
                Ok(found) => all = Some(found),
                Err(why) => return Some(Err(why)),
            },
            SEGMENT => return Some(Err("it has two segments".to_owned())),
            SYMBOLS if table.is_none() => table = Some(command_bytes),
            SYMBOLS => return Some(Err("it has two symbol tables".to_owned())),
            LINKER_OPTION => {
                return Some(Err(
                    "it carries instructions for the linker (LC_LINKER_OPTION)".to_owned(),
                ));
            }
            BUILD_VERSION if command_bytes.u32(8)? == MACOS => {}
            BUILD_VERSION => return Some(Err("it is not for macOS".to_owned())),
            known if DESCRIBING.contains(&known) => {}
            known if LISTS.contains(&known) => {
                file.slice(
                    command_bytes.u32(8)? as usize,
                    command_bytes.u32(12)? as usize,
                )?;
            }
            other => {
                return Some(Err(format!(
                    "it has a load command nsh does not know ({other:#x})"
                )));
            }
        }
        at = at.checked_add(size)?;
    }
    let Some(table) = table else {
        return Some(Err("it has no symbol table".to_owned()));
    };
    let all = all.unwrap_or_default();
    if let Err(why) = symbols(file, table, entry, &all, &mut object)? {
        return Some(Err(why));
    }
    relocations(file, &all, table)?;
    object.starts_by_itself.sort();
    object.starts_by_itself.dedup();
    object.imports.sort();
    object.imports.dedup();
    Some(Ok(object))
}

fn sections(
    file: Bytes<'_>,
    command: Bytes<'_>,
    object: &mut Object,
) -> Option<Result<Vec<Section>, String>> {
    let mut all = Vec::new();
    for i in 0..command.u32(64)? as usize {
        let at = 72 + i.checked_mul(80)?;
        let (section, segment) = (command.name(at)?, command.name(at + 16)?);
        let kind = command.u32(at + 64)? & 0xff;
        if segment == "__LLVM" || section == "__bitcode" {
            return Some(Err("it holds LLVM bitcode".to_owned()));
        }
        // S_INTERPOSING: replaces functions of the whole process.
        if kind == 0xd || section == "__interpose" {
            return Some(Err(
                "it replaces functions of the system (__interpose)".to_owned()
            ));
        }
        let runs = matches!(kind, 0x9 | 0xa | 0x15 | 0x16)
            || matches!(
                section,
                "__objc_nlclslist" | "__objc_catlist" | "__objc_nlcatlist"
            );
        if runs {
            object.starts_by_itself.push(section.to_owned());
        }
        let (address, size) = (command.u64(at + 32)?, command.u64(at + 40)?);
        address.checked_add(size)?;
        let relocations = (
            command.u32(at + 56)? as usize,
            command.u32(at + 60)? as usize,
        );
        // Zeros, of which the file has none to relocate, or bytes in it.
        if matches!(kind, 0x1 | 0xc | 0x12) {
            (relocations.1 == 0).then_some(())?;
        } else {
            file.slice(command.u32(at + 48)? as usize, usize::try_from(size).ok()?)?;
        }
        if command.u32(at + 52)? > MOST_ALIGNED {
            return Some(Err(format!(
                "its section {section} asks for an alignment above {}",
                1 << MOST_ALIGNED
            )));
        }
        all.push(Section {
            address,
            size,
            relocations,
        });
    }
    Some(Ok(all))
}

/// Whether every relocation is inside its section, names a symbol of `table`,
/// which was read ([`symbols`]), or a section, and has the one it goes with:
/// `None` when one does not.
fn relocations(file: Bytes<'_>, sections: &[Section], table: Bytes<'_>) -> Option<()> {
    let (symbols, count) = (table.u32(8)? as usize, table.u32(12)?);
    // Not a debugger's entry, which is no symbol to the linker.
    let is_symbol = |i: u32| {
        let kind = file.u8(symbols + i as usize * 16 + 4);
        i < count && kind.is_some_and(|kind| kind & 0xe0 == 0)
    };
    let mut bytes = 0_usize;
    for section in sections {
        let (at, count) = section.relocations;
        let list = Bytes(file.slice(at, count.checked_mul(8)?)?);
        // No two sections share a list, which would be read for each.
        bytes += list.0.len();
        (bytes <= file.0.len()).then_some(())?;
        for i in 0..count {
            let (address, about) = (list.u32(i * 8)?, list.u32(i * 8 + 4)?);
            let width = 1_u64 << ((about >> 25) & 3);
            // One with the top bit set is of a kind arm64 does not have.
            if address >> 31 != 0 || u64::from(address) + width > section.size {
                return None;
            }
            let (number, external) = (about & 0xff_ffff, about & (1 << 27) != 0);
            let known = match external {
                _ if about >> 28 == ADDEND => true,
                true => is_symbol(number),
                false => (1..=sections.len()).contains(&(number as usize)),
            };
            known.then_some(())?;
            // The linker takes the next one without looking whether there is one.
            let next: &[u32] = match about >> 28 {
                SUBTRACTOR => &[ADDRESS],
                ADDEND => TAKE_ADDEND,
                _ => continue,
            };
            let (next_address, about) = (list.u32(i * 8 + 8)?, list.u32(i * 8 + 12)?);
            (next_address == address && next.contains(&(about >> 28))).then_some(())?;
        }
    }
    Some(())
}

fn symbols(
    file: Bytes<'_>,
    table: Bytes<'_>,
    entry: &str,
    sections: &[Section],
    object: &mut Object,
) -> Option<Result<(), String>> {
    let (at, count) = (table.u32(8)? as usize, table.u32(12)? as usize);
    let strings = Bytes(file.slice(table.u32(16)? as usize, table.u32(20)? as usize)?);
    let list = Bytes(file.slice(at, count.checked_mul(16)?)?);
    let mut entries = 0;
    // Names may share bytes, but not so that reading them takes for ever.
    let mut left = strings.0.len().saturating_mul(16);
    for i in 0..count {
        let at = i * 16;
        let kind = list.u8(at + 4)?;
        // A debugger's entry, no symbol.
        if kind & 0xe0 != 0 {
            continue;
        }
        // A local one's is read by the linker too.
        let name = strings.text(list.u32(at)? as usize)?;
        left = left.checked_sub(name.len())?;
        let external = kind & 0x01 != 0;
        if kind & 0x0e == 0xe {
            let section = sections.get(usize::from(list.u8(at + 5)?).checked_sub(1)?)?;
            let past = list.u64(at + 8)?.checked_sub(section.address)?;
            (past <= section.size).then_some(())?;
        }
        match kind & 0x0e {
            // The linker reads these as global whether marked external or not.
            0x0 if list.u64(at + 8)? == 0 => object.imports.push(name.to_owned()),
            0x0 => return Some(Err(format!("it defines `{}` beside its entry", name))),
            // Defined in a section, or absolute. External ones are global
            // also when private (`hidden`): they are to the runner's link.
            0xe | 0x2 if !external => {}
            0xe if name.strip_prefix('_') == Some(entry) => entries += 1,
            0xe | 0x2 => return Some(Err(format!("it defines `{}` beside its entry", name))),
            _ => return Some(Err(format!("`{}` is a symbol of an unknown kind", name))),
        }
    }
    Some(if entries == 1 {
        Ok(())
    } else {
        Err(format!("it does not define its entry, `{entry}`"))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const ENTRY: &str = "nsh_nshm_acme";

    /// A symbol: its name, `n_type` and `n_value`.
    pub(crate) type Symbol<'a> = (&'a str, u8, u64);
    pub(crate) const GOOD: Symbol = ("_nsh_nshm_acme", 0x0f, 0);

    /// An object with `symbols` (in its first section, `__text`), more
    /// sections (section, segment, kind) and the load commands `extra`.
    pub(crate) fn object(
        symbols: &[Symbol],
        sections: &[(&str, &str, u32)],
        extra: &[u32],
    ) -> Vec<u8> {
        let mut commands: Vec<Vec<u8>> = Vec::new();
        let sections = [&[("__text", "__TEXT", 0)], sections].concat();
        let mut segment = vec![0_u8; 72 + 80 * sections.len()];
        segment[64..68].copy_from_slice(&(sections.len() as u32).to_le_bytes());
        for (i, (section, name, kind)) in sections.iter().enumerate() {
            let at = 72 + 80 * i;
            segment[at..at + section.len()].copy_from_slice(section.as_bytes());
            segment[at + 16..at + 16 + name.len()].copy_from_slice(name.as_bytes());
            segment[at + 40..at + 48].copy_from_slice(&32_u64.to_le_bytes());
            segment[at + 64..at + 68].copy_from_slice(&kind.to_le_bytes());
        }
        commands.push(command(SEGMENT, segment));
        // The platform of a build version is macOS.
        let body = [0, 0, MACOS, 0].map(u32::to_le_bytes).concat();
        commands.extend(extra.iter().map(|c| command(*c, body.clone())));
        let end = 32 + commands.iter().map(Vec::len).sum::<usize>() + 24;
        let mut list = Vec::new();
        let mut strings = vec![0_u8];
        for (name, kind, value) in symbols {
            list.extend((strings.len() as u32).to_le_bytes());
            list.extend([*kind, 1, 0, 0]);
            list.extend(value.to_le_bytes());
            strings.extend(name.as_bytes());
            strings.push(0);
        }
        let mut table = vec![0_u8; 8];
        for field in [end, symbols.len(), end + list.len(), strings.len()] {
            table.extend((field as u32).to_le_bytes());
        }
        commands.push(command(SYMBOLS, table));
        let mut out = Vec::new();
        for field in [MAGIC, ARM64, 0, RELOCATABLE, commands.len() as u32, 0, 0, 0] {
            out.extend(field.to_le_bytes());
        }
        out.extend(commands.concat());
        out.extend(list);
        out.extend(strings);
        out
    }

    fn command(id: u32, mut bytes: Vec<u8>) -> Vec<u8> {
        let size = bytes.len() as u32;
        bytes[..4].copy_from_slice(&id.to_le_bytes());
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes
    }

    fn refused(bytes: &[u8]) -> String {
        check(bytes, ENTRY).unwrap_err()
    }

    #[test]
    fn an_object_with_only_its_entry_passes_with_what_it_needs() {
        let bytes = object(
            &[
                ("_write", 0x01, 0),
                ("_open", 0x01, 0),
                GOOD,
                ("_local", 0x0e, 8),
                // "was a private external": local once prelinked.
                ("_was_hidden", 0x1e, 16),
                ("a stab", 0x64, 0),
            ],
            &[("__mod_init_func", "__DATA", 9)],
            &[0x32],
        );
        assert_eq!(
            check(&bytes, ENTRY),
            Ok(Object {
                imports: vec!["_open".to_owned(), "_write".to_owned()],
                starts_by_itself: vec!["__mod_init_func".to_owned()],
            })
        );
    }

    #[test]
    fn other_global_symbols_are_refused() {
        // External, private external, absolute, common.
        for symbol in [
            ("_verify", 0x0f, 0),
            ("_verify", 0x1f, 0),
            ("_verify", 0x03, 0),
            ("_verify", 0x01, 8),
            ("_verify", 0x00, 8),
        ] {
            let why = refused(&object(&[GOOD, symbol], &[], &[]));
            assert_eq!(why, "it defines `_verify` beside its entry");
        }
        // An alias of another symbol.
        assert!(refused(&object(&[GOOD, ("_verify", 0x0b, 0)], &[], &[])).contains("unknown kind"));
    }

    #[test]
    fn an_undefined_symbol_is_an_import_whether_external_or_not() {
        let bytes = object(&[GOOD, ("_verify", 0x00, 0)], &[], &[]);
        assert_eq!(check(&bytes, ENTRY).unwrap().imports, ["_verify"]);
    }

    #[test]
    fn the_entry_must_be_defined_once() {
        for symbols in [&[][..], &[("_nsh_nshm_acme", 0x01, 0)], &[GOOD, GOOD]] {
            assert!(refused(&object(symbols, &[], &[])).contains("does not define its entry"));
        }
    }

    #[test]
    fn what_instructs_the_linker_is_refused() {
        assert!(refused(&object(&[GOOD], &[], &[LINKER_OPTION])).contains("LC_LINKER_OPTION"));
        assert!(refused(&object(&[GOOD], &[], &[0x7777])).contains("does not know (0x7777)"));
        let bitcode = object(&[GOOD], &[("__bitcode", "__LLVM", 0)], &[]);
        assert!(refused(&bitcode).contains("bitcode"));
        let interpose = object(&[GOOD], &[("__interpose", "__DATA", 0)], &[]);
        assert!(refused(&interpose).contains("__interpose"));
    }

    #[test]
    fn other_files_are_refused() {
        for bytes in [
            &b""[..],
            b"INPUT(/tmp/other.o)",
            b"BC\xc0\xde",
            b"!<arch>\n",
        ] {
            assert_eq!(refused(bytes), "it is not a Mach-O object file");
        }
        let mut intel = object(&[GOOD], &[], &[]);
        intel[4..8].copy_from_slice(&0x0100_0007_u32.to_le_bytes());
        assert_eq!(refused(&intel), "it is not for arm64");
        let mut ios = object(&[GOOD], &[], &[BUILD_VERSION]);
        ios[32 + 72 + 80 + 8] = 2;
        assert_eq!(refused(&ios), "it is not for macOS");
    }

    /// The linker takes it for granted that these are inside.
    #[test]
    fn what_points_outside_the_object_is_refused() {
        let with = |at: usize, value: u32| {
            let mut bytes = object(&[GOOD, ("_local", 0x0e, 8)], &[], &[]);
            // A relocation of the local symbol's address, at the end.
            let end = bytes.len() as u32;
            bytes.extend(
                [16_u32, 3 << 25 | 1 << 27 | 1]
                    .map(u32::to_le_bytes)
                    .concat(),
            );
            bytes[SECTION + 56..SECTION + 60].copy_from_slice(&end.to_le_bytes());
            bytes[SECTION + 60..SECTION + 64].copy_from_slice(&1_u32.to_le_bytes());
            let at = if at >= RELOCATION {
                at - RELOCATION + end as usize
            } else {
                at
            };
            if at > 0 {
                bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            bytes
        };
        const SECTION: usize = 32 + 72;
        const RELOCATION: usize = 1 << 20;
        // Past the segment and the symbol table's command: the second symbol.
        const LOCAL: usize = SECTION + 80 + 24 + 16;
        assert!(check(&with(0, 0), ENTRY).is_ok());
        for (what, at, value) in [
            ("a section's size", SECTION + 40, 1 << 20),
            ("its place in the file", SECTION + 48, 1 << 20),
            ("its relocations", SECTION + 56, 1 << 20),
            ("how many they are", SECTION + 60, 2),
            ("a local symbol's name", LOCAL, 1 << 20),
            ("its section", LOCAL + 4, 0x020e),
            ("its address", LOCAL + 8, 33),
            ("a relocation's address", RELOCATION, 25),
            ("its symbol", RELOCATION + 4, 3 << 25 | 1 << 27 | 2),
            ("a debugger's entry", LOCAL + 4, 0x64),
            ("its section, 0", RELOCATION + 4, 3 << 25),
            ("its section, 2", RELOCATION + 4, 3 << 25 | 2),
            (
                "one to subtract, alone",
                RELOCATION + 4,
                1 << 28 | 3 << 25 | 1 << 27 | 1,
            ),
            ("one to add, alone", RELOCATION + 4, 10 << 28 | 2 << 25),
            ("one of a section of zeros", SECTION + 64, 1),
        ] {
            assert_eq!(
                refused(&with(at, value)),
                "the object file is damaged",
                "{what}"
            );
        }
    }

    /// Relocations that go together, a symbol at the end of its section, and
    /// what is large but not damaged.
    #[test]
    fn what_a_linker_writes_is_accepted() {
        let with = |relocations: &[[u32; 2]], align: u32| {
            let mut bytes = object(&[GOOD, ("_end", 0x0e, 32)], &[("__bss", "__DATA", 1)], &[]);
            let end = bytes.len() as u32;
            bytes.extend(
                relocations
                    .as_flattened()
                    .iter()
                    .flat_map(|n| n.to_le_bytes()),
            );
            for (at, value) in [(52, align), (56, end), (60, relocations.len() as u32)] {
                bytes[104 + at..108 + at].copy_from_slice(&value.to_le_bytes());
            }
            check(&bytes, ENTRY).map(|_| ())
        };
        const SYMBOL: u32 = 1 << 27 | 1;
        let subtract = [[24, 1 << 28 | 3 << 25 | SYMBOL], [24, 3 << 25 | SYMBOL]];
        let add = [
            [4, 10 << 28 | 2 << 25 | 0xff_ffff],
            [4, 3 << 28 | 1 << 24 | 2 << 25 | SYMBOL],
        ];
        assert_eq!(with(&subtract, 0), Ok(()));
        assert_eq!(with(&add, 15), Ok(()));
        assert_eq!(with(&[[0, 3 << 25 | 2]], 0), Ok(()));
        // Each needs its own second one, at the same address.
        let damaged = Err("the object file is damaged".to_owned());
        assert_eq!(with(&[subtract[0], add[1]], 0), damaged);
        assert_eq!(with(&[add[0], subtract[1]], 0), damaged);
        assert_eq!(with(&[subtract[0], [16, 3 << 25 | SYMBOL]], 0), damaged);
        assert_eq!(
            with(&[], 16).unwrap_err(),
            "its section __text asks for an alignment above 32768"
        );
    }

    /// Lists and names that many share would take minutes to read.
    #[test]
    fn what_is_shared_too_often_is_refused() {
        let long = "x".repeat(4096);
        let mut bytes = object(
            &[
                &[GOOD, (long.as_str(), 0x01, 0)][..],
                &[("_a", 0x01, 0); 40],
            ]
            .concat(),
            &[],
            &[],
        );
        assert!(check(&bytes, ENTRY).is_ok());
        let name = 32 + 72 + 80 + 24 + 16;
        for i in 1..41 {
            bytes.copy_within(name..name + 4, name + i * 16);
        }
        assert_eq!(refused(&bytes), "the object file is damaged");

        let mut bytes = object(&[GOOD], &[("__a", "__DATA", 0), ("__b", "__DATA", 0)], &[]);
        let end = bytes.len() as u32;
        let list = bytes.len() / 8 + 8;
        bytes.extend([0, 3 << 25 | 1].map(u32::to_le_bytes).concat().repeat(list));
        for (section, count) in [(0, list as u32), (1, 0), (2, 0)] {
            let at = 104 + 80 * section + 56;
            bytes[at..at + 4].copy_from_slice(&end.to_le_bytes());
            bytes[at + 4..at + 8].copy_from_slice(&count.to_le_bytes());
        }
        assert!(check(&bytes, ENTRY).is_ok());
        for section in 1..3 {
            let at = 104 + 80 * section + 60;
            bytes[at..at + 4].copy_from_slice(&(list as u32).to_le_bytes());
        }
        assert_eq!(refused(&bytes), "the object file is damaged");
    }

    /// Any prefix and any changed byte is read or refused, never a panic or
    /// a loop without end.
    #[test]
    fn a_damaged_object_does_not_panic() {
        let good = object(&[GOOD, ("_open", 0x01, 0)], &[], &[0x32]);
        assert!(check(&good, ENTRY).is_ok());
        for len in 0..good.len() {
            assert!(check(&good[..len], ENTRY).is_err(), "{len} bytes");
        }
        for at in 0..good.len() {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut bytes = good.clone();
                bytes[at] = value;
                let _ = check(&bytes, ENTRY);
            }
        }
    }
}
