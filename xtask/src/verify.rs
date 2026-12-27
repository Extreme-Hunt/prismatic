//! `xtask verify`: checks an update signature as the app and the 1.0.0 updater
//! do, with `minisign-verify`. `.github/scripts/sign.sh` writes them: `<file>.sig`
//! is the base64 of a whole minisign signature text, and a public key file the
//! base64 of a minisign public key. The app also wants the file's name in the
//! trusted comment.

use anyhow::{ensure, Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use std::path::Path;

/// `packaging/updater.pub`, built into every release since 1.0.0.
const UPDATER_PUBKEY: &str = include_str!("../../packaging/updater.pub");

/// `xtask verify <file> <sig> [--public-key F]`
pub fn command(file: &Path, sig: &Path, public_key: Option<&Path>) -> Result<()> {
    let read = |path: &Path| {
        std::fs::read_to_string(path).with_context(|| format!("couldn't read {}", path.display()))
    };
    let data = std::fs::read(file).with_context(|| format!("couldn't read {}", file.display()))?;
    let public_key = public_key.map_or_else(|| Ok(UPDATER_PUBKEY.to_string()), read)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    verify(&data, &name, &read(sig)?, &public_key)
        .with_context(|| format!("{} does not verify", file.display()))?;
    println!(
        "{}: signature OK (key {})",
        file.display(),
        key_id(&public_key)?
    );
    Ok(())
}

/// Check `data` against a base64 signature and a base64 public key, exactly
/// like tauri-plugin-updater 2.10.0's `verify_signature`, and that it was
/// signed as `name`, like the app.
fn verify(data: &[u8], name: &str, signature_b64: &str, pubkey_b64: &str) -> Result<()> {
    let pk_text = decode_text(pubkey_b64).context("bad public key")?;
    let public_key = minisign_verify::PublicKey::decode(&pk_text)
        .map_err(|e| anyhow::anyhow!("bad public key: {e}"))?;
    let sig_text = decode_text(signature_b64).context("bad signature")?;
    let signature = minisign_verify::Signature::decode(&sig_text)
        .map_err(|e| anyhow::anyhow!("bad signature: {e}"))?;
    public_key
        .verify(data, &signature, true)
        .map_err(|e| anyhow::anyhow!("signature mismatch: {e}"))?;
    let comment = signature.trusted_comment();
    let signed = comment.split('\t').find_map(|f| f.strip_prefix("file:"));
    ensure!(signed == Some(name), "not signed as {name}: {comment:?}");
    Ok(())
}

/// The minisign key ID from the public key's comment line, for messages.
fn key_id(pubkey_b64: &str) -> Result<String> {
    let text = decode_text(pubkey_b64)?;
    let first = text.lines().next().unwrap_or_default();
    Ok(first.rsplit(' ').next().unwrap_or_default().to_string())
}

fn decode_text(b64: &str) -> Result<String> {
    let bytes = B64.decode(b64.trim()).context("not base64")?;
    String::from_utf8(bytes).context("not UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keypair() -> (String, minisign::SecretKey) {
        let minisign::KeyPair { pk, sk } =
            minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        (B64.encode(pk.to_box().unwrap().to_string()), sk)
    }

    #[test]
    fn accepts_only_this_key_data_and_name() {
        let (pk, sk) = keypair();
        let comment = Some("timestamp:1766400000\tfile:app.msi");
        let sig = minisign::sign(None, &sk, &b"installer"[..], comment, None).unwrap();
        let sig = B64.encode(sig.to_string());
        verify(b"installer", "app.msi", &sig, &pk).unwrap();
        assert!(verify(b"Installer", "app.msi", &sig, &pk).is_err());
        assert!(verify(b"installer", "app.msi", &sig, &keypair().0).is_err());
        assert!(verify(b"installer", "old.msi", &sig, &pk).is_err());
    }

    #[test]
    fn committed_public_key_is_the_1_0_0_key() {
        assert_eq!(key_id(UPDATER_PUBKEY).unwrap(), "7E925295FA6C13FA");
        let text = decode_text(UPDATER_PUBKEY).unwrap();
        minisign_verify::PublicKey::decode(&text).unwrap();
    }
}
