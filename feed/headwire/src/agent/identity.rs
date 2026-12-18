//! Device X25519 static identity: generated at first boot, never leaves (§3).
//!
//! The private key is written before the public one, atomically, mode 0600 — a
//! crash between the two regenerates on next start, which is harmless because
//! nothing has been enrolled yet: enrollment reads the pub file.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::{Context, Result};
use headwire_proto::id::wire_id;
use headwire_proto::noise::{generate_keypair, keypair_from_private, Keypair};
use zeroize::Zeroize;

#[derive(Clone)]
pub struct Identity {
    pub keypair: Keypair,
    #[allow(dead_code)]
    pub wire_id: [u8; 6],
}

fn read_exact_32(path: &Path) -> Option<[u8; 32]> {
    let data = fs::read(path).ok()?;
    if data.len() != 32 {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&data);
    Some(out)
}

fn write_atomic(path: &Path, buf: &[u8], mode: u32) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create directory {}", parent.display()))?;
    }
    let tmp = path.with_extension("tmp");
    let res = (|| -> Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&tmp)
            .with_context(|| format!("open {}", tmp.display()))?;
        f.write_all(buf)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
            .with_context(|| format!("rename {} -> {}", tmp.display(), path.display()))?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

pub fn load_or_create(state_dir: &Path) -> Result<Identity> {
    let id_dir = state_dir.join("identity");
    let key_path = id_dir.join("static.key");
    let pub_path = id_dir.join("static.pub");

    let keypair = match read_exact_32(&key_path) {
        Some(mut priv_bytes) => {
            let kp = keypair_from_private(priv_bytes);
            priv_bytes.zeroize();
            kp
        }
        None => {
            let kp = generate_keypair();
            write_atomic(&key_path, &kp.private, 0o600)
                .with_context(|| format!("cannot persist identity at {}", key_path.display()))?;
            eprintln!("headwire: generated device identity");
            kp
        }
    };

    let wid = wire_id(&keypair.public);

    // The pub file is what adoption tooling reads; rewrite unconditionally
    // so it can never disagree with the private half.
    if let Err(e) = write_atomic(&pub_path, &keypair.public, 0o644) {
        eprintln!(
            "headwire: warning: could not write {}: {e:#}",
            pub_path.display()
        );
    }

    eprintln!("headwire: wire_id {}", hex::encode(wid));

    Ok(Identity {
        keypair,
        wire_id: wid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn generates_and_reloads_identity() {
        let dir = tempfile::tempdir().unwrap();
        let id1 = load_or_create(dir.path()).unwrap();

        let key_path = dir.path().join("identity/static.key");
        let pub_path = dir.path().join("identity/static.pub");

        assert_eq!(fs::read(&key_path).unwrap().len(), 32);
        assert_eq!(fs::read(&pub_path).unwrap(), id1.keypair.public);
        let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let id2 = load_or_create(dir.path()).unwrap();
        assert_eq!(id1.keypair.public, id2.keypair.public);
        assert_eq!(id1.wire_id, id2.wire_id);
    }

    #[test]
    fn regenerates_if_key_file_wrong_length() {
        let dir = tempfile::tempdir().unwrap();
        let id_dir = dir.path().join("identity");
        fs::create_dir_all(&id_dir).unwrap();
        fs::write(id_dir.join("static.key"), [0u8; 33]).unwrap();

        let id = load_or_create(dir.path()).unwrap();
        assert_eq!(fs::read(id_dir.join("static.key")).unwrap().len(), 32);
        assert_eq!(
            fs::read(id_dir.join("static.pub")).unwrap(),
            id.keypair.public
        );
    }
}
