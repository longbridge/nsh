// Ties each function's exception table to the function in the ELF object
// `file` (rewritten in place), so that `--gc-sections` drops both together.
// Used by the link kits of Linux and Android.
//
// LLVM gives `.gcc_except_table.<function>` the flag that says so,
// SHF_LINK_ORDER, only for an assembler known to be binutils 2.36 or later,
// which rustc has no option for. Without it `ld.lld` keeps every table that
// `.eh_frame` names, also of functions it drops: 1 MB of an app's executable.
// (Android's ARMv7 has `.ARM.extab` instead, which goes with its function.)
const fs = require('fs');

const SHF_LINK_ORDER = 0x80, SHF_GROUP = 0x200, SHN_XINDEX = 0xffff;
const TABLE = '.gcc_except_table.';

// Returns how many tables were tied to their function.
module.exports = file => {
  const b = fs.readFileSync(file);
  if (b.toString('latin1', 0, 4) !== '\x7fELF' || b[5] !== 1) throw new Error(`${file}: not a little-endian ELF object`);
  const wide = b[4] === 2;
  const word = at => (wide ? Number(b.readBigUInt64LE(at)) : b.readUInt32LE(at));
  const headers = word(wide ? 40 : 32), each = b.readUInt16LE(wide ? 58 : 46);
  // Where a section header has its flags, offset, size and link.
  const [FLAGS, OFFSET, SIZE, LINK] = wide ? [8, 24, 32, 40] : [8, 16, 20, 24];
  // More sections than the ELF header has room for: the first one has the numbers.
  const count = b.readUInt16LE(wide ? 60 : 48) || word(headers + SIZE);
  let names = b.readUInt16LE(wide ? 62 : 50);
  if (names === SHN_XINDEX) names = b.readUInt32LE(headers + LINK);
  const strings = word(headers + names * each + OFFSET);

  const functions = new Map(), tables = [];
  for (let i = 1; i < count; i++) {
    const at = headers + i * each;
    const start = strings + b.readUInt32LE(at);
    const name = b.toString('latin1', start, b.indexOf(0, start));
    if (name.startsWith(TABLE)) tables.push([at, name.slice(TABLE.length)]);
    const code = /^\.text\.(?:(?:unlikely|hot|startup|exit)\.)?(.+)$/.exec(name);
    // Two of one name: no telling whose table it is.
    if (code) functions.set(code[1], functions.has(code[1]) ? 0 : i);
  }
  let tied = 0;
  for (const [at, name] of tables) {
    const flags = b.readUInt32LE(at + FLAGS), code = functions.get(name);
    if (!code || flags & (SHF_LINK_ORDER | SHF_GROUP)) continue;
    b.writeUInt32LE(flags | SHF_LINK_ORDER, at + FLAGS);
    b.writeUInt32LE(code, at + LINK);
    tied++;
  }
  fs.writeFileSync(file, b);
  return tied;
};
