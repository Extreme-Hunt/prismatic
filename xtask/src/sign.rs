//! Update signatures, written and checked the way Tauri does it.
//!
//! `sign` matches `tauri signer sign` (tauri-cli 2.x): the secret key is the
//! base64 of a minisign secret-key box, the signature file `<file>.sig` holds
//! the base64 of the whole minisign signature text (untrusted comment, the
//! signature, the trusted comment `timestamp:<unix>\tfile:<name>` and its
//! global signature). `verify` checks it like tauri-plugin-updater 2.10.0 and
//! the 2.x updater do, with `minisign-verify` and the committed public key.

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const KEY_ENV: &str = "TAURI_SIGNING_PRIVATE_KEY";
pub const PASSWORD_ENV: &str = "TAURI_SIGNING_PRIVATE_KEY_PASSWORD";

/// The updater public key built into every release since 1.0.0
/// (`packaging/updater.pub`, base64 of the minisign public-key file).
pub const UPDATER_PUBKEY: &str = include_str!("../../packaging/updater.pub");

/// `xtask sign <file>...`: reads the key from the environment and writes a
/// `.sig` next to each file.
pub fn sign_command(files: &[PathBuf]) -> Result<()> {
    if files.is_empty() {
        bail!("usage: xtask sign <file>...");
    }
    let key = std::env::var(KEY_ENV).unwrap_or_default();
    if key.trim().is_empty() {
        bail!(
            "{KEY_ENV} is empty or not set. Add the updater private key as a repository secret \
             (key ID 7E925295FA6C13FA); releases are never published unsigned."
        );
    }
    // An unset password means an unencrypted key; never prompt.
    let password = std::env::var(PASSWORD_ENV).unwrap_or_default();
    let secret = load_secret_key(&key, password)?;
    for file in files {
        let sig_path = sign_file(&secret, file)?;
        println!("signed {} -> {}", file.display(), sig_path.display());
    }
    Ok(())
}

/// `xtask verify <file> <sig>` against `packaging/updater.pub`.
pub fn verify_command(file: &Path, sig: &Path) -> Result<()> {
    let data = std::fs::read(file).with_context(|| format!("couldn't read {}", file.display()))?;
    let signature =
        std::fs::read_to_string(sig).with_context(|| format!("couldn't read {}", sig.display()))?;
    verify(&data, &signature, UPDATER_PUBKEY).with_context(|| {
        format!(
            "{} does not verify against packaging/updater.pub",
            file.display()
        )
    })?;
    println!(
        "{}: signature OK (key {})",
        file.display(),
        key_id(UPDATER_PUBKEY)?
    );
    Ok(())
}

/// Decode the base64-wrapped secret-key box and decrypt it with `password`
/// (empty for a key without one). `key` may also be a path to a key file,
/// as `tauri signer sign` accepts. Errors never include the key.
pub fn load_secret_key(key: &str, password: String) -> Result<minisign::SecretKey> {
    let key = key.trim();
    let encoded = match B64.decode(key) {
        Ok(bytes) => bytes,
        Err(_) if Path::new(key).is_file() => {
            let text =
                std::fs::read_to_string(key).context("couldn't read the private key file")?;
            B64.decode(text.trim())
                .map_err(|_| anyhow::anyhow!("the private key file is not base64"))?
        }
        Err(_) => bail!("{KEY_ENV} is not base64 (expected the content of the .key file)"),
    };
    let text = String::from_utf8(encoded)
        .map_err(|_| anyhow::anyhow!("{KEY_ENV} does not decode to a minisign key"))?;
    let sk_box = minisign::SecretKeyBox::from_string(&text)
        .map_err(|_| anyhow::anyhow!("{KEY_ENV} is not a minisign secret key"))?;
    sk_box
        .into_secret_key(Some(password))
        .map_err(|_| anyhow::anyhow!("couldn't decrypt the private key: wrong {PASSWORD_ENV}?"))
}

/// Sign `file`, write `<file>.sig`, and return its path.
pub fn sign_file(secret: &minisign::SecretKey, file: &Path) -> Result<PathBuf> {
    let data =
        std::fs::File::open(file).with_context(|| format!("couldn't open {}", file.display()))?;
    let name = file
        .file_name()
        .context("the file to sign has no name")?
        .to_string_lossy()
        .into_owned();
    let encoded = sign_reader(secret, std::io::BufReader::new(data), &name, unix_now())?;
    let sig_path = sig_path(file);
    std::fs::write(&sig_path, encoded)
        .with_context(|| format!("couldn't write {}", sig_path.display()))?;
    Ok(sig_path)
}

/// The signature text tauri writes, base64-encoded.
pub fn sign_reader(
    secret: &minisign::SecretKey,
    data: impl std::io::Read,
    file_name: &str,
    timestamp: u64,
) -> Result<String> {
    let trusted = format!("timestamp:{timestamp}\tfile:{file_name}");
    let signature = minisign::sign(
        None,
        secret,
        data,
        Some(trusted.as_str()),
        Some("signature from tauri secret key"),
    )
    .map_err(|e| anyhow::anyhow!("signing failed: {e}"))?;
    Ok(B64.encode(signature.to_string()))
}

/// Check `data` against a base64 signature and a base64 public key, exactly
/// like tauri-plugin-updater 2.10.0's `verify_signature`.
pub fn verify(data: &[u8], signature_b64: &str, pubkey_b64: &str) -> Result<()> {
    let pk_text = decode_text(pubkey_b64).context("bad public key")?;
    let public_key = minisign_verify::PublicKey::decode(&pk_text)
        .map_err(|e| anyhow::anyhow!("bad public key: {e}"))?;
    let sig_text = decode_text(signature_b64).context("bad signature")?;
    let signature = minisign_verify::Signature::decode(&sig_text)
        .map_err(|e| anyhow::anyhow!("bad signature: {e}"))?;
    public_key
        .verify(data, &signature, true)
        .map_err(|e| anyhow::anyhow!("signature mismatch: {e}"))
}

/// The minisign key ID from the public key's comment line, for messages.
pub fn key_id(pubkey_b64: &str) -> Result<String> {
    let text = decode_text(pubkey_b64)?;
    let first = text.lines().next().unwrap_or_default();
    Ok(first.rsplit(' ').next().unwrap_or_default().to_string())
}

/// `<file>.sig`, keeping the original extension (`x.msi` -> `x.msi.sig`).
pub fn sig_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_os_string();
    name.push(".sig");
    PathBuf::from(name)
}

fn decode_text(b64: &str) -> Result<String> {
    let bytes = B64.decode(b64.trim()).context("not base64")?;
    String::from_utf8(bytes).context("not UTF-8")
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A throwaway key pair in tauri's encoding (`tauri signer generate`).
    pub(crate) fn generate(password: &str) -> (String, String) {
        let minisign::KeyPair { pk, sk } =
            minisign::KeyPair::generate_encrypted_keypair(Some(password.to_string())).unwrap();
        (
            B64.encode(pk.to_box().unwrap().to_string()),
            B64.encode(sk.to_box(None).unwrap().to_string()),
        )
    }

    fn round_trip(password: &str) {
        let (pk, sk) = generate(password);
        let secret = load_secret_key(&sk, password.to_string()).unwrap();
        let payload = b"installer bytes".repeat(500);
        let sig = sign_reader(
            &secret,
            &payload[..],
            "Prismatic_2.0.0_x64-setup.exe",
            1_766_400_000,
        )
        .unwrap();

        verify(&payload, &sig, &pk).unwrap();
        let mut tampered = payload.clone();
        tampered[10] ^= 1;
        assert!(verify(&tampered, &sig, &pk).is_err());

        // The signature file has tauri's layout.
        let text = String::from_utf8(B64.decode(&sig).unwrap()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "untrusted comment: signature from tauri secret key"
        );
        assert_eq!(
            lines[2],
            "trusted comment: timestamp:1766400000\tfile:Prismatic_2.0.0_x64-setup.exe"
        );
    }

    #[test]
    fn sign_verify_round_trip_with_password() {
        round_trip("correct horse");
    }

    #[test]
    fn sign_verify_round_trip_without_password() {
        round_trip("");
    }

    #[test]
    fn wrong_password_is_rejected_without_leaking_the_key() {
        let (_, sk) = generate("right");
        let err = load_secret_key(&sk, "wrong".into())
            .unwrap_err()
            .to_string();
        assert!(err.contains("wrong"), "{err}");
        assert!(!err.contains(&sk[..20]));
    }

    #[test]
    fn signature_from_another_key_is_rejected() {
        let (_, sk) = generate("");
        let (other_pk, _) = generate("");
        let secret = load_secret_key(&sk, String::new()).unwrap();
        let sig = sign_reader(&secret, &b"data"[..], "f", 1).unwrap();
        assert!(verify(b"data", &sig, &other_pk).is_err());
    }

    #[test]
    fn sign_file_writes_sig_next_to_file() {
        let dir = std::env::temp_dir().join(format!("xtask-sign-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Prismatic_2.0.0_x64_en-US.msi");
        std::fs::write(&file, b"msi").unwrap();
        let (pk, sk) = generate("");
        let sig_path = sign_file(&load_secret_key(&sk, String::new()).unwrap(), &file).unwrap();
        assert_eq!(sig_path, dir.join("Prismatic_2.0.0_x64_en-US.msi.sig"));
        verify(b"msi", &std::fs::read_to_string(&sig_path).unwrap(), &pk).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn committed_public_key_is_the_1_0_0_key() {
        assert_eq!(key_id(UPDATER_PUBKEY).unwrap(), "7E925295FA6C13FA");
        let text = decode_text(UPDATER_PUBKEY).unwrap();
        minisign_verify::PublicKey::decode(&text).unwrap();
    }
}
