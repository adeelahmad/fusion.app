//! Bloom filters (prints.py's): 512-bit blocks, 6 bits a key, all of a key's bits in one block, 10 bits
//! an entry. A run's `bloom.u64` is the words, little-endian.

use crate::BLOOM_BITS;

/// `_bloom_bits(key, nblocks)`: the key's block and its six bits in it (`a % 0` is 0, as numpy has it).
pub(crate) fn locate(key: u32, nblocks: u64) -> (u64, [u64; 6]) {
    let mut a = u64::from(key).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    a ^= a >> 29;
    a = a.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    a ^= a >> 32;
    let block = a.checked_rem(nblocks).unwrap_or(0);
    (block, std::array::from_fn(|j| (a >> (10 + 9 * j)) & 511))
}

/// Whether a block (its eight words) has all of a key's bits.
pub(crate) fn in_block(words: &[u64], bits: &[u64; 6]) -> bool {
    bits.iter().all(|&b| {
        words
            .get((b >> 6) as usize)
            .is_some_and(|w| (w >> (b & 63)) & 1 == 1)
    })
}

/// `bloom_words(n)`: an empty filter for n keys (at least one block).
pub fn bloom_words(n: u64) -> Vec<u64> {
    vec![0; (n * BLOOM_BITS).div_ceil(512).max(1) as usize * 8]
}

/// `bloom_add(words, keys)`.
pub fn bloom_add(words: &mut [u64], keys: &[u32]) {
    let nblocks = (words.len() / 8) as u64;
    for &k in keys {
        let (block, bits) = locate(k, nblocks);
        for b in bits {
            if let Some(w) = words.get_mut((block * 8 + (b >> 6)) as usize) {
                *w |= 1 << (b & 63);
            }
        }
    }
}

/// `bloom_build(keys)`.
pub fn bloom_build(keys: &[u32]) -> Vec<u64> {
    let mut words = bloom_words(keys.len() as u64);
    bloom_add(&mut words, keys);
    words
}

/// `bloom_maybe(words, keys)`: true where a key may be in the run (false: it surely isn't).
pub fn bloom_maybe(words: &[u64], keys: &[u32]) -> Vec<bool> {
    let nblocks = (words.len() / 8) as u64;
    keys.iter()
        .map(|&k| {
            let (block, bits) = locate(k, nblocks);
            let at = (block * 8) as usize;
            words.get(at..at + 8).is_some_and(|w| in_block(w, &bits))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sized_as_the_original() {
        assert_eq!(bloom_words(0).len(), 8);
        assert_eq!(bloom_words(51).len(), 8);
        assert_eq!(bloom_words(52).len(), 16);
        assert_eq!(bloom_words(1_000_000).len(), 156_256);
    }

    #[test]
    fn keys_are_found_and_others_mostly_not() {
        let keys: Vec<u32> = (0..10_000u32)
            .map(|i| i.wrapping_mul(2_654_435_761))
            .collect();
        let words = bloom_build(&keys);
        assert!(bloom_maybe(&words, &keys).iter().all(|m| *m));
        let others: Vec<u32> = (0..10_000u32)
            .map(|i| i.wrapping_mul(2_654_435_761) ^ 0x5555)
            .collect();
        let stray = bloom_maybe(&words, &others).iter().filter(|m| **m).count();
        assert!(stray < 300, "{stray}");
    }

    #[test]
    fn bits_as_the_original() {
        // prints._bloom_bits(np.array([1, 123456789], np.uint32), 7)
        let (block, bits) = locate(1, 7);
        let (block2, bits2) = locate(123_456_789, 7);
        assert_eq!((block, bits), BITS_1);
        assert_eq!((block2, bits2), BITS_2);
    }

    const BITS_1: (u64, [u64; 6]) = (6, [354, 271, 383, 184, 2, 404]);
    const BITS_2: (u64, [u64; 6]) = (5, [119, 445, 207, 310, 245, 305]);
}
