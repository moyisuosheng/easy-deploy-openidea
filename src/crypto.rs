//! Configuration file encryption compatible with easy-deploy's `EncryptionUtil`:
//! AES-128-CBC with PKCS#7 (Java's PKCS5Padding) padding, key = first 16 bytes
//! of SHA-1(password), fixed IV.

use aes::Aes128;
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use sha1::{Digest, Sha1};

type Encryptor = cbc::Encryptor<Aes128>;
type Decryptor = cbc::Decryptor<Aes128>;

/// `{119,111,-93,2,-43,-12,117,82,12,40,69,-34,78,86,-97,95}` from easy-deploy.
const IV: [u8; 16] = [0x77, 0x6f, 0xa3, 0x02, 0xd5, 0xf4, 0x75, 0x52, 0x0c, 0x28, 0x45, 0xde, 0x4e, 0x56, 0x9f, 0x5f];

fn derive_key(password: &str) -> [u8; 16] {
    let digest = Sha1::digest(password.as_bytes());
    let mut key = [0u8; 16];
    key.copy_from_slice(&digest[..16]);
    key
}

/// Encrypts UTF-8 text like easy-deploy's `encryptContentIntoFile`.
pub fn encrypt(content: &str, password: &str) -> Vec<u8> {
    let key = derive_key(password);
    let encrypted = Encryptor::new(&key.into(), &IV.into()).encrypt_padded_vec_mut::<Pkcs7>(content.as_bytes());
    encrypted
}

/// Decrypts bytes produced by [`encrypt`] or by easy-deploy and returns the
/// UTF-8 text. Fails with a readable message when the password is wrong or the
/// data is not an encrypted configuration.
pub fn decrypt(data: &[u8], password: &str) -> Result<String, String> {
    if data.is_empty() {
        return Err("The file is empty".into());
    }
    if data.len() % 16 != 0 {
        return Err("The file is not valid encrypted configuration data".into());
    }
    let key = derive_key(password);
    let plain = Decryptor::new(&key.into(), &IV.into())
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|_| "Wrong password or corrupted configuration file".to_owned())?;
    // Java's CipherInputStream does not validate the padding; strip trailing NULs
    // that some old exports may contain before parsing.
    String::from_utf8(plain).map_err(|_| "Wrong password or corrupted configuration file".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let text = r#"{"version":"1.3.9","options":{"command":true},"hostInfos":[]}"#;
        let data = encrypt(text, "s3cret-密码");
        assert_eq!(data.len() % 16, 0);
        assert_eq!(decrypt(&data, "s3cret-密码").unwrap(), text);
        assert!(decrypt(&data, "wrong").is_err());
        assert!(decrypt(&[], "x").is_err());
        assert!(decrypt(&[1, 2, 3], "x").is_err());
    }

    #[test]
    fn key_derivation_matches_sha1_truncation() {
        // SHA-1("password") = 5baa61e4c9b93f3f0682250b6cf8331b7ee68fd8
        let key = derive_key("password");
        assert_eq!(key[..4], [0x5b, 0xaa, 0x61, 0xe4]);
        assert_eq!(key[15], 0x1b);
    }

    #[test]
    fn empty_password_roundtrip_and_null_bytes_survive() {
        let text = "abc\u{0000}def".repeat(7);
        let data = encrypt(&text, "");
        assert_eq!(decrypt(&data, "").unwrap(), text);
    }
}
