//! Vanilla 26.3 network cryptography (`net.minecraft.util.Crypt`):
//! - RSA-1024 PKCS#1 v1.5 handshake key exchange (X.509 DER public key)
//! - AES-128/CFB8/NoPadding stream cipher (IV == key)
//! - Mojang signed two's-complement SHA-1 server hash

use aes::Aes128;
use bytes::Bytes;
use cfb8::cipher::generic_array::GenericArray;
use cfb8::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use rand::rngs::OsRng;
use rsa::pkcs8::{DecodePublicKey, EncodePublicKey};
use rsa::{Pkcs1v15Encrypt, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use sha1::{Digest, Sha1};
use thiserror::Error;

/// Shared secret length for AES-128/CFB8 (`Crypt.SYMMETRIC_BITS = 128`).
pub const SECRET_KEY_LEN: usize = 16;
/// RSA key size (`Crypt.ASYMMETRIC_BITS = 1024`).
pub const RSA_BITS: usize = 1024;

#[derive(Debug, Error)]
pub enum CryptError {
    #[error("rsa key generation failed: {0}")]
    KeyGen(String),
    #[error("rsa key encoding failed: {0}")]
    KeyEncode(String),
    #[error("rsa decrypt failed")]
    Decrypt,
    #[error("rsa encrypt failed")]
    Encrypt,
    #[error("invalid shared secret length: expected {SECRET_KEY_LEN}, got {0}")]
    BadSecretLen(usize),
}

/// Server RSA-1024 keypair generated once at startup (`Crypt.generateKeyPair`).
pub struct ServerKeyPair {
    private: RsaPrivateKey,
    public_der: Bytes,
}

impl ServerKeyPair {
    pub fn generate() -> Result<Self, CryptError> {
        let private = RsaPrivateKey::new(&mut OsRng, RSA_BITS)
            .map_err(|e| CryptError::KeyGen(e.to_string()))?;
        let public = RsaPublicKey::from(&private);
        let der = public
            .to_public_key_der()
            .map_err(|e| CryptError::KeyEncode(e.to_string()))?;
        Ok(Self {
            private,
            public_der: Bytes::copy_from_slice(der.as_bytes()),
        })
    }

    /// X.509 `SubjectPublicKeyInfo` DER bytes, identical to Java `publicKey.getEncoded()`.
    #[inline]
    pub fn public_key_der(&self) -> &[u8] {
        &self.public_der
    }

    /// PKCS#1 v1.5 decryption (`Crypt.decryptUsingKey`).
    pub fn decrypt_pkcs1(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CryptError> {
        self.private
            .decrypt(Pkcs1v15Encrypt, ciphertext)
            .map_err(|_| CryptError::Decrypt)
    }

    /// Decrypts the 16-byte AES shared secret (`Crypt.decryptByteToSecretKey`).
    pub fn decrypt_secret_key(&self, ciphertext: &[u8]) -> Result<[u8; SECRET_KEY_LEN], CryptError> {
        let raw = self.decrypt_pkcs1(ciphertext)?;
        raw.try_into().map_err(|v: Vec<u8>| CryptError::BadSecretLen(v.len()))
    }
}

/// PKCS#1 v1.5 encryption using an X.509 DER public key (`Crypt.encryptUsingKey`).
pub fn encrypt_pkcs1_der(public_der: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, CryptError> {
    let public = RsaPublicKey::from_public_key_der(public_der)
        .map_err(|e| CryptError::KeyEncode(e.to_string()))?;
    public
        .encrypt(&mut OsRng, Pkcs1v15Encrypt, plaintext)
        .map_err(|_| CryptError::Encrypt)
}

/// Validates that `public_der` is a well-formed X.509 `SubjectPublicKeyInfo` RSA public key.
pub fn is_valid_public_key_der(public_der: &[u8]) -> bool {
    RsaPublicKey::from_public_key_der(public_der).is_ok()
}

/// Computes raw 20-byte SHA-1 digest (used by RFC 6455 WebSocket accept & Mojang key certificates).
#[inline]
pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
    Sha1::digest(data).into()
}

/// RFC 8017 §9.2 ASN.1 DER DigestInfo prefix for SHA-256 (32-byte digest).
const SHA256_DIGEST_INFO_PREFIX: [u8; 19] = [
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

/// RFC 8017 §9.2 ASN.1 DER DigestInfo prefix for SHA-1 (20-byte digest).
const SHA1_DIGEST_INFO_PREFIX: [u8; 15] = [
    0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x0e, 0x03, 0x02, 0x1a, 0x05, 0x00, 0x04, 0x14,
];

fn pkcs1_sha256_digest_info(digest: &[u8; 32]) -> [u8; 51] {
    let mut out = [0u8; 51];
    out[..19].copy_from_slice(&SHA256_DIGEST_INFO_PREFIX);
    out[19..].copy_from_slice(digest);
    out
}

fn pkcs1_sha1_digest_info(digest: &[u8; 20]) -> [u8; 35] {
    let mut out = [0u8; 35];
    out[..15].copy_from_slice(&SHA1_DIGEST_INFO_PREFIX);
    out[15..].copy_from_slice(digest);
    out
}

/// Verifies a Java `SHA256withRSA` PKCS#1 v1.5 signature over a pre-computed 32-byte SHA-256 digest.
pub fn verify_pkcs1v15_sha256_digest(public_der: &[u8], sha256_digest: &[u8; 32], signature: &[u8]) -> bool {
    let Ok(public) = RsaPublicKey::from_public_key_der(public_der) else {
        return false;
    };
    let di = pkcs1_sha256_digest_info(sha256_digest);
    public.verify(Pkcs1v15Sign::new_unprefixed(), &di, signature).is_ok()
}

/// Verifies a Java `SHA1withRSA` PKCS#1 v1.5 signature over `data` (Mojang `ProfilePublicKey` cert).
pub fn verify_pkcs1v15_sha1(public_der: &[u8], data: &[u8], signature: &[u8]) -> bool {
    let Ok(public) = RsaPublicKey::from_public_key_der(public_der) else {
        return false;
    };
    let digest = sha1_digest(data);
    let di = pkcs1_sha1_digest_info(&digest);
    public.verify(Pkcs1v15Sign::new_unprefixed(), &di, signature).is_ok()
}

/// RSA signing keypair helper for `SHA256withRSA` / `SHA1withRSA` (used in tests & tooling).
pub struct RsaSigningKey {
    private: RsaPrivateKey,
    public_der: Bytes,
}

impl RsaSigningKey {
    pub fn generate(bits: usize) -> Result<Self, CryptError> {
        let private = RsaPrivateKey::new(&mut OsRng, bits)
            .map_err(|e| CryptError::KeyGen(e.to_string()))?;
        let public = RsaPublicKey::from(&private);
        let der = public
            .to_public_key_der()
            .map_err(|e| CryptError::KeyEncode(e.to_string()))?;
        Ok(Self {
            private,
            public_der: Bytes::copy_from_slice(der.as_bytes()),
        })
    }

    #[inline]
    pub fn public_key_der(&self) -> &[u8] {
        &self.public_der
    }

    pub fn sign_pkcs1v15_sha256_digest(&self, sha256_digest: &[u8; 32]) -> Result<Vec<u8>, CryptError> {
        let di = pkcs1_sha256_digest_info(sha256_digest);
        self.private
            .sign(Pkcs1v15Sign::new_unprefixed(), &di)
            .map_err(|_| CryptError::Encrypt)
    }

    pub fn sign_pkcs1v15_sha1(&self, data: &[u8]) -> Result<Vec<u8>, CryptError> {
        let digest = sha1_digest(data);
        let di = pkcs1_sha1_digest_info(&digest);
        self.private
            .sign(Pkcs1v15Sign::new_unprefixed(), &di)
            .map_err(|_| CryptError::Encrypt)
    }
}

/// Generates 4 random challenge bytes (`ServerLoginPacketListenerImpl.challenge`).
pub fn random_challenge() -> [u8; 4] {
    use rand::RngCore;
    let mut out = [0u8; 4];
    OsRng.fill_bytes(&mut out);
    out
}

/// Generates a random 16-byte AES shared secret (`Crypt.generateSecretKey`).
pub fn random_secret_key() -> [u8; SECRET_KEY_LEN] {
    use rand::RngCore;
    let mut out = [0u8; SECRET_KEY_LEN];
    OsRng.fill_bytes(&mut out);
    out
}

/// Streaming `AES/CFB8/NoPadding` encryptor (`Crypt.getCipher(ENCRYPT_MODE, key)`).
pub struct AesCfb8Enc(cfb8::Encryptor<Aes128>);

impl AesCfb8Enc {
    #[inline]
    pub fn new(key: &[u8; SECRET_KEY_LEN]) -> Self {
        Self(cfb8::Encryptor::<Aes128>::new_from_slices(key, key).expect("16-byte AES-128 key/iv"))
    }

    #[inline]
    pub fn encrypt(&mut self, data: &mut [u8]) {
        for b in data.iter_mut() {
            self.0.encrypt_block_mut(GenericArray::from_mut_slice(std::slice::from_mut(b)));
        }
    }
}

/// Streaming `AES/CFB8/NoPadding` decryptor (`Crypt.getCipher(DECRYPT_MODE, key)`).
pub struct AesCfb8Dec(cfb8::Decryptor<Aes128>);

impl AesCfb8Dec {
    #[inline]
    pub fn new(key: &[u8; SECRET_KEY_LEN]) -> Self {
        Self(cfb8::Decryptor::<Aes128>::new_from_slices(key, key).expect("16-byte AES-128 key/iv"))
    }

    #[inline]
    pub fn decrypt(&mut self, data: &mut [u8]) {
        for b in data.iter_mut() {
            self.0.decrypt_block_mut(GenericArray::from_mut_slice(std::slice::from_mut(b)));
        }
    }
}

/// Minecraft server ID hash:
/// `new BigInteger(Crypt.digestData(serverId, publicKey, secretKey)).toString(16)`.
///
/// Hashes `server_id` (ISO-8859-1 bytes), `shared_secret`, and `public_key_der`
/// with SHA-1, then formats the 20-byte big-endian digest as a signed two's-complement
/// lowercase hex string without leading zeros.
pub fn mc_server_hash(server_id: &str, shared_secret: &[u8], public_key_der: &[u8]) -> String {
    let mut hasher = Sha1::new();
    // Vanilla uses serverId.getBytes("ISO_8859_1"); serverId is "" in modern Minecraft.
    for ch in server_id.chars() {
        hasher.update([ch as u8]);
    }
    hasher.update(shared_secret);
    hasher.update(public_key_der);
    let digest: [u8; 20] = hasher.finalize().into();
    format_java_big_int_hex(digest)
}

/// Matches `new java.math.BigInteger(byte[20]).toString(16)` exactly.
fn format_java_big_int_hex(mut bytes: [u8; 20]) -> String {
    let negative = (bytes[0] & 0x80) != 0;
    if negative {
        // Two's complement negation: invert bits and add 1.
        let mut carry = 1u16;
        for b in bytes.iter_mut().rev() {
            let v = (!*b) as u16 + carry;
            *b = v as u8;
            carry = v >> 8;
        }
    }
    let mut hex = String::with_capacity(41);
    if negative {
        hex.push('-');
    }
    let mut started = false;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for b in bytes {
        let hi = (b >> 4) as usize;
        let lo = (b & 0x0f) as usize;
        if started || hi != 0 {
            hex.push(HEX[hi] as char);
            started = true;
        }
        if started || lo != 0 {
            hex.push(HEX[lo] as char);
            started = true;
        }
    }
    if !started {
        hex.push('0');
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mc_sha1_vectors_match_java_bigint() {
        // Classic Minecraft protocol test vectors (wiki.vg / BigInteger(SHA-1).toString(16))
        assert_eq!(
            mc_server_hash("Notch", &[], &[]),
            "4ed1f46bbe04bc756bcb17c0c7ce3e4632f06a48"
        );
        assert_eq!(
            mc_server_hash("jeb_", &[], &[]),
            "-7c9d5b0044c130109a5d7b5fb5c317c02b4e28c1"
        );
        assert_eq!(
            mc_server_hash("simon", &[], &[]),
            "88e16a1019277b15d58faf0541e11910eb756f6"
        );
        assert_eq!(format_java_big_int_hex([0u8; 20]), "0");
        let mut neg_one = [0xffu8; 20];
        assert_eq!(format_java_big_int_hex(neg_one), "-1");
        neg_one[19] = 0xfe;
        assert_eq!(format_java_big_int_hex(neg_one), "-2");
    }

    #[test]
    fn rsa_roundtrip_secret_and_challenge() {
        let kp = ServerKeyPair::generate().expect("keygen");
        let secret = random_secret_key();
        let challenge = random_challenge();

        let enc_secret = encrypt_pkcs1_der(kp.public_key_der(), &secret).expect("enc secret");
        let enc_challenge = encrypt_pkcs1_der(kp.public_key_der(), &challenge).expect("enc challenge");

        assert_eq!(kp.decrypt_secret_key(&enc_secret).expect("dec secret"), secret);
        assert_eq!(kp.decrypt_pkcs1(&enc_challenge).expect("dec challenge"), challenge);

        // PKCS#1 v1.5 SHA-256 and SHA-1 signature roundtrips
        let sk = RsaSigningKey::generate(1024).expect("sign keygen");
        let dig256 = [0x5Au8; 32];
        let sig256 = sk.sign_pkcs1v15_sha256_digest(&dig256).expect("sign sha256");
        assert!(verify_pkcs1v15_sha256_digest(sk.public_key_der(), &dig256, &sig256));
        let mut bad_dig = dig256;
        bad_dig[0] ^= 1;
        assert!(!verify_pkcs1v15_sha256_digest(sk.public_key_der(), &bad_dig, &sig256));

        let sig1 = sk.sign_pkcs1v15_sha1(b"profile-public-key-payload").expect("sign sha1");
        assert!(verify_pkcs1v15_sha1(sk.public_key_der(), b"profile-public-key-payload", &sig1));
        assert!(!verify_pkcs1v15_sha1(sk.public_key_der(), b"tampered", &sig1));
    }

    #[test]
    fn aes_cfb8_streaming_roundtrip_chunked() {
        let key = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe];
        let mut enc = AesCfb8Enc::new(&key);
        let mut dec = AesCfb8Dec::new(&key);

        let plain: Vec<u8> = (0..513u32).map(|i| ((i * 37 + 11) & 0xff) as u8).collect();
        let mut ct = plain.clone();
        // Encrypt in irregular chunks to verify streaming shift-register continuity.
        enc.encrypt(&mut ct[..1]);
        enc.encrypt(&mut ct[1..17]);
        enc.encrypt(&mut ct[17..200]);
        enc.encrypt(&mut ct[200..]);
        assert_ne!(ct, plain);

        let mut out = ct.clone();
        dec.decrypt(&mut out[..5]);
        dec.decrypt(&mut out[5..19]);
        dec.decrypt(&mut out[19..]);
        assert_eq!(out, plain);
    }

    #[test]
    fn aes_cfb8_matches_textbook_shift_register_multibyte() {
        use aes::cipher::{BlockEncrypt, KeyInit};
        let key = [0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c];
        let aes = Aes128::new_from_slice(&key).unwrap();
        let plain: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(13).wrapping_add(7)).collect();

        // Textbook NIST SP 800-38A CFB8 (IV == key):
        let mut reg = key;
        let mut expected = Vec::with_capacity(plain.len());
        for &p in &plain {
            let mut block = GenericArray::from(reg);
            aes.encrypt_block(&mut block);
            let c = p ^ block[0];
            expected.push(c);
            reg.copy_within(1..16, 0);
            reg[15] = c;
        }

        let mut actual = plain.clone();
        let mut enc = AesCfb8Enc::new(&key);
        enc.encrypt(&mut actual);
        assert_eq!(actual, expected, "AesCfb8Enc diverged from NIST CFB8!");

        let mut dec_out = actual.clone();
        let mut dec = AesCfb8Dec::new(&key);
        dec.decrypt(&mut dec_out);
        assert_eq!(dec_out, plain, "AesCfb8Dec diverged from NIST CFB8!");
    }
}
