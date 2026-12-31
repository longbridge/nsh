// A stub of a shared library: what a linker reads of it (its name, symbols
// and their versions) without its code. The link kit has glibc's (link-kit.js),
// so that a packaged app needs the glibc the release was built with. The
// linker binds each symbol to its newest version in the library it reads, so
// this machine's own glibc would make the app need one as new.
//
// Every section keeps its header, as a symbol names its section by index and
// a variable the program copies takes its alignment from there; the program
// headers say which of those variables are read-only.
const STRTAB = 3, DYNAMIC = 6, NOBITS = 8, DYNSYM = 11;
const VERDEF = 0x6ffffffd, VERNEED = 0x6ffffffe, VERSYM = 0x6fffffff;
const KEPT = new Set([STRTAB, DYNAMIC, DYNSYM, VERDEF, VERNEED, VERSYM]);
const EHDR = 64, PHDR = 56, SHDR = 64;

// glibc's own libraries, by their runtime file.
const isGlibc = name =>
  /^(lib(c|m|mvec|pthread|dl|rt|util|resolv|anl)\.so\.\d+|ld-linux[\w-]*\.so\.\d+)$/.test(name);

// The stub of `elf`, the bytes of a 64-bit little-endian shared library.
const stub = elf => {
  if (elf.toString('latin1', 0, 6) !== '\x7fELF\x02\x01') throw new Error('not a 64-bit little-endian ELF file');
  const at = Number(elf.readBigUInt64LE(0x28)), count = elf.readUInt16LE(0x3c);
  const phAt = Number(elf.readBigUInt64LE(0x20)), phCount = elf.readUInt16LE(0x38);
  const header = Buffer.from(elf.subarray(0, EHDR));
  const segments = Buffer.from(elf.subarray(phAt, phAt + phCount * PHDR));
  const sections = Buffer.from(elf.subarray(at, at + count * SHDR));
  const parts = [header, segments];
  let end = EHDR + segments.length;
  const add = bytes => {
    const pad = -end & 7;
    parts.push(Buffer.alloc(pad), bytes);
    const start = end + pad;
    end = start + bytes.length;
    return start;
  };
  for (let i = 1; i < count; i++) {
    const s = sections.subarray(i * SHDR, (i + 1) * SHDR);
    const type = s.readUInt32LE(4);
    const offset = Number(s.readBigUInt64LE(0x18)), size = Number(s.readBigUInt64LE(0x20));
    if (KEPT.has(type)) {
      s.writeBigUInt64LE(BigInt(add(elf.subarray(offset, offset + size))), 0x18);
    } else {
      s.writeUInt32LE(NOBITS, 4);
      s.writeBigUInt64LE(0n, 0x18);
    }
  }
  // The segments' contents are not here.
  for (let i = 0; i < phCount; i++) {
    segments.writeBigUInt64LE(0n, i * PHDR + 0x08);
    segments.writeBigUInt64LE(0n, i * PHDR + 0x20);
  }
  header.writeBigUInt64LE(BigInt(EHDR), 0x20);
  header.writeBigUInt64LE(BigInt(add(sections)), 0x28);
  return Buffer.concat(parts);
};

module.exports = { isGlibc, stub };
