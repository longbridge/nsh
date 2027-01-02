//! Looks at path data with a bit for each byte, 64 at a time. To compare bytes with
//! those before them is a shift then, and an addition goes from the start of a number
//! to its end.

#[cfg(target_arch = "aarch64")]
use std::arch::aarch64::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

use super::{Data, FEW_CURVES, LOT, adds_up, find_in, has_distance, read_number};

/// `bits`, each `count` places after where it was. `before` are those of the lot before.
#[inline(always)]
fn after(bits: u64, before: u64, count: u32) -> u64 {
    bits << count | before >> (u64::BITS - count)
}

/// The fewest bytes that [`Lot::short`] takes.
#[cfg(target_arch = "x86_64")]
pub(super) const LEAST: usize = 16;

/// Whether `look` is true for one of the lots of `data`. It has the bits for the bytes
/// of a lot that are something, the first one in the lowest bit.
#[inline(always)]
fn any_lot<const WIDE: bool>(data: Data<'_>, mut look: impl Look<WIDE>) -> bool {
    #[cfg(target_arch = "x86_64")]
    if WIDE && (LEAST..=LOT).contains(&data.bytes.len()) {
        return look.look(Lot::short(data.bytes), 0);
    }
    let (lots, rest) = data.bytes.as_chunks::<LOT>();
    for (at, bytes) in lots.iter().enumerate() {
        if look.look(Lot::new(bytes, 0), LOT * at) {
            return true;
        }
    }
    if rest.is_empty() {
        return false;
    }
    let at = data.bytes.len() - rest.len();
    match (data.bytes.last_chunk(), data.padded) {
        // Those that were looked at already are shifted out.
        (Some(bytes), _) => look.look(Lot::new(bytes, LOT - rest.len()), at),
        // A closure would be left as a function of its own, without AVX2.
        (None, Some(padded)) => match padded.first_chunk() {
            Some(bytes) => look.look(Lot::new(bytes, 0), at),
            None => true,
        },
        (None, None) => true,
    }
}

/// What [`any_lot`] asks about each lot. No closure, which would be left as a function of
/// its own, without AVX2 and with all this in memory.
trait Look<const WIDE: bool> {
    /// `lot` is the one from the byte `at` on.
    fn look(&mut self, lot: Lot<WIDE>, at: usize) -> bool;
}

/// The bytes of a lot, as the processor has them.
#[cfg(target_arch = "aarch64")]
type Parts = uint8x16x4_t;
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
struct Parts {
    /// Those for all processors, and what has them for AVX2. The others are zeros.
    plain: [__m128i; 4],
    wide: [__m256i; 2],
}
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
type Parts = [u8; LOT];

/// `WIDE` tells that the processor has AVX2: only code for it may make one.
#[derive(Clone, Copy)]
struct Lot<const WIDE: bool> {
    parts: Parts,
    last: u8,
    /// The bytes to leave out.
    skip: usize,
    /// Where the second half starts.
    #[cfg(target_arch = "x86_64")]
    half: usize,
}

impl<const WIDE: bool> Lot<WIDE> {
    #[inline(always)]
    fn digits(self) -> u64 {
        self.below(b'0', 10)
    }
}

/// The bits `OF` of each byte of `first`, and the others of `second`. The compiler makes
/// three instructions of what the standard library has for this one, as it sees which
/// bits they are.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
fn either<const OF: u8>(mut first: uint8x16_t, second: uint8x16_t) -> uint8x16_t {
    // SAFETY: this reads and sets vectors and nothing else.
    unsafe {
        std::arch::asm!(
            "bif {:v}.16b, {:v}.16b, {:v}.16b",
            inout(vreg) first, in(vreg) second, in(vreg) vdupq_n_u8(OF),
            options(pure, nomem, nostack, preserves_flags)
        );
    }
    first
}

/// On arm64.
#[cfg(target_arch = "aarch64")]
impl<const WIDE: bool> Lot<WIDE> {
    #[inline(always)]
    fn new(bytes: &[u8; LOT], skip: usize) -> Self {
        Self {
            // The first vector has the first byte of each four, and so on.
            // SAFETY: a lot has as many bytes as four vectors, and all processors for
            // arm64 that NSH is built for have NEON.
            parts: unsafe { vld4q_u8(bytes.as_ptr()) },
            last: bytes[LOT - 1],
            skip,
        }
    }

    #[inline(always)]
    fn equal(self, byte: u8) -> u64 {
        // SAFETY: as above.
        self.bits(|part| unsafe { vceqq_u8(part, vdupq_n_u8(byte)) })
    }

    /// The bytes from `first` on, `count` of them.
    #[inline(always)]
    fn below(self, first: u8, count: u8) -> u64 {
        // SAFETY: as above.
        self.bits(|part| unsafe { vcltq_u8(vsubq_u8(part, vdupq_n_u8(first)), vdupq_n_u8(count)) })
    }

    /// The letters, and others that are in no path: those with a bit that no digit, sign
    /// or space has.
    #[inline(always)]
    fn letters(self) -> u64 {
        // SAFETY: as above.
        self.bits(|part| unsafe { vtstq_u8(part, vdupq_n_u8(0x40)) })
    }

    /// Those that are `byte` but for the bits `but`.
    #[inline(always)]
    fn equal_but(self, but: u8, byte: u8) -> u64 {
        // SAFETY: as above.
        self.bits(|part| unsafe { vceqq_u8(vbicq_u8(part, vdupq_n_u8(but)), vdupq_n_u8(byte)) })
    }

    /// A plus, and the digits up to 7: what an exponent may start with.
    #[inline(always)]
    fn of_exponents(self) -> u64 {
        // From the plus on.
        const WANTED: [u8; 16] = {
            let mut wanted = [0; 16];
            wanted[0] = !0;
            let mut at = b'0' - b'+';
            while at <= b'7' - b'+' {
                wanted[at as usize] = !0;
                at += 1;
            }
            wanted
        };
        // SAFETY: as above, and there are as many as a vector has. A place after them
        // is none.
        self.bits(|part| unsafe {
            vqtbl1q_u8(vld1q_u8(WANTED.as_ptr()), vsubq_u8(part, vdupq_n_u8(b'+')))
        })
    }

    /// The bits of the bytes for which `look` returns all bits. It returns none for the
    /// others.
    #[inline(always)]
    fn bits(self, look: impl Fn(uint8x16_t) -> uint8x16_t) -> u64 {
        let uint8x16x4_t(a, b, c, d) = self.parts;
        // SAFETY: as above.
        let bits = unsafe {
            // Each half of a byte gets the bits of four bytes in a row, then the halves
            // that differ are put together.
            let pairs = either::<0x55>(look(a), look(b));
            let others = either::<0x55>(look(c), look(d));
            let fours = either::<0x33>(pairs, others);
            let bits = vshrn_n_u16::<4>(vreinterpretq_u16_u8(fours));
            vget_lane_u64::<0>(vreinterpret_u64_u8(bits))
        };
        bits >> self.skip
    }
}

#[cfg(not(target_arch = "aarch64"))]
impl<const WIDE: bool> Lot<WIDE> {
    /// A plus, and the digits up to 7: what an exponent may start with.
    #[inline(always)]
    fn of_exponents(self) -> u64 {
        self.below(b'0', 8) | self.equal(b'+')
    }

    /// The letters, and others that are in no path.
    #[inline(always)]
    fn letters(self) -> u64 {
        self.below(b'A', b'z' - b'A' + 1)
    }
}

/// On x86-64, 32 bytes at a time with AVX2, else 16, which all of them have.
#[cfg(target_arch = "x86_64")]
impl<const WIDE: bool> Lot<WIDE> {
    #[inline(always)]
    fn new(bytes: &[u8; LOT], skip: usize) -> Self {
        // SAFETY: zeros are a vector. A lot has as many bytes as four of 16 or two of 32. All
        // processors for x86-64 have SSE2, and one has AVX2 where `WIDE` is true.
        let parts = unsafe {
            let mut parts: Parts = std::mem::zeroed();
            // No `map`, the closure of which would be left as a function.
            if WIDE {
                let from: *const __m256i = bytes.as_ptr().cast();
                parts.wide = [_mm256_loadu_si256(from), _mm256_loadu_si256(from.add(1))];
            } else {
                let from: *const __m128i = bytes.as_ptr().cast();
                parts.plain = [
                    _mm_loadu_si128(from),
                    _mm_loadu_si128(from.add(1)),
                    _mm_loadu_si128(from.add(2)),
                    _mm_loadu_si128(from.add(3)),
                ];
            }
            parts
        };
        Self {
            parts,
            last: bytes[LOT - 1],
            skip,
            half: LOT / 2,
        }
    }

    /// All of `bytes`, which are [`LEAST`] to [`LOT`], and zeros after them. The second
    /// half has the last ones, some of which the first one may have too.
    #[inline(always)]
    fn short(bytes: &[u8]) -> Self {
        assert!(WIDE && (LEAST..=LOT).contains(&bytes.len()));
        let from = bytes.as_ptr();
        // SAFETY: zeros are a vector, there are as many bytes as are read, and the processor
        // has AVX2.
        let (parts, half) = unsafe {
            let mut parts: Parts = std::mem::zeroed();
            let half = if bytes.len() < LOT / 2 {
                let half = bytes.len() - 16;
                parts.wide = [
                    _mm256_zextsi128_si256(_mm_loadu_si128(from.cast())),
                    _mm256_zextsi128_si256(_mm_loadu_si128(from.add(half).cast())),
                ];
                half
            } else {
                let half = bytes.len() - LOT / 2;
                parts.wide = [
                    _mm256_loadu_si256(from.cast()),
                    _mm256_loadu_si256(from.add(half).cast()),
                ];
                half
            };
            (parts, half)
        };
        Self {
            parts,
            // No other one is after it.
            last: 0,
            skip: 0,
            half,
        }
    }

    #[inline(always)]
    fn equal(self, byte: u8) -> u64 {
        if WIDE {
            // SAFETY: as above.
            return unsafe {
                let byte = _mm256_set1_epi8(byte as i8);
                let [first, second] = self.parts.wide;
                self.join(
                    _mm256_cmpeq_epi8(first, byte),
                    _mm256_cmpeq_epi8(second, byte),
                )
            };
        }
        // SAFETY: as above.
        self.bits(|part| unsafe { _mm_cmpeq_epi8(part, _mm_set1_epi8(byte as i8)) })
    }

    /// The bytes from `first` on, `count` of them.
    #[inline(always)]
    fn below(self, first: u8, count: u8) -> u64 {
        // There is no comparison of numbers without a sign.
        if WIDE {
            // SAFETY: as above.
            return unsafe {
                let (least, most) = (
                    _mm256_set1_epi8(first as i8),
                    _mm256_set1_epi8(count as i8 - 1),
                );
                let [first, second] = self.parts.wide;
                let (first, second) = (
                    _mm256_sub_epi8(first, least),
                    _mm256_sub_epi8(second, least),
                );
                self.join(
                    _mm256_cmpeq_epi8(_mm256_min_epu8(first, most), first),
                    _mm256_cmpeq_epi8(_mm256_min_epu8(second, most), second),
                )
            };
        }
        // SAFETY: as above.
        self.bits(|part| unsafe {
            let part = _mm_sub_epi8(part, _mm_set1_epi8(first as i8));
            _mm_cmpeq_epi8(_mm_min_epu8(part, _mm_set1_epi8(count as i8 - 1)), part)
        })
    }

    /// Those that are `byte` but for the bits `but`.
    #[inline(always)]
    fn equal_but(self, but: u8, byte: u8) -> u64 {
        if WIDE {
            // SAFETY: as above.
            return unsafe {
                let (but, byte) = (_mm256_set1_epi8(but as i8), _mm256_set1_epi8(byte as i8));
                let [first, second] = self.parts.wide;
                self.join(
                    _mm256_cmpeq_epi8(_mm256_andnot_si256(but, first), byte),
                    _mm256_cmpeq_epi8(_mm256_andnot_si256(but, second), byte),
                )
            };
        }
        // SAFETY: as above.
        self.bits(|part| unsafe {
            let part = _mm_andnot_si128(_mm_set1_epi8(but as i8), part);
            _mm_cmpeq_epi8(part, _mm_set1_epi8(byte as i8))
        })
    }

    /// The highest bit of each byte of both halves. With AVX2 there are no closures, some of
    /// which would be left as functions.
    #[inline(always)]
    fn join(self, first: __m256i, second: __m256i) -> u64 {
        // SAFETY: as above.
        let (first, second) =
            unsafe { (_mm256_movemask_epi8(first), _mm256_movemask_epi8(second)) };
        (u64::from(second as u32) << self.half | u64::from(first as u32)) >> self.skip
    }

    /// The highest bit of each byte that `look` returns.
    #[inline(always)]
    fn bits(self, look: impl Fn(__m128i) -> __m128i) -> u64 {
        debug_assert!(!WIDE, "it has no such parts");
        let bits = self.parts.plain.iter().rev().fold(0, |bits, part| {
            // SAFETY: as above.
            bits << 16 | u64::from(unsafe { _mm_movemask_epi8(look(*part)) } as u16)
        });
        bits >> self.skip
    }
}

/// On all others.
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
impl<const WIDE: bool> Lot<WIDE> {
    #[inline(always)]
    fn new(bytes: &[u8; LOT], skip: usize) -> Self {
        Self {
            parts: *bytes,
            last: bytes[LOT - 1],
            skip,
        }
    }

    #[inline(always)]
    fn equal(self, byte: u8) -> u64 {
        self.bits(|other| other == byte)
    }

    /// The bytes from `first` on, `count` of them.
    #[inline(always)]
    fn below(self, first: u8, count: u8) -> u64 {
        self.bits(|byte| byte.wrapping_sub(first) < count)
    }

    /// Those that are `byte` but for the bits `but`.
    #[inline(always)]
    fn equal_but(self, but: u8, byte: u8) -> u64 {
        self.bits(|other| other & !but == byte)
    }

    #[inline(always)]
    fn bits(self, look: impl Fn(u8) -> bool) -> u64 {
        let bytes = self.parts.iter().rev();
        bytes.fold(0, |bits, byte| bits << 1 | u64::from(look(*byte))) >> self.skip
    }
}

/// Where runs of bits end.
#[derive(Default)]
struct Ends(bool);

impl Ends {
    /// The first place after each run of `bits` that has one of `marks`, which are all
    /// in runs, and up to one in each. A run may go on in the next lot. Some of `bits` are
    /// in it too: to be used for what has none of those.
    #[inline(always)]
    fn after(&mut self, bits: u64, marks: u64) -> u64 {
        #[cfg(target_arch = "x86_64")]
        {
            // One instruction, which the compiler does not make of two additions.
            let mut sum = 0;
            self.0 = _addcarry_u64(self.0.into(), bits, marks, &mut sum) != 0;
            sum
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let (sum, is_over) = bits.overflowing_add(marks);
            let (sum, goes_on) = sum.overflowing_add(self.0.into());
            self.0 = is_over | goes_on;
            sum
        }
    }
}

/// Whether some number of `data` may be 2e8 or more, or a radius of an arc less than 1
/// and not 0. It is true for a few others, as any number less than 1 may be a radius,
/// but for one that touches the flags before it. `has_exponent` tells whether there may
/// be an exponent.
#[inline(always)]
pub(super) fn has_wide_numbers<const WIDE: bool>(data: Data<'_>, has_exponent: bool) -> bool {
    match has_exponent {
        true => any_lot::<WIDE>(data, Wide::<true>::new(data.bytes)),
        false => any_lot::<WIDE>(data, Wide::<false>::new(data.bytes)),
    }
}

/// Looks for the numbers of [`has_wide_numbers`].
#[derive(Default)]
struct Wide<'a, const HAS_EXPONENT: bool> {
    data: &'a [u8],
    /// What the lot before has: digits, two and four in a row, points, and the first
    /// digits of numbers that do not start with a point.
    digits: u64,
    pairs: u64,
    fours: u64,
    points: u64,
    starts: u64,
    /// Numbers of two digits or more before the point, digits after one, and zeros
    /// that a number starts with.
    numbers: Ends,
    parts: Ends,
    zeros: Ends,
    exponents: Exponents,
}

impl<'a, const HAS_EXPONENT: bool> Wide<'a, HAS_EXPONENT> {
    #[inline(always)]
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            ..Self::default()
        }
    }

    /// Whether one of `numbers`, which are of nine digits at least and have the ninth
    /// there from `at` on, may be 2e8 or more. Those of ten that start with two flags,
    /// the first of them 0, are less: an arc may have no space after its flags.
    #[inline(always)]
    fn has_long(&self, mut numbers: u64, at: usize) -> bool {
        while numbers != 0 {
            let ninth = at + numbers.trailing_zeros() as usize;
            let is_digit = |at| self.data.get(at).is_some_and(u8::is_ascii_digit);
            let has_flags = matches!(self.data[ninth - 8..], [b'0', b'0' | b'1', ..]);
            if !has_flags || (is_digit(ninth + 1) && is_digit(ninth + 2)) {
                return true;
            }
            numbers &= numbers - 1;
        }
        false
    }
}

impl<const WIDE: bool, const HAS_EXPONENT: bool> Look<WIDE> for Wide<'_, HAS_EXPONENT> {
    #[inline(always)]
    fn look(&mut self, lot: Lot<WIDE>, at: usize) -> bool {
        let (digits, points) = (lot.digits(), lot.equal(b'.'));
        let number = digits | points;
        // If the ninth is a digit too, it is 1e8 or more.
        let starts = digits & !after(number, self.digits | self.points, 1);
        let pairs = digits & after(digits, self.digits, 1);
        let fours = pairs & after(pairs, self.pairs, 2);
        let long = fours & after(fours, self.fours, 4) & after(starts, self.starts, 8);
        if long != 0 && self.has_long(long, at) {
            return true;
        }
        let mut found = 0;
        let mut parts = digits & after(points, self.points, 1);
        let mut zeros = None;
        if HAS_EXPONENT {
            let powers = lot.equal_but(0x20, b'E');
            // Before one is a single digit, and what follows the point.
            let seconds = digits & after(starts, self.starts, 1);
            found |= self.numbers.after(number, seconds) & powers;
            if powers | self.exponents.powers != 0 {
                let zeros = *zeros.insert(lot.equal(b'0'));
                let (firsts, is_other) = self.exponents.look(lot, digits, zeros, powers);
                found |= is_other;
                // What is after one is another number.
                parts |= firsts;
            }
        }
        // A point after no digit starts a number less than 1, and so does one after
        // another with digits between them.
        if HAS_EXPONENT || points | parts != 0 || self.parts.0 {
            found |= points & !after(digits, self.digits, 1);
            found |= self.parts.after(digits, parts) & points;
        }
        // So do zeros before one.
        if HAS_EXPONENT || points != 0 || self.zeros.0 || lot.last == b'0' {
            let zeros = zeros.unwrap_or_else(|| lot.equal(b'0'));
            found |= self.zeros.after(zeros, zeros & starts) & points;
        }
        (self.digits, self.pairs, self.fours) = (digits, pairs, fours);
        (self.points, self.starts) = (points, starts);
        found != 0
    }
}

/// Whether no arc of `data` is far from round, or a number so large that one has a
/// radius of more than 6e16. An arc with two radii that are the same grows no farther
/// than it reaches, whatever they are, so this tells of small ones and of large
/// coordinates what [`has_wide_numbers`] does not. It is false for much that takes more
/// care: numbers that follow each other with nothing between them but a point, and arcs
/// that follow each other without a letter.
///
/// All numbers are less than 1e10, and take a byte each and one for each digit, so all
/// moves in the largest document lead to less than 3e16. Entities may add up to four times
/// as much, which takes nearly a third more curves.
#[inline(always)]
pub(super) fn has_even_arcs<const WIDE: bool>(data: Data<'_>, exponents: Powers) -> bool {
    match exponents {
        Powers::None => !any_lot::<WIDE>(data, Uneven::<false, false>::new(data)),
        Powers::Negative => !any_lot::<WIDE>(data, Uneven::<true, false>::new(data)),
        Powers::Any => !any_lot::<WIDE>(data, Uneven::<true, true>::new(data)),
    }
}

/// The exponents that path data has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Powers {
    None,
    Negative,
    Any,
}

/// Looks for what makes [`has_even_arcs`] false.
///
/// On x86-64 the compiler keeps vectors of 32 bytes next to it, in each lot. Where the
/// stack is not aligned for them, one may be in two lines of the cache, which takes twice
/// as long as all else.
#[cfg_attr(target_arch = "x86_64", repr(align(32)))]
struct Uneven<'a, const HAS_EXPONENT: bool, const HAS_POWER: bool> {
    data: Data<'a>,
    /// What the lot before has, as in [`Wide`].
    digits: u64,
    pairs: u64,
    fours: u64,
    eights: u64,
    points: u64,
    starts: u64,
    minuses: u64,
    /// Numbers of four digits or more before the point, and digits after one.
    numbers: Ends,
    parts: Ends,
    exponents: Exponents,
    /// The numbers of the arc that the lot before ends in.
    open: Option<u32>,
    /// Whether an arc may have two radii that are not the same, once that is known.
    may_differ: Option<bool>,
}

impl<'a, const HAS_EXPONENT: bool, const HAS_POWER: bool> Uneven<'a, HAS_EXPONENT, HAS_POWER> {
    /// The numbers of two arcs, if the flags are not apart from what follows them. One
    /// has seven at most.
    const TWO: u32 = 10;

    /// The bytes in which moves do not lead too far for radii that differ.
    const NEAR: usize = 64 << 10;

    #[inline(always)]
    fn new(data: Data<'a>) -> Self {
        Self {
            data,
            digits: 0,
            pairs: 0,
            fours: 0,
            eights: 0,
            points: 0,
            starts: 0,
            minuses: 0,
            numbers: Ends::default(),
            parts: Ends::default(),
            exponents: Exponents::default(),
            open: None,
            may_differ: None,
        }
    }

    /// Whether the radii of the arc whose numbers start at `at` are the same, or not far
    /// from it.
    #[inline(always)]
    fn is_even(&mut self, at: usize) -> bool {
        self.has_same(at) || self.is_near(at)
    }

    /// Whether the radii are written in the same way, of up to 15 bytes.
    #[inline(always)]
    fn has_same(&self, at: usize) -> bool {
        // Many are after a space.
        let at = at + usize::from(self.data.bytes.get(at) == Some(&b' '));
        let Some(first) = self.word(at) else {
            return false;
        };
        let ends = Self::ends(first, 0);
        if ends == 0 {
            return self.has_same_long(at, first);
        }
        let length = ends.trailing_zeros() as usize / 8;
        let Some(second) = self.word(at + length + 1).filter(|_| length > 0) else {
            return false;
        };
        Self::is_same(first, second, length)
            || (!HAS_EXPONENT
                && self.data.bytes.len() <= Self::NEAR
                && first >> (8 * length) & 0xFF == u64::from(b' ')
                && ((Self::is_common(first) && Self::is_common(second))
                    || (Self::is_part(first) && Self::is_part(second))))
    }

    /// Whether the number that `word` starts with is 1 or more and less than 1,000, if it
    /// has no exponent.
    #[inline(always)]
    fn is_common(word: u64) -> bool {
        const HIGH: u64 = u64::from_ne_bytes([0x80; 8]);
        const ZEROS: u64 = u64::from_ne_bytes([b'0'; 8]);

        // As for the end, but for a point too.
        let others = !((word | HIGH) - ZEROS) & !word & HIGH;
        (word as u8).wrapping_sub(b'1') < 9 && others & 0xFFFF_FFFF != 0
    }

    /// Whether the number that `word` starts with is 0.1 or more and less than 1, if it
    /// has no exponent.
    #[inline(always)]
    fn is_part(word: u64) -> bool {
        let word = if word as u8 == b'0' { word >> 8 } else { word };
        word as u8 == b'.' && ((word >> 8) as u8).wrapping_sub(b'1') < 9
    }

    /// The same for more than 7 bytes, of which `first` are the first ones.
    #[inline(never)]
    fn has_same_long(&self, at: usize, first: u64) -> bool {
        let Some(rest) = self.word(at + 8) else {
            return false;
        };
        let ends = Self::ends(rest, first);
        let length = ends.trailing_zeros() as usize / 8;
        let next = at + 8 + length + 1;
        ends != 0
            && self.word(next) == Some(first)
            && (self.word(next + 8)).is_some_and(|second| Self::is_same(rest, second, length))
    }

    /// The eight bytes from `at` on.
    #[inline(always)]
    fn word(&self, at: usize) -> Option<u64> {
        let bytes = self.data.bytes.get(at..)?.first_chunk()?;
        Some(u64::from_le_bytes(*bytes))
    }

    /// The highest bit of the first byte of `word` that ends a number, and of some after
    /// it: one that is less than a point and not the sign of an exponent. `before` are
    /// the eight bytes before.
    #[inline(always)]
    fn ends(word: u64, before: u64) -> u64 {
        const HIGH: u64 = u64::from_ne_bytes([0x80; 8]);
        const POINTS: u64 = u64::from_ne_bytes([b'.'; 8]);

        let ends = !((word | HIGH) - POINTS) & !word & HIGH;
        if !HAS_EXPONENT {
            return ends;
        }
        let powers = find_in(&word.to_le_bytes(), b'e', 0x20);
        let is_after = u64::from(before >> 56 | 0x20 == u64::from(b'e')) << 7;
        ends & !(powers << 8 | is_after)
    }

    /// Whether the first `length` bytes of the words are the same, and a space or a comma
    /// is after them in both.
    #[inline(always)]
    fn is_same(first: u64, second: u64, length: usize) -> bool {
        // Those two differ in these bits. What else has the others is in no path.
        const EITHER: u64 = (b' ' ^ b',') as u64;

        let end = first >> (8 * length) & 0xFF;
        let differs = (first ^ second) << (56 - 8 * length);
        end & !EITHER == u64::from(b' ') && differs & !(EITHER << 56) == 0
    }

    /// Whether one radius is up to a thousand times the other, or 0, and moves do not
    /// lead too far for that.
    #[inline(never)]
    fn is_near(&mut self, mut at: usize) -> bool {
        let data = self.data;
        let is_short = data.bytes.len() <= Self::NEAR;
        let mut read = || read_number(data.bytes, &mut at);
        let (Some(first), Some(second)) = (read(), read()) else {
            return false;
        };
        let (least, most) = (first.min(second), first.max(second));
        first == second
            || least == 0.0
            || (most <= 1000.0 * least
                && *(self.may_differ).get_or_insert_with(|| is_short || !adds_up(data)))
    }
}

impl<const WIDE: bool, const HAS_EXPONENT: bool, const HAS_POWER: bool> Look<WIDE>
    for Uneven<'_, HAS_EXPONENT, HAS_POWER>
{
    #[inline(always)]
    fn look(&mut self, lot: Lot<WIDE>, at: usize) -> bool {
        let (digits, points) = (lot.digits(), lot.equal(b'.'));
        let number = digits | points;
        let before = after(number, self.digits | self.points, 1);
        let starts = digits & !before;
        let pairs = digits & after(digits, self.digits, 1);
        let fours = pairs & after(pairs, self.pairs, 2);
        let eights = fours & after(fours, self.fours, 4);
        // An eleventh digit.
        let mut found = eights & after(eights, self.eights, 3) & after(starts, self.starts, 10);
        // A point after another one, with digits between them or none.
        let mut parts = digits & after(points, self.points, 1);
        found |= points & after(points, self.points, 1);
        let mut letters = lot.letters();
        // The first digit or point of each number.
        let mut firsts = number & !before;
        if HAS_EXPONENT && !HAS_POWER {
            // A minus is after each, and they make small numbers.
            let powers = lot.equal_but(0x20, b'E');
            letters &= !powers;
            let small = after(powers, self.exponents.powers, 2) & digits;
            parts |= small;
            firsts &= !small;
            self.exponents.powers = powers;
        }
        if HAS_POWER {
            let powers = lot.equal_but(0x20, b'E');
            letters &= !powers;
            let fourth = fours & after(starts, self.starts, 3);
            found |= self.numbers.after(number, fourth) & powers;
            // What is after a minus makes a small number, however large it is.
            let minuses = after(powers, self.exponents.powers, 1) & lot.equal(b'-');
            let small = after(minuses, self.minuses, 1) & digits;
            let (others, is_other) = self.exponents.look(lot, digits, lot.equal(b'0'), powers);
            found |= is_other & !(minuses | small);
            parts |= others | small;
            firsts &= !(others | small);
            self.minuses = minuses;
        }
        found |= self.parts.after(digits, parts) & points;
        (self.digits, self.pairs, self.fours) = (digits, pairs, fours);
        (self.eights, self.points, self.starts) = (eights, points, starts);
        if found != 0 {
            return true;
        }
        // The numbers of the arc before the first letter, then those of each arc.
        let count = |from: u64, letters: u64| {
            // All up to the next letter.
            let until = letters.isolate_lowest_one();
            (firsts & from & until.wrapping_sub(1)).count_ones()
        };
        if let Some(open) = self.open {
            let open = open + count(!0, letters);
            if open >= Self::TWO {
                return true;
            }
            self.open = (letters == 0).then_some(open);
        }
        let mut arcs = letters & lot.equal_but(0x20, b'A');
        while arcs != 0 {
            let place = arcs.trailing_zeros();
            // Those after the letter.
            let from = !1 << place;
            arcs &= from;
            let numbers = count(from, letters & from);
            if numbers >= Self::TWO || !self.is_even(at + place as usize + 1) {
                return true;
            }
            self.open = (letters & from == 0).then_some(numbers);
        }
        false
    }
}

/// Whether there is an arc.
#[inline(always)]
pub(super) fn has_arc(data: Data<'_>) -> bool {
    /// Looks for the letter.
    struct Arc;

    impl Look<false> for Arc {
        #[inline(always)]
        fn look(&mut self, lot: Lot<false>, _: usize) -> bool {
            lot.equal_but(0x20, b'A') != 0
        }
    }

    any_lot::<false>(data, Arc)
}

/// Whether `bytes` may have an `a` or an `A`. It is true for what else has their five lowest
/// bits, such as a `!`, none of which is in a path. This takes two thirds of the instructions
/// that it takes to compare each byte.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub(super) fn may_have_arc(bytes: &[u8; 4 * LOT]) -> bool {
    // A product without carries leaves only the five lowest bits of a byte, at the top. It is
    // another one for each of the 32 there are, and this one, the largest, for a 1.
    const OF_ONE: u8 = 0xF8;

    // SAFETY: a lot has as many bytes as four vectors, and all processors for arm64 that NSH
    // is built for have NEON.
    unsafe {
        let of = |part| {
            let part = vreinterpretq_p8_u8(part);
            vreinterpretq_u8_p8(vmulq_p8(part, vdupq_n_p8(OF_ONE)))
        };
        let mut most = vdupq_n_u8(0);
        for lot in bytes.as_chunks::<LOT>().0 {
            let uint8x16x4_t(a, b, c, d) = vld1q_u8_x4(lot.as_ptr());
            let these = vmaxq_u8(vmaxq_u8(of(a), of(b)), vmaxq_u8(of(c), of(d)));
            most = vmaxq_u8(most, these);
        }
        vmaxvq_u8(most) == OF_ONE
    }
}

/// Whether `text`, a document without references to characters, may have path data with an arc:
/// an `a` before what a number may start with. It is true for some text and ids too.
#[inline(always)]
pub(super) fn may_have_arcs(text: Data<'_>) -> bool {
    /// Looks for the letter.
    struct Arc<'a>(&'a [u8]);

    impl Arc<'_> {
        #[inline(always)]
        fn may_start(&self, at: usize) -> bool {
            let next = self.0.get(at + 1);
            let is_followed = next.is_some_and(
                |next| matches!(next, b'0'..=b'9' | b'+' | b'-' | b'.' | b',' | b' ' | b'\t'..=b'\r'),
            );
            // Nothing after a `#` is read of path data, but a color has digits after it.
            is_followed && !self.0[at.saturating_sub(6)..at].contains(&b'#')
        }
    }

    impl Look<false> for Arc<'_> {
        #[inline(always)]
        fn look(&mut self, lot: Lot<false>, at: usize) -> bool {
            // Most are in a word.
            let mut arcs = lot.equal_but(0x20, b'A') & !(lot.letters() >> 1);
            while arcs != 0 {
                if self.may_start(at + arcs.trailing_zeros() as usize) {
                    return true;
                }
                arcs &= arcs - 1;
            }
            false
        }
    }

    any_lot::<false>(text, Arc(text.bytes))
}

/// Whether each number of `data` is less than 1,000, and zero or 0.1 and more, and no arc
/// ends at a place while something may lead by distances to where it starts. It is false for
/// some where that is so too, as for all with an exponent.
#[inline(always)]
pub(super) fn has_brief_arcs<const WIDE: bool>(data: Data<'_>) -> bool {
    /// What the lot before has.
    #[derive(Default)]
    struct Brief {
        digits: u64,
        pairs: u64,
        fours: u64,
        points: u64,
        /// The arcs that end at a place, and the commands in lower case but for a `z`.
        places: u64,
        distances: u64,
    }

    impl<const WIDE: bool> Look<WIDE> for &mut Brief {
        #[inline(always)]
        fn look(&mut self, lot: Lot<WIDE>, _: usize) -> bool {
            let (digits, points) = (lot.digits(), lot.equal(b'.'));
            let pairs = digits & after(digits, self.digits, 1);
            let fours = pairs & after(pairs, self.pairs, 2);
            // The first four of a number, which are not after a point.
            let first = fours & !after(fours, self.fours, 1);
            let mut found = first & !after(points, self.points, 4);
            found |= after(points, self.points, 1) & lot.equal(b'0');
            found |= lot.equal_but(0x20, b'E');
            (self.digits, self.pairs) = (digits, pairs);
            (self.fours, self.points) = (fours, points);
            self.places |= lot.equal(b'A');
            self.distances |= lot.below(b'a', b'z' - b'a');
            found != 0
        }
    }

    let mut brief = Brief::default();
    !any_lot::<WIDE>(data, &mut brief) && (brief.places == 0 || brief.distances == 0)
}

/// Whether each number of `data` is less than 10,000, and zero or 1 and more, so that no arc has
/// more vertices than bytes. It is false for some where that is so too, as
/// [`has_small_numbers`] is.
///
/// None is written with a radius over [`FEW_CURVES`] then, so an arc with a larger one grew
/// until it reached its end, and is half an ellipse. For that one radius has to be many times
/// the other, and the ends far apart, which takes digits: with ten times the radius there is a
/// byte more, and up to half more vertices of 1 to 16. The most are 16, for a radius of 7.1e7
/// from `9999 1` and ends that are 9,999 apart both ways. Such an arc has 21 bytes, or 15 and
/// shares the 21 of the one before, but for what [`is_reached`] tells.
#[inline(always)]
pub(super) fn has_middle_numbers<const WIDE: bool>(data: Data<'_>) -> bool {
    let mut middle = Middle::default();
    !any_lot::<WIDE>(data, &mut middle) && is_reached::<WIDE>(data, middle.places, true)
}

/// Whether the arcs of `data` start no farther from where they end than its numbers tell, and
/// have the bytes for that. `places` are the arcs that end at a place, and `is_long` tells
/// whether there may be numbers of 1,000 and more. There is no exponent.
#[inline(always)]
fn is_reached<const WIDE: bool>(data: Data<'_>, places: u64, is_long: bool) -> bool {
    /// Looks for what is not in path data that is long.
    #[derive(Default)]
    struct Returns {
        closes: u32,
        moves: u32,
    }

    impl<const WIDE: bool> Look<WIDE> for &mut Returns {
        #[inline(always)]
        fn look(&mut self, lot: Lot<WIDE>, _: usize) -> bool {
            let distances = lot.below(b'a', b'z' - b'a');
            self.closes += lot.equal_but(0x20, b'Z').count_ones();
            self.moves += lot.equal(b'M').count_ones();
            // Places are less than 10,000 apart too if none is negative.
            distances | lot.equal(b'-') != 0
        }
    }

    // The bytes of a distance are in the arc.
    if places == 0 {
        return true;
    }
    if !is_long {
        return !has_distance(data);
    }
    // To go back to the start takes one byte, however far that is. To move has more bytes
    // than vertices.
    let mut returns = Returns::default();
    !any_lot::<WIDE>(data, &mut returns) && returns.closes <= returns.moves
}

/// What the lot before has, for [`has_middle_numbers`].
#[derive(Default)]
struct Middle {
    digits: u64,
    pairs: u64,
    /// The first digits of numbers that are no zeros.
    starts: u64,
    points: u64,
    /// The arcs that end at a place.
    places: u64,
    zeros: Ends,
    parts: Ends,
}

impl<const WIDE: bool> Look<WIDE> for &mut Middle {
    #[inline(always)]
    fn look(&mut self, lot: Lot<WIDE>, _: usize) -> bool {
        let (digits, points) = (lot.digits(), lot.equal(b'.'));
        let parts = digits & after(points, self.points, 1);
        let starts = digits & !after(digits | points, self.digits | self.points, 1);
        // A point after no digit, after zeros only, or after another point and its digits.
        let bare = points & !after(digits, self.digits, 1);
        let zeros = lot.equal(b'0');
        let less = self.zeros.after(zeros, starts & zeros) & !zeros;
        // The fifth digit before a point, not counting zeros before others. Flags are often
        // written together with what follows them: `01125`.
        let starts = starts & !zeros | less & digits;
        let pairs = digits & after(digits, self.digits, 1);
        let fifth = pairs & after(pairs, self.pairs, 2) & after(starts, self.starts, 4);
        let second = self.parts.after(digits, parts) & !digits;
        let powers = lot.equal_but(0x20, b'E');
        self.places |= lot.equal(b'A');
        (self.digits, self.pairs) = (digits, pairs);
        (self.starts, self.points) = (starts, points);
        fifth | bare | (less | second) & points | powers != 0
    }
}

/// Whether each number of `data` is less than 100, and zero or 0.1 and more, so that no arc has
/// a radius over [`FEW_CURVES`]. It is false for some where that is so too, as for all with an
/// exponent. It stops at the first number that is larger.
#[inline(always)]
pub(super) fn has_small_numbers<const WIDE: bool>(data: Data<'_>) -> bool {
    /// What the lot before has.
    #[derive(Default)]
    struct Small {
        digits: u64,
        starts: u64,
        points: u64,
        /// The arcs that end at a place.
        places: u64,
    }

    impl<const WIDE: bool> Look<WIDE> for &mut Small {
        #[inline(always)]
        fn look(&mut self, lot: Lot<WIDE>, _: usize) -> bool {
            let (digits, points) = (lot.digits(), lot.equal(b'.'));
            let starts = digits & !after(digits | points, self.digits | self.points, 1);
            // The third digit before a point. Flags that are written together count as some.
            let third = digits & after(digits, self.digits, 1) & after(starts, self.starts, 2);
            let zeros = after(points, self.points, 1) & lot.equal(b'0');
            let powers = lot.equal_but(0x20, b'E');
            self.places |= lot.equal(b'A');
            (self.digits, self.starts, self.points) = (digits, starts, points);
            zeros | third | powers != 0
        }
    }

    // One radius is less than 1,000 times the other, and an arc grows by that to half of how
    // far its ends are apart. That is less than 71 if it ends at a distance, and less than 142
    // if all of the path ends at places.
    let mut small = Small::default();
    !any_lot::<WIDE>(data, &mut small) && is_reached::<WIDE>(data, small.places, false)
}

/// The same as [`has_middle_numbers`], but other numbers than radii may be less than 1, and
/// radii too, from 0.1 on, if all numbers are less than 1,000. This takes a look at each arc.
///
/// An arc of `999 .1` grows to 1.5e7 where its ends are 999 and -999 both ways. It has 13
/// vertices at most and no fewer than 15 bytes.
#[inline(always)]
pub(super) fn has_middle_radii<const WIDE: bool>(data: Data<'_>) -> bool {
    let mut radii = MiddleRadii::default();
    !any_lot::<WIDE>(data, &mut radii)
        && !(radii.is_long && radii.is_less)
        && is_reached::<WIDE>(data, radii.places, radii.is_long)
}

/// What the lot before has, for [`has_middle_radii`].
#[derive(Default)]
struct MiddleRadii {
    digits: u64,
    pairs: u64,
    starts: u64,
    points: u64,
    /// The points of numbers that are less than 1.
    parts: u64,
    /// The arcs that end at a place.
    places: u64,
    zeros: Ends,
    fractions: Ends,
    /// How many numbers of an arc the lot before ends in, with one that may go on.
    open: Option<u32>,
    /// Whether a number has four digits before the point, and whether a radius is less than 1.
    is_long: bool,
    is_less: bool,
}

/// The numbers of a lot.
#[derive(Clone, Copy)]
struct Numbers {
    /// Where each starts.
    firsts: u64,
    /// The points of those that are less than 1, and the zeros after these.
    parts: u64,
    tiny: u64,
}

impl MiddleRadii {
    /// The numbers of an arc after `count` of them, in `from` and before the next of the
    /// `letters`. None if one of its radii is less than 0.1, or if it may be two arcs. No
    /// closure, as for [`Look`].
    #[inline(always)]
    fn count(&mut self, numbers: Numbers, count: u32, from: u64, letters: u64) -> Option<u32> {
        let within = from & letters.isolate_lowest_one().wrapping_sub(1);
        let firsts = numbers.firsts & within;
        let all = count + firsts.count_ones();
        if count <= 2 {
            // Up to where the third one starts. The second may have begun in the lot before.
            let mut others = firsts;
            for _ in count..2 {
                others &= others.wrapping_sub(1);
            }
            let radii = within & others.isolate_lowest_one().wrapping_sub(1);
            if numbers.tiny & radii != 0 {
                return None;
            }
            self.is_less |= numbers.parts & radii != 0;
        }
        (all < Uneven::<false, false>::TWO).then_some(all)
    }
}

impl<const WIDE: bool> Look<WIDE> for &mut MiddleRadii {
    #[inline(always)]
    fn look(&mut self, lot: Lot<WIDE>, _: usize) -> bool {
        let (digits, points) = (lot.digits(), lot.equal(b'.'));
        let number = digits | points;
        let others = !after(number, self.digits | self.points, 1);
        let zeros = lot.equal(b'0');
        let less = self.zeros.after(zeros, digits & others & zeros) & !zeros;
        // As in `Middle`.
        let starts = digits & others & !zeros | less & digits;
        let pairs = digits & after(digits, self.digits, 1);
        let fours = pairs & after(pairs, self.pairs, 2);
        let fifth = fours & after(starts, self.starts, 4);
        self.is_long |= fours & after(starts, self.starts, 3) != 0;
        // A point after another one and its digits starts a number.
        let after_points = after(points, self.points, 1);
        let second = self.fractions.after(digits, digits & after_points) & points;
        let firsts = number & others | second;
        let parts = points & (others | less | second);
        let tiny = after(parts, self.parts, 1) & zeros;
        let powers = lot.equal_but(0x20, b'E');
        self.places |= lot.equal(b'A');
        (self.digits, self.pairs, self.starts) = (digits, pairs, starts);
        (self.points, self.parts) = (points, parts);
        // Two points are in no number.
        if fifth | powers | points & after_points != 0 {
            return true;
        }
        let letters = lot.letters();
        let numbers = Numbers {
            firsts,
            parts,
            tiny,
        };
        if let Some(open) = self.open {
            let Some(all) = self.count(numbers, open, !0, letters) else {
                return true;
            };
            self.open = (letters == 0).then_some(all);
        }
        let mut arcs = letters & lot.equal_but(0x20, b'A');
        while arcs != 0 {
            let from = !1 << arcs.trailing_zeros();
            arcs &= from;
            let Some(all) = self.count(numbers, 0, from, letters & from) else {
                return true;
            };
            self.open = (letters & from == 0).then_some(all);
        }
        false
    }
}

/// Whether no arc of `data` has a radius over [`FEW_CURVES`] for certain. This reads no
/// number if all are short, each arc has a letter, and its radii are written in the same way.
/// It is false for much that has none too: see [`has_even_arcs`].
#[inline(always)]
pub(super) fn has_few_curves<const WIDE: bool>(data: Data<'_>) -> bool {
    let mut arcs = ShortArcs {
        data,
        digits: 0,
        pairs: 0,
        fours: 0,
        points: 0,
        starts: 0,
        parts: Ends::default(),
        open: None,
        has_four: false,
        is_far: false,
        ratio: 1.0,
    };
    !any_lot::<WIDE>(data, &mut arcs) && arcs.are_small()
}

/// What [`has_few_curves`] sees of the arcs.
struct ShortArcs<'a> {
    data: Data<'a>,
    /// What the lot before has, as in [`Wide`].
    digits: u64,
    pairs: u64,
    fours: u64,
    points: u64,
    starts: u64,
    parts: Ends,
    /// The numbers of the arc that the lot before ends in.
    open: Option<u32>,
    /// Whether a number has four digits before the point. None has more.
    has_four: bool,
    /// Whether an arc ends at a place, and not at a distance.
    is_far: bool,
    /// How many times the smaller radius of an arc the larger one is at most.
    ratio: f64,
}

impl ShortArcs<'_> {
    /// An arc grows to half of how far its ends are apart, and by as much more as its radii
    /// differ.
    #[inline(always)]
    fn are_small(&self) -> bool {
        // All numbers are less, and a byte leads no farther: they have another byte each.
        let (number, byte) = match self.has_four {
            true => (1e4, 2000.0),
            false => (1e3, 250.0),
        };
        // How far all numbers lead together.
        let all = self.data.bytes.len() as f64 * byte;
        self.ratio * number <= FEW_CURVES
            && (!self.is_far
                || self.ratio * (number + all / 2.0) <= FEW_CURVES
                || (self.ratio * 2.0 * number <= FEW_CURVES && !has_distance(self.data)))
    }

    /// Reads the radii of the arc whose numbers start at `at`. `false` if that takes more care.
    #[inline(never)]
    fn add_ratio(&mut self, mut at: usize) -> bool {
        let mut read = || read_number(self.data.bytes, &mut at);
        let (Some(first), Some(second)) = (read(), read()) else {
            return false;
        };
        let (least, most) = (first.min(second), first.max(second));
        // It is a line without one.
        if least > 0.0 {
            self.ratio = self.ratio.max(most / least);
        }
        true
    }

    /// Whether the radii are written in the same way, of up to 7 bytes.
    #[inline(always)]
    fn has_same(&self, at: usize) -> bool {
        let word = |at: usize| {
            let bytes = self.data.bytes.get(at..)?.first_chunk()?;
            Some(u64::from_le_bytes(*bytes))
        };
        let at = at + usize::from(self.data.bytes.get(at) == Some(&b' '));
        let Some(first) = word(at) else {
            return false;
        };
        let ends = Uneven::<false, false>::ends(first, 0);
        let length = ends.trailing_zeros() as usize / 8;
        ends != 0
            && length > 0
            && word(at + length + 1)
                .is_some_and(|second| Uneven::<false, false>::is_same(first, second, length))
    }
}

impl<const WIDE: bool> Look<WIDE> for &mut ShortArcs<'_> {
    #[inline(always)]
    fn look(&mut self, lot: Lot<WIDE>, at: usize) -> bool {
        let (digits, points) = (lot.digits(), lot.equal(b'.'));
        let number = digits | points;
        let before = after(number, self.digits | self.points, 1);
        let starts = digits & !before;
        let pairs = digits & after(digits, self.digits, 1);
        let fours = pairs & after(pairs, self.pairs, 2);
        let fourth = fours & after(starts, self.starts, 3);
        self.has_four |= fourth != 0;
        let fifth = digits & after(fours & after(starts, self.starts, 3), self.fours, 1);
        // A point after another one, with digits between them or none.
        let parts = digits & after(points, self.points, 1);
        let mut found = fifth | points & after(points, self.points, 1);
        found |= self.parts.after(digits, parts) & points;
        (self.digits, self.pairs, self.fours) = (digits, pairs, fourth);
        (self.points, self.starts) = (points, starts);
        if found != 0 {
            return true;
        }
        let letters = lot.letters();
        let firsts = number & !before;
        // The numbers of the arc before the first letter, then those of each arc.
        let count = |from: u64, letters: u64| {
            let until = letters.isolate_lowest_one();
            (firsts & from & until.wrapping_sub(1)).count_ones()
        };
        if let Some(open) = self.open {
            let open = open + count(!0, letters);
            if open >= Uneven::<false, false>::TWO {
                return true;
            }
            self.open = (letters == 0).then_some(open);
        }
        // An `a` or an `e` in any case.
        let mut arcs = lot.equal_but(0x24, b'A');
        while arcs != 0 {
            let place = arcs.trailing_zeros();
            let from = !1 << place;
            arcs &= from;
            let place = at + place as usize;
            let letter = self.data.bytes[place];
            let numbers = count(from, letters & from);
            if letter | 0x20 == b'e' || numbers >= Uneven::<false, false>::TWO {
                return true;
            }
            self.is_far |= letter == b'A';
            if !self.has_same(place + 1) && !self.add_ratio(place + 1) {
                return true;
            }
            self.open = (letters & from == 0).then_some(numbers);
        }
        false
    }
}

/// The parts of the exponents in the lot before. One may have a plus and a zero.
#[derive(Default)]
struct Exponents {
    powers: u64,
    signs: u64,
    zeros: u64,
    /// The digit after the zero, and the first one if it is no zero.
    lasts: u64,
}

impl Exponents {
    /// The first digits of the exponents, and what is in one that is not up to 7.
    #[inline(always)]
    fn look<const WIDE: bool>(
        &mut self,
        lot: Lot<WIDE>,
        digits: u64,
        all_zeros: u64,
        powers: u64,
    ) -> (u64, u64) {
        let known = lot.of_exponents();
        let next = after(powers, self.powers, 1);
        let signs = next & known & !digits;
        let firsts = (next & !signs) | after(signs, self.signs, 1);
        let zeros = firsts & all_zeros;
        let seconds = after(zeros, self.zeros, 1) & digits;
        let lasts = seconds | (firsts & !zeros);
        let mut found = (firsts | seconds) & !(known & digits);
        found |= after(lasts, self.lasts, 1) & digits;
        *self = Self {
            powers,
            signs,
            zeros,
            lasts,
        };
        (firsts & digits, found)
    }
}

/// What letters path data has.
#[cfg(target_arch = "x86_64")]
pub(super) struct Letters {
    pub(super) has_arc: bool,
    /// Data that ends in one ends in no number, and so in no arc: it may be told as either.
    pub(super) powers: Powers,
    /// Whether the first exponent of a lot has a plus.
    pub(super) has_plus: bool,
    /// What the lot before has.
    before: u64,
}

#[cfg(target_arch = "x86_64")]
impl Letters {
    #[inline(always)]
    pub(super) fn of<const WIDE: bool>(data: Data<'_>) -> Self {
        let mut this = Self {
            has_arc: false,
            powers: Powers::None,
            has_plus: false,
            before: 0,
        };
        any_lot::<WIDE>(data, &mut this);
        this
    }
}

#[cfg(target_arch = "x86_64")]
impl<const WIDE: bool> Look<WIDE> for &mut Letters {
    #[inline(always)]
    fn look(&mut self, lot: Lot<WIDE>, _: usize) -> bool {
        self.has_arc |= lot.equal_but(0x20, b'A') != 0;
        let powers = lot.equal_but(0x20, b'E');
        if powers | self.before != 0 {
            let next = after(powers, self.before, 1);
            if next & !lot.equal(b'-') != 0 {
                self.powers = Powers::Any;
            } else if self.powers == Powers::None {
                self.powers = Powers::Negative;
            }
            self.has_plus |= next.isolate_lowest_one() & lot.equal(b'+') != 0;
            self.before = powers;
        }
        false
    }
}

/// Whether a number has five digits before the point.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[inline(always)]
pub(super) fn has_five_digits<const WIDE: bool>(data: Data<'_>) -> bool {
    any_lot::<WIDE>(data, FiveDigits::default())
}

/// What the lot before has: digits, two and five in a row, and points.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[derive(Default)]
struct FiveDigits {
    digits: u64,
    pairs: u64,
    fives: u64,
    points: u64,
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
impl FiveDigits {
    /// Where the fifth digit of a number is, and the points.
    #[inline(always)]
    fn next<const WIDE: bool>(&mut self, lot: Lot<WIDE>, digits: u64) -> (u64, u64) {
        let pairs = digits & after(digits, self.digits, 1);
        // Two pairs, and one more.
        let fives = pairs & after(pairs, self.pairs, 2) & after(digits, self.digits, 4);
        // The first five of a number, which are not after a point.
        let first = fives & !after(fives, self.fives, 1);
        let points = lot.equal(b'.');
        let found = first & !after(points, self.points, 5);
        (self.digits, self.pairs, self.fives) = (digits, pairs, fives);
        (found, points)
    }
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
impl<const WIDE: bool> Look<WIDE> for FiveDigits {
    #[inline(always)]
    fn look(&mut self, lot: Lot<WIDE>, _: usize) -> bool {
        let (found, points) = self.next(lot, lot.digits());
        self.points = points;
        found != 0
    }
}

/// Whether a number has eight digits before the point, or a zero after it.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[inline(always)]
pub(super) fn has_eight_digits_or_zero<const WIDE: bool>(data: Data<'_>) -> bool {
    any_lot::<WIDE>(data, EightDigitsOrZero::default())
}

/// What the lot before has: digits, two, four and eight in a row, and points.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[derive(Default)]
struct EightDigitsOrZero {
    digits: u64,
    pairs: u64,
    fours: u64,
    eights: u64,
    points: u64,
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
impl<const WIDE: bool> Look<WIDE> for EightDigitsOrZero {
    #[inline(always)]
    fn look(&mut self, lot: Lot<WIDE>, _: usize) -> bool {
        let digits = lot.digits();
        let pairs = digits & after(digits, self.digits, 1);
        let fours = pairs & after(pairs, self.pairs, 2);
        let eights = fours & after(fours, self.fours, 4);
        let first = eights & !after(eights, self.eights, 1);
        let points = lot.equal(b'.');
        let has_eight = first & !after(points, self.points, 8) != 0;
        let after_point = after(points, self.points, 1);
        let has_zero = after_point != 0 && after_point & lot.equal(b'0') != 0;
        (self.digits, self.pairs, self.fours) = (digits, pairs, fours);
        (self.eights, self.points) = (eights, points);
        has_eight | has_zero
    }
}

/// Whether a number has five digits before the point, a zero after it, or an exponent
/// that is not a single digit up to 3.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[inline(always)]
pub(super) fn has_five_digits_or_other_power<const WIDE: bool>(data: Data<'_>) -> bool {
    // An exponent at the very end counts, as nothing tells that it ends there.
    let mut end = data.bytes.iter().rev().take(2);
    end.any(|byte| byte | 0x20 == b'e') || any_lot::<WIDE>(data, FiveDigitsOrOtherPower::default())
}

/// What the lot before has: besides digits, each `e` in any case and the digits up to 3.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[derive(Default)]
struct FiveDigitsOrOtherPower {
    five: FiveDigits,
    powers: u64,
    smalls: u64,
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
impl<const WIDE: bool> Look<WIDE> for FiveDigitsOrOtherPower {
    #[inline(always)]
    fn look(&mut self, lot: Lot<WIDE>, _: usize) -> bool {
        let digits = lot.digits();
        let (found, points) = self.five.next(lot, digits);
        let after_point = after(points, self.five.points, 1);
        let has_zero = after_point != 0 && after_point & lot.equal(b'0') != 0;
        let powers = lot.equal_but(0x20, b'E');
        let smalls = lot.equal_but(0x03, b'0');
        let is_short = after(smalls, self.smalls, 1) & !digits;
        let has_other = after(powers, self.powers, 2) & !is_short != 0;
        self.five.points = points;
        (self.powers, self.smalls) = (powers, smalls);
        (found != 0) | has_zero | has_other
    }
}
