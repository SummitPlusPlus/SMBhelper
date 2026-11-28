//! Password obfuscation for the settings file.
//!
//! Passwords are encrypted with XChaCha20-Poly1305 and a key that is built into SMBhelper.
//! This keeps them unreadable for anyone who opens the settings file, but it is not a
//! protection against someone who has both the settings file and SMBhelper.exe.
//! The settings folder is meant to stay on the user's own PC, so this trade-off was chosen
//! on purpose: SMBhelper can connect drives at sign-in without asking for a master password,
//! and the folder can move to another PC or Windows account.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

const PREFIX: &str = "obf1:";

// Fixed application key. Changing it makes existing settings files unreadable.
const KEY: [u8; 32] = *b"SMBhelper/obf1/2026-11-28/key\x5a\xc3\x11";

/// Turns a password into the text stored in the settings file.
pub fn hide(plain: &str) -> String {
    let cipher = XChaCha20Poly1305::new((&KEY).into());
    let mut nonce = [0u8; 24];
    getrandom::getrandom(&mut nonce).expect("no random source");
    let ct = cipher
        .encrypt(XNonce::from_slice(&nonce), plain.as_bytes())
        .expect("encryption can't fail");
    let mut blob = nonce.to_vec();
    blob.extend_from_slice(&ct);
    format!("{PREFIX}{}", B64.encode(blob))
}

/// Reads a stored password. Returns `None` if the text was changed or isn't an SMBhelper password.
pub fn reveal(stored: &str) -> Option<String> {
    if stored.is_empty() {
        return Some(String::new());
    }
    let blob = B64.decode(stored.strip_prefix(PREFIX)?).ok()?;
    if blob.len() < 24 {
        return None;
    }
    let (nonce, ct) = blob.split_at(24);
    let cipher = XChaCha20Poly1305::new((&KEY).into());
    let plain = cipher.decrypt(XNonce::from_slice(nonce), ct).ok()?;
    String::from_utf8(plain).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for p in [
            "",
            "a",
            "Pässwörd mit Leerzeichen",
            "x".repeat(300).as_str(),
        ] {
            assert_eq!(reveal(&hide(p)).as_deref(), Some(p));
        }
    }

    #[test]
    fn not_plain_and_not_repeating() {
        let a = hide("secret");
        let b = hide("secret");
        assert_ne!(a, b);
        assert!(!a.contains("secret"));
    }

    #[test]
    fn tampering_is_detected() {
        let mut s = hide("secret");
        s.pop();
        s.push('A');
        assert_eq!(reveal(&s), None);
        assert_eq!(reveal("plain text"), None);
    }
}
