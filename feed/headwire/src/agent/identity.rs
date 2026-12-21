//! Device X25519 static and DPP P-384 identities: generated at first boot, never leave (§3, §5.10).
//!
//! Private keys are written before public ones, atomically, mode 0600 — a crash
//! between the two regenerates on next start, which is harmless because nothing
//! has been enrolled yet: enrollment reads the pub files.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use headwire_proto::dpp::{verify_connector, DppKeypair, VerifiedConnector};
use headwire_proto::id::wire_id;
use headwire_proto::noise::{generate_keypair, keypair_from_private, Keypair};
use zeroize::Zeroize;

#[derive(Clone)]
pub struct Identity {
    pub keypair: Keypair,
    #[allow(dead_code)]
    pub wire_id: [u8; 6],
    #[allow(dead_code)]
    pub dpp_pub_hex: String,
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

pub(crate) fn write_atomic(path: &Path, buf: &[u8], mode: u32) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create directory {}", parent.display()))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let res = (|| -> Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&tmp)
            .with_context(|| format!("open {}", tmp.display()))?;
        f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))
            .with_context(|| format!("chmod {}", tmp.display()))?;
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

/// Loads `dpp_netaccesskey` / `dpp_netaccesskey.pub`, generating a fresh P-384
/// keypair if the private key file is absent or corrupt (§3, §5.10).
pub fn load_or_create_dpp(state_dir: &Path) -> Result<DppKeypair> {
    let id_dir = state_dir.join("identity");
    let key_path = id_dir.join("dpp_netaccesskey");
    let pub_path = id_dir.join("dpp_netaccesskey.pub");

    let existing = fs::read_to_string(&key_path)
        .ok()
        .and_then(|s| DppKeypair::from_pkcs8_hex(&s).ok());
    let dpp = match existing {
        Some(kp) => kp,
        None => {
            let kp = DppKeypair::generate();
            let mut priv_hex = kp.private_pkcs8_hex();
            let res = write_atomic(&key_path, priv_hex.as_bytes(), 0o600);
            priv_hex.zeroize();
            res.with_context(|| format!("cannot persist DPP key at {}", key_path.display()))?;
            eprintln!("headwire: generated device DPP network access key");
            kp
        }
    };

    let pub_hex = dpp.public_spki_hex();
    if let Err(e) = write_atomic(&pub_path, pub_hex.as_bytes(), 0o644) {
        eprintln!(
            "headwire: warning: could not write {}: {e:#}",
            pub_path.display()
        );
    }

    Ok(dpp)
}

/// Reads the local device's DPP public key SPKI hex if generated.
pub fn load_dpp_pub_hex(state_dir: &Path) -> Option<String> {
    let path = state_dir.join("identity/dpp_netaccesskey.pub");
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_ascii_lowercase())
}

/// Verifies a signed DPP connector against `csign`, `site_id`, and the local
/// `dpp_netaccesskey.pub`, then atomically installs `dpp_connector` and `dpp_csign` (§5.10).
pub fn install_dpp_connector(
    state_dir: &Path,
    connector: &str,
    csign: &str,
    site_id: &str,
) -> Result<VerifiedConnector> {
    let id_dir = state_dir.join("identity");
    let Some(local_pub) = load_dpp_pub_hex(state_dir) else {
        bail!("local dpp_netaccesskey.pub is missing");
    };

    let verified = verify_connector(connector, csign, site_id)?;
    if !verified.pub_spki_hex.eq_ignore_ascii_case(&local_pub) {
        bail!("DPP connector netAccessKey does not match local dpp_netaccesskey.pub");
    }

    let csign_norm = csign.trim().to_ascii_lowercase();
    let conn_norm = connector.trim();
    write_atomic(&id_dir.join("dpp_csign"), csign_norm.as_bytes(), 0o644)
        .context("persist dpp_csign")?;
    write_atomic(&id_dir.join("dpp_connector"), conn_norm.as_bytes(), 0o644)
        .context("persist dpp_connector")?;
    Ok(verified)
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

    let dpp = load_or_create_dpp(state_dir)?;
    let dpp_pub_hex = dpp.public_spki_hex();

    eprintln!("headwire: wire_id {}", hex::encode(wid));

    Ok(Identity {
        keypair,
        wire_id: wid,
        dpp_pub_hex,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use headwire_proto::dpp::sign_connector;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn generates_and_reloads_identity_and_dpp_keys() {
        let dir = tempfile::tempdir().unwrap();
        let id1 = load_or_create(dir.path()).unwrap();

        let key_path = dir.path().join("identity/static.key");
        let pub_path = dir.path().join("identity/static.pub");
        let dpp_key_path = dir.path().join("identity/dpp_netaccesskey");
        let dpp_pub_path = dir.path().join("identity/dpp_netaccesskey.pub");

        assert_eq!(fs::read(&key_path).unwrap().len(), 32);
        assert_eq!(fs::read(&pub_path).unwrap(), id1.keypair.public);
        let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let dpp_mode = fs::metadata(&dpp_key_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dpp_mode, 0o600);
        let dpp_pub_mode = fs::metadata(&dpp_pub_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dpp_pub_mode, 0o644);
        assert_eq!(fs::read_to_string(&dpp_pub_path).unwrap(), id1.dpp_pub_hex);
        assert_eq!(load_dpp_pub_hex(dir.path()), Some(id1.dpp_pub_hex.clone()));

        let id2 = load_or_create(dir.path()).unwrap();
        assert_eq!(id1.keypair.public, id2.keypair.public);
        assert_eq!(id1.wire_id, id2.wire_id);
        assert_eq!(id1.dpp_pub_hex, id2.dpp_pub_hex);
    }

    #[test]
    fn regenerates_if_key_files_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let id_dir = dir.path().join("identity");
        fs::create_dir_all(&id_dir).unwrap();
        fs::write(id_dir.join("static.key"), [0u8; 33]).unwrap();
        fs::write(id_dir.join("dpp_netaccesskey"), "corrupt-key").unwrap();

        let id = load_or_create(dir.path()).unwrap();
        assert_eq!(fs::read(id_dir.join("static.key")).unwrap().len(), 32);
        assert_eq!(
            fs::read(id_dir.join("static.pub")).unwrap(),
            id.keypair.public
        );
        let reloaded = DppKeypair::from_pkcs8_hex(
            &fs::read_to_string(id_dir.join("dpp_netaccesskey")).unwrap(),
        )
        .unwrap();
        assert_eq!(reloaded.public_spki_hex(), id.dpp_pub_hex);
    }

    #[test]
    fn install_dpp_verifies_and_rejects_mismatches() {
        let dir = tempfile::tempdir().unwrap();
        let id = load_or_create(dir.path()).unwrap();
        let cfg = DppKeypair::generate();
        let other_cfg = DppKeypair::generate();
        let other_dev = DppKeypair::generate();

        let valid_conn = sign_connector(&cfg, "site-1", &id.dpp_pub_hex, &["ap", "sta"]).unwrap();
        let csign = cfg.public_spki_hex();

        // Reject mismatched key.
        let wrong_key_conn =
            sign_connector(&cfg, "site-1", &other_dev.public_spki_hex(), &["ap"]).unwrap();
        assert!(install_dpp_connector(dir.path(), &wrong_key_conn, &csign, "site-1").is_err());

        // Reject wrong site.
        assert!(install_dpp_connector(dir.path(), &valid_conn, &csign, "site-2").is_err());

        // Reject wrong csign / tampered signature.
        assert!(install_dpp_connector(
            dir.path(),
            &valid_conn,
            &other_cfg.public_spki_hex(),
            "site-1"
        )
        .is_err());
        let mut bad_conn = valid_conn.clone();
        let last = bad_conn.pop().unwrap();
        bad_conn.push(if last == 'A' { 'B' } else { 'A' });
        assert!(install_dpp_connector(dir.path(), &bad_conn, &csign, "site-1").is_err());
        assert!(!dir.path().join("identity/dpp_connector").exists());

        // Accept valid connector and persist atomically.
        let verified = install_dpp_connector(dir.path(), &valid_conn, &csign, "site-1").unwrap();
        assert_eq!(verified.site_id, "site-1");
        assert_eq!(verified.roles, vec!["ap", "sta"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("identity/dpp_connector")).unwrap(),
            valid_conn
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("identity/dpp_csign")).unwrap(),
            csign
        );
        let conn_mode = fs::metadata(dir.path().join("identity/dpp_connector"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(conn_mode, 0o644);
    }
}
