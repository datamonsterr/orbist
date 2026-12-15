use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    hkdf::{HKDF_SHA256, Salt},
    rand::{SecureRandom, SystemRandom},
};
use secrecy::{SecretString, zeroize::Zeroizing};

use super::{VaultError, unavailable, validate_plaintext};

const MAGIC: &[u8] = b"ORBISTVAULT\x01";
const SALT_LEN: usize = 32;
const HEADER_LEN: usize = MAGIC.len() + SALT_LEN + NONCE_LEN;
const HKDF_INFO: &[u8] = b"orbist-device-vault-v1";

pub(super) fn random(bytes: &mut [u8]) -> Result<(), VaultError> {
    SystemRandom::new().fill(bytes).map_err(unavailable)
}

fn derive_subkey(master: &[u8], salt: &[u8]) -> Result<LessSafeKey, VaultError> {
    if master.len() != 32 {
        return Err(unavailable(()));
    }
    let prk = Salt::new(HKDF_SHA256, salt).extract(master);
    let okm = prk
        .expand(&[HKDF_INFO], &AES_256_GCM)
        .map_err(unavailable)?;
    let mut subkey = Zeroizing::new([0u8; 32]);
    okm.fill(subkey.as_mut()).map_err(unavailable)?;
    let key = UnboundKey::new(&AES_256_GCM, subkey.as_ref()).map_err(unavailable)?;
    Ok(LessSafeKey::new(key))
}

fn header_aad(header: &[u8], entry: &str) -> Aad<Vec<u8>> {
    Aad::from([header, entry.as_bytes()].concat())
}

pub(super) fn seal(master: &[u8], entry: &str, value: &str) -> Result<Vec<u8>, VaultError> {
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    random(&mut salt)?;
    random(&mut nonce)?;
    let key = derive_subkey(master, &salt)?;
    let mut out = [MAGIC, &salt, &nonce].concat();
    let mut plain = Zeroizing::new(Vec::with_capacity(value.len() + AES_256_GCM.tag_len()));
    plain.extend_from_slice(value.as_bytes());
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        header_aad(&out, entry),
        &mut *plain,
    )
    .map_err(unavailable)?;
    out.extend_from_slice(&plain);
    Ok(out)
}

pub(super) fn open(
    master: &[u8],
    entry: &str,
    bytes: &mut [u8],
) -> Result<Option<SecretString>, VaultError> {
    if bytes.len() < HEADER_LEN + AES_256_GCM.tag_len() || !bytes.starts_with(MAGIC) {
        return Err(unavailable(()));
    }
    let (header, ciphertext) = bytes.split_at_mut(HEADER_LEN);
    let (salt, nonce) = header[MAGIC.len()..].split_at(SALT_LEN);
    let key = derive_subkey(master, salt)?;
    let plain = key
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).map_err(unavailable)?,
            header_aad(header, entry),
            ciphertext,
        )
        .map_err(unavailable)?;
    if plain.is_empty() {
        return Ok(None);
    }
    let value = std::str::from_utf8(plain).map_err(unavailable)?;
    validate_plaintext(value)?;
    Ok(Some(SecretString::from(value)))
}
