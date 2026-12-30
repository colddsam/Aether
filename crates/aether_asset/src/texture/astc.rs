//! ASTC blocks of 4 by 4 pixels. Each is stored in the best of these ways:
//! - One pair of colours, with 12 different weights for opaque blocks and 6 for others, so that
//!   colours keep all 8 bits. Most blocks need no more.
//! - Two parts with a pair of colours and 6 weights each, for opaque blocks.
//! - One pair of colours and two planes of 4 weights. One plane belongs to a single channel, which
//!   suits alpha and the vectors of normal maps.
//!
//! <https://registry.khronos.org/DataFormat/specs/1.3/dataformat.1.3.html#ASTC>

use std::array::from_fn;
use std::sync::LazyLock;

use glam::Vec4;

use super::fit::{Fit, GOOD, Parts, fit, fit_parts, mix, separate, vectors};
use super::{Bits, Block, Reader};

/// Weights of pixels: a trit, if there is one, above some bits.
struct Weights<const N: usize> {
    /// Size of the grid of weights and their range.
    mode: u32,
    has_trits: bool,
    bits: u32,
    /// The shares, growing, and the number that stands for each.
    levels: [u8; N],
    numbers: [u8; N],
}

const WEIGHTS_12: Weights<12> = Weights {
    mode: 0x251,
    has_trits: true,
    bits: 2,
    levels: [0, 5, 11, 17, 23, 28, 36, 41, 47, 53, 59, 64],
    numbers: [0, 4, 8, 2, 6, 10, 11, 7, 3, 9, 5, 1],
};
const WEIGHTS_6: Weights<6> = Weights {
    mode: 0x43,
    has_trits: true,
    bits: 1,
    levels: [0, 12, 25, 39, 52, 64],
    numbers: [0, 2, 4, 5, 3, 1],
};
/// With two planes.
const WEIGHTS_4: Weights<4> = Weights {
    mode: 0x442,
    has_trits: false,
    bits: 2,
    levels: [0, 21, 43, 64],
    numbers: [0, 1, 2, 3],
};

/// How colours are stored: the lower and the upper one, channel by channel.
const RGB: u32 = 8;
const RGBA: u32 = 12;

/// Five trits in eight bits, as the specification unpacks them.
fn trits(packed: u32) -> [u32; 5] {
    let bit = |i: u32| packed >> i & 1;
    let bits = |high: u32, low: u32| packed >> low & ((1 << (high - low + 1)) - 1);
    let (c, t3, t4) = if bits(4, 2) == 7 {
        (bits(7, 5) << 2 | bits(1, 0), 2, 2)
    } else if bits(6, 5) == 3 {
        (bits(4, 0), bit(7), 2)
    } else {
        (bits(4, 0), bits(6, 5), bit(7))
    };
    let of_c = |i: u32| c >> i & 1;
    let (t0, t1, t2) = if c & 3 == 3 {
        (of_c(3) << 1 | (of_c(2) & !of_c(3) & 1), of_c(4), 2)
    } else if c >> 2 & 3 == 3 {
        (c & 3, 2, 2)
    } else {
        (of_c(1) << 1 | (of_c(0) & !of_c(1) & 1), c >> 2 & 3, of_c(4))
    };
    [t0, t1, t2, t3, t4]
}

/// The way back, by the number that the trits make in base 3. The lowest candidate is kept,
/// because groups that are cut off need zeros at the end.
static PACKED: LazyLock<[u8; 243]> = LazyLock::new(|| {
    let mut table = [0; 243];
    for packed in (0..=255u8).rev() {
        let number = trits(packed.into()).iter().rev().fold(0, |sum, t| sum * 3 + t);
        table[number as usize] = packed;
    }
    table
});

/// Bits of the packed trits that follow each of five numbers.
const AFTER: [u32; 5] = [2, 2, 1, 2, 1];

/// Numbers of a trit above some bits.
fn put_trits(out: &mut Bits, numbers: &[u8], bits: u32) {
    for group in numbers.chunks(5) {
        let trits = group.iter().rev().fold(0, |sum, n| sum * 3 + u32::from(n >> bits));
        let mut packed = u32::from(PACKED[trits as usize]);
        for (&number, after) in group.iter().zip(AFTER) {
            out.put(u32::from(number) & ((1 << bits) - 1), bits);
            out.put(packed & ((1 << after) - 1), after);
            packed >>= after;
        }
    }
}

fn take_trits(from: &mut Reader, numbers: &mut [u8], bits: u32) {
    for group in numbers.chunks_mut(5) {
        let (mut packed, mut at) = (0, 0);
        for (number, after) in group.iter_mut().zip(AFTER) {
            *number = from.take(bits) as u8;
            packed |= from.take(after) << at;
            at += after;
        }
        group.iter_mut().zip(trits(packed)).for_each(|(n, trit)| *n |= (trit << bits) as u8);
    }
}

/// Colours that are stored as a trit above some bits.
struct Shades {
    bits: u32,
    /// What each number stands for.
    values: Vec<u8>,
    /// The number that is nearest to each value.
    nearest: [u8; 256],
}

impl Shades {
    /// `factor` and `spread`, which places the bits above the lowest one, are from the
    /// specification.
    fn new(bits: u32, factor: u32, spread: fn(u32) -> u32) -> Self {
        let value = |number: u32| {
            let all = if number & 1 == 1 { 0x1ff } else { 0 };
            let t = (number >> bits) * factor + spread(number >> 1 & ((1 << (bits - 1)) - 1));
            let t = t ^ all;
            ((all & 0x80) | t >> 2) as u8
        };
        let values: Vec<u8> = (0..3 << bits).map(value).collect();
        let nearest = from_fn(|wanted| {
            let off = |n: &u8| values[usize::from(*n)].abs_diff(wanted as u8);
            (0..values.len() as u8).min_by_key(off).unwrap_or(0)
        });
        Self { bits, values, nearest }
    }

    fn snap(&self, color: Vec4) -> [u8; 4] {
        let color = color.round().clamp(Vec4::ZERO, Vec4::splat(255.0));
        color.to_array().map(|c| self.values[usize::from(self.nearest[c as usize])])
    }
}

static SHADES_24: LazyLock<Shades> =
    LazyLock::new(|| Shades::new(3, 44, |cb| cb << 7 | cb << 2 | cb));
static SHADES_48: LazyLock<Shades> = LazyLock::new(|| Shades::new(4, 22, |dcb| dcb << 6 | dcb));

/// How the 1024 kinds of blocks with two parts divide 4 by 4 pixels. A bit is set for each pixel
/// of the second part.
fn mask_of(kind: u32) -> u16 {
    let mut n = kind + 1024;
    n ^= n >> 15;
    n = n.wrapping_mul(0xeede_0891);
    n ^= n >> 5;
    n = n.wrapping_add(n << 16);
    n ^= n >> 7;
    n ^= n >> 3;
    n ^= n << 6;
    n ^= n >> 17;
    let other = if kind & 2 == 2 { 4 } else { 5 };
    let shifts = if kind & 1 == 1 { [other, 5] } else { [5, other] };
    let seed = |i: u32| (n >> (i * 4) & 15).pow(2) >> shifts[i as usize % 2];
    let mut mask = 0;
    for i in 0..16 {
        // Small blocks count in steps of two.
        let (x, y) = (i % 4 * 2, i / 4 * 2);
        let a = (seed(0) * x + seed(1) * y + (n >> 14)) & 63;
        let b = (seed(2) * x + seed(3) * y + (n >> 10)) & 63;
        mask |= u16::from(a < b) << i;
    }
    mask
}

/// The kinds that differ, and their masks.
static PARTS: LazyLock<(Vec<u16>, Vec<u16>)> = LazyLock::new(|| {
    let (mut kinds, mut masks) = (Vec::new(), Vec::new());
    for kind in 0..1024 {
        let mask = mask_of(kind.into());
        if mask != 0 && mask != u16::MAX && !masks.contains(&mask) && !masks.contains(&!mask) {
            kinds.push(kind);
            masks.push(mask);
        }
    }
    (kinds, masks)
});

fn snap_bytes(color: Vec4) -> [u8; 4] {
    color.round().clamp(Vec4::ZERO, Vec4::splat(255.0)).to_array().map(|c| c as u8)
}

/// The colours have to be in this order, because the other one would mean something else.
fn is_in_order([a, b]: &[[u8; 4]; 2]) -> bool {
    let sum = |e: &[u8; 4]| e[..3].iter().map(|&c| u32::from(c)).sum::<u32>();
    sum(b) >= sum(a)
}

impl<const N: usize> Weights<N> {
    /// Weights start at the other end of the block, with their bits in reverse.
    fn put(&self, chosen: &[u8]) -> Bits {
        let mut numbers = [0; 32];
        numbers.iter_mut().zip(chosen).for_each(|(n, &i)| *n = self.numbers[usize::from(i)]);
        let numbers = &numbers[..chosen.len()];
        let mut out = Bits::default();
        if self.has_trits {
            put_trits(&mut out, numbers, self.bits);
        } else {
            numbers.iter().for_each(|&n| out.put(n.into(), self.bits));
        }
        out
    }

    /// The shares of the pixels.
    fn take<const M: usize>(&self, block: u128) -> [u8; M] {
        let mut from = Reader { block: block.reverse_bits() };
        let mut numbers = [0; M];
        if self.has_trits {
            take_trits(&mut from, &mut numbers, self.bits);
        } else {
            numbers.iter_mut().for_each(|n| *n = from.take(self.bits) as u8);
        }
        numbers.map(|n| {
            let level = self.numbers.iter().position(|&m| m == n);
            level.map_or(0, |i| self.levels[i])
        })
    }

    fn turn(&self, chosen: &mut u8) {
        *chosen = N as u8 - 1 - *chosen;
    }

    fn put_whole(&self, Fit { mut ends, mut chosen, .. }: Fit, colors: u32) -> u128 {
        if !is_in_order(&ends) {
            ends.swap(0, 1);
            chosen.iter_mut().for_each(|c| self.turn(c));
        }
        let mut out = Bits::default();
        out.put(self.mode, 11);
        out.put(0, 2);
        out.put(colors, 4);
        for channel in 0..channels(colors) {
            ends.iter().for_each(|e| out.put(e[channel].into(), 8));
        }
        out.block | self.put(&chosen).block.reverse_bits()
    }
}

fn channels(colors: u32) -> usize {
    if colors == RGBA { 4 } else { 3 }
}

fn put_parts(Parts { index, mut ends, mut chosen, .. }: Parts) -> u128 {
    let (kinds, masks) = &*PARTS;
    for (part, ends) in ends.iter_mut().enumerate().filter(|(_, ends)| !is_in_order(ends)) {
        ends.swap(0, 1);
        let own = chosen.iter_mut().enumerate();
        own.filter(|(i, _)| usize::from(masks[index] >> i & 1) == part)
            .for_each(|(_, c)| WEIGHTS_6.turn(c));
    }
    let mut out = Bits::default();
    out.put(WEIGHTS_6.mode, 11);
    out.put(1, 2);
    out.put(kinds[index].into(), 10);
    // Both parts store their colours in the same way.
    out.put(0, 2);
    out.put(RGB, 4);
    let number = |i: usize| SHADES_24.nearest[usize::from(ends[i / 6][i % 2][i % 6 / 2])];
    put_trits(&mut out, &from_fn::<_, 12, _>(number), SHADES_24.bits);
    out.block | WEIGHTS_6.put(&chosen).block.reverse_bits()
}

/// The bits of the weights of two planes.
const PLANES: u32 = 64;

/// Opaque blocks store their alpha as well.
fn put_separate(channel: usize, mut others: Fit, own: Fit) -> u128 {
    others.ends.iter_mut().zip(own.ends).for_each(|(e, own)| e[channel] = own[0]);
    let mut chosen: [u8; 32] =
        from_fn(|i| if i % 2 == 0 { others.chosen[i / 2] } else { own.chosen[i / 2] });
    if !is_in_order(&others.ends) {
        others.ends.swap(0, 1);
        chosen.iter_mut().for_each(|c| WEIGHTS_4.turn(c));
    }
    let mut out = Bits::default();
    out.put(WEIGHTS_4.mode, 11);
    out.put(0, 2);
    out.put(RGBA, 4);
    let number = |i: usize| SHADES_48.nearest[usize::from(others.ends[i % 2][i / 2])];
    put_trits(&mut out, &from_fn::<_, 8, _>(number), SHADES_48.bits);
    let channel = (channel as u128) << (128 - PLANES - 2);
    out.block | channel | WEIGHTS_4.put(&chosen).block.reverse_bits()
}

pub fn encode(block: &Block) -> u128 {
    let pixels = vectors(block);
    let is_opaque = block.iter().all(|p| p[3] == 255);
    let snap = |ends: [Vec4; 2]| ends.map(snap_bytes);
    let whole = if is_opaque {
        fit(&pixels, &WEIGHTS_12.levels, snap)
    } else {
        fit(&pixels, &WEIGHTS_6.levels, snap)
    };
    let mut least = whole.error;
    let mut out = None;
    if is_opaque && least >= GOOD {
        let parts =
            fit_parts(&pixels, &PARTS.1, &WEIGHTS_6.levels, |ends| ends.map(|e| SHADES_24.snap(e)));
        if parts.error < least {
            least = parts.error;
            out = Some(put_parts(parts));
        }
    }
    // Alpha that is the same everywhere needs no plane.
    let count = if is_opaque { 3 } else { 4 };
    for channel in 0..if least >= GOOD { count } else { 0 } {
        let [others, own] = separate(&pixels, channel);
        let snap = |ends: [Vec4; 2]| ends.map(|e| SHADES_48.snap(e));
        let own = fit(&own, &WEIGHTS_4.levels, snap);
        if own.error >= least {
            continue;
        }
        let others = fit(&others, &WEIGHTS_4.levels, snap);
        if own.error + others.error < least {
            least = own.error + others.error;
            out = Some(put_separate(channel, others, own));
        }
    }
    out.unwrap_or_else(|| {
        if is_opaque { WEIGHTS_12.put_whole(whole, RGB) } else { WEIGHTS_6.put_whole(whole, RGBA) }
    })
}

pub fn decode(block: u128) -> Option<Block> {
    let mut bits = Reader { block };
    let (mode, parts) = (bits.take(11), bits.take(2));
    let is = |weights: u32, count| mode == weights && parts == count;
    if is(WEIGHTS_6.mode, 1) {
        let mask = mask_of(bits.take(10));
        if bits.take(6) != RGB << 2 {
            return None;
        }
        let mut numbers = [0; 12];
        take_trits(&mut bits, &mut numbers, SHADES_24.bits);
        let shares: [u8; 16] = WEIGHTS_6.take(block);
        return Some(from_fn(|i| {
            let at = usize::from(mask >> i & 1) * 6;
            let value = |i: usize| SHADES_24.values[usize::from(numbers[i])];
            from_fn(|c| match c {
                3 => 255,
                _ => mix(value(at + c * 2), value(at + c * 2 + 1), shares[i]),
            })
        }));
    }
    let colors = bits.take(4);
    let mut ends = [[255u8; 4]; 2];
    if is(WEIGHTS_4.mode, 0) && colors == RGBA {
        let mut numbers = [0; 8];
        take_trits(&mut bits, &mut numbers, SHADES_48.bits);
        for (i, &number) in numbers.iter().enumerate() {
            ends[i % 2][i / 2] = SHADES_48.values[usize::from(number)];
        }
        let own = (block >> (128 - PLANES - 2)) as usize & 3;
        let shares: [u8; 32] = WEIGHTS_4.take(block);
        return Some(from_fn(|i| {
            from_fn(|c| mix(ends[0][c], ends[1][c], shares[i * 2 + usize::from(c == own)]))
        }));
    }
    for channel in 0..channels(colors) {
        ends.iter_mut().for_each(|e| e[channel] = bits.take(8) as u8);
    }
    let shares: [u8; 16] = match colors {
        RGB if is(WEIGHTS_12.mode, 0) => WEIGHTS_12.take(block),
        RGBA if is(WEIGHTS_6.mode, 0) => WEIGHTS_6.take(block),
        _ => return None,
    };
    Some(shares.map(|share| from_fn(|c| mix(ends[0][c], ends[1][c], share))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trits_can_be_packed_and_unpacked() {
        for number in 0..243u32 {
            let packed = PACKED[number as usize];
            let digits = [1, 3, 9, 27, 81].map(|place| number / place % 3);
            assert_eq!(trits(packed.into()), digits);
        }
        // A single one leaves everything after its two bits at zero.
        assert_eq!([0, 1, 2].map(|i| PACKED[i]), [0, 1, 2]);
    }

    /// Works out the shares like the specification does.
    #[test]
    fn numbers_stand_for_the_right_shares() {
        fn check<const N: usize>(kind: &Weights<N>, factor: u32, second: u32) {
            for (level, number) in kind.levels.iter().zip(kind.numbers.map(u32::from)) {
                let (trit, low) = (number >> kind.bits, number & ((1 << kind.bits) - 1));
                let all = if low & 1 == 1 { 0x7f } else { 0 };
                let t = (trit * factor + if low & 2 == 2 { second } else { 0 }) ^ all;
                let t = (all & 0x20) | t >> 2;
                assert_eq!(u32::from(*level), if t > 32 { t + 1 } else { t }, "{number}");
            }
        }
        check(&WEIGHTS_12, 23, 0b100_0101);
        check(&WEIGHTS_6, 50, 0);
    }

    #[test]
    fn shades_are_spread_evenly() {
        for (shades, step) in [(&*SHADES_24, 13), (&*SHADES_48, 7)] {
            let mut values = shades.values.clone();
            values.sort_unstable();
            assert_eq!((values[0], values[values.len() - 1]), (0, 255));
            for pair in values.windows(2) {
                assert!((1..=step).contains(&(pair[1] - pair[0])), "{pair:?} of {step}");
            }
        }
    }
}
