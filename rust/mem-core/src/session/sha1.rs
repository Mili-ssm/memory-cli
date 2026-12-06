//! SHA-1 for the 12-character folder names of the background jobs (`hashlib.sha1(...).hexdigest()[:12]`): a name,
//! not a security measure, so it is written here instead of added as a dependency.

use std::fmt::Write;

/// The lowercase hex SHA-1 of `data`.
pub(super) fn hex(data: &[u8]) -> String {
    let mut state: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        let mut schedule = [0u32; 80];
        for (slot, word) in schedule.iter_mut().zip(block.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            schedule[i] = (schedule[i - 3] ^ schedule[i - 8] ^ schedule[i - 14] ^ schedule[i - 16])
                .rotate_left(1);
        }
        let mut reg = state;
        for (i, word) in schedule.iter().enumerate() {
            reg = round(reg, i, *word);
        }
        for (slot, add) in state.iter_mut().zip(reg) {
            *slot = slot.wrapping_add(add);
        }
    }
    state.iter().fold(String::new(), |mut out, word| {
        let _ = write!(out, "{word:08x}");
        out
    })
}

/// One of the 80 rounds on the registers `[a, b, c, d, e]`.
#[expect(
    clippy::many_single_char_names,
    reason = "the registers a to e and the round index of FIPS 180-4"
)]
fn round(reg: [u32; 5], i: usize, word: u32) -> [u32; 5] {
    let [a, b, c, d, e] = reg;
    let (f, k) = match i {
        0..20 => ((b & c) | (!b & d), 0x5A82_7999),
        20..40 => (b ^ c ^ d, 0x6ED9_EBA1),
        40..60 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
        _ => (b ^ c ^ d, 0xCA62_C1D6),
    };
    let next = a
        .rotate_left(5)
        .wrapping_add(f)
        .wrapping_add(e)
        .wrapping_add(k)
        .wrapping_add(word);
    [next, a, b.rotate_left(30), c, d]
}

#[cfg(test)]
mod tests {
    use super::hex;

    #[test]
    fn matches_the_published_vectors() {
        assert_eq!(hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        let long = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(
            hex(long.as_bytes()),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }
}
