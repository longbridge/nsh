//! Looks at path data with a bit for each byte, 64 at a time. To compare bytes with
//! those before them is a shift then, and an addition goes from the start of a number
//! to its end.

#[cfg(target_arch = "aarch64")]
use std::arch::aarch64::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

use super::{Data, LOT};

/// `bits`, each `count` places after where it was. `before` are those of the lot before.
#[inline(always)]
fn after(bits: u64, before: u64, count: u32) -> u64 {
    bits << count | before >> (u64::BITS - count)
}

/// Whether `look` is true for one of the lots of `data`. It has the bits for the bytes
/// of a lot that are something, the first one in the lowest bit.
#[inline(always)]
fn any_lot(data: Data<'_>, mut look: impl Look) -> bool {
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
        (None, Some(padded)) => {
            let bytes = padded.first_chunk();
            bytes.is_some_and(|bytes| look.look(Lot::new(bytes, 0), at))
        }
        (None, None) => true,
    }
}

/// What [`any_lot`] asks about each lot.
trait Look {
    /// `lot` is the one from the byte `at` on.
    fn look(&mut self, lot: Lot, at: usize) -> bool;
}

impl<T: FnMut(Lot) -> bool> Look for T {
    #[inline(always)]
    fn look(&mut self, lot: Lot, _: usize) -> bool {
        self(lot)
    }
}

/// The bytes of a lot, as the processor has them.
#[cfg(target_arch = "aarch64")]
type Parts = uint8x16x4_t;
#[cfg(target_arch = "x86_64")]
type Parts = [__m128i; 4];
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
type Parts = [u8; LOT];

#[derive(Clone, Copy)]
struct Lot {
    parts: Parts,
    last: u8,
    /// The bytes to leave out.
    skip: usize,
}

impl Lot {
    #[inline(always)]
    fn digits(self) -> u64 {
        self.below(b'0', 10)
    }
}

/// On arm64.
#[cfg(target_arch = "aarch64")]
impl Lot {
    #[inline(always)]
    fn new(bytes: &[u8; LOT], skip: usize) -> Self {
        Self {
            // SAFETY: a lot has as many bytes as four vectors, and all processors for
            // arm64 that NSH is built for have NEON.
            parts: unsafe { vld1q_u8_x4(bytes.as_ptr()) },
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
            let places = vreinterpretq_u8_u64(vdupq_n_u64(0x8040_2010_0804_0201));
            let [a, b, c, d] = [a, b, c, d].map(|part| vandq_u8(look(part), places));
            let sums = vpaddq_u8(vpaddq_u8(a, b), vpaddq_u8(c, d));
            vgetq_lane_u64::<0>(vreinterpretq_u64_u8(vpaddq_u8(sums, sums)))
        };
        bits >> self.skip
    }
}

#[cfg(not(target_arch = "aarch64"))]
impl Lot {
    /// A plus, and the digits up to 7: what an exponent may start with.
    #[inline(always)]
    fn of_exponents(self) -> u64 {
        self.below(b'0', 8) | self.equal(b'+')
    }
}

/// On x86-64, 16 bytes at a time, which all of them have.
#[cfg(target_arch = "x86_64")]
impl Lot {
    #[inline(always)]
    fn new(bytes: &[u8; LOT], skip: usize) -> Self {
        let (parts, _) = bytes.as_chunks::<16>();
        Self {
            // SAFETY: a part has as many bytes as a vector, and all processors for x86-64
            // have SSE2.
            parts: [0, 1, 2, 3].map(|at| unsafe { _mm_loadu_si128(parts[at].as_ptr().cast()) }),
            last: bytes[LOT - 1],
            skip,
        }
    }

    #[inline(always)]
    fn equal(self, byte: u8) -> u64 {
        // SAFETY: as above.
        self.bits(|part| unsafe { _mm_cmpeq_epi8(part, _mm_set1_epi8(byte as i8)) })
    }

    /// The bytes from `first` on, `count` of them.
    #[inline(always)]
    fn below(self, first: u8, count: u8) -> u64 {
        // There is no comparison of numbers without a sign.
        // SAFETY: as above.
        self.bits(|part| unsafe {
            let part = _mm_sub_epi8(part, _mm_set1_epi8(first as i8));
            _mm_cmpeq_epi8(_mm_min_epu8(part, _mm_set1_epi8(count as i8 - 1)), part)
        })
    }

    /// Those that are `byte` but for the bits `but`.
    #[inline(always)]
    fn equal_but(self, but: u8, byte: u8) -> u64 {
        // SAFETY: as above.
        self.bits(|part| unsafe {
            let part = _mm_andnot_si128(_mm_set1_epi8(but as i8), part);
            _mm_cmpeq_epi8(part, _mm_set1_epi8(byte as i8))
        })
    }

    /// The highest bit of each byte that `look` returns.
    #[inline(always)]
    fn bits(self, look: impl Fn(__m128i) -> __m128i) -> u64 {
        let bits = self.parts.iter().rev().fold(0, |bits, part| {
            // SAFETY: as above.
            bits << 16 | u64::from(unsafe { _mm_movemask_epi8(look(*part)) } as u16)
        });
        bits >> self.skip
    }
}

/// On all others.
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
impl Lot {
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
    /// in runs, and up to one in each. A run may go on in the next lot.
    #[inline(always)]
    fn after(&mut self, bits: u64, marks: u64) -> u64 {
        let (sum, is_over) = bits.overflowing_add(marks);
        let (sum, goes_on) = sum.overflowing_add(self.0.into());
        self.0 = is_over | goes_on;
        sum & !bits
    }
}

/// Whether some number of `data` may be 2e8 or more, or a radius of an arc less than 1
/// and not 0. It is true for a few others, as any number less than 1 may be a radius,
/// but for one that touches the flags before it. `has_exponent` tells whether there may
/// be an exponent.
#[inline(always)]
pub(super) fn has_wide_numbers(data: Data<'_>, has_exponent: bool) -> bool {
    match has_exponent {
        true => any_lot(data, Wide::<true>::new(data.bytes)),
        false => any_lot(data, Wide::<false>::new(data.bytes)),
    }
}

/// Looks for the numbers of [`has_wide_numbers`]. No closure, which would be left as a
/// function of its own, with all this in memory.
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

impl<const HAS_EXPONENT: bool> Look for Wide<'_, HAS_EXPONENT> {
    #[inline(always)]
    fn look(&mut self, lot: Lot, at: usize) -> bool {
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

/// The parts of the exponents in the lot before. One may have a plus and a zero.
#[derive(Default)]
struct Exponents {
    powers: u64,
    signs: u64,
    zeros: u64,
    /// The digit after the zero.
    seconds: u64,
    /// The first digit, if it is no zero.
    others: u64,
}

impl Exponents {
    /// The first digits of the exponents, and what is in one that is not up to 7.
    #[inline(always)]
    fn look(&mut self, lot: Lot, digits: u64, all_zeros: u64, powers: u64) -> (u64, u64) {
        let known = lot.of_exponents();
        let next = after(powers, self.powers, 1);
        let signs = next & known & !digits;
        let firsts = (next & !signs) | after(signs, self.signs, 1);
        let zeros = firsts & all_zeros;
        let seconds = after(zeros, self.zeros, 1) & digits;
        let others = firsts & !zeros;
        let mut found = (firsts | seconds) & !(known & digits);
        found |= (after(seconds, self.seconds, 1) | after(others, self.others, 1)) & digits;
        *self = Self {
            powers,
            signs,
            zeros,
            seconds,
            others,
        };
        (firsts & digits, found)
    }
}

/// Whether a number has five digits before the point.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub(super) fn has_five_digits(data: Data<'_>) -> bool {
    let (mut one, mut two, mut five, mut points) = (0, 0, 0, 0);
    any_lot(data, |lot: Lot| {
        let digits = lot.digits();
        let pairs = digits & after(digits, one, 1);
        // Two pairs, and one more.
        let fives = pairs & after(pairs, two, 2) & after(digits, one, 4);
        // The first five of a number, which are not after a point.
        let first = fives & !after(fives, five, 1);
        let here = lot.equal(b'.');
        let has_five = first & !after(here, points, 5) != 0;
        (one, two, five, points) = (digits, pairs, fives, here);
        has_five
    })
}

/// Whether a number has eight digits before the point, or a zero after it.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub(super) fn has_eight_digits_or_zero(data: Data<'_>) -> bool {
    let (mut one, mut two, mut four, mut eight, mut points) = (0, 0, 0, 0, 0);
    any_lot(data, |lot: Lot| {
        let digits = lot.digits();
        let pairs = digits & after(digits, one, 1);
        let fours = pairs & after(pairs, two, 2);
        let eights = fours & after(fours, four, 4);
        let first = eights & !after(eights, eight, 1);
        let here = lot.equal(b'.');
        let has_eight = first & !after(here, points, 8) != 0;
        let after_point = after(here, points, 1);
        let has_zero = after_point != 0 && after_point & lot.equal(b'0') != 0;
        (one, two, four, eight, points) = (digits, pairs, fours, eights, here);
        has_eight | has_zero
    })
}

/// Whether a number has five digits before the point, a zero after it, or an exponent
/// that is not a single digit up to 3.
#[cfg(target_arch = "aarch64")]
#[inline(always)]
pub(super) fn has_five_digits_or_other_power(data: Data<'_>) -> bool {
    let (mut one, mut two, mut five, mut points) = (0, 0, 0, 0);
    let (mut power, mut small) = (0, 0);
    // An exponent at the very end counts, as nothing tells that it ends there.
    let mut end = data.bytes.iter().rev().take(2);
    end.any(|byte| byte | 0x20 == b'e')
        || any_lot(data, |lot: Lot| {
            let digits = lot.digits();
            let pairs = digits & after(digits, one, 1);
            let fives = pairs & after(pairs, two, 2) & after(digits, one, 4);
            let first = fives & !after(fives, five, 1);
            let here = lot.equal(b'.');
            let has_five = first & !after(here, points, 5) != 0;
            let after_point = after(here, points, 1);
            let has_zero = after_point != 0 && after_point & lot.equal(b'0') != 0;
            // An `e` in any case, and a digit up to 3.
            let powers = lot.equal_but(0x20, b'E');
            let smalls = lot.equal_but(0x03, b'0');
            let is_short = after(smalls, small, 1) & !digits;
            let has_other = after(powers, power, 2) & !is_short != 0;
            (one, two, five, points) = (digits, pairs, fives, here);
            (power, small) = (powers, smalls);
            has_five | has_zero | has_other
        })
}
