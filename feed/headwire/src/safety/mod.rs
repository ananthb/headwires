//! Commit-confirm watchdog and boot counter (design §6.4).

pub mod bootcount;
pub mod store;

use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

use headwire_proto::ubus::{
    ArgSpec, BlobMsgType, InvokeRequest, MethodSpec, UbusConn, STATUS_INVALID_ARGUMENT,
    STATUS_METHOD_NOT_FOUND, STATUS_NOT_SUPPORTED, STATUS_OK, STATUS_UNKNOWN_ERROR,
};
use serde_json::{Map, Value};

pub use bootcount::{arm_stable, boot_sequence, bootcount_clear, bootcount_read};
pub use store::{
    decode_b64_capped, rollback_read, rollback_record, store_init, Paths, RollbackRecord,
};

use store::{
    decode_tarball_b64, hw_reboot, link_target, manifest_read_generation, store_apply,
    store_commit, store_has_candidate, store_promote_bootstrap, store_prune, store_revert_lastgood,
    store_stage, write_file_0600,
};

/// Commit-confirm window (design §6.4).
pub const HW_CONFIRM_TIMEOUT_MS: u64 = 90 * 1000;

const APPLY_ARGS: &[ArgSpec] = &[
    ArgSpec {
        name: "tarball",
        typ: BlobMsgType::String,
    },
    ArgSpec {
        name: "tarball_b64",
        typ: BlobMsgType::String,
    },
];

pub const SAFETY_METHODS: &[MethodSpec] = &[
    MethodSpec {
        name: "apply",
        args: APPLY_ARGS,
    },
    MethodSpec {
        name: "confirm",
        args: &[],
    },
    MethodSpec {
        name: "status",
        args: &[],
    },
];

pub struct SafetyState {
    pub paths: Paths,
    pub confirm_deadline: Option<Instant>,
    pub stable_deadline: Option<Instant>,
}

impl SafetyState {
    pub fn new(paths: Paths, stable_deadline: Option<Instant>) -> Self {
        Self {
            paths,
            confirm_deadline: None,
            stable_deadline,
        }
    }

    pub fn confirm_pending(&self) -> bool {
        self.confirm_deadline.is_some()
    }

    fn arm_confirm(&mut self) {
        if OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&self.paths.pending)
            .is_err()
        {
            eprintln!(
                "headwire: could not create {}",
                self.paths.pending.display()
            );
        }

        self.confirm_deadline = Some(Instant::now() + Duration::from_millis(HW_CONFIRM_TIMEOUT_MS));
        eprintln!("headwire: commit-confirm armed, {HW_CONFIRM_TIMEOUT_MS} ms");
    }

    fn disarm_confirm(&mut self) {
        self.confirm_deadline = None;
        let _ = fs::remove_file(&self.paths.pending);
    }

    fn note_confirm(&mut self) {
        if self.confirm_pending() {
            eprintln!("headwire: confirmed, disarming");
            self.disarm_confirm();
            store_promote_bootstrap(&self.paths);
            store_prune(&self.paths);
        }
    }

    pub fn confirm_expired(&mut self) -> RollbackRecord {
        eprintln!("headwire: commit-confirm window expired with no confirm, rolling back");
        self.confirm_deadline = None;
        let _ = fs::remove_file(&self.paths.pending);

        let rec = match rollback_record(&self.paths, "confirm_timeout") {
            Ok(r) => r,
            Err(e) => {
                eprintln!("headwire: failed to record rollback: {e}");
                let prev = rollback_read(&self.paths);
                RollbackRecord {
                    count: prev.count.saturating_add(1),
                    last_reason: Some("confirm_timeout".to_string()),
                    last_at_epoch_s: None,
                }
            }
        };

        if store_revert_lastgood(&self.paths).is_err() {
            hw_reboot(&self.paths, "lastgood reload failed after rollback");
        }

        rec
    }

    fn handle_apply(&mut self, args: &Map<String, Value>) -> i32 {
        let tarball = args.get("tarball").and_then(Value::as_str);
        let tarball_b64 = args.get("tarball_b64").and_then(Value::as_str);

        if tarball.is_some() == tarball_b64.is_some() {
            return STATUS_INVALID_ARGUMENT;
        }

        if self.confirm_pending() {
            eprintln!("headwire: apply refused, a confirm is still pending");
            return STATUS_NOT_SUPPORTED;
        }

        if let Some(b64) = tarball_b64 {
            let decoded = match decode_tarball_b64(b64) {
                Ok(buf) => buf,
                Err(e) => {
                    eprintln!("headwire: {e}");
                    return STATUS_INVALID_ARGUMENT;
                }
            };

            if write_file_0600(&self.paths.apply_tmp, &decoded).is_err() {
                return STATUS_UNKNOWN_ERROR;
            }

            let tmp_str = self.paths.apply_tmp.to_string_lossy().into_owned();
            let rc = store_stage(&self.paths, &tmp_str);
            let _ = fs::remove_file(&self.paths.apply_tmp);
            if rc.is_err() {
                return STATUS_UNKNOWN_ERROR;
            }
        } else if let Some(tb) = tarball {
            if store_stage(&self.paths, tb).is_err() {
                return STATUS_UNKNOWN_ERROR;
            }
        }

        if store_commit(&self.paths).is_err() {
            return STATUS_UNKNOWN_ERROR;
        }

        // Arm before applying: applying is what may sever the management path.
        self.arm_confirm();

        if store_apply(&self.paths).is_err() {
            eprintln!("headwire: apply of new running config failed, rolling back now");
            self.disarm_confirm();
            if store_revert_lastgood(&self.paths).is_err() {
                hw_reboot(&self.paths, "lastgood reload failed after a failed apply");
            }
            return STATUS_UNKNOWN_ERROR;
        }

        if let Err(e) = crate::tailscale::reconcile(&self.paths) {
            eprintln!("headwire: tailscale reconcile: {e}");
        }

        STATUS_OK
    }

    fn build_status(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert(
            "confirm_pending".to_string(),
            Value::Bool(self.confirm_pending()),
        );
        out.insert(
            "bootcount".to_string(),
            Value::Number((bootcount_read(&self.paths) as u64).into()),
        );
        out.insert(
            "candidate_staged".to_string(),
            Value::Bool(store_has_candidate(&self.paths)),
        );

        if let Some(running) = link_target(&self.paths.running) {
            let mpath = self.paths.config_dir.join(&running).join("manifest.json");
            out.insert("running".to_string(), Value::String(running));
            if let Some(gen) = manifest_read_generation(&mpath) {
                out.insert("generation".to_string(), Value::Number(gen.into()));
            }
        }

        if let Some(lastgood) = link_target(&self.paths.lastgood) {
            out.insert("lastgood".to_string(), Value::String(lastgood));
        }

        let rb = rollback_read(&self.paths);
        out.insert("rollback_count".to_string(), Value::Number(rb.count.into()));
        if let Some(reason) = rb.last_reason {
            out.insert("last_rollback_reason".to_string(), Value::String(reason));
        }

        out
    }

    pub fn handle_invoke(
        &mut self,
        conn: &mut UbusConn,
        req: &InvokeRequest,
    ) -> anyhow::Result<()> {
        match req.method.as_str() {
            "apply" => {
                let status = self.handle_apply(&req.args);
                conn.reply_status(req, status)?;
            }
            "confirm" => {
                self.note_confirm();
                conn.reply_status(req, STATUS_OK)?;
            }
            "status" => {
                let data = self.build_status();
                conn.reply_data(req, &data)?;
                conn.reply_status(req, STATUS_OK)?;
            }
            _ => {
                conn.reply_status(req, STATUS_METHOD_NOT_FOUND)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use store::link_set;

    #[test]
    fn confirm_expired_records_rollback_and_status_exposes_it() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir_all(p.join("etc/headwire/config/gen/1/bootstrap/config")).unwrap();
        fs::create_dir_all(p.join("etc/headwire/config/gen/2/config")).unwrap();
        fs::create_dir_all(p.join("var/run")).unwrap();
        fs::create_dir_all(p.join("sbin")).unwrap();
        fs::write(p.join("sbin/headwire-apply"), "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(
            p.join("sbin/headwire-apply"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        let paths = Paths::new(p.to_str().unwrap());
        store_init(&paths).unwrap();
        link_set(&paths.bootstrap, "gen/1/bootstrap").unwrap();
        link_set(&paths.lastgood, "gen/1").unwrap();
        link_set(&paths.running, "gen/2").unwrap();

        let mut state = SafetyState::new(paths.clone(), None);
        let before = state.build_status();
        assert_eq!(before.get("rollback_count"), Some(&Value::from(0)));
        assert!(before.get("last_rollback_reason").is_none());

        state.arm_confirm();
        let rec = state.confirm_expired();
        assert_eq!(rec.count, 1);
        assert_eq!(rec.last_reason.as_deref(), Some("confirm_timeout"));
        assert!(!state.confirm_pending());
        assert_eq!(link_target(&paths.running).as_deref(), Some("gen/1"));

        let after = state.build_status();
        assert_eq!(after.get("rollback_count"), Some(&Value::from(1)));
        assert_eq!(
            after.get("last_rollback_reason"),
            Some(&Value::String("confirm_timeout".to_string()))
        );
    }
}
