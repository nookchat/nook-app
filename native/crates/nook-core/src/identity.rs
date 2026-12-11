//! Who this person is: a secp256k1 key. Its x-only public half names them in every space, signs
//! what they write (BIP-340 Schnorr), and with somebody else's key gives the two of them a key
//! nobody else can work out.

use std::collections::HashMap;
use std::sync::Arc;

use k256::elliptic_curve::sec1::ToEncodedPoint;
use k256::schnorr::signature::hazmat::{PrehashSigner, PrehashVerifier};
use k256::schnorr::{Signature, SigningKey, VerifyingKey};
use k256::{ProjectivePoint, PublicKey, Scalar, SecretKey};
use parking_lot::Mutex;

use crate::bytes::{from_hex, is_hex, to_hex};
use crate::crypto::{sha256, sha256_hex, AesKey};
use crate::js;

pub struct Identity {
    secret: [u8; 32],
    signing: SigningKey,
    /// Hex x-only public key.
    pub pubkey: String,
    shared: Mutex<HashMap<String, Option<AesKey>>>,
}

impl Identity {
    pub fn generate() -> Arc<Self> {
        loop {
            let secret: [u8; 32] = crate::bytes::random_bytes();
            if let Some(identity) = Self::from_secret(&to_hex(&secret)) {
                return identity;
            }
        }
    }

    pub fn from_secret(secret_hex: &str) -> Option<Arc<Self>> {
        if !is_hex(secret_hex, 64) {
            return None;
        }
        let bytes = from_hex(secret_hex)?;
        let signing = SigningKey::from_bytes(&bytes).ok()?;
        let pubkey = to_hex(&signing.verifying_key().to_bytes());
        let mut secret = [0u8; 32];
        secret.copy_from_slice(&bytes);
        Some(Arc::new(Self { secret, signing, pubkey, shared: Mutex::new(HashMap::new()) }))
    }

    pub fn secret_hex(&self) -> String {
        to_hex(&self.secret)
    }

    /// Signs a 32 byte digest given as hex.
    pub fn sign(&self, id_hex: &str) -> String {
        let digest = from_hex(id_hex).unwrap_or_default();
        let sig: Signature = self.signing.sign_prehash(&digest).expect("a 32 byte digest signs");
        to_hex(&sig.to_bytes())
    }

    pub fn sign_claim(&self, parts: &serde_json::Value) -> String {
        self.sign(&hash_parts(parts))
    }

    /// The AES key this person and another share: SHA-256 of the x coordinate of the ECDH point.
    pub fn shared_key(&self, their_pubkey: &str) -> Option<AesKey> {
        if let Some(held) = self.shared.lock().get(their_pubkey) {
            return held.clone();
        }
        let made = self.make_shared(their_pubkey);
        self.shared.lock().insert(their_pubkey.to_string(), made.clone());
        made
    }

    fn make_shared(&self, their_pubkey: &str) -> Option<AesKey> {
        if !is_hex(their_pubkey, 64) {
            return None;
        }
        // An x-only schnorr key is the point with even y, hence the 02 prefix.
        let mut sec1 = vec![0x02u8];
        sec1.extend(from_hex(their_pubkey)?);
        let theirs = PublicKey::from_sec1_bytes(&sec1).ok()?;
        let mine = SecretKey::from_slice(&self.secret).ok()?;
        let scalar: Scalar = *mine.to_nonzero_scalar();
        let point = (ProjectivePoint::from(*theirs.as_affine()) * scalar).to_affine();
        let encoded = point.to_encoded_point(true);
        let x = encoded.x()?;
        AesKey::new(&sha256(x))
    }

    /// SHA-256(private key + label): each label gives independent bytes that reveal nothing of the key.
    pub fn personal_bytes(&self, label: &str) -> [u8; 32] {
        let mut material = self.secret.to_vec();
        material.extend(label.as_bytes());
        sha256(&material)
    }
}

pub fn hash_parts(parts: &serde_json::Value) -> String {
    sha256_hex(js::stringify(parts).as_bytes())
}

pub fn verify_claim(parts: &serde_json::Value, sig_hex: &str, pubkey_hex: &str) -> bool {
    verify(&hash_parts(parts), sig_hex, pubkey_hex)
}

pub fn verify(id_hex: &str, sig_hex: &str, pubkey_hex: &str) -> bool {
    if !is_hex(id_hex, 64) || !is_hex(sig_hex, 128) || !is_hex(pubkey_hex, 64) {
        return false;
    }
    let (Some(id), Some(sig), Some(key)) = (from_hex(id_hex), from_hex(sig_hex), from_hex(pubkey_hex)) else {
        return false;
    };
    let Ok(key) = VerifyingKey::from_bytes(&key) else { return false };
    let Ok(sig) = Signature::try_from(sig.as_slice()) else { return false };
    key.verify_prehash(&id, &sig).is_ok()
}

/// The public key a secret key makes, hex, or '' when it is not one.
pub fn public_key_of(secret_hex: &str) -> String {
    static MADE: once_cell::sync::Lazy<Mutex<HashMap<String, String>>> = once_cell::sync::Lazy::new(Default::default);
    if let Some(held) = MADE.lock().get(secret_hex) {
        return held.clone();
    }
    let made = if is_hex(secret_hex, 64) {
        from_hex(secret_hex)
            .and_then(|b| SigningKey::from_bytes(&b).ok())
            .map(|k| to_hex(&k.verifying_key().to_bytes()))
            .unwrap_or_default()
    } else {
        String::new()
    };
    MADE.lock().insert(secret_hex.to_string(), made.clone());
    made
}

pub fn short_key(pubkey: &str) -> String {
    format!("#{}", &pubkey[..pubkey.len().min(6)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_and_verifies() {
        let me = Identity::generate();
        let id = sha256_hex(b"hello");
        let sig = me.sign(&id);
        assert!(verify(&id, &sig, &me.pubkey));
        assert!(!verify(&sha256_hex(b"other"), &sig, &me.pubkey));
    }

    #[test]
    fn two_people_share_one_key() {
        let a = Identity::generate();
        let b = Identity::generate();
        let ab = a.shared_key(&b.pubkey).unwrap();
        let ba = b.shared_key(&a.pubkey).unwrap();
        let sealed = ab.seal(b"secret");
        assert_eq!(ba.open(&sealed).unwrap(), b"secret");
    }

    /// BIP-340 test vector 0: the key every implementation must make from this secret.
    #[test]
    fn bip340_public_key() {
        let secret = "0000000000000000000000000000000000000000000000000000000000000003";
        assert_eq!(public_key_of(secret), "f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9");
    }
}
