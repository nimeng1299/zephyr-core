use crate::error::ZephyrError;

const OFFLINE_PLAYER_PREFIX: &str = "OfflinePlayer:";

/// An account that uses Minecraft's offline-mode identity.
///
/// Minecraft derives an offline player's UUID from the UTF-8 bytes of
/// `OfflinePlayer:<username>`. The resulting MD5 digest is converted to a
/// version 3, RFC 4122 UUID. Keeping the username and UUID together gives
/// callers everything needed to build the game's authentication arguments
/// without contacting Mojang's authentication service.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfflineAccount {
    pub username: String,
    pub uuid: String,
}

impl OfflineAccount {
    /// Construct an offline account for `username`.
    ///
    /// Offline UUID generation is deterministic. The same username always
    /// produces the same UUID, and no network request is made. The username
    /// is intentionally kept exactly as supplied because it is part of the
    /// input to Minecraft's UUID algorithm.
    pub fn login_offline(username: &str) -> Result<Self, ZephyrError> {
        Ok(Self {
            username: username.to_owned(),
            uuid: offline_uuid(username),
        })
    }
}

/// Return the UUID Minecraft assigns to an offline player with `username`.
pub fn offline_uuid(username: &str) -> String {
    let mut input = Vec::with_capacity(OFFLINE_PLAYER_PREFIX.len() + username.len());
    input.extend_from_slice(OFFLINE_PLAYER_PREFIX.as_bytes());
    input.extend_from_slice(username.as_bytes());

    let mut digest = md5_digest(&input);
    // UUID.nameUUIDFromBytes uses MD5, then marks the value as version 3 and
    // applies the RFC 4122 variant bits.
    digest[6] = (digest[6] & 0x0f) | 0x30;
    digest[8] = (digest[8] & 0x3f) | 0x80;

    format_uuid(digest)
}

fn format_uuid(bytes: [u8; 16]) -> String {
    // UUID.toString() uses the byte order produced by MessageDigest and
    // inserts separators after bytes 4, 6, 8, and 10.
    let mut result = String::with_capacity(36);
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            result.push('-');
        }
        result.push(HEX[(byte >> 4) as usize] as char);
        result.push(HEX[(byte & 0x0f) as usize] as char);
    }
    result
}

const HEX: &[u8; 16] = b"0123456789abcdef";

// MD5 as specified by RFC 1321. It is kept local so offline login does not
// require another dependency merely to reproduce Java's
// UUID.nameUUIDFromBytes behaviour.
fn md5_digest(input: &[u8]) -> [u8; 16] {
    const SHIFT: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const CONSTANT: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];

    let bit_length = (input.len() as u64).wrapping_mul(8);
    let padded_length = (input.len() + 9).next_multiple_of(64);
    let mut message = Vec::with_capacity(padded_length);
    message.extend_from_slice(input);
    message.push(0x80);
    message.resize(padded_length - 8, 0);
    message.extend_from_slice(&bit_length.to_le_bytes());

    let mut a0 = 0x6745_2301_u32;
    let mut b0 = 0xefcd_ab89_u32;
    let mut c0 = 0x98ba_dcfe_u32;
    let mut d0 = 0x1032_5476_u32;

    for chunk in message.chunks(64) {
        let mut words = [0_u32; 16];
        for (index, word) in words.iter_mut().enumerate() {
            let offset = index * 4;
            *word = u32::from_le_bytes([
                chunk[offset],
                chunk[offset + 1],
                chunk[offset + 2],
                chunk[offset + 3],
            ]);
        }

        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for round in 0..64 {
            let (function, index) = match round {
                0..=15 => ((b & c) | ((!b) & d), round),
                16..=31 => ((d & b) | ((!d) & c), (5 * round + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * round + 5) % 16),
                _ => (c ^ (b | !d), (7 * round) % 16),
            };
            let rotated = a
                .wrapping_add(function)
                .wrapping_add(CONSTANT[round])
                .wrapping_add(words[index])
                .rotate_left(SHIFT[round]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(rotated);
        }

        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0_u8; 16];
    digest[..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..].copy_from_slice(&d0.to_le_bytes());
    digest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_minecraft_offline_uuid() {
        let account = OfflineAccount::login_offline("Steve").expect("offline login should work");

        assert_eq!(account.username, "Steve");
        assert_eq!(account.uuid, "5627dd98-e6be-3c21-b8a8-e92344183641");
    }

    #[test]
    fn keeps_uuid_generation_deterministic_and_case_sensitive() {
        assert_eq!(offline_uuid("Alex"), offline_uuid("Alex"));
        assert_ne!(offline_uuid("Alex"), offline_uuid("alex"));
    }

    #[test]
    fn handles_unicode_usernames_as_utf8() {
        let account = OfflineAccount::login_offline("玩家").expect("offline login should work");

        assert_eq!(account.username, "玩家");
        assert_eq!(account.uuid.len(), 36);
        assert!(
            account
                .uuid
                .chars()
                .all(|character| { character.is_ascii_hexdigit() || character == '-' })
        );
    }

    #[test]
    fn md5_matches_the_rfc_1321_empty_vector() {
        assert_eq!(
            md5_digest(b""),
            [
                0xd4, 0x1d, 0x8c, 0xd9, 0x8f, 0x00, 0xb2, 0x04, 0xe9, 0x80, 0x09, 0x98, 0xec, 0xf8,
                0x42, 0x7e,
            ]
        );
    }
}
