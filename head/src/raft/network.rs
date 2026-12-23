//! HTTP transport for inter-HEAD Raft RPCs and follower write forwarding (§7.4).

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use axum::body::{to_bytes, Body};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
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
use crate::registry::Registry;

const RPC_TIMEOUT: Duration = Duration::from_secs(5);
const FORWARD_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RAFT_CLOCK_SKEW_SECS: u64 = 60;
const MAX_RAFT_BODY_BYTES: usize = 16 * 1024 * 1024;

pub const HEADER_RAFT_TS: &str = "x-headwires-raft-ts";
pub const HEADER_RAFT_PUB: &str = "x-headwires-raft-pub";
pub const HEADER_RAFT_SIG: &str = "x-headwires-raft-sig";

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Signs `format!("{ts}:{path}:") || body` with the local registry's Ed25519 signing key.
pub(crate) fn sign_raft_headers(
    signing_key_seed: [u8; 32],
    ts: u64,
    path: &str,
    body: &[u8],
) -> (String, String, String) {
    let signing_key = SigningKey::from_bytes(&signing_key_seed);
    let pub_hex = hex::encode(signing_key.verifying_key().to_bytes());
    let mut msg = format!("{ts}:{path}:").into_bytes();
    msg.extend_from_slice(body);
    let sig = signing_key.sign(&msg);
    (ts.to_string(), pub_hex, hex::encode(sig.to_bytes()))
}

fn attach_raft_auth(
    builder: reqwest::RequestBuilder,
    registry: &Registry,
    path: &str,
    body: &[u8],
) -> reqwest::RequestBuilder {
    let (ts, pub_hex, sig_hex) =
        sign_raft_headers(registry.signing_key_seed(), current_unix_secs(), path, body);
    builder
        .header(HEADER_RAFT_TS, ts)
        .header(HEADER_RAFT_PUB, pub_hex)
        .header(HEADER_RAFT_SIG, sig_hex)
}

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
    registry: Arc<Registry>,
}

impl RaftHttpNetwork {
    pub fn new(registry: Arc<Registry>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(RPC_TIMEOUT)
            .build()
            .expect("build raft reqwest client");
        Self { client, registry }
    }
}

impl RaftNetworkFactory<TypeConfig> for RaftHttpNetwork {
    type Network = RaftHttpConnection;

    async fn new_client(&mut self, target: u64, node: &HeadNodeMeta) -> Self::Network {
        RaftHttpConnection {
            client: self.client.clone(),
            registry: Arc::clone(&self.registry),
            target,
            target_addr: node.raft_addr.clone(),
        }
    }
}

/// Per-peer HTTP client implementing `openraft::RaftNetwork`.
pub struct RaftHttpConnection {
    client: reqwest::Client,
    registry: Arc<Registry>,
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
        let full_path = format!("/raft/{path}");
        let url = format!("http://{}{full_path}", self.target_addr);
        let body = serde_json::to_vec(rpc).map_err(|e| RPCError::Network(NetworkError::new(&e)))?;
        let req = attach_raft_auth(
            self.client
                .post(&url)
                .header(header::CONTENT_TYPE, "application/json"),
            &self.registry,
            &full_path,
            &body,
        )
        .body(body);
        let resp = req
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
    registry: &Registry,
) -> Result<ClusterResponse> {
    let client = reqwest::Client::builder()
        .timeout(FORWARD_TIMEOUT)
        .build()
        .expect("build raft forward client");
    let full_path = "/raft/forward";
    let url = format!("http://{leader_raft_addr}{full_path}");
    let body = serde_json::to_vec(cmd)
        .map_err(|e| NoQuorumError(format!("encode forward command: {e}")))?;
    let resp = attach_raft_auth(
        client
            .post(&url)
            .header(header::CONTENT_TYPE, "application/json"),
        registry,
        full_path,
        &body,
    )
    .body(body)
    .send()
    .await
    .map_err(|e| NoQuorumError(format!("forward to leader {leader_raft_addr} failed: {e}")))?;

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
    registry: &Registry,
) -> Result<(u64, Vec<u8>)> {
    let client = reqwest::Client::builder()
        .timeout(FORWARD_TIMEOUT)
        .build()
        .expect("build raft forward client");
    let full_path = "/raft/add-member";
    let url = format!("http://{leader_raft_addr}{full_path}");
    let body = serde_json::to_vec(req)
        .map_err(|e| NoQuorumError(format!("encode add-member request: {e}")))?;
    let resp = attach_raft_auth(
        client
            .post(&url)
            .header(header::CONTENT_TYPE, "application/json"),
        registry,
        full_path,
        &body,
    )
    .body(body)
    .send()
    .await
    .map_err(|e| {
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

pub(crate) async fn trigger_peer_elect(peer_raft_addr: &str, registry: &Registry) -> Result<()> {
    let client = reqwest::Client::builder()
        .timeout(RPC_TIMEOUT)
        .build()
        .expect("build raft elect client");
    let full_path = "/raft/elect";
    let url = format!("http://{peer_raft_addr}{full_path}");
    let resp = attach_raft_auth(client.post(&url), registry, full_path, &[])
        .send()
        .await?;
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
        .layer(DefaultBodyLimit::max(MAX_RAFT_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            node.clone(),
            verify_raft_request,
        ))
        .with_state(node)
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn unauthorized(msg: &'static str) -> Response {
    (StatusCode::UNAUTHORIZED, msg).into_response()
}

async fn verify_raft_request(
    State(node): State<Arc<ClusterNode>>,
    req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    let headers = req.headers();

    let Some(ts_str) = header_str(headers, HEADER_RAFT_TS).map(str::to_string) else {
        return unauthorized("missing raft timestamp header");
    };
    let Some(pub_hex) = header_str(headers, HEADER_RAFT_PUB) else {
        return unauthorized("missing raft pubkey header");
    };
    let Some(sig_hex) = header_str(headers, HEADER_RAFT_SIG) else {
        return unauthorized("missing raft signature header");
    };

    if ts_str.is_empty() || !ts_str.bytes().all(|b| b.is_ascii_digit()) {
        return unauthorized("invalid raft timestamp");
    }
    let Ok(ts) = ts_str.parse::<u64>() else {
        return unauthorized("invalid raft timestamp");
    };
    if current_unix_secs().abs_diff(ts) > MAX_RAFT_CLOCK_SKEW_SECS {
        return unauthorized("expired raft timestamp");
    }

    if pub_hex.len() != 64 || sig_hex.len() != 128 {
        return unauthorized("invalid raft auth header length");
    }
    let Ok(pub_raw) = hex::decode(pub_hex) else {
        return unauthorized("invalid raft pubkey hex");
    };
    let Ok(pub_bytes): std::result::Result<[u8; 32], _> = pub_raw.try_into() else {
        return unauthorized("invalid raft pubkey length");
    };
    let Ok(verify_key) = VerifyingKey::from_bytes(&pub_bytes) else {
        return unauthorized("invalid raft ed25519 pubkey");
    };

    let Ok(sig_raw) = hex::decode(sig_hex) else {
        return unauthorized("invalid raft signature hex");
    };
    let Ok(sig_bytes): std::result::Result<[u8; 64], _> = sig_raw.try_into() else {
        return unauthorized("invalid raft signature length");
    };
    let sig = Signature::from_bytes(&sig_bytes);

    if node.is_keys_initialized() {
        if pub_bytes != node.registry().verify_key().to_bytes() {
            return unauthorized("raft pubkey does not match cluster key");
        }
    } else if !matches!(path.as_str(), "/raft/append" | "/raft/snapshot") {
        return unauthorized("uninitialized node rejects non-replication raft RPC");
    }

    let (parts, body) = req.into_parts();
    let body_bytes = match to_bytes(body, MAX_RAFT_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "raft request body too large").into_response()
        }
    };

    let mut msg = format!("{ts_str}:{path}:").into_bytes();
    msg.extend_from_slice(&body_bytes);
    if verify_key.verify_strict(&msg, &sig).is_err() {
        return unauthorized("invalid raft signature");
    }

    let req = Request::from_parts(parts, Body::from(body_bytes));
    next.run(req).await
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
) -> (StatusCode, Json<ForwardResult>) {
    if matches!(cmd, ClusterCommand::InitClusterKeys { .. }) {
        return (
            StatusCode::FORBIDDEN,
            Json(ForwardResult::Error(
                "InitClusterKeys is forbidden on /raft/forward".to_string(),
            )),
        );
    }
    let res = match node.submit_local(cmd).await {
        Ok(resp) => ForwardResult::Ok(resp),
        Err(e) => {
            if e.downcast_ref::<NoQuorumError>().is_some() {
                ForwardResult::NoQuorum(e.to_string())
            } else {
                ForwardResult::Error(e.to_string())
            }
        }
    };
    (StatusCode::OK, Json(res))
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
