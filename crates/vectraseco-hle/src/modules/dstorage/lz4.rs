//! LZ4's block format, for bytes kept on disk (`super::inflated`): a quick
//! packer, and an unpacker that takes any bytes and never writes or reads
//! outside what it is given. The block's unpacked length is kept beside it.

/// Bytes of the shortest match.
const LEAST: usize = 4;
/// The format's end: the last five bytes are literals, and no match begins
/// in the last twelve.
const TAIL: usize = 5;
const LAST_MATCH: usize = 12;
const FARTHEST: usize = 65_535;
const HASH_BITS: u32 = 14;

/// The packer's memory, used again from block to block.
pub(super) struct Packer(Vec<u32>);

impl Packer {
    pub(super) fn new() -> Packer {
        Packer(vec![0; 1 << HASH_BITS])
    }

    /// `bytes` as a block appended to `out`, or false with `out` as it was
    /// where that takes more than `most` bytes.
    pub(super) fn pack(&mut self, bytes: &[u8], most: usize, out: &mut Vec<u8>) -> bool {
        let began = out.len();
        self.0.fill(0);
        let word = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let (mut at, mut from, mut missed) = (0usize, 0usize, 0usize);
        while at + LAST_MATCH < bytes.len() {
            let hash = (word(at).wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize;
            // (Places are kept from 1 on: 0 is none.)
            let seen = std::mem::replace(&mut self.0[hash], at as u32 + 1) as usize;
            if seen == 0 || at + 1 - seen > FARTHEST || word(seen - 1) != word(at) {
                // Where nothing repeats, look less and less closely.
                missed += 1;
                at += 1 + (missed >> 6);
                continue;
            }
            missed = 0;
            let (mut start, mut source) = (at, seen - 1);
            while start > from && source > 0 && bytes[start - 1] == bytes[source - 1] {
                start -= 1;
                source -= 1;
            }
            let mut end = at + LEAST;
            let most_end = bytes.len() - TAIL;
            while end < most_end && bytes[end] == bytes[source + (end - start)] {
                end += 1;
            }
            sequence(out, &bytes[from..start], Some((start - source, end - start)));
            if out.len() - began > most {
                out.truncate(began);
                return false;
            }
            from = end;
            at = end;
        }
        sequence(out, &bytes[from..], None);
        if out.len() - began > most {
            out.truncate(began);
            return false;
        }
        true
    }
}

/// One sequence: literals, then a match (how far back, how long).
fn sequence(out: &mut Vec<u8>, literals: &[u8], found: Option<(usize, usize)>) {
    let extra = found.map_or(0, |(_, len)| len - LEAST);
    out.push((literals.len().min(15) << 4 | extra.min(15)) as u8);
    let long = |out: &mut Vec<u8>, len: usize| {
        if let Some(mut rest) = len.checked_sub(15) {
            while rest >= 255 {
                out.push(255);
                rest -= 255;
            }
            out.push(rest as u8);
        }
    };
    long(out, literals.len());
    out.extend_from_slice(literals);
    if let Some((back, _)) = found {
        out.extend_from_slice(&(back as u16).to_le_bytes());
        long(out, extra);
    }
}

/// A length's further bytes: each adds itself, and one under 255 ends it.
fn longer(block: &[u8], at: &mut usize, len: &mut usize) -> Option<()> {
    loop {
        let more = *block.get(*at)?;
        *at += 1;
        *len = len.checked_add(usize::from(more))?;
        if more != 255 {
            return Some(());
        }
    }
}

/// Unpacks from `at` and `to` on for as long as each sequence is a short one
/// far from both ends, which most are: up to 14 literals and a match of up to
/// 18 bytes from 16 back or more. One look at the room left then does for the
/// whole sequence. Gives where it stopped, always between two sequences:
/// whatever it does not take, damaged ones too, is [`unpack`]'s.
#[inline]
fn short_ones(block: &[u8], mut at: usize, out: &mut [u8], mut to: usize) -> (usize, usize) {
    /// The token, the literals' step, and the place of the match after 14.
    const TAKEN: usize = 17;
    /// 14 literals and two steps of 16.
    const GIVEN: usize = 46;
    while block.len() - at >= TAKEN && out.len() - to >= GIVEN {
        // SAFETY: `TAKEN` bytes of `block` from `at`: the token, 16 bytes
        // after it, and with at most 14 literals the two bytes after those.
        // `GIVEN` bytes of `out` from `to`: 16 for the literals, and 32 from
        // at most 14 further on. The match's source begins `back` bytes
        // before its place, asked to lie in `out`, and with `back >= 16` no
        // step of 16 overlaps its source. The two slices are apart.
        unsafe {
            let from = block.as_ptr().add(at);
            let token = usize::from(*from);
            let (literals, more) = (token >> 4, token & 15);
            if literals == 15 || more == 15 {
                break;
            }
            let back = usize::from(u16::from_le_bytes([*from.add(1 + literals), *from.add(2 + literals)]));
            if back < 16 || back > to + literals {
                break;
            }
            let into = out.as_mut_ptr().add(to);
            std::ptr::copy_nonoverlapping(from.add(1), into, 16);
            let into = into.add(literals);
            std::ptr::copy_nonoverlapping(into.sub(back).cast_const(), into, 16);
            if more + LEAST > 16 {
                std::ptr::copy_nonoverlapping(into.sub(back).add(16).cast_const(), into.add(16), 16);
            }
            at += 3 + literals;
            to += literals + more + LEAST;
        }
    }
    (at, to)
}

/// Unpacks `block` into the whole of `out`. `None` where it is no block of
/// exactly that many bytes (part of `out` may then be written).
pub(super) fn unpack(block: &[u8], out: &mut [u8]) -> Option<()> {
    /// Bytes moved at a step, past the end of what is asked for where there
    /// is room.
    const STEP: usize = 16;
    let (mut at, mut to) = (0usize, 0usize);
    loop {
        (at, to) = short_ones(block, at, out, to);
        let token = *block.get(at)?;
        at += 1;
        let mut literals = usize::from(token >> 4);
        if literals == 15 {
            longer(block, &mut at, &mut literals)?;
        }
        if literals > block.len() - at || literals > out.len() - to {
            return None;
        }
        if literals <= STEP && block.len() - at >= STEP && out.len() - to >= STEP {
            // SAFETY: `STEP` bytes of each, just asked; a block and what it
            // is unpacked into are apart (one is borrowed to be written).
            unsafe {
                std::ptr::copy_nonoverlapping(block.as_ptr().add(at), out.as_mut_ptr().add(to), STEP);
            }
        } else {
            out[to..to + literals].copy_from_slice(&block[at..at + literals]);
        }
        at += literals;
        to += literals;
        if at == block.len() {
            // The last sequence has no match.
            return (to == out.len()).then_some(());
        }
        let back = usize::from(u16::from_le_bytes([*block.get(at)?, *block.get(at + 1)?]));
        at += 2;
        let mut len = usize::from(token & 15);
        if len == 15 {
            longer(block, &mut at, &mut len)?;
        }
        len = len.checked_add(LEAST)?;
        if back == 0 || back > to || len > out.len() - to {
            return None;
        }
        if back >= STEP && out.len() - to - len >= STEP {
            let mut done = 0;
            while done < len {
                // SAFETY: `done < len`, and `STEP` bytes past `to + len` lie
                // in `out`; the source is `back >= STEP` bytes before, inside
                // `out` too, so the two do not overlap.
                unsafe {
                    let into = out.as_mut_ptr().add(to + done);
                    std::ptr::copy_nonoverlapping(into.sub(back).cast_const(), into, STEP);
                }
                done += STEP;
            }
        } else if back >= len {
            out.copy_within(to - back..to - back + len, to);
        } else if back == 1 {
            let byte = out[to - 1];
            out[to..to + len].fill(byte);
        } else {
            // It repeats itself: what is there doubles at each step.
            let source = to - back;
            let mut done = 0;
            while done < len {
                let n = (back + done).min(len - done);
                out.copy_within(source..source + n, to + done);
                done += n;
            }
        }
        to += len;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in super::super) struct Dice(pub(in super::super) u64);
    impl Dice {
        pub(in super::super) fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % n.max(1)
        }
    }

    /// Bytes with runs, repeats near and far, and noise.
    pub(in super::super) fn sample(dice: &mut Dice, len: usize) -> Vec<u8> {
        let mut bytes: Vec<u8> = Vec::with_capacity(len + 700);
        while bytes.len() < len {
            let n = 1 + dice.below(600);
            match dice.below(4) {
                0 => bytes.extend(std::iter::repeat_n(dice.below(256) as u8, n)),
                1 | 2 if !bytes.is_empty() => {
                    let back = 1 + dice.below(bytes.len().min(if n % 2 == 0 { 24 } else { 80_000 }));
                    for _ in 0..n {
                        bytes.push(bytes[bytes.len() - back]);
                    }
                }
                _ => bytes.extend((0..n).map(|_| dice.below(256) as u8)),
            }
        }
        bytes.truncate(len);
        bytes
    }

    #[test]
    fn what_is_packed_unpacks_to_the_same_bytes() {
        let mut dice = Dice(0x9E37_79B9);
        let mut packer = Packer::new();
        for round in 0..600 {
            let len = if round < 80 { round } else { dice.below(200_000) };
            let bytes = sample(&mut dice, len);
            let mut block = vec![9];
            assert!(packer.pack(&bytes, usize::MAX, &mut block));
            let mut out = vec![0; len];
            assert_eq!(unpack(&block[1..], &mut out), Some(()), "{len} bytes");
            assert!(out == bytes, "{len} bytes");
            // Of another length: refused.
            assert_eq!(unpack(&block[1..], &mut vec![0; len + 1]), None);
            if len > 0 {
                assert_eq!(unpack(&block[1..], &mut out[..len - 1]), None);
            }
        }
    }

    #[test]
    fn a_block_from_another_packer_unpacks() {
        // "abcd" and a match of 8 at 4 back, then five literals.
        let block = [0x44, b'a', b'b', b'c', b'd', 4, 0, 0x50, b'v', b'w', b'x', b'y', b'z'];
        let mut out = [0; 17];
        assert_eq!(unpack(&block, &mut out), Some(()));
        assert_eq!(&out, b"abcdabcdabcdvwxyz");
    }

    #[test]
    fn a_damaged_block_never_leaves_its_bounds() {
        let mut dice = Dice(77);
        let mut packer = Packer::new();
        for _ in 0..4_000 {
            let len = 1 + dice.below(3_000);
            let bytes = sample(&mut dice, len);
            let mut block = Vec::new();
            packer.pack(&bytes, usize::MAX, &mut block);
            for _ in 0..1 + dice.below(4) {
                let at = dice.below(block.len());
                block[at] = dice.below(256) as u8;
            }
            block.truncate(1 + dice.below(block.len()));
            let mut out = vec![0xA5; len + 64];
            let _ = unpack(&block, &mut out[32..32 + len]);
            assert!(out[..32].iter().chain(&out[32 + len..]).all(|&b| b == 0xA5));
        }
        assert_eq!(unpack(&[], &mut []), None);
    }

    #[test]
    fn what_does_not_shrink_enough_is_not_packed() {
        let mut dice = Dice(5);
        let noise: Vec<u8> = (0..50_000).map(|_| dice.below(256) as u8).collect();
        let mut out = vec![1, 2, 3];
        assert!(!Packer::new().pack(&noise, 45_000, &mut out));
        assert_eq!(out, [1, 2, 3]);
    }
}
