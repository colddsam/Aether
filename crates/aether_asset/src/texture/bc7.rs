//! BC7 blocks. Each is stored in the best of three of the eight modes:
//! - Mode 6 has two colours with alpha, and 16 mixtures of them. Most blocks need no more.
//! - Mode 1 divides opaque blocks into two parts with two colours and 8 mixtures each.
//! - Mode 5 gives one channel its own mixtures, which suits alpha and the vectors of normal maps.
//!
//! <https://registry.khronos.org/DataFormat/specs/1.3/dataformat.1.3.html#bptc_bc7>

use glam::Vec4;

use super::fit::{Fit, GOOD, Parts, fit, fit_parts, mix, separate, vectors};
use super::{Bits, Block, Reader};

const LEVELS_4: [u8; 4] = [0, 21, 43, 64];
const LEVELS_8: [u8; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const LEVELS_16: [u8; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

/// The parts of blocks in mode 1. A bit is set for each pixel of the second part.
#[rustfmt::skip]
const PARTS: [u16; 64] = [
    0xcccc, 0x8888, 0xeeee, 0xecc8, 0xc880, 0xfeec, 0xfec8, 0xec80,
    0xc800, 0xffec, 0xfe80, 0xe800, 0xffe8, 0xff00, 0xfff0, 0xf000,
    0xf710, 0x008e, 0x7100, 0x08ce, 0x008c, 0x7310, 0x3100, 0x8cce,
    0x088c, 0x3110, 0x6666, 0x366c, 0x17e8, 0x0ff0, 0x718e, 0x399c,
    0xaaaa, 0xf0f0, 0x5a5a, 0x33cc, 0x3c3c, 0x55aa, 0x9696, 0xa55a,
    0x73ce, 0x13c8, 0x324c, 0x3bdc, 0x6996, 0xc33c, 0x9966, 0x0660,
    0x0272, 0x04e4, 0x4e40, 0x2720, 0xc936, 0x936c, 0x39c6, 0x639c,
    0x9336, 0x9cc6, 0x817e, 0xe718, 0xccf0, 0x0fcc, 0x7744, 0xee22,
];
/// The pixel of the second part whose number lacks its highest bit.
#[rustfmt::skip]
const ANCHORS: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15,
    15, 2, 8, 2, 2, 8, 8, 15, 2, 8, 2, 2, 8, 8, 2, 2,
    15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6,
    6, 2, 6, 8, 15, 15, 2, 2, 15, 15, 15, 15, 15, 2, 2, 15,
];

/// Colours have 7 bits per channel, and share an eighth bit among their channels.
fn snap_shared(color: Vec4, is_opaque: bool) -> [u8; 4] {
    let with = |shared: f32| {
        let high = ((color - shared) * 0.5).round().clamp(Vec4::ZERO, Vec4::splat(127.0));
        high * 2.0 + shared
    };
    let [even, odd] = [with(0.0), with(1.0)];
    // Only odd numbers reach 255.
    let odd_is_better = odd.distance_squared(color) < even.distance_squared(color);
    let best = if is_opaque || odd_is_better { odd } else { even };
    best.to_array().map(|c| c as u8)
}

/// Seven bits as eight.
fn widen(c: u8) -> u8 {
    c << 1 | c >> 6
}

const SEVEN_BITS: f32 = 127.0 / 255.0;

fn snap_seven(color: Vec4) -> [u8; 4] {
    let stored = (color * SEVEN_BITS).round().clamp(Vec4::ZERO, Vec4::splat(127.0));
    stored.to_array().map(|c| widen(c as u8))
}

/// Six bits per channel, and a seventh that all channels of both colours share.
fn snap_pair(ends: [Vec4; 2]) -> [[u8; 4]; 2] {
    let with = |shared: f32| {
        let stored = ends.map(|e| {
            let high = ((e * SEVEN_BITS - shared) * 0.5).round();
            let all = high.clamp(Vec4::ZERO, Vec4::splat(63.0)) * 2.0 + shared;
            let mut color = all.to_array().map(|c| widen(c as u8));
            color[3] = 255;
            color
        });
        let error: f32 = (stored.iter().zip(ends))
            .map(|(s, e)| Vec4::from_array(s.map(f32::from)).distance_squared(e))
            .sum();
        (stored, error)
    };
    let [even, odd] = [with(0.0), with(1.0)];
    if odd.1 < even.1 { odd.0 } else { even.0 }
}

pub fn encode(block: &Block) -> u128 {
    let pixels = vectors(block);
    let is_opaque = block.iter().all(|p| p[3] == 255);
    let whole = fit(&pixels, &LEVELS_16, |ends| ends.map(|e| snap_shared(e, is_opaque)));
    let mut least = whole.error;
    if least < GOOD {
        return put_whole(whole);
    }
    let mut out = None;
    if is_opaque {
        let parts = fit_parts(&pixels, &PARTS, &LEVELS_8, snap_pair);
        if parts.error < least {
            least = parts.error;
            out = Some(put_parts(parts));
        }
    }
    // Without the alpha channel, colours would have fewer mixtures than in mode 6.
    for channel in 0..if is_opaque { 3 } else { 4 } {
        let [others, own] = separate(&pixels, channel);
        let own = fit(&own, &LEVELS_4, |ends| {
            ends.map(|e| [e.x.round().clamp(0.0, 255.0) as u8, 0, 0, 0])
        });
        if own.error >= least {
            continue;
        }
        let others = fit(&others, &LEVELS_4, |ends| ends.map(snap_seven));
        if own.error + others.error < least {
            least = own.error + others.error;
            out = Some(put_separate(channel, others, own));
        }
    }
    out.unwrap_or_else(|| put_whole(whole))
}

/// The highest bit of the number of some pixels is not stored, so it has to be 0. The colours
/// change places if it is not.
fn lower<const N: usize>(ends: &mut [[u8; 4]; 2], chosen: &mut [u8; 16], anchor: u8, part: u16) {
    if usize::from(chosen[usize::from(anchor)]) >= N / 2 {
        ends.swap(0, 1);
        for (_, chosen) in chosen.iter_mut().enumerate().filter(|(i, _)| part >> i & 1 == 1) {
            *chosen = N as u8 - 1 - *chosen;
        }
    }
}

fn put_whole(Fit { mut ends, mut chosen, .. }: Fit) -> u128 {
    lower::<16>(&mut ends, &mut chosen, 0, u16::MAX);
    let mut out = Bits::default();
    out.put(1 << 6, 7);
    for channel in 0..4 {
        ends.iter().for_each(|e| out.put(u32::from(e[channel] >> 1), 7));
    }
    ends.iter().for_each(|e| out.put(u32::from(e[0] & 1), 1));
    put_chosen(&mut out, &chosen, 4, 1);
    out.block
}

fn put_parts(Parts { index, mut ends, mut chosen, .. }: Parts) -> u128 {
    let (mask, anchor) = (PARTS[index], ANCHORS[index]);
    lower::<8>(&mut ends[0], &mut chosen, 0, !mask);
    lower::<8>(&mut ends[1], &mut chosen, anchor, mask);
    let mut out = Bits::default();
    out.put(1 << 1, 2);
    out.put(index as u32, 6);
    for channel in 0..3 {
        ends.as_flattened().iter().for_each(|e| out.put(u32::from(e[channel] >> 2), 6));
    }
    ends.iter().for_each(|e| out.put(u32::from(e[0][0] >> 1 & 1), 1));
    put_chosen(&mut out, &chosen, 3, 1 | 1 << anchor);
    out.block
}

/// The channel with its own mixtures is stored in the place of alpha.
fn put_separate(channel: usize, mut others: Fit, mut own: Fit) -> u128 {
    lower::<4>(&mut others.ends, &mut others.chosen, 0, u16::MAX);
    lower::<4>(&mut own.ends, &mut own.chosen, 0, u16::MAX);
    others.ends.iter_mut().for_each(|e| e.swap(channel, 3));
    let mut out = Bits::default();
    out.put(1 << 5, 6);
    out.put((channel as u32 + 1) % 4, 2);
    for channel in 0..3 {
        others.ends.iter().for_each(|e| out.put(u32::from(e[channel] >> 1), 7));
    }
    own.ends.iter().for_each(|e| out.put(e[0].into(), 8));
    put_chosen(&mut out, &others.chosen, 2, 1);
    put_chosen(&mut out, &own.chosen, 2, 1);
    out.block
}

/// The numbers of the pixels in `anchors` lack their highest bit.
fn put_chosen(out: &mut Bits, chosen: &[u8; 16], bits: u32, anchors: u16) {
    for (i, &index) in chosen.iter().enumerate() {
        out.put(index.into(), bits - u32::from(anchors >> i & 1));
    }
}

fn take_chosen(bits: &mut Reader, count: u32, anchors: u16) -> [usize; 16] {
    std::array::from_fn(|i| bits.take(count - u32::from(anchors >> i & 1)) as usize)
}

pub fn decode(block: u128) -> Option<Block> {
    let mut bits = Reader { block };
    // The mode is the number of zeros before the first one.
    let mode = (block as u8).trailing_zeros();
    bits.take(mode + 1);
    match mode {
        1 => {
            let index = bits.take(6) as usize;
            let mut ends = [[[255u8; 4]; 2]; 2];
            for channel in 0..3 {
                let all = ends.as_flattened_mut().iter_mut();
                all.for_each(|e| e[channel] = (bits.take(6) << 1) as u8);
            }
            for pair in &mut ends {
                let shared = bits.take(1) as u8;
                pair.iter_mut().flat_map(|e| &mut e[..3]).for_each(|c| *c = widen(*c | shared));
            }
            let chosen = take_chosen(&mut bits, 3, 1 | 1 << ANCHORS[index]);
            Some(std::array::from_fn(|i| {
                let [a, b] = ends[usize::from(PARTS[index] >> i & 1)];
                std::array::from_fn(|c| mix(a[c], b[c], LEVELS_8[chosen[i]]))
            }))
        }
        5 => {
            let channel = (bits.take(2) as usize + 3) % 4;
            let mut ends = [[0u8; 4]; 2];
            for channel in 0..3 {
                ends.iter_mut().for_each(|e| e[channel] = widen(bits.take(7) as u8));
            }
            ends.iter_mut().for_each(|e| e[3] = bits.take(8) as u8);
            let others = take_chosen(&mut bits, 2, 1);
            let own = take_chosen(&mut bits, 2, 1);
            Some(std::array::from_fn(|i| {
                let mut pixel = std::array::from_fn(|c| {
                    let chosen = if c == 3 { own[i] } else { others[i] };
                    mix(ends[0][c], ends[1][c], LEVELS_4[chosen])
                });
                pixel.swap(channel, 3);
                pixel
            }))
        }
        6 => {
            let mut ends = [[0u8; 4]; 2];
            for channel in 0..4 {
                ends.iter_mut().for_each(|e| e[channel] = (bits.take(7) << 1) as u8);
            }
            for end in &mut ends {
                let shared = bits.take(1) as u8;
                end.iter_mut().for_each(|c| *c |= shared);
            }
            let chosen = take_chosen(&mut bits, 4, 1);
            Some(chosen.map(|i| std::array::from_fn(|c| mix(ends[0][c], ends[1][c], LEVELS_16[i]))))
        }
        _ => None,
    }
}
