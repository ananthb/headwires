//! HTTP transport for inter-HEAD Raft RPCs and follower write forwarding (§7.4).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use openraft::error::{
    InstallSnapshotError, NetworkError, RPCError, RaftError, RemoteError, Unreachable,
};
use openraft::network::{RPCOption, RaftNetwork, RaftNetworkFactory};
use openraft::raft::{
    AppendEntriesRequest, AppendEntriesResponse, InstallSnapshotRequest, InstallSnapshotResponse,
    VoteRequest, VoteResponse,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::node::ClusterNode;
use super::types::{ClusterCommand, ClusterResponse, HeadNodeMeta, NoQuorumError, TypeConfig};

const RPC_TIMEOUT: Duration = Duration::from_secs(5);
const FORWARD_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
struct RpcStatusError(String);

impl fmt::Display for RpcStatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RpcStatusError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum ForwardResult {
    Ok(ClusterResponse),
    NoQuorum(String),
    Error(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AddMemberRequest {
    pub node_id: u64,
    pub meta: HeadNodeMeta,
    pub added_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum AddMemberResult {
    Ok { version: u64, blob: Vec<u8> },
    NoQuorum(String),
    Error(String),
}

/// `RaftNetworkFactory` creating HTTP/JSON clients targeting peer Raft listeners.
#[derive(Clone)]
pub struct RaftHttpNetwork {
    client: reqwest::Client,
}

impl Default for RaftHttpNetwork {
    fn default() -> Self {
        Self::new()
    }
}

impl RaftHttpNetwork {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(RPC_TIMEOUT)
            .build()
            .expect("build raft reqwest client");
        Self { client }
    }
}

impl RaftNetworkFactory<TypeConfig> for RaftHttpNetwork {
    type Network = RaftHttpConnection;

    async fn new_client(&mut self, target: u64, node: &HeadNodeMeta) -> Self::Network {
        RaftHttpConnection {
            client: self.client.clone(),
            target,
            target_addr: node.raft_addr.clone(),
        }
    }
}

/// Per-peer HTTP client implementing `openraft::RaftNetwork`.
pub struct RaftHttpConnection {
    client: reqwest::Client,
    target: u64,
    target_addr: String,
}

impl RaftHttpConnection {
    #[allow(clippy::result_large_err)]
    async fn post_rpc<Req, Resp, E>(
        &self,
        path: &str,
        rpc: &Req,
    ) -> std::result::Result<Resp, RPCError<u64, HeadNodeMeta, RaftError<u64, E>>>
    where
        Req: Serialize,
        Resp: DeserializeOwned,
        E: std::error::Error + DeserializeOwned,
    {
        let url = format!("http://{}/raft/{path}", self.target_addr);
        let resp = self
            .client
            .post(&url)
            .json(rpc)
            .send()
            .await
            .map_err(|e| RPCError::Unreachable(Unreachable::new(&e)))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            let err = RpcStatusError(format!("POST {url} returned HTTP {status}: {body}"));
            return Err(RPCError::Network(NetworkError::new(&err)));
        }

        let result: std::result::Result<Resp, RaftError<u64, E>> = resp
            .json()
            .await
            .map_err(|e| RPCError::Network(NetworkError::new(&e)))?;
        result.map_err(|e| RPCError::RemoteError(RemoteError::new(self.target, e)))
    }
}

impl RaftNetwork<TypeConfig> for RaftHttpConnection {
    async fn append_entries(
        &mut self,
        rpc: AppendEntriesRequest<TypeConfig>,
        _option: RPCOption,
    ) -> std::result::Result<AppendEntriesResponse<u64>, RPCError<u64, HeadNodeMeta, RaftError<u64>>>
    {
        self.post_rpc("append", &rpc).await
    }

    async fn install_snapshot(
        &mut self,
        rpc: InstallSnapshotRequest<TypeConfig>,
        _option: RPCOption,
    ) -> std::result::Result<
        InstallSnapshotResponse<u64>,
        RPCError<u64, HeadNodeMeta, RaftError<u64, InstallSnapshotError>>,
    > {
        self.post_rpc("snapshot", &rpc).await
    }

    async fn vote(
        &mut self,
        rpc: VoteRequest<u64>,
        _option: RPCOption,
    ) -> std::result::Result<VoteResponse<u64>, RPCError<u64, HeadNodeMeta, RaftError<u64>>> {
        self.post_rpc("vote", &rpc).await
    }
}

/// Forwards a write command to the current leader's `/raft/forward` endpoint.
pub async fn forward_write(
    leader_raft_addr: &str,
    cmd: &ClusterCommand,
) -> Result<ClusterResponse> {
    let client = reqwest::Client::builder()
        .timeout(FORWARD_TIMEOUT)
        .build()
        .expect("build raft forward client");
    let url = format!("http://{leader_raft_addr}/raft/forward");
    let resp =
        client.post(&url).json(cmd).send().await.map_err(|e| {
            NoQuorumError(format!("forward to leader {leader_raft_addr} failed: {e}"))
        })?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(NoQuorumError(format!(
            "forward to leader {leader_raft_addr} returned HTTP {status}: {body}"
        ))
        .into());
    }

    let result: ForwardResult = resp.json().await.map_err(|e| {
        NoQuorumError(format!(
            "decode forward response from {leader_raft_addr}: {e}"
        ))
    })?;
    match result {
        ForwardResult::Ok(r) => Ok(r),
        ForwardResult::NoQuorum(msg) => Err(NoQuorumError(msg).into()),
        ForwardResult::Error(msg) => anyhow::bail!(msg),
    }
}

pub(crate) async fn forward_add_member(
    leader_raft_addr: &str,
    req: &AddMemberRequest,
) -> Result<(u64, Vec<u8>)> {
    let client = reqwest::Client::builder()
        .timeout(FORWARD_TIMEOUT)
        .build()
        .expect("build raft forward client");
    let url = format!("http://{leader_raft_addr}/raft/add-member");
    let resp = client.post(&url).json(req).send().await.map_err(|e| {
        NoQuorumError(format!(
            "forward add-member to {leader_raft_addr} failed: {e}"
        ))
    })?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(NoQuorumError(format!(
            "forward add-member to {leader_raft_addr} returned HTTP {status}: {body}"
        ))
        .into());
    }

    let result: AddMemberResult = resp
        .json()
        .await
        .map_err(|e| NoQuorumError(format!("decode add-member response: {e}")))?;
    match result {
        AddMemberResult::Ok { version, blob } => Ok((version, blob)),
        AddMemberResult::NoQuorum(msg) => Err(NoQuorumError(msg).into()),
        AddMemberResult::Error(msg) => anyhow::bail!(msg),
    }
}

pub(crate) async fn trigger_peer_elect(peer_raft_addr: &str) -> Result<()> {
    let client = reqwest::Client::builder()
        .timeout(RPC_TIMEOUT)
        .build()
        .expect("build raft elect client");
    let url = format!("http://{peer_raft_addr}/raft/elect");
    let resp = client.post(&url).send().await?;
    if !resp.status().is_success() {
        anyhow::bail!("POST {url} returned HTTP {}", resp.status());
    }
    Ok(())
}

/// Builds the axum router serving inter-HEAD Raft RPCs and write forwarding.
pub fn raft_router(node: Arc<ClusterNode>) -> Router {
    Router::new()
        .route("/raft/vote", post(handle_vote))
        .route("/raft/append", post(handle_append))
        .route("/raft/snapshot", post(handle_snapshot))
        .route("/raft/forward", post(handle_forward))
        .route("/raft/add-member", post(handle_add_member))
        .route("/raft/elect", post(handle_elect))
        .with_state(node)
}

async fn handle_vote(
    State(node): State<Arc<ClusterNode>>,
    Json(req): Json<VoteRequest<u64>>,
) -> Json<std::result::Result<VoteResponse<u64>, RaftError<u64>>> {
    Json(node.raft().vote(req).await)
}

async fn handle_append(
    State(node): State<Arc<ClusterNode>>,
    Json(req): Json<AppendEntriesRequest<TypeConfig>>,
) -> Json<std::result::Result<AppendEntriesResponse<u64>, RaftError<u64>>> {
    Json(node.raft().append_entries(req).await)
}

async fn handle_snapshot(
    State(node): State<Arc<ClusterNode>>,
    Json(req): Json<InstallSnapshotRequest<TypeConfig>>,
) -> Json<std::result::Result<InstallSnapshotResponse<u64>, RaftError<u64, InstallSnapshotError>>> {
    Json(node.raft().install_snapshot(req).await)
}

async fn handle_forward(
    State(node): State<Arc<ClusterNode>>,
    Json(cmd): Json<ClusterCommand>,
) -> Json<ForwardResult> {
    match node.submit_local(cmd).await {
        Ok(resp) => Json(ForwardResult::Ok(resp)),
        Err(e) => {
            if e.downcast_ref::<NoQuorumError>().is_some() {
                Json(ForwardResult::NoQuorum(e.to_string()))
            } else {
                Json(ForwardResult::Error(e.to_string()))
            }
        }
    }
}

async fn handle_add_member(
    State(node): State<Arc<ClusterNode>>,
    Json(req): Json<AddMemberRequest>,
) -> Json<AddMemberResult> {
    match node
        .add_member_local(req.node_id, req.meta, &req.added_by)
        .await
    {
        Ok((version, blob)) => Json(AddMemberResult::Ok { version, blob }),
        Err(e) => {
            if e.downcast_ref::<NoQuorumError>().is_some() {
                Json(AddMemberResult::NoQuorum(e.to_string()))
            } else {
                Json(AddMemberResult::Error(e.to_string()))
            }
        }
    }
}

async fn handle_elect(
    State(node): State<Arc<ClusterNode>>,
) -> Json<std::result::Result<(), String>> {
    match node.raft().trigger().elect().await {
        Ok(()) => Json(Ok(())),
        Err(e) => Json(Err(e.to_string())),
    }
}
