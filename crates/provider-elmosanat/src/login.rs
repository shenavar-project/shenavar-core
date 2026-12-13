//! The two ways the login page encodes a password before posting it
//! (`/Scripts/Security/SecurityManager1.js`: `eosEncode`, `eosHash`).
//! The password itself is never posted; the plain input has no `name`.

use encoding_rs::WINDOWS_1256;
use sha2::{Digest, Sha256};

/// `eosEncode` (encryption type 0): each character's windows-1256 byte XOR `0x1F * (i + 1)`,
/// dropping results that are `\n` or `\r`. From the 9th character on the XOR exceeds 255, so the
/// result holds code points above U+00FF; it is posted UTF-8 encoded like any form value.
///
/// `Err` names the first character windows-1256 cannot encode (Persian digits, for one):
/// the site's script throws there too, so such a password cannot log in with this encoding.
pub fn eos_encode(password: &str) -> Result<String, char> {
    let mut out = String::with_capacity(password.len());
    let mut buf = [0u8; 4];
    for (i, ch) in password.chars().enumerate() {
        let (bytes, _, unmappable) = WINDOWS_1256.encode(ch.encode_utf8(&mut buf));
        if unmappable || bytes.len() != 1 {
            return Err(ch);
        }
        let c = u32::from(bytes[0]) ^ (0x1F * (i as u32 + 1));
        if c != 10 && c != 13 {
            out.push(char::from_u32(c).expect("below the surrogate range"));
        }
    }
    Ok(out)
}

/// `eosHash` (encryption type 1): uppercase hex SHA-256 of the UTF-8 password.
pub fn eos_hash(password: &str) -> String {
    Sha256::digest(password.as_bytes())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected code points produced by the site's own `eosEncode` + `windows-1256.js` in node.
    #[test]
    fn matches_the_sites_javascript() {
        let cases: [(&str, &[u32]); 5] = [
            (
                "Abc12345!xyz",
                &[94, 92, 62, 77, 169, 137, 237, 205, 310, 334, 300, 270],
            ),
            (
                "پسوردtest99",
                &[158, 237, 187, 173, 84, 206, 188, 139, 355, 271, 364],
            ),
            (
                "aaaaaaaaaaaaaaaa",
                &[
                    126, 95, 60, 29, 250, 219, 184, 153, 374, 343, 308, 277, 498, 467, 432, 401,
                ],
            ),
            // One character XORs to 13 and is dropped.
            ("Z9#qW", &[69, 7, 126, 204]),
            ("<>&= x%+", &[35, 0, 123, 65, 187, 194, 252, 211]),
        ];
        for (pw, want) in cases {
            let got: Vec<u32> = eos_encode(pw).unwrap().chars().map(u32::from).collect();
            assert_eq!(got, want, "{pw}");
        }
    }

    #[test]
    fn unencodable_character_is_an_error() {
        assert_eq!(eos_encode("pass۱۲۳"), Err('۱'));
    }

    #[test]
    fn hash_is_uppercase_hex_sha256() {
        assert_eq!(
            eos_hash("abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }
}
