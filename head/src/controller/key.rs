use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{bail, Context, Result};

use crate::gateway::{self, Keypair};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Loads a 32-byte raw X25519 private key from `path` and derives its public
/// key, or generates a new keypair via [`gateway::generate_keypair`] and
/// atomically persists the private key with mode `0600`. In both cases the
/// matching `.pub` sidecar (64 lowercase hex chars + `\n`, mode `0644`) is
/// atomically written beside `path`.
pub fn load_or_create_key(path: &Path) -> Result<Keypair> {
    let key = match fs::read(path) {
        Ok(raw) => {
            if raw.len() != 32 {
                bail!(
                    "{} is {} bytes, want 32-byte X25519 private key",
                    path.display(),
                    raw.len()
                );
            }
            let priv_bytes: [u8; 32] = raw.try_into().unwrap();
            gateway::keypair_from_private(priv_bytes)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let dir = path.parent().unwrap_or_else(|| Path::new("."));
            create_dir_0700(dir)?;

            let key = gateway::generate_keypair();
            write_atomic(path, &key.private, ".head-key", 0o600)
                .with_context(|| format!("write key to {}", path.display()))?;
            key
        }
        Err(e) => return Err(e.into()),
    };

    let pub_path = path.with_extension("pub");
    let pub_hex = format!("{}\n", hex::encode(key.public));
    write_atomic(&pub_path, pub_hex.as_bytes(), ".head-pub", 0o644)
        .with_context(|| format!("write public key to {}", pub_path.display()))?;

    Ok(key)
}

fn write_atomic(path: &Path, bytes: &[u8], tmp_prefix: &str, mode: u32) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!("{tmp_prefix}-{pid}-{seq}"));

    let write_res = (|| -> Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode);
        }
        let mut file = opts
            .open(&tmp_path)
            .with_context(|| format!("create temp file {}", tmp_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode))
                .with_context(|| format!("chmod temp file {}", tmp_path.display()))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("rename temp file to {}", path.display()));
    }

    Ok(())
}

fn create_dir_0700(dir: &Path) -> Result<()> {
    if dir.as_os_str().is_empty() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)?;
    }
    Ok(())
}
