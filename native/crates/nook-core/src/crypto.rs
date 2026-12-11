//! AES-GCM and SHA-256, in the shapes the wire format uses.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use sha2::{Digest, Sha256};

use crate::bytes::random_bytes;

pub const IV_BYTES: usize = 12;
pub const TAG_BYTES: usize = 16;

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(sha256(bytes))
}

/// A 256 bit AES-GCM key.
#[derive(Clone)]
pub struct AesKey {
    cipher: Aes256Gcm,
}

impl AesKey {
    pub fn new(raw: &[u8]) -> Option<Self> {
        if raw.len() != 32 {
            return None;
        }
        Some(Self { cipher: Aes256Gcm::new_from_slice(raw).ok()? })
    }

    pub fn encrypt(&self, iv: &[u8], plain: &[u8], aad: &[u8]) -> Vec<u8> {
        self.cipher
            .encrypt(Nonce::from_slice(iv), Payload { msg: plain, aad })
            .expect("AES-GCM does not fail to seal")
    }

    pub fn decrypt(&self, iv: &[u8], sealed: &[u8], aad: &[u8]) -> Option<Vec<u8>> {
        if iv.len() != IV_BYTES {
            return None;
        }
        self.cipher.decrypt(Nonce::from_slice(iv), Payload { msg: sealed, aad }).ok()
    }

    /// A fresh IV, then the sealed bytes with their tag.
    pub fn seal(&self, plain: &[u8]) -> Vec<u8> {
        let iv: [u8; IV_BYTES] = random_bytes();
        let mut out = iv.to_vec();
        out.extend(self.encrypt(&iv, plain, &[]));
        out
    }

    /// Opens what `seal` made.
    pub fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        if sealed.len() < IV_BYTES + TAG_BYTES {
            return None;
        }
        self.decrypt(&sealed[..IV_BYTES], &sealed[IV_BYTES..], &[])
    }
}
