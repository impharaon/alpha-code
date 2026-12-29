//! Ed25519 signature verification (RFC 8032 §5.1.7), the primitive under the desktop's two trust
//! chains. It only verifies: no key is made and nothing is signed here, every input is public, so
//! nothing needs to run in constant time.
//!
//! The rules are the strict ones of the RFC: a key or a commitment that is not the canonical encoding
//! of a point is refused, and so is a scalar that was not reduced, which makes a signature the only
//! one of its key and message.

use crate::release_manifest::ManifestSignatureVerifier;
use crate::signature::{ED25519_PUBLIC_KEY_BYTES, ED25519_SIGNATURE_BYTES, raw_ed25519_key};

/// Verifies signatures under keys in their SPKI encoding.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ed25519Verifier;

impl ManifestSignatureVerifier for Ed25519Verifier {
    fn verify_ed25519(&self, public_key_spki_der: &[u8], message: &[u8], signature: &[u8]) -> bool {
        let signature = <&[u8; ED25519_SIGNATURE_BYTES]>::try_from(signature).ok();
        raw_ed25519_key(public_key_spki_der)
            .zip(signature)
            .is_some_and(|(key, signature)| verifies(&key, message, signature))
    }
}

fn verifies(key: &[u8; ED25519_PUBLIC_KEY_BYTES], message: &[u8], signature: &[u8; ED25519_SIGNATURE_BYTES]) -> bool {
    let (mut commitment, mut response) = ([0; 32], [0; 32]);
    commitment.copy_from_slice(&signature[..32]);
    response.copy_from_slice(&signature[32..]);
    let response = Scalar::from_le_bytes(&response);
    let Some(public) = Point::decode(key) else { return false };
    if !response.is_reduced() {
        return false;
    }
    let challenge = Scalar::reduce(&sha512(&[&commitment, key, message]));
    // R = [S]B - [k]A. Only the canonical encoding of R is equal to an encoding.
    Point::sum_of_multiples(&response, &BASE, &challenge, &public.negated()).encode() == commitment
}

// ── the field of 2^255 - 19 ──────────────────────────────────────────────────────────────────

const LIMB_BITS: u32 = 51;
const LIMB: u64 = (1 << LIMB_BITS) - 1;

/// An element in five limbs of 51 bits. Every operation returns limbs below 2^52.
#[derive(Clone, Copy, Debug)]
struct Fe([u64; 5]);

const ZERO: Fe = Fe([0; 5]);
const ONE: Fe = Fe([1, 0, 0, 0, 0]);
/// -121665/121666, the constant of the curve.
const D: Fe = Fe([0x34dca_135978a3, 0x1a828_3b156ebd, 0x5e7a2_6001c029, 0x739c6_63a03cbb, 0x52036_cee2b6ff]);
const TWO_D: Fe = Fe([0x69b94_26b2f159, 0x35050_762add7a, 0x3cf44_c0038052, 0x6738c_c7407977, 0x2406d_9dc56dff]);
const SQRT_MINUS_ONE: Fe =
    Fe([0x61b27_4a0ea0b0, 0x0d5a5_fc8f189d, 0x7ef5e_9cbd0c60, 0x78595_a6804c9e, 0x2b832_4804fc1d]);

impl Fe {
    fn carried(mut limbs: [u64; 5]) -> Self {
        let mut carry = 0;
        for limb in &mut limbs {
            *limb += carry;
            carry = *limb >> LIMB_BITS;
            *limb &= LIMB;
        }
        limbs[0] += 19 * carry;
        Self(limbs)
    }

    fn plus(self, other: Self) -> Self {
        Self::carried(std::array::from_fn(|index| self.0[index] + other.0[index]))
    }

    fn minus(self, other: Self) -> Self {
        // Four times the modulus keeps every limb positive.
        const FOUR_P: [u64; 5] = [4 * (LIMB - 18), 4 * LIMB, 4 * LIMB, 4 * LIMB, 4 * LIMB];
        Self::carried(std::array::from_fn(|index| self.0[index] + FOUR_P[index] - other.0[index]))
    }

    fn times(self, other: Self) -> Self {
        let mut wide = [0u128; 5];
        for (row, left) in self.0.into_iter().enumerate() {
            for (column, right) in other.0.into_iter().enumerate() {
                // 2^255 is 19.
                let folded = if row + column >= 5 { 19 * right } else { right };
                wide[(row + column) % 5] += u128::from(left) * u128::from(folded);
            }
        }
        let mut carry = 0u128;
        let limbs = wide.map(|limb| {
            let limb = limb + carry;
            carry = limb >> LIMB_BITS;
            low_limb(limb)
        });
        let folded = u128::from(limbs[0]) + 19 * carry;
        let (first, second) = (low_limb(folded), limbs[1] + low_limb(folded >> LIMB_BITS));
        Self([first, second, limbs[2], limbs[3], limbs[4]])
    }

    /// `self` to the power of the little-endian `exponent`.
    fn power(self, exponent: &[u8; 32]) -> Self {
        bits(exponent).rev().fold(ONE, |result, bit| {
            let squared = result.times(result);
            if bit { squared.times(self) } else { squared }
        })
    }

    fn inverted(self) -> Self {
        // 2^255 - 21
        let mut exponent = [0xff; 32];
        (exponent[0], exponent[31]) = (0xeb, 0x7f);
        self.power(&exponent)
    }

    /// The low 255 bits of `bytes`; `None` when they are not below the modulus.
    fn decode(bytes: &[u8; 32]) -> Option<Self> {
        let mut limbs = [0; 5];
        for (index, bit) in bits(bytes).take(255).enumerate() {
            limbs[index / LIMB_BITS as usize] |= u64::from(bit) << (index % LIMB_BITS as usize);
        }
        let read = Self(limbs);
        let mut own = *bytes;
        own[31] &= 0x7f;
        (read.encode() == own).then_some(read)
    }

    /// The one encoding below the modulus.
    fn encode(self) -> [u8; 32] {
        let mut limbs = Self::carried(self.0).0;
        // One more than the quotient's carry says whether the modulus still fits.
        let carry = limbs.iter().fold(19, |carry, limb| (limb + carry) >> LIMB_BITS);
        limbs[0] += 19 * carry;
        let mut carry = 0;
        for limb in &mut limbs {
            *limb += carry;
            carry = *limb >> LIMB_BITS;
            *limb &= LIMB;
        }
        let mut bytes = [0; 32];
        for index in 0..255 {
            let bit = (limbs[index / LIMB_BITS as usize] >> (index % LIMB_BITS as usize)) & 1;
            bytes[index / 8] |= u8::from(bit == 1) << (index % 8);
        }
        bytes
    }

    fn is_odd(self) -> bool {
        self.encode()[0] & 1 == 1
    }

    fn equals(self, other: Self) -> bool {
        self.encode() == other.encode()
    }
}

/// The low 51 bits, which always fit.
fn low_limb(wide: u128) -> u64 {
    u64::try_from(wide & u128::from(LIMB)).unwrap_or(LIMB)
}

/// The bits of `bytes`, lowest first.
fn bits(bytes: &[u8]) -> impl DoubleEndedIterator<Item = bool> + '_ {
    bytes.iter().flat_map(|byte| (0..8).map(move |bit| (byte >> bit) & 1 == 1))
}

// ── the curve ────────────────────────────────────────────────────────────────────────────────

/// A point of the curve in extended coordinates: `x = X/Z`, `y = Y/Z`, `xy = T/Z`.
#[derive(Clone, Copy, Debug)]
struct Point {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

const IDENTITY: Point = Point { x: ZERO, y: ONE, z: ONE, t: ZERO };
/// The base point.
const BASE: Point = Point {
    x: Fe([0x62d60_8f25d51a, 0x412a4_b4f6592a, 0x75b71_71a4b31d, 0x1ff60_527118fe, 0x21693_6d3cd6e5]),
    y: Fe([0x66666_66666658, 0x4cccc_cccccccc, 0x19999_99999999, 0x33333_33333333, 0x66666_66666666]),
    z: ONE,
    t: Fe([0x68ab3_a5b7dda3, 0x00eea_2a5eadbb, 0x2af8d_f483c27e, 0x332b3_75274732, 0x67875_f0fd78b7]),
};

impl Point {
    fn decode(bytes: &[u8; 32]) -> Option<Self> {
        let y = Fe::decode(bytes)?;
        let odd = bytes[31] >> 7 == 1;
        // x^2 = (y^2 - 1) / (d y^2 + 1), whose root is taken as RFC 8032 §5.1.3 does.
        let square = y.times(y);
        let (u, v) = (square.minus(ONE), D.times(square).plus(ONE));
        let cube = v.times(v).times(v);
        // 2^252 - 3
        let mut exponent = [0xff; 32];
        (exponent[0], exponent[31]) = (0xfd, 0x0f);
        let root = u.times(cube).times(u.times(cube).times(cube).times(v).power(&exponent));
        let found = v.times(root).times(root);
        let root = if found.equals(u) {
            root
        } else if found.equals(ZERO.minus(u)) {
            root.times(SQRT_MINUS_ONE)
        } else {
            return None;
        };
        if odd && root.equals(ZERO) {
            return None;
        }
        let x = if root.is_odd() == odd { root } else { ZERO.minus(root) };
        Some(Self { x, y, z: ONE, t: x.times(y) })
    }

    fn encode(self) -> [u8; 32] {
        let inverse = self.z.inverted();
        let mut bytes = self.y.times(inverse).encode();
        bytes[31] |= u8::from(self.x.times(inverse).is_odd()) << 7;
        bytes
    }

    fn negated(self) -> Self {
        Self { x: ZERO.minus(self.x), t: ZERO.minus(self.t), ..self }
    }

    /// The addition of RFC 8032 §5.1.4, which holds for every two points, equal ones included.
    fn plus(self, other: Self) -> Self {
        let a = self.y.minus(self.x).times(other.y.minus(other.x));
        let b = self.y.plus(self.x).times(other.y.plus(other.x));
        let c = self.t.times(TWO_D).times(other.t);
        let d = self.z.plus(self.z).times(other.z);
        let (e, f, g, h) = (b.minus(a), d.minus(c), d.plus(c), b.plus(a));
        Self { x: e.times(f), y: g.times(h), z: f.times(g), t: e.times(h) }
    }

    /// `[left]first + [right]second`.
    fn sum_of_multiples(left: &Scalar, first: &Self, right: &Scalar, second: &Self) -> Self {
        let both = first.plus(*second);
        (0..256).rev().fold(IDENTITY, |sum, bit| {
            let doubled = sum.plus(sum);
            match (left.bit(bit), right.bit(bit)) {
                (false, false) => doubled,
                (true, false) => doubled.plus(*first),
                (false, true) => doubled.plus(*second),
                (true, true) => doubled.plus(both),
            }
        })
    }
}

// ── scalars ──────────────────────────────────────────────────────────────────────────────────

/// A number below 2^256, lowest word first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scalar([u64; 4]);

/// The order of the base point.
const ORDER: Scalar =
    Scalar([0x5812_631a_5cf5_d3ed, 0x14de_f9de_a2f7_9cd6, 0x0000_0000_0000_0000, 0x1000_0000_0000_0000]);

impl Scalar {
    fn from_le_bytes(bytes: &[u8; 32]) -> Self {
        let mut words = [0; 4];
        for (index, byte) in bytes.iter().enumerate() {
            words[index / 8] |= u64::from(*byte) << (index % 8 * 8);
        }
        Self(words)
    }

    fn bit(&self, index: usize) -> bool {
        (self.0[index / 64] >> (index % 64)) & 1 == 1
    }

    fn is_reduced(&self) -> bool {
        self.0.iter().rev().lt(ORDER.0.iter().rev())
    }

    /// The little-endian `digest` modulo the order.
    fn reduce(digest: &[u8; 64]) -> Self {
        bits(digest).rev().fold(Self([0; 4]), |rest, bit| {
            // Below the order, so twice it still fits.
            let mut carry = u64::from(bit);
            let doubled = Self(rest.0.map(|word| {
                let next = word << 1 | carry;
                carry = word >> 63;
                next
            }));
            if doubled.is_reduced() { doubled } else { doubled.less_order() }
        })
    }

    fn less_order(self) -> Self {
        let mut borrow = false;
        Self(std::array::from_fn(|index| {
            let (less, first) = self.0[index].overflowing_sub(ORDER.0[index]);
            let (less, second) = less.overflowing_sub(u64::from(borrow));
            borrow = first || second;
            less
        }))
    }
}

// ── SHA-512 (FIPS 180-4) ─────────────────────────────────────────────────────────────────────

const INITIAL: [u64; 8] = [
    0x6a09_e667_f3bc_c908,
    0xbb67_ae85_84ca_a73b,
    0x3c6e_f372_fe94_f82b,
    0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1,
    0x9b05_688c_2b3e_6c1f,
    0x1f83_d9ab_fb41_bd6b,
    0x5be0_cd19_137e_2179,
];

#[rustfmt::skip]
const ROUNDS: [u64; 80] = [
    0x428a_2f98_d728_ae22, 0x7137_4491_23ef_65cd, 0xb5c0_fbcf_ec4d_3b2f, 0xe9b5_dba5_8189_dbbc,
    0x3956_c25b_f348_b538, 0x59f1_11f1_b605_d019, 0x923f_82a4_af19_4f9b, 0xab1c_5ed5_da6d_8118,
    0xd807_aa98_a303_0242, 0x1283_5b01_4570_6fbe, 0x2431_85be_4ee4_b28c, 0x550c_7dc3_d5ff_b4e2,
    0x72be_5d74_f27b_896f, 0x80de_b1fe_3b16_96b1, 0x9bdc_06a7_25c7_1235, 0xc19b_f174_cf69_2694,
    0xe49b_69c1_9ef1_4ad2, 0xefbe_4786_384f_25e3, 0x0fc1_9dc6_8b8c_d5b5, 0x240c_a1cc_77ac_9c65,
    0x2de9_2c6f_592b_0275, 0x4a74_84aa_6ea6_e483, 0x5cb0_a9dc_bd41_fbd4, 0x76f9_88da_8311_53b5,
    0x983e_5152_ee66_dfab, 0xa831_c66d_2db4_3210, 0xb003_27c8_98fb_213f, 0xbf59_7fc7_beef_0ee4,
    0xc6e0_0bf3_3da8_8fc2, 0xd5a7_9147_930a_a725, 0x06ca_6351_e003_826f, 0x1429_2967_0a0e_6e70,
    0x27b7_0a85_46d2_2ffc, 0x2e1b_2138_5c26_c926, 0x4d2c_6dfc_5ac4_2aed, 0x5338_0d13_9d95_b3df,
    0x650a_7354_8baf_63de, 0x766a_0abb_3c77_b2a8, 0x81c2_c92e_47ed_aee6, 0x9272_2c85_1482_353b,
    0xa2bf_e8a1_4cf1_0364, 0xa81a_664b_bc42_3001, 0xc24b_8b70_d0f8_9791, 0xc76c_51a3_0654_be30,
    0xd192_e819_d6ef_5218, 0xd699_0624_5565_a910, 0xf40e_3585_5771_202a, 0x106a_a070_32bb_d1b8,
    0x19a4_c116_b8d2_d0c8, 0x1e37_6c08_5141_ab53, 0x2748_774c_df8e_eb99, 0x34b0_bcb5_e19b_48a8,
    0x391c_0cb3_c5c9_5a63, 0x4ed8_aa4a_e341_8acb, 0x5b9c_ca4f_7763_e373, 0x682e_6ff3_d6b2_b8a3,
    0x748f_82ee_5def_b2fc, 0x78a5_636f_4317_2f60, 0x84c8_7814_a1f0_ab72, 0x8cc7_0208_1a64_39ec,
    0x90be_fffa_2363_1e28, 0xa450_6ceb_de82_bde9, 0xbef9_a3f7_b2c6_7915, 0xc671_78f2_e372_532b,
    0xca27_3ece_ea26_619c, 0xd186_b8c7_21c0_c207, 0xeada_7dd6_cde0_eb1e, 0xf57d_4f7f_ee6e_d178,
    0x06f0_67aa_7217_6fba, 0x0a63_7dc5_a2c8_98a6, 0x113f_9804_bef9_0dae, 0x1b71_0b35_131c_471b,
    0x28db_77f5_2304_7d84, 0x32ca_ab7b_40c7_2493, 0x3c9e_be0a_15c9_bebc, 0x431d_67c4_9c10_0d4c,
    0x4cc5_d4be_cb3e_42b6, 0x597f_299c_fc65_7e2a, 0x5fcb_6fab_3ad6_faec, 0x6c44_198c_4a47_5817,
];

/// The digest of the concatenation of `parts`.
pub(crate) fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    let mut message = parts.concat();
    let length = message.len() as u128 * 8;
    message.push(0x80);
    message.resize((message.len() + 16).next_multiple_of(128) - 16, 0);
    message.extend_from_slice(&length.to_be_bytes());

    let mut state = INITIAL;
    for block in message.as_chunks::<128>().0 {
        let mut schedule = [0u64; 80];
        for (word, bytes) in schedule.iter_mut().zip(block.as_chunks::<8>().0) {
            *word = u64::from_be_bytes(*bytes);
        }
        for t in 16..80 {
            let (early, late) = (schedule[t - 15], schedule[t - 2]);
            let low = early.rotate_right(1) ^ early.rotate_right(8) ^ (early >> 7);
            let high = late.rotate_right(19) ^ late.rotate_right(61) ^ (late >> 6);
            schedule[t] = schedule[t - 16].wrapping_add(low).wrapping_add(schedule[t - 7]).wrapping_add(high);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for (constant, word) in ROUNDS.iter().zip(schedule) {
            let high = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let choice = (e & f) ^ (!e & g);
            let first = h.wrapping_add(high).wrapping_add(choice).wrapping_add(*constant).wrapping_add(word);
            let low = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let second = low.wrapping_add(majority);
            (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(first), c, b, a, first.wrapping_add(second));
        }
        for (word, mixed) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *word = word.wrapping_add(mixed);
        }
    }
    let mut digest = [0; 64];
    for (bytes, word) in digest.as_chunks_mut::<8>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    digest
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests;
