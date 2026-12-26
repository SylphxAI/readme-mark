//! Zero-dependency RFC 4648 base64, FIPS 180-4 SHA-256, and RFC 3986 percent-coding
//! backed by the single-source pure-Silex kernel (`src/mark_policy/mark_policy.sx`).

use crate::mark_policy::{
    rm_b64_pack24, rm_b64_pad_needed, rm_b64_sextet, rm_b64_std_char, rm_hex_pair_byte,
    rm_hex_upper, rm_hex_val, rm_pct_out_len, rm_rfc3986_unreserved, rm_sha256_pad_zeros,
};

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// Encodes `input` using standard RFC 4648 base64 with `=` padding.
pub fn base64_standard(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u64;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u64;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u64;
        let packed = rm_b64_pack24(b0, b1, b2);
        let pad = rm_b64_pad_needed(chunk.len() as u64);
        out.push(rm_b64_std_char(rm_b64_sextet(packed, 0)) as u8 as char);
        out.push(rm_b64_std_char(rm_b64_sextet(packed, 1)) as u8 as char);
        out.push(if pad < 2 {
            rm_b64_std_char(rm_b64_sextet(packed, 2)) as u8 as char
        } else {
            '='
        });
        out.push(if pad == 0 {
            rm_b64_std_char(rm_b64_sextet(packed, 3)) as u8 as char
        } else {
            '='
        });
    }
    out
}

/// Computes the FIPS 180-4 SHA-256 digest of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    let zeros = rm_sha256_pad_zeros(data.len() as u64) as usize;
    padded.resize(padded.len() + zeros, 0);
    padded.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    let mut w = [0u32; 64];
    for block in padded.as_chunks::<64>().0 {
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            *slot = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h = [
            h[0].wrapping_add(a),
            h[1].wrapping_add(b),
            h[2].wrapping_add(c),
            h[3].wrapping_add(d),
            h[4].wrapping_add(e),
            h[5].wrapping_add(f),
            h[6].wrapping_add(g),
            h[7].wrapping_add(hh),
        ];
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Percent-encodes every byte outside RFC 3986 unreserved characters (`A-Za-z0-9-_.~`).
pub fn percent_encode(s: &str) -> String {
    let cap: usize = s.bytes().map(|b| rm_pct_out_len(b as u64) as usize).sum();
    let mut out = String::with_capacity(cap);
    for b in s.bytes() {
        if rm_rfc3986_unreserved(b as u64) != 0 {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(rm_hex_upper((b >> 4) as u64) as u8 as char);
            out.push(rm_hex_upper((b & 0x0f) as u64) as u8 as char);
        }
    }
    out
}

/// Decodes `%XX` sequences; preserves malformed escapes and returns `s` on invalid UTF-8.
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = rm_hex_val(bytes[i + 1] as u64);
            let lo = rm_hex_val(bytes[i + 2] as u64);
            if hi != 255 && lo != 255 {
                out.push(rm_hex_pair_byte(hi, lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4648_fips180_and_percent_vectors() {
        assert_eq!(base64_standard(b""), "");
        assert_eq!(base64_standard(b"f"), "Zg==");
        assert_eq!(base64_standard(b"fo"), "Zm8=");
        assert_eq!(base64_standard(b"foo"), "Zm9v");
        assert_eq!(base64_standard(b"foobar"), "Zm9vYmFy");
        assert_eq!(
            base64_standard(&sha256(b"")),
            "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="
        );
        assert_eq!(
            base64_standard(&sha256(b"abc")),
            "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
        );
        assert_eq!(percent_encode("a-b_c.d~e f/g?h"), "a-b_c.d~e%20f%2Fg%3Fh");
        assert_eq!(percent_decode("hello%20%F0%9F%94%A5%ZZ%2"), "hello 🔥%ZZ%2");
        assert_eq!(percent_decode("%FF"), "%FF");
    }
}
