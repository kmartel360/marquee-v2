use std::path::Path;

use anyhow::{Context, Result, bail};
use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use chacha20poly1305::{
    ChaCha20Poly1305, Key, Nonce,
    aead::{Aead, KeyInit},
};
use rand::{TryRng, rngs::SysRng};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};

const CIPHER_PREFIX: &str = "v1:";
const NONCE_LEN: usize = 12;

/// Upper bound on password byte length to prevent Argon2id CPU/memory DoS.
pub const MAX_PASSWORD_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKeySource {
    EnvVar,
    File,
    Ephemeral,
}

#[derive(Clone)]
pub struct SecretKey {
    bytes: [u8; 32],
    pub source: SecretKeySource,
}

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretKey")
            .field("source", &self.source)
            .field("bytes", &"[REDACTED]")
            .finish()
    }
}

impl SecretKey {
    pub fn load_or_create(env_value: Option<&str>, config_dir: &Path) -> Result<Self> {
        if let Some(raw) = env_value {
            let bytes = decode_key_material(raw)
                .context("Invalid MARQUEE_SECRET_KEY (expected 32-byte base64 or 64-char hex)")?;
            return Ok(Self {
                bytes,
                source: SecretKeySource::EnvVar,
            });
        }

        std::fs::create_dir_all(config_dir)
            .with_context(|| format!("Failed to create CONFIG_DIR at {}", config_dir.display()))?;

        let key_path = config_dir.join("secret.key");
        if key_path.exists() {
            let contents = std::fs::read_to_string(&key_path)
                .with_context(|| format!("Failed to read {}", key_path.display()))?;
            let bytes = decode_key_material(contents.trim())
                .with_context(|| format!("Invalid key material in {}", key_path.display()))?;
            return Ok(Self {
                bytes,
                source: SecretKeySource::File,
            });
        }

        let mut bytes = [0u8; 32];
        SysRng
            .try_fill_bytes(&mut bytes)
            .map_err(|e| anyhow::anyhow!("OS CSPRNG failure: {e}"))?;
        let encoded = STANDARD.encode(bytes);

        write_secret_file(&key_path, &encoded)?;
        tracing::info!(path = %key_path.display(), "generated new secret.key");

        Ok(Self {
            bytes,
            source: SecretKeySource::File,
        })
    }

    pub fn ephemeral_for_tests() -> Self {
        let mut bytes = [0u8; 32];
        SysRng
            .try_fill_bytes(&mut bytes)
            .expect("OS CSPRNG unavailable");
        Self {
            bytes,
            source: SecretKeySource::Ephemeral,
        }
    }

    pub fn from_bytes(bytes: [u8; 32], source: SecretKeySource) -> Self {
        Self { bytes, source }
    }

    pub fn encrypt(&self, plaintext: &str) -> Result<String> {
        let key = Key::from(self.bytes);
        let cipher = ChaCha20Poly1305::new(&key);
        let mut nonce_bytes = [0u8; NONCE_LEN];
        SysRng
            .try_fill_bytes(&mut nonce_bytes)
            .map_err(|e| anyhow::anyhow!("OS CSPRNG failure: {e}"))?;
        let nonce = Nonce::from(nonce_bytes);

        let ciphertext = cipher
            .encrypt(&nonce, plaintext.as_bytes())
            .map_err(|_| anyhow::anyhow!("AEAD encryption failed"))?;

        let mut payload = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        payload.extend_from_slice(&nonce_bytes);
        payload.extend_from_slice(&ciphertext);

        Ok(format!("{CIPHER_PREFIX}{}", STANDARD.encode(payload)))
    }

    pub fn encrypt_secret(&self, secret: &SecretString) -> Result<String> {
        self.encrypt(secret.expose_secret())
    }

    pub fn decrypt(&self, encoded: &str) -> Result<SecretString> {
        let b64 = encoded
            .strip_prefix(CIPHER_PREFIX)
            .context("Unsupported ciphertext version prefix")?;
        let payload = STANDARD
            .decode(b64)
            .context("Failed to decode base64 ciphertext")?;
        if payload.len() <= NONCE_LEN {
            bail!("Ciphertext payload too short");
        }

        let (nonce_bytes, ciphertext) = payload.split_at(NONCE_LEN);
        let key = Key::from(self.bytes);
        let cipher = ChaCha20Poly1305::new(&key);
        let nonce = Nonce::try_from(nonce_bytes)
            .map_err(|_| anyhow::anyhow!("Invalid AEAD nonce length"))?;
        let plaintext = cipher
            .decrypt(&nonce, ciphertext)
            .map_err(|_| anyhow::anyhow!("AEAD decryption failed (wrong key or tampered data)"))?;

        let s = String::from_utf8(plaintext).context("Decrypted secret is not valid UTF-8")?;
        Ok(SecretString::from(s))
    }
}

fn decode_key_material(raw: &str) -> Result<[u8; 32]> {
    let trimmed = raw.trim();
    if trimmed.len() == 64
        && let Ok(decoded) = hex::decode(trimmed)
        && decoded.len() == 32
    {
        let mut out = [0u8; 32];
        out.copy_from_slice(&decoded);
        return Ok(out);
    }

    if let Ok(decoded) = STANDARD.decode(trimmed)
        && decoded.len() == 32
    {
        let mut out = [0u8; 32];
        out.copy_from_slice(&decoded);
        return Ok(out);
    }

    if let Ok(decoded) = URL_SAFE_NO_PAD.decode(trimmed)
        && decoded.len() == 32
    {
        let mut out = [0u8; 32];
        out.copy_from_slice(&decoded);
        return Ok(out);
    }

    bail!("Secret key must decode to exactly 32 bytes (base64 or hex)");
}

fn write_secret_file(path: &Path, content: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("Failed to create {}", path.display()))?;
        file.write_all(content.as_bytes())
            .with_context(|| format!("Failed to write {}", path.display()))?;
        Ok(())
    }

    #[cfg(not(unix))]
    {
        std::fs::write(path, content)
            .with_context(|| format!("Failed to write {}", path.display()))
    }
}

pub fn hash_password(password: &str) -> Result<String> {
    if password.len() > MAX_PASSWORD_BYTES {
        bail!("Password must not exceed {MAX_PASSWORD_BYTES} bytes");
    }
    let argon2 = Argon2::default();
    let hash = argon2
        .hash_password(password.as_bytes())
        .map_err(|e| anyhow::anyhow!("Password hashing failed: {e}"))?;
    Ok(hash.to_string())
}

pub fn verify_password(password: &str, password_hash: &str) -> bool {
    if password.len() > MAX_PASSWORD_BYTES {
        return false;
    }
    let Ok(parsed) = PasswordHash::new(password_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn generate_opaque_token() -> String {
    let mut buf = [0u8; 32];
    SysRng
        .try_fill_bytes(&mut buf)
        .expect("OS CSPRNG unavailable");
    URL_SAFE_NO_PAD.encode(buf)
}

pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}
