//! Encryption: RSA-1024 key exchange, AES-128/CFB8 stream cipher, Minecraft server-id hash.
//! vanilla: util/Crypt, network/CipherBase.

use aes::Aes128;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use rsa::pkcs8::EncodePublicKey;
use rsa::{Pkcs1v15Encrypt, RsaPrivateKey, RsaPublicKey};
use sha1::{Digest, Sha1};

/// One direction of an encrypted connection (vanilla `Crypt.getCipher(mode, key)`:
/// `AES/CFB8/NoPadding` with IV = key).
pub struct Cfb8Encryptor(cfb8::Encryptor<Aes128>);
pub struct Cfb8Decryptor(cfb8::Decryptor<Aes128>);

impl Cfb8Encryptor {
    pub fn new(key: &[u8; 16]) -> Self {
        Cfb8Encryptor(cfb8::Encryptor::new(key.into(), key.into()))
    }
    pub fn encrypt(&mut self, data: &mut [u8]) {
        for b in data.chunks_mut(1) {
            self.0.encrypt_block_mut(GenericArray::from_mut_slice(b));
        }
    }
}

impl Cfb8Decryptor {
    pub fn new(key: &[u8; 16]) -> Self {
        Cfb8Decryptor(cfb8::Decryptor::new(key.into(), key.into()))
    }
    pub fn decrypt(&mut self, data: &mut [u8]) {
        for b in data.chunks_mut(1) {
            self.0.decrypt_block_mut(GenericArray::from_mut_slice(b));
        }
    }
}

/// Server RSA key pair (vanilla `Crypt.generateKeyPair`: RSA 1024).
pub struct ServerKeyPair {
    private: RsaPrivateKey,
    /// X.509 SubjectPublicKeyInfo DER (`PublicKey.getEncoded()`).
    pub public_der: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum CryptError {
    #[error("RSA: {0}")]
    Rsa(String),
    #[error("shared secret must be 16 bytes, got {0}")]
    BadSecret(usize),
}

impl ServerKeyPair {
    pub fn generate() -> Result<Self, CryptError> {
        let mut rng = rand::thread_rng();
        let private = RsaPrivateKey::new(&mut rng, 1024).map_err(|e| CryptError::Rsa(e.to_string()))?;
        let public_der = RsaPublicKey::from(&private)
            .to_public_key_der()
            .map_err(|e| CryptError::Rsa(e.to_string()))?
            .as_bytes()
            .to_vec();
        Ok(ServerKeyPair { private, public_der })
    }
    /// vanilla: Crypt.decryptUsingKey (RSA/ECB/PKCS1Padding)
    pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>, CryptError> {
        self.private.decrypt(Pkcs1v15Encrypt, data).map_err(|e| CryptError::Rsa(e.to_string()))
    }
    /// vanilla: ServerboundKeyPacket.getSecretKey
    pub fn decrypt_secret(&self, data: &[u8]) -> Result<[u8; 16], CryptError> {
        let s = self.decrypt(data)?;
        s.as_slice().try_into().map_err(|_| CryptError::BadSecret(s.len()))
    }
}

/// Client side of the key exchange (test client): encrypt with the server's public key.
pub fn encrypt_with_public_key(public_der: &[u8], data: &[u8]) -> Result<Vec<u8>, CryptError> {
    use rsa::pkcs8::DecodePublicKey;
    let key = RsaPublicKey::from_public_key_der(public_der).map_err(|e| CryptError::Rsa(e.to_string()))?;
    key.encrypt(&mut rand::thread_rng(), Pkcs1v15Encrypt, data)
        .map_err(|e| CryptError::Rsa(e.to_string()))
}

/// vanilla: `new BigInteger(Crypt.digestData(serverId, publicKey, secretKey)).toString(16)` —
/// SHA-1 interpreted as a signed two's-complement integer, printed in hex without leading zeros.
pub fn server_hash(server_id: &str, shared_secret: &[u8], public_der: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(server_id.as_bytes()); // ISO-8859-1 in vanilla; server id is always ASCII ("")
    h.update(shared_secret);
    h.update(public_der);
    signed_hex(&h.finalize())
}

fn signed_hex(digest: &[u8]) -> String {
    let negative = digest[0] & 0x80 != 0;
    let mut bytes = digest.to_vec();
    if negative {
        // two's complement negate
        let mut carry = true;
        for b in bytes.iter_mut().rev() {
            *b = !*b;
            if carry {
                let (v, c) = b.overflowing_add(1);
                *b = v;
                carry = c;
            }
        }
    }
    let mut s = String::with_capacity(41);
    for b in &bytes {
        s.push_str(&format!("{b:02x}"));
    }
    let trimmed = s.trim_start_matches('0');
    let trimmed = if trimmed.is_empty() { "0" } else { trimmed };
    if negative { format!("-{trimmed}") } else { trimmed.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha1_hex(name: &str) -> String {
        let mut h = Sha1::new();
        h.update(name.as_bytes());
        signed_hex(&h.finalize())
    }

    #[test]
    fn minecraft_style_hashes() {
        // Well-known reference values for the Minecraft server-id digest format.
        assert_eq!(sha1_hex("Notch"), "4ed1f46bbe04bc756bcb17c0c7ce3e4632f06a48");
        assert_eq!(sha1_hex("jeb_"), "-7c9d5b0044c130109a5d7b5fb5c317c02b4e28c1");
        assert_eq!(sha1_hex("simon"), "88e16a1019277b15d58faf0541e11910eb756f6");
    }

    #[test]
    fn cfb8_nist_vector() {
        // NIST SP 800-38A F.3.7 CFB8-AES128.Encrypt
        let key: [u8; 16] = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap().try_into().unwrap();
        let iv: [u8; 16] = hex::decode("000102030405060708090a0b0c0d0e0f").unwrap().try_into().unwrap();
        let mut pt = hex::decode("6bc1bee22e409f96e93d7e117393172aae2d").unwrap();
        let mut enc = cfb8::Encryptor::<Aes128>::new((&key).into(), (&iv).into());
        for b in pt.chunks_mut(1) {
            enc.encrypt_block_mut(GenericArray::from_mut_slice(b));
        }
        assert_eq!(hex::encode(&pt), "3b79424c9c0dd436bace9e0ed4586a4f32b9");
    }

    #[test]
    fn cfb8_stream_round_trip_split() {
        let key = [7u8; 16];
        let mut e = Cfb8Encryptor::new(&key);
        let mut d = Cfb8Decryptor::new(&key);
        let msg: Vec<u8> = (0..1000u32).map(|i| (i * 31) as u8).collect();
        let mut c = msg.clone();
        // encrypt in uneven chunks; stream state must carry across calls
        let (a, b) = c.split_at_mut(333);
        e.encrypt(a);
        e.encrypt(b);
        let (a, b) = c.split_at_mut(1);
        d.decrypt(a);
        d.decrypt(b);
        assert_eq!(c, msg);
    }

    #[test]
    fn rsa_exchange() {
        let kp = ServerKeyPair::generate().unwrap();
        let secret = [42u8; 16];
        let enc = encrypt_with_public_key(&kp.public_der, &secret).unwrap();
        assert_eq!(kp.decrypt_secret(&enc).unwrap(), secret);
        assert!(kp.decrypt(&[1, 2, 3]).is_err());
    }
}
