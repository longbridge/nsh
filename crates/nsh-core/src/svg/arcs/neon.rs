//! Looks at path data on arm64 with a bit for each byte, 64 at a time. To compare
//! bytes with those before them takes the vector units most of the time that a look at
//! long data takes. With bits it is a shift, which leaves them half of the work.

use std::arch::aarch64::*;

use super::{Data, LOT};

/// `bits`, each `count` places after where it was. `before` are those of the lot before.
#[inline(always)]
fn after(bits: u64, before: u64, count: u32) -> u64 {
    bits << count | before >> (u64::BITS - count)
}

/// Whether `look` is true for one of the lots of `data`. It has the bits for the bytes
/// of a lot that are something, the first one in the lowest bit.
#[inline(always)]
fn any_lot(data: Data<'_>, mut look: impl FnMut(Lot<'_>) -> bool) -> bool {
    let (lots, rest) = data.bytes.as_chunks::<LOT>();
    for bytes in lots {
        if look(Lot { bytes, skip: 0 }) {
            return true;
        }
    }
    if rest.is_empty() {
        return false;
    }
    match (data.bytes.last_chunk(), data.padded) {
        // Those that were looked at already are shifted out.
        (Some(bytes), _) => look(Lot {
            bytes,
            skip: LOT - rest.len(),
        }),
        (None, Some(padded)) => {
            let bytes = padded.first_chunk();
            bytes.is_some_and(|bytes| look(Lot { bytes, skip: 0 }))
        }
        (None, None) => true,
    }
}

#[derive(Clone, Copy)]
struct Lot<'a> {
    bytes: &'a [u8; LOT],
    /// The bytes to leave out.
    skip: usize,
}

impl Lot<'_> {
    #[inline(always)]
    fn equal(self, byte: u8) -> u64 {
        self.bits(|part, places| {
            // SAFETY: all processors for arm64 that NSH is built for have NEON.
            unsafe { vandq_u8(vceqq_u8(part, vdupq_n_u8(byte)), places) }
        })
    }

    /// The same, but for the bits `but` of a byte.
    #[inline(always)]
    fn equal_but(self, but: u8, byte: u8) -> u64 {
        self.bits(|part, places| {
            // SAFETY: as above.
            unsafe {
                let part = vbicq_u8(part, vdupq_n_u8(but));
                vandq_u8(vceqq_u8(part, vdupq_n_u8(byte)), places)
            }
        })
    }

    #[inline(always)]
    fn digits(self) -> u64 {
        self.bits(|part, places| {
            // SAFETY: as above.
            unsafe {
                let digit = vsubq_u8(part, vdupq_n_u8(b'0'));
                vandq_u8(vcltq_u8(digit, vdupq_n_u8(10)), places)
            }
        })
    }

    /// `look` returns the one of `places` for each byte of a vector that has a bit, and
    /// 0 for the others.
    #[inline(always)]
    fn bits(self, look: impl Fn(uint8x16_t, uint8x16_t) -> uint8x16_t) -> u64 {
        // SAFETY: a lot has as many bytes as four vectors, and as above.
        let bits = unsafe {
            let places = vreinterpretq_u8_u64(vdupq_n_u64(0x8040_2010_0804_0201));
            let lot = vld1q_u8_x4(self.bytes.as_ptr());
            let [a, b, c, d] = [lot.0, lot.1, lot.2, lot.3].map(|part| look(part, places));
            let sums = vpaddq_u8(vpaddq_u8(a, b), vpaddq_u8(c, d));
            vgetq_lane_u64::<0>(vreinterpretq_u64_u8(vpaddq_u8(sums, sums)))
        };
        bits >> self.skip
    }
}

/// Whether a number has five digits before the point.
#[inline(always)]
pub(super) fn has_five_digits(data: Data<'_>) -> bool {
    let (mut one, mut two, mut five, mut points) = (0, 0, 0, 0);
    any_lot(data, |lot| {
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
#[inline(always)]
pub(super) fn has_eight_digits_or_zero(data: Data<'_>) -> bool {
    let (mut one, mut two, mut four, mut eight, mut points) = (0, 0, 0, 0, 0);
    any_lot(data, |lot| {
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
#[inline(always)]
pub(super) fn has_five_digits_or_other_power(data: Data<'_>) -> bool {
    let (mut one, mut two, mut five, mut points) = (0, 0, 0, 0);
    let (mut power, mut small) = (0, 0);
    // An exponent at the very end counts, as nothing tells that it ends there.
    let mut end = data.bytes.iter().rev().take(2);
    end.any(|byte| byte | 0x20 == b'e')
        || any_lot(data, |lot| {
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
