use anyhow::{bail, Result};
use ed25519_dalek::VerifyingKey;
use serde::Serialize;

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}

/// Matches `feed/headwire-agent/src/seed.c`'s `seed_policy` byte-for-byte.
#[derive(Serialize)]
struct BootstrapSeed<'a> {
    site_id: &'a str,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    head_endpoints: &'a [String],
    head_statics: [String; 1],
    head_verify: String,
    #[serde(skip_serializing_if = "is_zero_u16")]
    mgmt_vlan: u16,
}

/// Renders the seed JSON consumed by `headwire-agent`'s `seed_load`
/// (`feed/headwire-agent/src/seed.c`). All keys are lowercase hex (32 bytes =
/// 64 hex chars).
pub fn bootstrap_json(
    site_id: &str,
    head_pub: &[u8; 32],
    verify_key: &VerifyingKey,
    endpoints: &[String],
    mgmt_vlan: u16,
) -> Result<Vec<u8>> {
    if site_id.is_empty() {
        bail!("site_id is required");
    }
    if mgmt_vlan > 4094 {
        bail!("mgmt_vlan {mgmt_vlan} out of range");
    }

    let seed = BootstrapSeed {
        site_id,
        head_endpoints: endpoints,
        head_statics: [hex::encode(head_pub)],
        head_verify: hex::encode(verify_key.as_bytes()),
        mgmt_vlan,
    };

    let mut raw = serde_json::to_vec_pretty(&seed)?;
    raw.push(b'\n');
    Ok(raw)
}
