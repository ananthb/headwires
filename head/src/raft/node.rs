//! `ClusterNode` lifecycle, membership management, write forwarding, and leader step-down (§7.4).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use openraft::error::{ClientWriteError, RaftError};
use openraft::{ChangeMembers, Raft, RaftMetrics, ServerState, SnapshotPolicy};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

use super::network::{self, AddMemberRequest, RaftHttpNetwork};
use super::storage;
use super::types::{
    validate_cluster_size, AppliedEvent, ClusterCommand, ClusterResponse, HeadNodeMeta,
    InitialClusterState, NoQuorumError, TypeConfig,
};
use crate::intent;
use crate::registry::Registry;
use crate::rf;

const WRITE_TIMEOUT: Duration = Duration::from_secs(3);
const MEMBERSHIP_TIMEOUT: Duration = Duration::from_secs(10);
const BOOTSTRAP_LEADER_TIMEOUT: Duration = Duration::from_secs(5);
const STEP_DOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Configuration for one HEAD node participating in a Raft cluster.
#[derive(Debug, Clone)]
pub struct ClusterConfig {
    pub node_id: u64,
    pub site_id: String,
    pub state_dir: PathBuf,
    pub raft_listen: String,
    pub raft_advertise: String,
    pub http_advertise: String,
    pub mgmt_advertise: String,
    pub head_pubkey: [u8; 32],
    pub bootstrap: bool,
}

impl ClusterConfig {
    pub fn self_meta(&self) -> HeadNodeMeta {
        HeadNodeMeta {
            raft_addr: self.raft_advertise.clone(),
            http_addr: self.http_advertise.clone(),
            mgmt_endpoint: self.mgmt_advertise.clone(),
            pubkey_hex: hex::encode(self.head_pubkey),
        }
    }
}

/// Snapshot of local Raft status for control-plane APIs and diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterStatus {
    pub enabled: bool,
    pub node_id: u64,
    pub role: String,
    pub leader_id: Option<u64>,
    pub leader_http_addr: Option<String>,
    pub current_term: u64,
    pub last_applied: Option<u64>,
    pub voters: Vec<u64>,
    pub learners: Vec<u64>,
    pub nodes: BTreeMap<u64, HeadNodeMeta>,
}

/// Running Raft node bound to the HEAD's local SQLite stores.
pub struct ClusterNode {
    cfg: ClusterConfig,
    raft: Raft<TypeConfig>,
    registry: Arc<Registry>,
    intent: Arc<intent::Store>,
    rf: Arc<rf::RfStore>,
    applied_tx: broadcast::Sender<AppliedEvent>,
    keys_initialized: Arc<AtomicBool>,
}

struct StepDownGuard<'a> {
    raft: &'a Raft<TypeConfig>,
}

impl Drop for StepDownGuard<'_> {
    fn drop(&mut self) {
        self.raft.runtime_config().heartbeat(true);
        self.raft.runtime_config().elect(true);
    }
}

impl ClusterNode {
    /// Opens `<state_dir>/raft.db` and starts the `openraft` consensus task.
    pub async fn open(
        cfg: ClusterConfig,
        registry: Arc<Registry>,
        intent: Arc<intent::Store>,
        rf: Arc<rf::RfStore>,
    ) -> Result<Arc<Self>> {
        let (applied_tx, _) = broadcast::channel(128);
        let (log_store, sm_store) = storage::open_stores(
            &cfg.state_dir,
            registry.clone(),
            intent.clone(),
            rf.clone(),
            applied_tx.clone(),
        )?;

        let raft_cfg = Arc::new(
            openraft::Config {
                cluster_name: format!("headwires-{}", cfg.site_id),
                heartbeat_interval: 200,
                election_timeout_min: 600,
                election_timeout_max: 1200,
                snapshot_policy: SnapshotPolicy::LogsSinceLast(500),
                ..Default::default()
            }
            .validate()
            .context("validate openraft config")?,
        );

        let keys_initialized = sm_store.keys_initialized();
        let raft = Raft::new(
            cfg.node_id,
            raft_cfg,
            RaftHttpNetwork::new(Arc::clone(&registry)),
            log_store,
            sm_store,
        )
        .await
        .context("start openraft node")?;

        Ok(Arc::new(Self {
            cfg,
            raft,
            registry,
            intent,
            rf,
            applied_tx,
            keys_initialized,
        }))
    }

    /// Initializes a single-node seed cluster when `cfg.bootstrap` is true and no logs exist yet,
    /// then replicates the shared cluster keys and adds self to `heads.signed`.
    pub async fn bootstrap_if_needed(&self) -> Result<()> {
        if !self.cfg.bootstrap {
            return Ok(());
        }
        let last_log_index = self.raft.metrics().borrow().last_log_index;
        if last_log_index.is_some() || self.raft.is_initialized().await? {
            return Ok(());
        }

        let mut members = BTreeMap::new();
        members.insert(self.cfg.node_id, self.cfg.self_meta());
        self.raft
            .initialize(members)
            .await
            .context("initialize bootstrap Raft cluster")?;

        let node_id = self.cfg.node_id;
        self.raft
            .wait(Some(BOOTSTRAP_LEADER_TIMEOUT))
            .metrics(
                |m| m.current_leader == Some(node_id),
                "bootstrap node becomes leader",
            )
            .await
            .context("wait for bootstrap leadership")?;

        let reg_snap = self
            .registry
            .export_snapshot()
            .context("export initial registry snapshot")?;
        let intent_snap = self
            .intent
            .export_snapshot()
            .context("export initial intent snapshot")?;
        let rf_snap = self
            .rf
            .export_snapshot()
            .context("export initial RF plan snapshot")?;
        let has_initial_state = !reg_snap.pending.is_empty()
            || !reg_snap.approved.is_empty()
            || !reg_snap.heads.is_empty()
            || !reg_snap.revoked_macs.is_empty()
            || reg_snap.wires_list.is_some()
            || reg_snap.heads_list.is_some()
            || !intent_snap.generations.is_empty()
            || !rf_snap.plans.is_empty();
        let initial_state = has_initial_state.then(|| {
            Box::new(InitialClusterState {
                registry: reg_snap,
                intent: intent_snap,
                rf_plans: rf_snap,
            })
        });

        let init_keys = ClusterCommand::InitClusterKeys {
            signing_key_seed: self.registry.signing_key_seed(),
            dpp_csign_pkcs8_hex: self.registry.dpp_csign_pkcs8_hex(),
            ft_key: self.rf.ft_secret(),
            initial_state,
        };
        match self.submit(init_keys).await? {
            ClusterResponse::Ok => {}
            ClusterResponse::Error(msg) => bail!("InitClusterKeys failed: {msg}"),
            other => bail!("unexpected InitClusterKeys response: {other:?}"),
        }

        let add_self = ClusterCommand::AddHead {
            pubkey: self.cfg.head_pubkey,
            endpoint: self.cfg.mgmt_advertise.clone(),
            added_by: "bootstrap".to_string(),
        };
        match self.submit(add_self).await? {
            ClusterResponse::SignedList { .. } => Ok(()),
            ClusterResponse::Error(msg) => bail!("bootstrap AddHead failed: {msg}"),
            other => bail!("unexpected bootstrap AddHead response: {other:?}"),
        }
    }

    /// Serves inter-HEAD Raft RPCs on `cfg.raft_listen` until `shutdown` becomes `true`.
    pub async fn serve_rpc(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) -> Result<()> {
        let listener = tokio::net::TcpListener::bind(&self.cfg.raft_listen)
            .await
            .with_context(|| format!("bind raft listener {}", self.cfg.raft_listen))?;
        let app = network::raft_router(self);
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown.wait_for(|done| *done).await;
            })
            .await
            .context("serve raft RPC")?;
        Ok(())
    }

    /// Gracefully shuts down the underlying `openraft` task.
    pub async fn shutdown(&self) -> Result<()> {
        self.raft.shutdown().await.context("shutdown openraft")?;
        Ok(())
    }

    pub fn raft(&self) -> &Raft<TypeConfig> {
        &self.raft
    }

    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    pub fn is_keys_initialized(&self) -> bool {
        self.keys_initialized.load(Ordering::Acquire)
    }

    pub fn node_id(&self) -> u64 {
        self.cfg.node_id
    }

    pub fn is_leader(&self) -> bool {
        self.raft.metrics().borrow().state.is_leader()
    }

    pub fn leader_id(&self) -> Option<u64> {
        self.raft.metrics().borrow().current_leader
    }

    /// Returns sorted learner node IDs whose replication log is caught up with the leader
    /// (within 8 entries). Returns an empty vector when this node is not the leader.
    pub fn caught_up_learners(&self) -> Vec<u64> {
        let m = self.raft.metrics().borrow().clone();
        let Some(repl) = m.replication else {
            return Vec::new();
        };
        let leader_last = m.last_log_index.unwrap_or(0);
        let mut out: Vec<u64> = m
            .membership_config
            .membership()
            .learner_ids()
            .filter(|nid| {
                leader_last == 0
                    || matches!(
                        repl.get(nid),
                        Some(Some(matched)) if matched.index.saturating_add(8) >= leader_last
                    )
            })
            .collect();
        out.sort_unstable();
        out
    }

    /// Returns `true` if `node_id` is caught up in Raft replication (within 8 log entries).
    ///
    /// For this node itself, returns `true` only when it is the current leader. For peers
    /// (voters or learners), requires leader metrics and membership presence.
    pub fn is_node_caught_up(&self, node_id: u64) -> bool {
        let m = self.raft.metrics().borrow().clone();
        is_node_caught_up_from_metrics(self.cfg.node_id, &m, node_id)
    }

    /// Returns `true` if at least one peer voter (excluding this node) is caught up.
    pub fn has_caught_up_peer_voter(&self) -> bool {
        let m = self.raft.metrics().borrow().clone();
        has_caught_up_peer_voter_from_metrics(self.cfg.node_id, &m)
    }

    /// Verifies the cluster has enough caught-up voters to take one HEAD offline
    /// without losing quorum (`caught_up_voters - 1 >= voters.len() / 2 + 1`).
    ///
    /// Single-voter clusters always pass. Multi-voter clusters require this node to be leader.
    pub fn check_upgrade_quorum(&self) -> Result<()> {
        let m = self.raft.metrics().borrow().clone();
        check_upgrade_quorum_from_metrics(self.cfg.node_id, &m)
    }

    pub fn leader_meta(&self) -> Option<HeadNodeMeta> {
        let metrics = self.raft.metrics().borrow().clone();
        let leader_id = metrics.current_leader?;
        metrics
            .membership_config
            .membership()
            .get_node(&leader_id)
            .cloned()
    }

    pub fn status(&self) -> ClusterStatus {
        let m = self.raft.metrics().borrow().clone();
        let role = match m.state {
            ServerState::Leader => "leader",
            ServerState::Follower => "follower",
            ServerState::Candidate => "candidate",
            ServerState::Learner => "learner",
            ServerState::Shutdown => "shutdown",
        }
        .to_string();
        let membership = m.membership_config.membership();
        let leader_http_addr = m
            .current_leader
            .and_then(|id| membership.get_node(&id))
            .map(|meta| meta.http_addr.clone());
        let voters = membership.voter_ids().collect();
        let learners = membership.learner_ids().collect();
        let nodes = membership
            .nodes()
            .map(|(id, meta)| (*id, meta.clone()))
            .collect();
        ClusterStatus {
            enabled: true,
            node_id: self.cfg.node_id,
            role,
            leader_id: m.current_leader,
            leader_http_addr,
            current_term: m.current_term,
            last_applied: m.last_applied.map(|id| id.index),
            voters,
            learners,
            nodes,
        }
    }

    pub fn subscribe_metrics(&self) -> watch::Receiver<RaftMetrics<u64, HeadNodeMeta>> {
        self.raft.metrics()
    }

    pub fn subscribe_applied(&self) -> broadcast::Receiver<AppliedEvent> {
        self.applied_tx.subscribe()
    }

    /// Commits a write command via Raft, forwarding transparently to the leader if this node is a follower.
    pub async fn submit(&self, cmd: ClusterCommand) -> Result<ClusterResponse> {
        match tokio::time::timeout(WRITE_TIMEOUT, self.raft.client_write(cmd.clone())).await {
            Ok(Ok(resp)) => Ok(resp.data),
            Ok(Err(RaftError::APIError(ClientWriteError::ForwardToLeader(fwd)))) => {
                let leader_addr = fwd
                    .leader_node
                    .as_ref()
                    .map(|n| n.raft_addr.clone())
                    .or_else(|| self.leader_meta().map(|n| n.raft_addr));
                let Some(addr) = leader_addr else {
                    return Err(NoQuorumError("no cluster leader elected".to_string()).into());
                };
                network::forward_write(&addr, &cmd, &self.registry).await
            }
            Ok(Err(RaftError::APIError(ClientWriteError::ChangeMembershipError(e)))) => {
                bail!("membership error: {e}")
            }
            Ok(Err(RaftError::Fatal(e))) => {
                Err(NoQuorumError(format!("raft fatal error: {e}")).into())
            }
            Err(_) => {
                Err(NoQuorumError("write timed out waiting for Raft quorum".to_string()).into())
            }
        }
    }

    /// Leader-only submit used by `/raft/forward` to prevent forwarding loops.
    pub(crate) async fn submit_local(&self, cmd: ClusterCommand) -> Result<ClusterResponse> {
        match tokio::time::timeout(WRITE_TIMEOUT, self.raft.client_write(cmd)).await {
            Ok(Ok(resp)) => Ok(resp.data),
            Ok(Err(RaftError::APIError(ClientWriteError::ForwardToLeader(_)))) => {
                Err(NoQuorumError("target node is no longer leader".to_string()).into())
            }
            Ok(Err(RaftError::APIError(ClientWriteError::ChangeMembershipError(e)))) => {
                bail!("membership error: {e}")
            }
            Ok(Err(RaftError::Fatal(e))) => {
                Err(NoQuorumError(format!("raft fatal error: {e}")).into())
            }
            Err(_) => {
                Err(NoQuorumError("write timed out waiting for Raft quorum".to_string()).into())
            }
        }
    }

    /// Adds a learner and enrolls it in `heads.signed`, forwarding to the leader when needed.
    pub async fn add_member(
        &self,
        node_id: u64,
        meta: HeadNodeMeta,
        added_by: &str,
    ) -> Result<(u64, Vec<u8>)> {
        if self.is_leader() {
            return self.add_member_local(node_id, meta, added_by).await;
        }
        let Some(leader) = self.leader_meta() else {
            return Err(NoQuorumError("no cluster leader elected".to_string()).into());
        };
        let req = AddMemberRequest {
            node_id,
            meta,
            added_by: added_by.to_string(),
        };
        network::forward_add_member(&leader.raft_addr, &req, &self.registry).await
    }

    pub(crate) async fn add_member_local(
        &self,
        node_id: u64,
        meta: HeadNodeMeta,
        added_by: &str,
    ) -> Result<(u64, Vec<u8>)> {
        let pk_raw = hex::decode(&meta.pubkey_hex).context("invalid head pubkey hex")?;
        let pubkey: [u8; 32] = pk_raw
            .try_into()
            .map_err(|_| anyhow::anyhow!("head pubkey must be 32 bytes"))?;

        match tokio::time::timeout(
            MEMBERSHIP_TIMEOUT,
            self.raft.add_learner(node_id, meta.clone(), true),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(RaftError::APIError(ClientWriteError::ForwardToLeader(_)))) => {
                return Err(NoQuorumError("target node is no longer leader".to_string()).into());
            }
            Ok(Err(e)) => return Err(e).context("add Raft learner"),
            Err(_) => {
                return Err(NoQuorumError(
                    "add_learner timed out waiting for Raft quorum/catch-up".to_string(),
                )
                .into());
            }
        }

        let cmd = ClusterCommand::AddHead {
            pubkey,
            endpoint: meta.mgmt_endpoint,
            added_by: added_by.to_string(),
        };
        match self.submit_local(cmd).await? {
            ClusterResponse::SignedList { version, blob } => Ok((version, blob)),
            ClusterResponse::Error(msg) => bail!("AddHead failed: {msg}"),
            other => bail!("unexpected AddHead response: {other:?}"),
        }
    }

    /// Promotes the given set of node IDs to voters after enforcing the odd-size rule (§7.4).
    /// Retains any non-voter learners and demoted voters as learners so warm standbys are not evicted.
    pub async fn promote_voters(&self, voter_ids: BTreeSet<u64>) -> Result<()> {
        validate_cluster_size(voter_ids.len())?;
        match tokio::time::timeout(
            MEMBERSHIP_TIMEOUT,
            self.raft.change_membership(voter_ids, true),
        )
        .await
        {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(RaftError::APIError(ClientWriteError::ForwardToLeader(_)))) => {
                Err(NoQuorumError("must be executed on the cluster leader".to_string()).into())
            }
            Ok(Err(e)) => Err(e).context("change Raft membership"),
            Err(_) => Err(NoQuorumError(
                "change_membership timed out waiting for Raft quorum".to_string(),
            )
            .into()),
        }
    }

    /// Removes a member from Raft membership (enforcing odd voter count if removing a voter)
    /// and removes it from `heads.signed`.
    pub async fn remove_member(
        &self,
        node_id: u64,
        head_id: &str,
        removed_by: &str,
    ) -> Result<(u64, Vec<u8>)> {
        let mem = self.raft.metrics().borrow().membership_config.clone();
        let mut voters: BTreeSet<u64> = mem.membership().voter_ids().collect();
        let is_voter = voters.contains(&node_id);
        let is_learner = mem.membership().learner_ids().any(|id| id == node_id);

        if is_voter {
            voters.remove(&node_id);
            validate_cluster_size(voters.len())?;
            tokio::time::timeout(
                MEMBERSHIP_TIMEOUT,
                self.raft.change_membership(voters, true),
            )
            .await
            .map_err(|_| NoQuorumError("remove_member timed out waiting for quorum".to_string()))?
            .context("demote voter from Raft membership")?;
            tokio::time::timeout(
                MEMBERSHIP_TIMEOUT,
                self.raft.change_membership(
                    ChangeMembers::RemoveNodes(BTreeSet::from([node_id])),
                    false,
                ),
            )
            .await
            .map_err(|_| NoQuorumError("remove_member timed out waiting for quorum".to_string()))?
            .context("remove demoted voter from Raft membership")?;
        } else if is_learner {
            tokio::time::timeout(
                MEMBERSHIP_TIMEOUT,
                self.raft.change_membership(
                    ChangeMembers::RemoveNodes(BTreeSet::from([node_id])),
                    false,
                ),
            )
            .await
            .map_err(|_| NoQuorumError("remove_member timed out waiting for quorum".to_string()))?
            .context("remove learner from Raft membership")?;
        }

        let cmd = ClusterCommand::RemoveHead {
            head_id: head_id.to_string(),
            removed_by: removed_by.to_string(),
        };
        match self.submit(cmd).await? {
            ClusterResponse::SignedList { version, blob } => Ok((version, blob)),
            ClusterResponse::Error(msg) => bail!("RemoveHead failed: {msg}"),
            other => bail!("unexpected RemoveHead response: {other:?}"),
        }
    }

    /// Hands off leadership to another voter without dropping active WIRE sessions.
    pub async fn step_down(&self) -> Result<()> {
        if !self.is_leader() {
            return Ok(());
        }

        let other_voters: Vec<(u64, String)> = {
            let m = self.raft.metrics().borrow().clone();
            let mem = m.membership_config.membership();
            mem.voter_ids()
                .filter(|id| *id != self.cfg.node_id)
                .filter_map(|id| mem.get_node(&id).map(|meta| (id, meta.raft_addr.clone())))
                .collect()
        };
        if other_voters.is_empty() {
            bail!("cannot step down: cluster has no other voters");
        }

        let _guard = StepDownGuard { raft: &self.raft };
        self.raft.runtime_config().heartbeat(false);
        self.raft.runtime_config().elect(false);

        let mut rx = self.raft.metrics();
        let deadline = Instant::now() + STEP_DOWN_TIMEOUT;
        let mut next_elect_at = Instant::now() + Duration::from_millis(700);
        let mut peer_idx = 0usize;

        loop {
            let leader = rx.borrow().current_leader;
            if leader.is_some() && leader != Some(self.cfg.node_id) {
                return Ok(());
            }

            let now = Instant::now();
            if now >= deadline {
                bail!("timed out waiting for another voter to take leadership");
            }
            if now >= next_elect_at {
                let (_, ref addr) = other_voters[peer_idx % other_voters.len()];
                peer_idx += 1;
                let _ = network::trigger_peer_elect(addr, &self.registry).await;
                next_elect_at = now + Duration::from_millis(250);
            }

            let wait_for = next_elect_at
                .min(deadline)
                .saturating_duration_since(Instant::now());
            let _ = tokio::time::timeout(wait_for, rx.changed()).await;
        }
    }
}

fn is_node_caught_up_from_metrics(
    self_id: u64,
    m: &RaftMetrics<u64, HeadNodeMeta>,
    node_id: u64,
) -> bool {
    if node_id == self_id {
        return m.current_leader == Some(self_id);
    }
    let Some(repl) = m.replication.as_ref() else {
        return false;
    };
    if m.membership_config
        .membership()
        .get_node(&node_id)
        .is_none()
    {
        return false;
    }
    let leader_last = m.last_log_index.unwrap_or(0);
    leader_last == 0
        || matches!(
            repl.get(&node_id),
            Some(Some(matched)) if matched.index.saturating_add(8) >= leader_last
        )
}

fn has_caught_up_peer_voter_from_metrics(self_id: u64, m: &RaftMetrics<u64, HeadNodeMeta>) -> bool {
    m.membership_config
        .membership()
        .voter_ids()
        .any(|nid| nid != self_id && is_node_caught_up_from_metrics(self_id, m, nid))
}

fn check_upgrade_quorum_from_metrics(
    self_id: u64,
    m: &RaftMetrics<u64, HeadNodeMeta>,
) -> Result<()> {
    let voters: Vec<u64> = m.membership_config.membership().voter_ids().collect();
    if voters.len() <= 1 {
        return Ok(());
    }
    if !m.state.is_leader() {
        return Err(NoQuorumError(
            "cluster quorum check must execute on the Raft leader".to_string(),
        )
        .into());
    }
    let caught_up_voters = voters
        .iter()
        .filter(|&&nid| is_node_caught_up_from_metrics(self_id, m, nid))
        .count();
    let quorum = voters.len() / 2 + 1;
    if caught_up_voters.saturating_sub(1) < quorum {
        bail!(
            "cluster quorum margin insufficient to upgrade a HEAD ({caught_up_voters}/{} voters caught up; need at least {} so taking one offline preserves quorum of {quorum})",
            voters.len(),
            quorum + 1
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent::{Intent, Site};
    use crate::raft::types::InvalidClusterSizeError;
    use crate::registry::{site_id8, verify_heads, verify_wires, wire_id};
    use rand::TryRng;
    use tempfile::TempDir;

    struct TestNode {
        _dir: TempDir,
        node: Arc<ClusterNode>,
        registry: Arc<Registry>,
        intent: Arc<intent::Store>,
        rf: Arc<rf::RfStore>,
        shutdown_tx: watch::Sender<bool>,
        rpc_task: tokio::task::JoinHandle<Result<()>>,
    }

    async fn free_addr() -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().to_string()
    }

    async fn spawn_test_node(node_id: u64, site_id: &str, bootstrap: bool) -> TestNode {
        let dir = TempDir::new().unwrap();
        let raft_addr = free_addr().await;
        let http_addr = free_addr().await;
        let mgmt_addr = format!("127.0.0.1:{}", 17700 + node_id);
        let mut pubkey = [0u8; 32];
        rand::rngs::SysRng
            .try_fill_bytes(&mut pubkey)
            .expect("OS RNG unavailable");

        let registry = Arc::new(Registry::open(dir.path(), site_id).unwrap());
        let intent = Arc::new(intent::Store::open(&dir.path().join("intent.db")).unwrap());
        let rf = Arc::new(rf::RfStore::open(dir.path()).unwrap());

        let cfg = ClusterConfig {
            node_id,
            site_id: site_id.to_string(),
            state_dir: dir.path().to_path_buf(),
            raft_listen: raft_addr.clone(),
            raft_advertise: raft_addr,
            http_advertise: http_addr,
            mgmt_advertise: mgmt_addr,
            head_pubkey: pubkey,
            bootstrap,
        };

        let node = ClusterNode::open(cfg, registry.clone(), intent.clone(), rf.clone())
            .await
            .unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let rpc_task = tokio::spawn(node.clone().serve_rpc(shutdown_rx));

        TestNode {
            _dir: dir,
            node,
            registry,
            intent,
            rf,
            shutdown_tx,
            rpc_task,
        }
    }

    async fn stop_node(n: TestNode) {
        let _ = n.shutdown_tx.send(true);
        let _ = n.node.shutdown().await;
        let _ = n.rpc_task.await;
    }

    fn sample_intent(site_id: &str, domain: &str) -> Intent {
        Intent {
            site: Site {
                site_id: site_id.to_string(),
                name: "ha-site".to_string(),
                domain: domain.to_string(),
                country: "DE".to_string(),
                mgmt_vlan: 99,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    async fn wait_for_leader(nodes: &[&TestNode], exclude: Option<u64>) -> u64 {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            for tn in nodes {
                if let Some(lid) = tn.node.leader_id() {
                    if exclude != Some(lid)
                        && nodes
                            .iter()
                            .any(|c| c.node.cfg.node_id == lid && c.node.is_leader())
                    {
                        return lid;
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for leader (exclude={exclude:?})"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn wait_for_applied(tn: &TestNode, target_idx: u64) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if tn.node.status().last_applied.unwrap_or(0) >= target_idx {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "node {} did not reach applied index {}",
                tn.node.cfg.node_id,
                target_idx
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    #[test]
    fn cluster_size_validation_enforces_odd_sizes() {
        for ok in [1usize, 3, 5, 7] {
            assert!(validate_cluster_size(ok).is_ok(), "size {ok} must be valid");
        }
        for bad in [0usize, 2, 4, 6, 8, 9] {
            let err = validate_cluster_size(bad).unwrap_err();
            assert!(
                err.downcast_ref::<InvalidClusterSizeError>().is_some(),
                "size {bad} returned {err:?}, want InvalidClusterSizeError"
            );
        }
    }

    fn make_metrics(
        self_id: u64,
        state: ServerState,
        leader_id: Option<u64>,
        voters: &[u64],
        learners: &[u64],
        leader_last: u64,
        matched: &[(u64, u64)],
    ) -> RaftMetrics<u64, HeadNodeMeta> {
        let mut m = RaftMetrics::new_initial(self_id);
        m.state = state;
        m.current_leader = leader_id;
        m.last_log_index = (leader_last > 0).then_some(leader_last);
        let voter_set: BTreeSet<u64> = voters.iter().copied().collect();
        let mut nodes = BTreeMap::new();
        for &id in voters.iter().chain(learners.iter()) {
            nodes.insert(id, HeadNodeMeta::default());
        }
        let mem = openraft::Membership::new(vec![voter_set], nodes);
        m.membership_config = Arc::new(openraft::StoredMembership::new(None, mem));
        if state.is_leader() {
            let mut repl = BTreeMap::new();
            for &(nid, idx) in matched {
                repl.insert(
                    nid,
                    Some(openraft::LogId::new(
                        openraft::CommittedLeaderId::new(1, leader_id.unwrap_or(self_id)),
                        idx,
                    )),
                );
            }
            m.replication = Some(repl);
        }
        m
    }

    #[test]
    fn upgrade_quorum_and_catch_up_helpers() {
        // Single-voter cluster always passes quorum check, even without leader state.
        let single = make_metrics(1, ServerState::Follower, None, &[1], &[], 10, &[]);
        assert!(check_upgrade_quorum_from_metrics(1, &single).is_ok());
        assert!(!is_node_caught_up_from_metrics(1, &single, 1));
        assert!(!has_caught_up_peer_voter_from_metrics(1, &single));

        // 3-node leader with all voters caught up (node 3 right at lag=8 boundary).
        let three_ok = make_metrics(
            1,
            ServerState::Leader,
            Some(1),
            &[1, 2, 3],
            &[4],
            100,
            &[(2, 100), (3, 92), (4, 95)],
        );
        assert!(is_node_caught_up_from_metrics(1, &three_ok, 1));
        assert!(is_node_caught_up_from_metrics(1, &three_ok, 2));
        assert!(is_node_caught_up_from_metrics(1, &three_ok, 3));
        assert!(is_node_caught_up_from_metrics(1, &three_ok, 4));
        assert!(!is_node_caught_up_from_metrics(1, &three_ok, 99));
        assert!(has_caught_up_peer_voter_from_metrics(1, &three_ok));
        assert!(check_upgrade_quorum_from_metrics(1, &three_ok).is_ok());

        // 3-node leader with node 3 lagging by 9 entries -> only 2/3 caught up, must refuse.
        let three_lag = make_metrics(
            1,
            ServerState::Leader,
            Some(1),
            &[1, 2, 3],
            &[],
            100,
            &[(2, 100), (3, 91)],
        );
        assert!(!is_node_caught_up_from_metrics(1, &three_lag, 3));
        assert!(has_caught_up_peer_voter_from_metrics(1, &three_lag));
        let err = check_upgrade_quorum_from_metrics(1, &three_lag).unwrap_err();
        assert!(err.to_string().contains("2/3 voters caught up"));

        // 3-node leader with no caught-up peer voter (only a caught-up learner).
        let no_peer_voter = make_metrics(
            1,
            ServerState::Leader,
            Some(1),
            &[1, 2, 3],
            &[4],
            100,
            &[(2, 50), (3, 50), (4, 100)],
        );
        assert!(!has_caught_up_peer_voter_from_metrics(1, &no_peer_voter));
        assert!(check_upgrade_quorum_from_metrics(1, &no_peer_voter).is_err());

        // Follower on a 3-node cluster must fail check_upgrade_quorum with NoQuorumError.
        let follower = make_metrics(2, ServerState::Follower, Some(1), &[1, 2, 3], &[], 10, &[]);
        let err = check_upgrade_quorum_from_metrics(2, &follower).unwrap_err();
        assert!(err.downcast_ref::<NoQuorumError>().is_some());
        assert!(!is_node_caught_up_from_metrics(2, &follower, 1));
        assert!(!has_caught_up_peer_voter_from_metrics(2, &follower));

        // 5-node cluster: quorum=3, needs 4/5 caught up.
        let five_ok = make_metrics(
            1,
            ServerState::Leader,
            Some(1),
            &[1, 2, 3, 4, 5],
            &[],
            50,
            &[(2, 50), (3, 50), (4, 42), (5, 10)],
        );
        assert!(check_upgrade_quorum_from_metrics(1, &five_ok).is_ok());

        let five_bad = make_metrics(
            1,
            ServerState::Leader,
            Some(1),
            &[1, 2, 3, 4, 5],
            &[],
            50,
            &[(2, 50), (3, 50), (4, 10), (5, 10)],
        );
        let err = check_upgrade_quorum_from_metrics(1, &five_bad).unwrap_err();
        assert!(err.to_string().contains("3/5 voters caught up"));

        // 7-node cluster: quorum=4, needs 5/7 caught up.
        let seven_ok = make_metrics(
            1,
            ServerState::Leader,
            Some(1),
            &[1, 2, 3, 4, 5, 6, 7],
            &[],
            20,
            &[(2, 20), (3, 20), (4, 20), (5, 15)],
        );
        assert!(check_upgrade_quorum_from_metrics(1, &seven_ok).is_ok());
    }

    #[tokio::test]
    async fn three_node_cluster_replication_forwarding_failover_and_quorum() {
        let site_id = "raft-test-site";
        let site8 = site_id8(site_id);

        let n1 = spawn_test_node(1, site_id, true).await;
        let n2 = spawn_test_node(2, site_id, false).await;
        let n3 = spawn_test_node(3, site_id, false).await;

        n1.node.bootstrap_if_needed().await.unwrap();

        let seed_verify = n1.registry.verify_key();
        let seed_dpp = n1.registry.dpp_csign_hex();
        let seed_ft = n1.rf.ft_secret();

        // Add learners 2 and 3.
        n1.node
            .add_member(2, n2.node.cfg.self_meta(), "operator")
            .await
            .unwrap();
        n1.node
            .add_member(3, n3.node.cfg.self_meta(), "operator")
            .await
            .unwrap();

        // Even voter count (2) must be refused.
        let even_err = n1
            .node
            .promote_voters(BTreeSet::from([1, 2]))
            .await
            .unwrap_err();
        assert!(
            even_err.downcast_ref::<InvalidClusterSizeError>().is_some(),
            "expected InvalidClusterSizeError, got {even_err:?}"
        );

        // Promote {1, 2, 3}.
        n1.node
            .promote_voters(BTreeSet::from([1, 2, 3]))
            .await
            .unwrap();

        let applied = n1.node.status().last_applied.unwrap();
        for tn in [&n1, &n2, &n3] {
            wait_for_applied(tn, applied).await;
            assert_eq!(tn.registry.verify_key().to_bytes(), seed_verify.to_bytes());
            assert_eq!(tn.registry.dpp_csign_hex(), seed_dpp);
            assert_eq!(tn.rf.ft_secret(), seed_ft);
            let (_, heads_blob) = tn.registry.heads_signed().unwrap();
            let (entries, _) = verify_heads(&heads_blob, &seed_verify, site8, 0).unwrap();
            assert_eq!(
                entries.len(),
                3,
                "node {} missing heads",
                tn.node.cfg.node_id
            );
        }

        // Submit intent and wire adoption writes to a follower; confirm forwarding + replication.
        let it1 = sample_intent(site_id, "one");
        let gen = n2
            .node
            .submit(ClusterCommand::ProposeIntent {
                intent: it1.clone(),
                author: "alice".to_string(),
                comment: "initial ha intent".to_string(),
            })
            .await
            .unwrap();
        assert!(matches!(gen, ClusterResponse::IntentGen(1)));

        let mut wire_pk = [0u8; 32];
        rand::rngs::SysRng
            .try_fill_bytes(&mut wire_pk)
            .expect("OS RNG unavailable");
        let wid = hex::encode(wire_id(&wire_pk));
        assert!(matches!(
            n3.node
                .submit(ClusterCommand::ReportPendingWire {
                    pubkey: wire_pk,
                    reported_by: "neighbor".to_string(),
                    observed_port: "lan2".to_string(),
                })
                .await
                .unwrap(),
            ClusterResponse::Ok
        ));
        let approved = n2
            .node
            .submit(ClusterCommand::ApproveWire {
                wire_id: wid.clone(),
                approved_by: "bob".to_string(),
            })
            .await
            .unwrap();
        assert!(matches!(
            approved,
            ClusterResponse::SignedList { version: 1, .. }
        ));

        let applied = n1.node.status().last_applied.unwrap();
        for tn in [&n1, &n2, &n3] {
            wait_for_applied(tn, applied).await;
            let (cur, g) = tn.intent.current().unwrap();
            assert_eq!(g, 1);
            assert_eq!(cur.site.domain, "one");
            assert!(tn.registry.is_approved(&wire_pk).unwrap());
            let (_, wblob) = tn.registry.wires_signed().unwrap();
            let (wires, ver) = verify_wires(&wblob, &seed_verify, site8, 0).unwrap();
            assert_eq!(ver, 1);
            assert_eq!(wires.len(), 1);
            assert_eq!(wires[0].pub_key, wire_pk);
        }

        // Verify local step-down hands leadership cleanly to another voter.
        let initial_leader = wait_for_leader(&[&n1, &n2, &n3], None).await;
        assert_eq!(initial_leader, 1);
        n1.node.step_down().await.unwrap();
        let next_leader = wait_for_leader(&[&n1, &n2, &n3], Some(initial_leader)).await;
        assert_ne!(next_leader, initial_leader);

        let it2 = sample_intent(site_id, "two");
        let gen2 = n1
            .node
            .submit(ClusterCommand::ProposeIntent {
                intent: it2,
                author: "carol".to_string(),
                comment: "after step_down".to_string(),
            })
            .await
            .unwrap();
        assert!(matches!(gen2, ClusterResponse::IntentGen(2)));

        // Shut down the current leader; remaining 2 nodes must elect a new leader and commit.
        let (leader_node, survivors): (TestNode, Vec<TestNode>) = match next_leader {
            1 => (n1, vec![n2, n3]),
            2 => (n2, vec![n1, n3]),
            _ => (n3, vec![n1, n2]),
        };
        stop_node(leader_node).await;

        let refs: Vec<&TestNode> = survivors.iter().collect();
        let failover_leader = wait_for_leader(&refs, Some(next_leader)).await;
        assert_ne!(failover_leader, next_leader);

        let it3 = sample_intent(site_id, "three");
        let gen3 = survivors[0]
            .node
            .submit(ClusterCommand::ProposeIntent {
                intent: it3,
                author: "dave".to_string(),
                comment: "after leader crash".to_string(),
            })
            .await
            .unwrap();
        assert!(matches!(gen3, ClusterResponse::IntentGen(3)));

        let applied = survivors
            .iter()
            .map(|tn| tn.node.status().last_applied.unwrap_or(0))
            .max()
            .unwrap();
        for tn in &survivors {
            wait_for_applied(tn, applied).await;
            let (cur, g) = tn.intent.current().unwrap();
            assert_eq!(g, 3);
            assert_eq!(cur.site.domain, "three");
        }

        // Shut down a 2nd node (1 of 3 left): writes must fail with NoQuorumError.
        let mut iter = survivors.into_iter();
        let s1 = iter.next().unwrap();
        let s2 = iter.next().unwrap();
        stop_node(s2).await;

        let no_quorum_err = s1
            .node
            .submit(ClusterCommand::ProposeIntent {
                intent: sample_intent(site_id, "four"),
                author: "eve".to_string(),
                comment: "should fail without quorum".to_string(),
            })
            .await
            .unwrap_err();
        assert!(
            no_quorum_err.downcast_ref::<NoQuorumError>().is_some(),
            "expected NoQuorumError, got {no_quorum_err:?}"
        );

        stop_node(s1).await;
    }

    fn signed_request(
        client: &reqwest::Client,
        addr: &str,
        path: &str,
        seed: [u8; 32],
        ts: u64,
        body: Vec<u8>,
    ) -> reqwest::RequestBuilder {
        let (ts_hdr, pub_hex, sig_hex) = network::sign_raft_headers(seed, ts, path, &body);
        client
            .post(format!("http://{addr}{path}"))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(network::HEADER_RAFT_TS, ts_hdr)
            .header(network::HEADER_RAFT_PUB, pub_hex)
            .header(network::HEADER_RAFT_SIG, sig_hex)
            .body(body)
    }

    fn unix_now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    #[tokio::test]
    async fn raft_rpc_requires_valid_signature_timestamp_and_guards_init_keys() {
        let site_id = "raft-auth-test";
        let leader = spawn_test_node(1, site_id, true).await;
        let joiner = spawn_test_node(2, site_id, false).await;
        leader.node.bootstrap_if_needed().await.unwrap();
        assert!(leader.node.is_keys_initialized());
        assert!(!joiner.node.is_keys_initialized());

        let client = reqwest::Client::new();
        let leader_addr = leader.node.cfg.raft_advertise.clone();
        let joiner_addr = joiner.node.cfg.raft_advertise.clone();
        let leader_seed = leader.registry.signing_key_seed();
        let mut wrong_seed = [0u8; 32];
        rand::rngs::SysRng
            .try_fill_bytes(&mut wrong_seed)
            .expect("OS RNG unavailable");

        let all_endpoints = [
            "/raft/vote",
            "/raft/append",
            "/raft/snapshot",
            "/raft/forward",
            "/raft/add-member",
            "/raft/elect",
        ];

        // 1. Unauthenticated requests to all 6 Raft endpoints return 401 Unauthorized.
        for path in all_endpoints {
            let resp = client
                .post(format!("http://{leader_addr}{path}"))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body("{}")
                .send()
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "unauthenticated {path} must return 401"
            );
        }

        // 2. Wrong-key signature returns 401 on an initialized node.
        let elect_resp = signed_request(
            &client,
            &leader_addr,
            "/raft/elect",
            wrong_seed,
            unix_now(),
            Vec::new(),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(elect_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

        // 3. Expired timestamps (>60s past and >60s future) return 401.
        let now = unix_now();
        for bad_ts in [now.saturating_sub(61), now + 61] {
            let resp = signed_request(
                &client,
                &leader_addr,
                "/raft/elect",
                leader_seed,
                bad_ts,
                Vec::new(),
            )
            .send()
            .await
            .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "ts={bad_ts} (now={now}) must return 401"
            );
        }

        // 4. Uninitialized joiner rejects /raft/forward, /raft/add-member, /raft/elect, /raft/vote
        // even with a valid Ed25519 signature.
        for path in [
            "/raft/forward",
            "/raft/add-member",
            "/raft/elect",
            "/raft/vote",
        ] {
            let resp = signed_request(
                &client,
                &joiner_addr,
                path,
                leader_seed,
                now,
                b"{}".to_vec(),
            )
            .send()
            .await
            .unwrap();
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::UNAUTHORIZED,
                "uninitialized joiner must reject {path} with 401"
            );
        }

        // 5. InitClusterKeys over /raft/forward is rejected unconditionally with 403 Forbidden.
        let init_cmd = ClusterCommand::InitClusterKeys {
            signing_key_seed: wrong_seed,
            dpp_csign_pkcs8_hex: leader.registry.dpp_csign_pkcs8_hex(),
            ft_key: [7u8; 32],
            initial_state: None,
        };
        let init_body = serde_json::to_vec(&init_cmd).unwrap();
        let fwd_resp = signed_request(
            &client,
            &leader_addr,
            "/raft/forward",
            leader_seed,
            now,
            init_body,
        )
        .send()
        .await
        .unwrap();
        assert_eq!(fwd_resp.status(), reqwest::StatusCode::FORBIDDEN);

        // 6. Duplicate InitClusterKeys submitted locally is rejected by state machine.
        let dup_resp = leader.node.submit(init_cmd).await.unwrap();
        match dup_resp {
            ClusterResponse::Error(msg) => assert!(
                msg.contains("already initialized"),
                "unexpected duplicate InitClusterKeys error: {msg}"
            ),
            other => panic!("expected Error for duplicate InitClusterKeys, got {other:?}"),
        }

        // Verify leader's original signing key was NOT overwritten.
        assert_eq!(leader.registry.signing_key_seed(), leader_seed);

        stop_node(joiner).await;
        stop_node(leader).await;
    }
}
