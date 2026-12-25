//! Local HTTP API and minimal embedded UI for zero-SSH first-boot setup,
//! offline Wi-Fi STA joining, captive-portal toggling, Tailscale management,
//! and cellular uplink configuration (design §5.13, §5.14, §7.3).

use std::sync::Arc;

use anyhow::{Context, Result};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing::info;

use crate::controller::{
    CellularUpdate, Controller, InitialSetupRequest, IntentAlreadyInitializedError,
    NoConnectedWireError, TailscaleUpdate, UpgradeAlreadyRunningError, UpsertNetworkRequest,
    WifiStaUpdate,
};
use crate::intent::NoGenerationsError;
use crate::upgrade::UpgradeRequest;

const INDEX_HTML: &str = include_str!("index.html");
const STYLE_CSS: &str = include_str!("style.css");
const APP_JS: &str = include_str!("app.js");

fn default_true() -> bool {
    true
}

struct ApiError(StatusCode, String);

impl ApiError {
    fn from_anyhow(err: anyhow::Error, default_status: StatusCode) -> Self {
        let status = if err
            .chain()
            .any(|e| e.is::<NoConnectedWireError>() || e.is::<crate::raft::NoQuorumError>())
        {
            StatusCode::SERVICE_UNAVAILABLE
        } else if err
            .chain()
            .any(|e| e.is::<crate::raft::InvalidClusterSizeError>())
        {
            StatusCode::BAD_REQUEST
        } else if err.chain().any(|e| {
            e.is::<NoGenerationsError>()
                || e.is::<IntentAlreadyInitializedError>()
                || e.is::<UpgradeAlreadyRunningError>()
        }) {
            StatusCode::CONFLICT
        } else {
            default_status
        };
        Self(status, format!("{err:#}"))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

#[derive(Debug, Deserialize)]
struct ScanQuery {
    wire: Option<String>,
    device: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TailscaleQuery {
    wire: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SetupRequest {
    wire_id: Option<String>,
    site_name: Option<String>,
    router_name: Option<String>,
    country: Option<String>,
    domain: Option<String>,
    mgmt_vlan: Option<i32>,
    lan_cidr: Option<String>,
    wan_port: Option<String>,
    ap_ssid: String,
    ap_passphrase: String,
    ap_security: Option<String>,
    cellular_device: Option<String>,
    cellular_apn: Option<String>,
    cellular_mtu: Option<u16>,
    cellular_metric: Option<u32>,
    #[serde(default)]
    tailscale_enabled: bool,
    tailscale_auth_key: Option<String>,
    #[serde(default)]
    tailscale_exit_node: bool,
    tailscale_accept_routes: Option<bool>,
    #[serde(default)]
    tailscale_ssh: bool,
    tailscale_domain: Option<String>,
}

#[derive(Debug, Deserialize)]
struct JoinRequest {
    wire_id: Option<String>,
    name: Option<String>,
    device: String,
    ssid: String,
    bssid: Option<String>,
    security: String,
    passphrase: Option<String>,
    #[serde(default)]
    untrusted: bool,
    #[serde(default)]
    captive_portal: bool,
}

#[derive(Debug, Deserialize)]
struct CaptivePortalRequest {
    wire_id: Option<String>,
    name: Option<String>,
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct TailscaleUpdateRequest {
    enabled: bool,
    auth_key: Option<String>,
    #[serde(default)]
    clear_auth_key: bool,
    #[serde(default)]
    advertise_exit_node: bool,
    #[serde(default = "default_true")]
    accept_routes: bool,
    #[serde(default)]
    ssh: bool,
    tailnet_domain: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CellularUpdateRequest {
    wire_id: Option<String>,
    enabled: bool,
    name: Option<String>,
    device: Option<String>,
    apn: Option<String>,
    mtu: Option<u16>,
    metric: Option<u32>,
}

const MAX_HTTP_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Deserialize)]
struct WirePendingRequest {
    pubkey: String,
    reported_by: Option<String>,
    observed_port: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireActionRequest {
    wire_id: String,
    by: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ArmPortRequest {
    wire_id: String,
    port: String,
    duration_s: Option<i32>,
}

#[derive(Debug, Deserialize)]
struct MeshingRequest {
    enabled: bool,
    wire_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RfReplanRequest {
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Default, Deserialize)]
struct TelemetryQuery {
    #[serde(default)]
    collect: bool,
}

#[derive(Debug, Default, Deserialize)]
struct AlertsQuery {
    #[serde(default)]
    all: bool,
    limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct AckAlertRequest {
    id: Option<i64>,
    #[serde(default)]
    all: bool,
}

#[derive(Debug, Default, Deserialize)]
struct UpgradesQuery {
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct AbortUpgradeRequest {
    run_id: String,
}

#[derive(Debug, Deserialize)]
struct ClusterAddMemberRequest {
    node_id: u64,
    pubkey: String,
    mgmt_endpoint: String,
    raft_addr: String,
    http_addr: String,
    by: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ClusterPromoteVotersRequest {
    voter_ids: Vec<u64>,
}

#[derive(Debug, Deserialize)]
struct ClusterRemoveMemberRequest {
    node_id: u64,
    head_id: String,
    by: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct IntentHistoryQuery {
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct IntentRollbackRequest {
    generation: i64,
    #[serde(default)]
    by: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpsertNetworkHttpRequest {
    original_name: Option<String>,
    name: String,
    security: String,
    passphrase: Option<String>,
    radius_server: Option<String>,
    radius_port: Option<u16>,
    radius_secret: Option<String>,
    txpower: Option<String>,
    txpower_dbm: Option<u8>,
    vlan: Option<i32>,
    kind: Option<String>,
    internet: Option<bool>,
    mdns_reflect: Option<bool>,
    allow_from_main: Option<bool>,
    bands: Option<Vec<String>>,
    isolate: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct DeleteNetworkHttpRequest {
    name: String,
}

#[derive(Debug, Deserialize)]
struct AssignNetworkPortHttpRequest {
    wire_id: String,
    port: String,
    network: Option<String>,
}

/// Builds the axum [`Router`] for the local HEAD HTTP UI/API.
pub fn router(ctrl: Arc<Controller>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/style.css", get(style_css))
        .route("/app.js", get(app_js))
        .route("/api/status", get(status))
        .route("/api/setup", post(setup))
        .route("/api/networks", get(networks_list).post(networks_upsert))
        .route("/api/networks/delete", post(networks_delete))
        .route("/api/networks/ports", post(networks_assign_port))
        .route("/api/intent/history", get(intent_history))
        .route("/api/intent/rollback", post(intent_rollback))
        .route("/api/wifi/scan", get(wifi_scan))
        .route("/api/wifi/join", post(wifi_join))
        .route("/api/wifi/captive-portal", post(wifi_captive_portal))
        .route(
            "/api/tailscale",
            get(tailscale_status).post(tailscale_update),
        )
        .route("/api/uplinks/cellular", post(cellular_update))
        .route("/api/fabric", get(fabric_status))
        .route("/api/backhaul", get(backhaul_status))
        .route("/api/wires/pending", post(wire_pending))
        .route("/api/wires/approve", post(wire_approve))
        .route("/api/wires/revoke", post(wire_revoke))
        .route("/api/fabric/arm-port", post(fabric_arm_port))
        .route("/api/fabric/meshing", post(fabric_meshing))
        .route("/api/rf", get(rf_status))
        .route("/api/rf/replan", post(rf_replan))
        .route("/api/telemetry", get(telemetry_status))
        .route("/metrics", get(prometheus_metrics))
        .route("/api/alerts", get(alerts_list))
        .route("/api/alerts/ack", post(alerts_ack))
        .route("/api/upgrades", get(upgrades_list))
        .route("/api/upgrades/{run_id}", get(upgrades_get))
        .route("/api/upgrades/start", post(upgrades_start))
        .route("/api/upgrades/abort", post(upgrades_abort))
        .route("/api/cluster", get(cluster_status))
        .route("/api/cluster/add-member", post(cluster_add_member))
        .route("/api/cluster/promote-voters", post(cluster_promote_voters))
        .route("/api/cluster/remove-member", post(cluster_remove_member))
        .route("/api/cluster/step-down", post(cluster_step_down))
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .layer(middleware::from_fn(add_security_headers))
        .with_state(ctrl)
}

async fn add_security_headers(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'self'"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Listens on `listen_addr` and serves the local HTTP UI/API until `shutdown`
/// signals `true` (or its sender drops).
pub async fn serve(
    ctrl: Arc<Controller>,
    listen_addr: &str,
    mut shutdown: watch::Receiver<bool>,
) -> Result<()> {
    let bind_addr = if listen_addr.starts_with(':') {
        format!("0.0.0.0{listen_addr}")
    } else {
        listen_addr.to_string()
    };

    let listener = TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("bind http listener {bind_addr}"))?;
    let local_addr = listener.local_addr()?;
    info!(addr = %local_addr, "local HTTP UI/API listening");

    axum::serve(listener, router(ctrl))
        .with_graceful_shutdown(async move {
            loop {
                if *shutdown.borrow() {
                    break;
                }
                if shutdown.changed().await.is_err() {
                    break;
                }
            }
        })
        .await
        .context("http server error")
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn style_css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLE_CSS,
    )
}

async fn app_js() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        APP_JS,
    )
}

async fn status(State(ctrl): State<Arc<Controller>>) -> Result<impl IntoResponse, ApiError> {
    let snap = ctrl
        .status_snapshot()
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(snap))
}

async fn networks_list(State(ctrl): State<Arc<Controller>>) -> Result<impl IntoResponse, ApiError> {
    let snap = ctrl
        .networks_snapshot()
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(snap))
}

async fn networks_upsert(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<UpsertNetworkHttpRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let name = req.name.trim().to_string();
    let gen = ctrl
        .upsert_network(UpsertNetworkRequest {
            original_name: req.original_name,
            name: req.name,
            security: req.security,
            passphrase: req.passphrase,
            radius_server: req.radius_server,
            radius_port: req.radius_port,
            radius_secret: req.radius_secret,
            txpower: req.txpower,
            txpower_dbm: req.txpower_dbm,
            vlan: req.vlan,
            kind: req.kind,
            internet: req.internet,
            mdns_reflect: req.mdns_reflect,
            allow_from_main: req.allow_from_main,
            bands: req.bands,
            isolate: req.isolate,
        })
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({
        "generation": gen,
        "name": name,
        "status": "ok",
    })))
}

async fn networks_delete(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<DeleteNetworkHttpRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let name = req.name.trim().to_string();
    let gen = ctrl
        .delete_network(&name)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({
        "generation": gen,
        "deleted": name,
        "status": "ok",
    })))
}

async fn networks_assign_port(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<AssignNetworkPortHttpRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let wire_id = req.wire_id.trim().to_string();
    let port = req.port.trim().to_string();
    let network = req
        .network
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let gen = ctrl
        .assign_network_port(&wire_id, &port, network.as_deref())
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({
        "generation": gen,
        "wire_id": wire_id,
        "port": port,
        "network": network,
    })))
}

async fn setup(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<SetupRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let gen = ctrl
        .initial_setup(InitialSetupRequest {
            wire_id: req.wire_id,
            site_name: req.site_name,
            router_name: req.router_name,
            country: req.country,
            domain: req.domain,
            mgmt_vlan: req.mgmt_vlan,
            lan_cidr: req.lan_cidr,
            wan_port: req.wan_port,
            ap_ssid: req.ap_ssid,
            ap_passphrase: req.ap_passphrase,
            ap_security: req.ap_security,
            cellular_device: req.cellular_device,
            cellular_apn: req.cellular_apn,
            cellular_mtu: req.cellular_mtu,
            cellular_metric: req.cellular_metric,
            tailscale_enabled: req.tailscale_enabled,
            tailscale_auth_key: req.tailscale_auth_key,
            tailscale_exit_node: req.tailscale_exit_node,
            tailscale_accept_routes: req.tailscale_accept_routes,
            tailscale_ssh: req.tailscale_ssh,
            tailscale_domain: req.tailscale_domain,
        })
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "generation": gen, "status": "ok" })))
}

async fn wifi_scan(
    State(ctrl): State<Arc<Controller>>,
    Query(q): Query<ScanQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let result = ctrl
        .scan_wifi(q.wire.as_deref(), q.device.as_deref())
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_GATEWAY))?;
    Ok(Json(result))
}

async fn wifi_join(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<JoinRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let gen = ctrl
        .update_wifi_sta(WifiStaUpdate {
            wire_id: req.wire_id,
            name: req.name,
            device: req.device,
            ssid: req.ssid,
            bssid: req.bssid,
            security: req.security,
            passphrase: req.passphrase,
            untrusted: req.untrusted,
            captive_portal: req.captive_portal,
        })
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "generation": gen, "status": "ok" })))
}

async fn wifi_captive_portal(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<CaptivePortalRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let gen = ctrl
        .set_captive_portal(req.wire_id.as_deref(), req.name.as_deref(), req.enabled)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "generation": gen, "enabled": req.enabled })))
}

async fn tailscale_status(
    State(ctrl): State<Arc<Controller>>,
    Query(q): Query<TailscaleQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let result = ctrl
        .tailscale_status(q.wire.as_deref())
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_GATEWAY))?;
    Ok(Json(result))
}

async fn tailscale_update(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<TailscaleUpdateRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let gen = ctrl
        .update_tailscale(TailscaleUpdate {
            enabled: req.enabled,
            auth_key: req.auth_key,
            clear_auth_key: req.clear_auth_key,
            advertise_exit_node: req.advertise_exit_node,
            accept_routes: req.accept_routes,
            ssh: req.ssh,
            tailnet_domain: req.tailnet_domain,
        })
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "generation": gen, "enabled": req.enabled })))
}

async fn cellular_update(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<CellularUpdateRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let gen = ctrl
        .update_cellular(CellularUpdate {
            wire_id: req.wire_id,
            enabled: req.enabled,
            name: req.name,
            device: req.device,
            apn: req.apn,
            mtu: req.mtu,
            metric: req.metric,
        })
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "generation": gen, "enabled": req.enabled })))
}

async fn fabric_status(State(ctrl): State<Arc<Controller>>) -> Result<impl IntoResponse, ApiError> {
    let snap = ctrl
        .fabric_status()
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(snap))
}

async fn wire_pending(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<WirePendingRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let pub_raw = hex::decode(req.pubkey.trim())
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("invalid pubkey hex: {e}")))?;
    let pubkey: [u8; 32] = pub_raw.try_into().map_err(|_| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "pubkey must be 32 bytes (64 hex chars)".to_string(),
        )
    })?;
    let reported_by = req
        .reported_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local-ui");
    let observed_port = req
        .observed_port
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("api");
    let wire_id = ctrl
        .report_pending_wire(&pubkey, reported_by, observed_port)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "wire_id": wire_id, "status": "ok" })))
}

async fn wire_approve(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<WireActionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let wire_id = req.wire_id.trim().to_string();
    let by = req
        .by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local-ui");
    let (ver, _) = ctrl
        .approve_wire(&wire_id, by)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "wire_id": wire_id, "wires_version": ver })))
}

async fn wire_revoke(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<WireActionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let wire_id = req.wire_id.trim().to_string();
    let by = req
        .by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local-ui");
    let (ver, _) = ctrl
        .revoke_wire(&wire_id, by)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "wire_id": wire_id, "wires_version": ver })))
}

async fn fabric_arm_port(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<ArmPortRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let wire_id = req.wire_id.trim();
    let result = ctrl
        .arm_port(wire_id, &req.port, req.duration_s)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(result))
}

async fn backhaul_status(
    State(ctrl): State<Arc<Controller>>,
) -> Result<impl IntoResponse, ApiError> {
    let snap = ctrl
        .backhaul_status()
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(snap))
}

async fn fabric_meshing(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<MeshingRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let wire_id = req
        .wire_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let gen = ctrl
        .set_meshing(req.enabled, wire_id)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({
        "generation": gen,
        "enabled": req.enabled,
        "wire_id": wire_id,
    })))
}

async fn rf_status(State(ctrl): State<Arc<Controller>>) -> Result<impl IntoResponse, ApiError> {
    let snap = ctrl
        .rf_status()
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(snap))
}

async fn rf_replan(
    State(ctrl): State<Arc<Controller>>,
    body: axum::body::Bytes,
) -> Result<impl IntoResponse, ApiError> {
    let force = if body.iter().all(|b| b.is_ascii_whitespace()) {
        false
    } else {
        let req: RfReplanRequest = serde_json::from_slice(&body)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("invalid json body: {e}")))?;
        req.force
    };
    let res = ctrl
        .run_rf_plan(force)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(res))
}

async fn telemetry_status(
    State(ctrl): State<Arc<Controller>>,
    Query(q): Query<TelemetryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    if q.collect {
        ctrl.collect_telemetry()
            .await
            .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    }
    let snap = ctrl
        .telemetry_snapshot()
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(snap))
}

async fn prometheus_metrics(
    State(ctrl): State<Arc<Controller>>,
) -> Result<impl IntoResponse, ApiError> {
    let body = ctrl
        .prometheus_metrics()
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok((
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    ))
}

async fn alerts_list(
    State(ctrl): State<Arc<Controller>>,
    Query(q): Query<AlertsQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let alerts = ctrl
        .telemetry
        .alerts(q.all, q.limit.unwrap_or(200))
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(json!({ "alerts": alerts })))
}

async fn alerts_ack(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<AckAlertRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let acked = if req.all {
        ctrl.telemetry
            .ack_all_alerts()
            .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?
    } else if let Some(id) = req.id {
        usize::from(
            ctrl.telemetry
                .ack_alert(id)
                .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?,
        )
    } else {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "either id or all=true is required".to_string(),
        ));
    };
    Ok(Json(json!({ "acked": acked })))
}

async fn upgrades_list(
    State(ctrl): State<Arc<Controller>>,
    Query(q): Query<UpgradesQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let runs = ctrl
        .upgrade_runs(q.limit.unwrap_or(50))
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(json!({ "runs": runs })))
}

async fn upgrades_get(
    State(ctrl): State<Arc<Controller>>,
    Path(run_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    match ctrl
        .upgrade_run(&run_id)
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?
    {
        Some(run) => Ok(Json(run)),
        None => Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("upgrade run {run_id} not found"),
        )),
    }
}

async fn upgrades_start(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<UpgradeRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let run = ctrl
        .start_upgrade(req)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok((StatusCode::ACCEPTED, Json(run)))
}

async fn upgrades_abort(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<AbortUpgradeRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let run_id = req.run_id.trim();
    let aborted = ctrl
        .abort_upgrade(run_id)
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "run_id": run_id, "aborted": aborted })))
}

async fn cluster_status(State(ctrl): State<Arc<Controller>>) -> impl IntoResponse {
    Json(ctrl.cluster_status())
}

async fn cluster_add_member(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<ClusterAddMemberRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let by = req
        .by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local-ui");
    let meta = crate::raft::HeadNodeMeta {
        raft_addr: req.raft_addr.trim().to_string(),
        http_addr: req.http_addr.trim().to_string(),
        mgmt_endpoint: req.mgmt_endpoint.trim().to_string(),
        pubkey_hex: req.pubkey.trim().to_string(),
    };
    let status = ctrl
        .cluster_add_member(req.node_id, meta, by)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(status))
}

async fn cluster_promote_voters(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<ClusterPromoteVotersRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let status = ctrl
        .cluster_promote_voters(req.voter_ids)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(status))
}

async fn cluster_remove_member(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<ClusterRemoveMemberRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let by = req
        .by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local-ui");
    let status = ctrl
        .cluster_remove_member(req.node_id, req.head_id.trim(), by)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(status))
}

async fn cluster_step_down(
    State(ctrl): State<Arc<Controller>>,
) -> Result<impl IntoResponse, ApiError> {
    ctrl.cluster_step_down()
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({ "status": "ok" })))
}

async fn intent_history(
    State(ctrl): State<Arc<Controller>>,
    Query(q): Query<IntentHistoryQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    let generations = ctrl
        .intent_history(limit)
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    let current_generation = match ctrl.intent.current() {
        Ok((_, gen)) => Some(gen),
        Err(err) if err.chain().any(|e| e.is::<NoGenerationsError>()) => None,
        Err(err) => {
            return Err(ApiError::from_anyhow(
                err,
                StatusCode::INTERNAL_SERVER_ERROR,
            ))
        }
    };
    Ok(Json(json!({
        "current_generation": current_generation,
        "generations": generations,
    })))
}

async fn intent_rollback(
    State(ctrl): State<Arc<Controller>>,
    Json(req): Json<IntentRollbackRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let by = req
        .by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local-ui");
    let new_gen = ctrl
        .rollback_intent(req.generation, by)
        .await
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::BAD_REQUEST))?;
    Ok(Json(json!({
        "generation": new_gen,
        "rolled_back_to": req.generation,
        "status": "ok",
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Mutex as StdMutex;
    use std::time::Duration;

    use base64::Engine as _;
    use serde_json::{Map, Value};
    use tempfile::TempDir;
    use tokio::sync::mpsc;

    use crate::controller::tests::MockWire;
    use crate::controller::Config;
    use crate::gateway;
    use crate::intent::{Intent, Site, UplinkKind, Wire};

    async fn spawn_http(
        ctrl: Arc<Controller>,
    ) -> (String, watch::Sender<bool>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let app = router(ctrl);
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.changed().await;
                })
                .await
                .unwrap();
        });
        (format!("http://{addr}"), shutdown_tx, server)
    }

    #[tokio::test]
    async fn http_routes_status_join_captive_portal_and_scan_503() {
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: "http-test".to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let it = Intent {
            site: Site {
                site_id: "http-test".to_string(),
                name: "Travel".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 99,
                ..Default::default()
            },
            wires: vec![Wire {
                wire_id: "a1b2c3d4e5f6".to_string(),
                pubkey: "k1".to_string(),
                name: "travel-gw".to_string(),
                wan_port: "eth1".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let gen1 = ctrl.intent.propose(&it, "tester", "initial").unwrap();

        let (base, shutdown_tx, server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        // GET /
        let html = client.get(format!("{base}/")).send().await.unwrap();
        assert_eq!(html.status(), StatusCode::OK);
        assert!(html.text().await.unwrap().contains("headwires"));

        // GET /api/wifi/scan returns 503 when no WIRE is connected.
        let scan = client
            .get(format!("{base}/api/wifi/scan"))
            .send()
            .await
            .unwrap();
        assert_eq!(scan.status(), StatusCode::SERVICE_UNAVAILABLE);

        // GET /api/tailscale returns 503 when no WIRE is connected.
        let ts = client
            .get(format!("{base}/api/tailscale"))
            .send()
            .await
            .unwrap();
        assert_eq!(ts.status(), StatusCode::SERVICE_UNAVAILABLE);

        // POST /api/wifi/join (WPA2, then verify passphrase redacted in /api/status).
        let join = client
            .post(format!("{base}/api/wifi/join"))
            .json(&json!({
                "device": "5g",
                "ssid": "Hotel WiFi",
                "bssid": "AA:BB:CC:DD:EE:FF",
                "security": "psk2",
                "passphrase": "super-secret-passphrase",
                "untrusted": true,
                "captive_portal": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(join.status(), StatusCode::OK);
        let join_body: Value = join.json().await.unwrap();
        let gen2 = join_body["generation"].as_i64().unwrap();
        assert!(gen2 > gen1);

        let st_raw = client
            .get(format!("{base}/api/status"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(
            !st_raw.contains("super-secret-passphrase"),
            "status leaked passphrase: {st_raw}"
        );
        let st: Value = serde_json::from_str(&st_raw).unwrap();
        assert_eq!(st["generation"], gen2);
        assert_eq!(st["connected_wires"], json!([]));
        assert_eq!(st["sites"][0]["wires"][0]["wan_port"], "eth1");
        assert!(st["sites"][0]["tailscale_config"].is_null());
        assert!(st["sites"][0]["wires"][0]["cellular"].is_null());
        assert_eq!(
            st["sites"][0]["wires"][0]["wifi_sta"][0]["ssid"],
            "Hotel WiFi"
        );
        assert_eq!(
            st["sites"][0]["wires"][0]["wifi_sta"][0]["captive_portal"],
            false
        );

        // Verify wan_port was preserved as ethernet uplink "wan".
        let (cur, _) = ctrl.intent.current().unwrap();
        assert!(cur.wires[0].wan_port.is_empty());
        assert_eq!(cur.wires[0].uplinks.len(), 2);
        assert_eq!(cur.wires[0].uplinks[0].name, "wan");
        assert_eq!(cur.wires[0].uplinks[1].name, "wwan");

        // POST /api/wifi/captive-portal toggles captive_portal on.
        let toggle = client
            .post(format!("{base}/api/wifi/captive-portal"))
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(toggle.status(), StatusCode::OK);
        let toggle_body: Value = toggle.json().await.unwrap();
        let gen3 = toggle_body["generation"].as_i64().unwrap();
        assert!(gen3 > gen2);
        assert_eq!(toggle_body["enabled"], true);

        let (cur2, _) = ctrl.intent.current().unwrap();
        assert!(cur2.wires[0].uplinks[1].captive_portal);

        // Open Wi-Fi join without passphrase works.
        let open_join = client
            .post(format!("{base}/api/wifi/join"))
            .json(&json!({
                "device": "2g",
                "ssid": "Airport Free",
                "security": "none",
                "untrusted": true,
                "captive_portal": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(open_join.status(), StatusCode::OK);
        let (cur3, _) = ctrl.intent.current().unwrap();
        assert_eq!(cur3.wires[0].uplinks[1].ssid, "Airport Free");
        assert_eq!(cur3.wires[0].uplinks[1].security, "none");
        assert!(cur3.wires[0].uplinks[1].passphrase.is_empty());
        assert!(cur3.wires[0].uplinks[1].captive_portal);

        let _ = shutdown_tx.send(true);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn http_setup_tailscale_status_and_duplicate_409() {
        const SITE_ID: &str = "setup-site";
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: SITE_ID.to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let (base, http_shutdown, http_server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        // Before setup: generation is null, setup returns 503 without connected WIRE,
        // and POST /api/tailscale returns 409 Conflict.
        let pre_st: Value = client
            .get(format!("{base}/api/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(pre_st["generation"].is_null());

        let no_wire = client
            .post(format!("{base}/api/setup"))
            .json(&json!({
                "ap_ssid": "RoadNet",
                "ap_passphrase": "road-secret-password"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(no_wire.status(), StatusCode::SERVICE_UNAVAILABLE);

        let ts_pre = client
            .post(format!("{base}/api/tailscale"))
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(ts_pre.status(), StatusCode::CONFLICT);

        // Register and connect a mock WIRE exposing device.info, safety, and tailscale.status.
        let dev_key = gateway::generate_keypair();
        let p = ctrl
            .registry
            .report_pending(&dev_key.public, "self", "lan1")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&p.wire_id, "tester").unwrap();

        let gw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw_listener.local_addr().unwrap();
        let (gw_shutdown, gw_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(gw_listener, gw_rx).await;
        });

        let applied = Arc::new(StdMutex::new(0usize));
        let applied_cb = Arc::clone(&applied);
        let (confirmed_tx, mut confirmed_rx) = mpsc::channel::<()>(4);
        let mut running_gen = 0i64;
        let mut confirm_pending = false;

        let mw = MockWire::dial(gw_addr, &dev_key, &ctrl.static_key.public, SITE_ID).await;
        let mw_close = mw.close_tx.clone();
        tokio::spawn(async move {
            mw.serve_mock_ubus_with_obj(move |obj, method, _args| match (obj, method) {
                ("headwire.device", "info") => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("glinet,gl-mt3000"));
                    m.insert(
                        "ports".to_string(),
                        json!([
                            { "name": "eth1", "role": "wan" },
                            { "name": "lan1", "role": "lan" }
                        ]),
                    );
                    m.insert(
                        "radios".to_string(),
                        json!([
                            { "name": "radio0", "path": "platform/soc/w0", "band": "2g" },
                            { "name": "radio1", "path": "platform/soc/w1", "band": "5g" }
                        ]),
                    );
                    (Some(m), false)
                }
                ("headwire.tailscale", "status") => {
                    let mut m = Map::new();
                    m.insert("backend_state".to_string(), json!("NeedsLogin"));
                    m.insert(
                        "auth_url".to_string(),
                        json!("https://login.tailscale.com/a/example"),
                    );
                    m.insert("tailscale_ips".to_string(), json!([]));
                    m.insert("hostname".to_string(), json!("pocket-gw"));
                    (Some(m), false)
                }
                ("headwire.safety", "status") => {
                    let mut m = Map::new();
                    m.insert("generation".to_string(), json!(running_gen));
                    m.insert("confirm_pending".to_string(), json!(confirm_pending));
                    (Some(m), false)
                }
                ("headwire.safety", "apply") => {
                    *applied_cb.lock().unwrap() += 1;
                    running_gen += 1;
                    confirm_pending = true;
                    let mut m = Map::new();
                    m.insert("ok".to_string(), json!(true));
                    (Some(m), false)
                }
                ("headwire.safety", "confirm") => {
                    confirm_pending = false;
                    let _ = confirmed_tx.try_send(());
                    let mut m = Map::new();
                    m.insert("ok".to_string(), json!(true));
                    (Some(m), false)
                }
                _ => (None, false),
            })
            .await;
        });

        // Wait until the controller registers the session.
        tokio::time::timeout(Duration::from_secs(5), async {
            while ctrl.connected_wires().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("wire did not connect");

        // GET /api/tailscale succeeds while connected.
        let ts_status = client
            .get(format!("{base}/api/tailscale"))
            .send()
            .await
            .unwrap();
        assert_eq!(ts_status.status(), StatusCode::OK);
        let ts_body: Value = ts_status.json().await.unwrap();
        assert_eq!(ts_body["backend_state"], "NeedsLogin");
        assert_eq!(ts_body["auth_url"], "https://login.tailscale.com/a/example");
        assert_eq!(ts_body["hostname"], "pocket-gw");

        // POST /api/setup creates generation 1, auto-discovers WAN port eth1,
        // includes cellular + redacted tailscale auth key, and reconciles.
        let setup_resp = client
            .post(format!("{base}/api/setup"))
            .json(&json!({
                "router_name": "pocket-gw",
                "site_name": "Road",
                "country": "us",
                "lan_cidr": "192.168.42.0/24",
                "ap_ssid": "RoadNet",
                "ap_passphrase": "road-secret-password",
                "cellular_device": "/sys/devices/platform/usb0/1-1",
                "cellular_apn": "internet",
                "tailscale_enabled": true,
                "tailscale_auth_key": "tskey-auth-initial-secret",
                "tailscale_exit_node": true,
                "tailscale_accept_routes": false,
                "tailscale_domain": "example.ts.net"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(setup_resp.status(), StatusCode::OK);
        let setup_body: Value = setup_resp.json().await.unwrap();
        let gen1 = setup_body["generation"].as_i64().unwrap();
        assert_eq!(gen1, 1);

        tokio::time::timeout(Duration::from_secs(5), confirmed_rx.recv())
            .await
            .expect("setup reconcile confirm timed out")
            .unwrap();
        assert_eq!(*applied.lock().unwrap(), 1);

        let st_raw = client
            .get(format!("{base}/api/status"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(
            !st_raw.contains("tskey-auth-initial-secret"),
            "status leaked tailscale auth_key: {st_raw}"
        );
        assert!(
            !st_raw.contains("road-secret-password"),
            "status leaked ap_passphrase: {st_raw}"
        );
        let st: Value = serde_json::from_str(&st_raw).unwrap();
        assert_eq!(st["generation"], 1);
        assert_eq!(st["sites"][0]["lan_cidr"], "192.168.42.0/24");
        assert_eq!(st["sites"][0]["ap_ssid"], "RoadNet");
        assert_eq!(st["sites"][0]["wires"][0]["wan_port"], "eth1");
        assert_eq!(st["sites"][0]["wires"][0]["board"], "glinet,gl-mt3000");
        assert_eq!(
            st["sites"][0]["wires"][0]["cellular"]["device"],
            "/sys/devices/platform/usb0/1-1"
        );
        assert_eq!(st["sites"][0]["wires"][0]["cellular"]["apn"], "internet");
        assert_eq!(st["sites"][0]["wires"][0]["cellular"]["metric"], 30);
        let ts_cfg = &st["sites"][0]["tailscale_config"];
        assert_eq!(ts_cfg["enabled"], true);
        assert_eq!(ts_cfg["has_auth_key"], true);
        assert_eq!(ts_cfg["advertise_exit_node"], true);
        assert_eq!(ts_cfg["accept_routes"], false);
        assert_eq!(ts_cfg["tailnet_domain"], "example.ts.net");
        assert!(ts_cfg["advertise_routes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "192.168.42.0/24"));

        // Duplicate POST /api/setup returns 409 Conflict without clobbering gen 1.
        let dup = client
            .post(format!("{base}/api/setup"))
            .json(&json!({
                "ap_ssid": "OtherNet",
                "ap_passphrase": "other-secret-password"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(dup.status(), StatusCode::CONFLICT);
        let (cur, cur_gen) = ctrl.intent.current().unwrap();
        assert_eq!(cur_gen, 1);
        assert_eq!(cur.ssids[0].name, "RoadNet");

        let _ = mw_close.send(true);
        let _ = gw_shutdown.send(true);
        let _ = http_shutdown.send(true);
        http_server.await.unwrap();
        ctrl.close();
    }

    #[tokio::test]
    async fn http_tailscale_update_preserves_and_redacts_auth_key_and_cellular_crud() {
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: "ops-site".to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let it = Intent {
            site: Site {
                site_id: "ops-site".to_string(),
                name: "Travel".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 4094,
                ..Default::default()
            },
            wires: vec![Wire {
                wire_id: "a1b2c3d4e5f6".to_string(),
                pubkey: "k1".to_string(),
                name: "gw".to_string(),
                wan_port: "eth0".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        ctrl.intent.propose(&it, "tester", "initial").unwrap();

        let (base, shutdown_tx, server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        // 1. Enable Tailscale with an auth key.
        let r1 = client
            .post(format!("{base}/api/tailscale"))
            .json(&json!({
                "enabled": true,
                "auth_key": "tskey-auth-first-secret",
                "advertise_exit_node": false,
                "accept_routes": true,
                "ssh": true,
                "tailnet_domain": "example.ts.net"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);

        let st1_raw = client
            .get(format!("{base}/api/status"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(!st1_raw.contains("tskey-auth-first-secret"));
        let st1: Value = serde_json::from_str(&st1_raw).unwrap();
        assert_eq!(st1["sites"][0]["tailscale_config"]["has_auth_key"], true);
        assert_eq!(st1["sites"][0]["tailscale_config"]["ssh"], true);

        // 2. Update flags without retyping auth_key — existing key is preserved.
        let r2 = client
            .post(format!("{base}/api/tailscale"))
            .json(&json!({
                "enabled": true,
                "advertise_exit_node": true,
                "accept_routes": false,
                "ssh": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        let (cur, _) = ctrl.intent.current().unwrap();
        let ts = cur.tailscale.unwrap();
        assert_eq!(ts.auth_key.as_deref(), Some("tskey-auth-first-secret"));
        assert!(ts.advertise_exit_node);
        assert!(!ts.accept_routes);
        assert!(!ts.ssh);
        assert_eq!(ts.tailnet_domain, "example.ts.net");

        // 3. Clear auth key explicitly.
        let r3 = client
            .post(format!("{base}/api/tailscale"))
            .json(&json!({
                "enabled": true,
                "clear_auth_key": true,
                "advertise_exit_node": true,
                "accept_routes": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
        let (cur, _) = ctrl.intent.current().unwrap();
        assert_eq!(cur.tailscale.unwrap().auth_key, None);
        let st3: Value = client
            .get(format!("{base}/api/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(st3["sites"][0]["tailscale_config"]["has_auth_key"], false);

        // 4. Disable Tailscale.
        let r4 = client
            .post(format!("{base}/api/tailscale"))
            .json(&json!({ "enabled": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(r4.status(), StatusCode::OK);
        let (cur, _) = ctrl.intent.current().unwrap();
        assert!(cur.tailscale.is_none());

        // 5. Cellular add.
        let c1 = client
            .post(format!("{base}/api/uplinks/cellular"))
            .json(&json!({
                "enabled": true,
                "device": "/sys/devices/platform/usb0/1-1",
                "apn": "carrier.example",
                "mtu": 1420,
                "metric": 35
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(c1.status(), StatusCode::OK);
        let st_c1: Value = client
            .get(format!("{base}/api/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(st_c1["sites"][0]["wires"][0]["cellular"]["name"], "usbwan");
        assert_eq!(
            st_c1["sites"][0]["wires"][0]["cellular"]["apn"],
            "carrier.example"
        );
        assert_eq!(st_c1["sites"][0]["wires"][0]["cellular"]["mtu"], 1420);
        assert_eq!(st_c1["sites"][0]["wires"][0]["cellular"]["metric"], 35);

        // 6. Cellular update in place (no duplicate).
        let c2 = client
            .post(format!("{base}/api/uplinks/cellular"))
            .json(&json!({
                "enabled": true,
                "device": "/sys/devices/platform/usb0/1-2",
                "apn": "fast.carrier",
                "metric": 40
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(c2.status(), StatusCode::OK);
        let (cur, _) = ctrl.intent.current().unwrap();
        let cell_count = cur.wires[0]
            .uplinks
            .iter()
            .filter(|u| u.kind == UplinkKind::Cellular)
            .count();
        assert_eq!(cell_count, 1);
        assert_eq!(
            cur.wires[0].uplinks[1].device,
            "/sys/devices/platform/usb0/1-2"
        );
        assert_eq!(cur.wires[0].uplinks[1].apn.as_deref(), Some("fast.carrier"));
        assert_eq!(cur.wires[0].uplinks[1].mtu, None);
        assert_eq!(cur.wires[0].uplinks[1].metric, Some(40));

        // 7. Reject invalid sysfs path and non-cellular uplink collision.
        let c_bad = client
            .post(format!("{base}/api/uplinks/cellular"))
            .json(&json!({ "enabled": true, "device": "wwan0" }))
            .send()
            .await
            .unwrap();
        assert_eq!(c_bad.status(), StatusCode::BAD_REQUEST);

        let c_col = client
            .post(format!("{base}/api/uplinks/cellular"))
            .json(&json!({
                "enabled": true,
                "name": "wan",
                "device": "/sys/devices/platform/usb0/1-2"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(c_col.status(), StatusCode::BAD_REQUEST);

        // 8. Cellular remove.
        let c_rm = client
            .post(format!("{base}/api/uplinks/cellular"))
            .json(&json!({ "enabled": false }))
            .send()
            .await
            .unwrap();
        assert_eq!(c_rm.status(), StatusCode::OK);
        let (cur, _) = ctrl.intent.current().unwrap();
        assert!(cur.wires[0]
            .uplinks
            .iter()
            .all(|u| u.kind != UplinkKind::Cellular));
        let st_rm: Value = client
            .get(format!("{base}/api/status"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(st_rm["sites"][0]["wires"][0]["cellular"].is_null());

        let _ = shutdown_tx.send(true);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn http_fabric_status_approve_revoke_and_arm_port() {
        const SITE_ID: &str = "http-fabric-site";
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: SITE_ID.to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let dev_a = gateway::generate_keypair();
        let pa = ctrl
            .registry
            .report_pending(&dev_a.public, "seed", "cli")
            .unwrap()
            .unwrap();
        let (v1, _) = ctrl.registry.approve(&pa.wire_id, "tester").unwrap();

        let dev_b = gateway::generate_keypair();
        let pb = ctrl
            .registry
            .report_pending(&dev_b.public, &pa.wire_id, "lan2")
            .unwrap()
            .unwrap();

        let gw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw_listener.local_addr().unwrap();
        let (gw_shutdown, gw_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(gw_listener, gw_rx).await;
        });

        let (base, http_shutdown, http_server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        // arm-port returns 503 when target WIRE is not connected.
        let arm_503 = client
            .post(format!("{base}/api/fabric/arm-port"))
            .json(&json!({
                "wire_id": pa.wire_id,
                "port": "lan2",
                "duration_s": 60
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(arm_503.status(), StatusCode::SERVICE_UNAVAILABLE);

        // Connect mock WIRE A with headwire.fabric.
        let (wires_tx, mut wires_rx) = mpsc::channel::<Vec<u8>>(8);
        let (_note_tx, note_rx) = mpsc::channel::<(String, Map<String, Value>)>(8);
        let mw = MockWire::dial(gw_addr, &dev_a, &ctrl.static_key.public, SITE_ID).await;
        let mw_close = mw.close_tx.clone();
        tokio::spawn(async move {
            mw.serve_mock_ubus_with_fabric(note_rx, move |obj, method, args| match (obj, method) {
                ("headwire.fabric", "update_wires") => {
                    if let Some(b64) = args.and_then(|a| a.get("blob_b64")).and_then(Value::as_str)
                    {
                        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            let _ = wires_tx.try_send(raw);
                        }
                    }
                    let mut m = Map::new();
                    m.insert("updated".to_string(), json!(true));
                    (Some(m), false)
                }
                ("headwire.fabric", "pending") => {
                    let mut m = Map::new();
                    m.insert("pending".to_string(), json!([]));
                    (Some(m), false)
                }
                ("headwire.fabric", "status") => {
                    let mut m = Map::new();
                    m.insert("is_root".to_string(), json!(true));
                    m.insert("wires_version".to_string(), json!(v1));
                    (Some(m), false)
                }
                ("headwire.fabric", "arm_port") => {
                    let mut m = Map::new();
                    m.insert("armed".to_string(), json!(true));
                    m.insert(
                        "port".to_string(),
                        args.and_then(|a| a.get("port"))
                            .cloned()
                            .unwrap_or(json!("")),
                    );
                    if let Some(d) = args.and_then(|a| a.get("duration_s")) {
                        m.insert("duration_s".to_string(), d.clone());
                    }
                    (Some(m), false)
                }
                ("headwire.safety", "status") => {
                    let mut m = Map::new();
                    m.insert("generation".to_string(), json!(0));
                    m.insert("confirm_pending".to_string(), json!(false));
                    (Some(m), false)
                }
                _ => (None, false),
            })
            .await;
        });

        // Wait for initial connect push.
        let _ = tokio::time::timeout(Duration::from_secs(5), wires_rx.recv())
            .await
            .expect("initial connect wires push timed out")
            .unwrap();

        // GET /api/fabric returns version, pending, approved, and connected wire status.
        let fab: Value = client
            .get(format!("{base}/api/fabric"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(fab["wires_version"], v1);
        assert_eq!(fab["pending"].as_array().unwrap().len(), 1);
        assert_eq!(fab["pending"][0]["wire_id"], pb.wire_id);
        assert_eq!(fab["approved"].as_array().unwrap().len(), 1);
        assert_eq!(fab["wires"][&pa.wire_id]["is_root"], true);

        // POST /api/fabric/arm-port succeeds on connected WIRE.
        let arm = client
            .post(format!("{base}/api/fabric/arm-port"))
            .json(&json!({
                "wire_id": pa.wire_id,
                "port": "lan3",
                "duration_s": 180
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(arm.status(), StatusCode::OK);
        let arm_body: Value = arm.json().await.unwrap();
        assert_eq!(arm_body["armed"], true);
        assert_eq!(arm_body["port"], "lan3");
        assert_eq!(arm_body["duration_s"], 180);

        // POST /api/wires/approve approves pending wire B and pushes wires.signed to wire A.
        let appr = client
            .post(format!("{base}/api/wires/approve"))
            .json(&json!({
                "wire_id": pb.wire_id,
                "by": "admin"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(appr.status(), StatusCode::OK);
        let appr_body: Value = appr.json().await.unwrap();
        assert_eq!(appr_body["wire_id"], pb.wire_id);
        let v2 = appr_body["wires_version"].as_u64().unwrap();
        assert!(v2 > v1);

        let _ = tokio::time::timeout(Duration::from_secs(5), wires_rx.recv())
            .await
            .expect("approve wires push timed out")
            .unwrap();

        // Approving a non-pending wire returns 400.
        let bad_appr = client
            .post(format!("{base}/api/wires/approve"))
            .json(&json!({ "wire_id": "deadbeef0000" }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_appr.status(), StatusCode::BAD_REQUEST);

        // POST /api/wires/revoke revokes wire B and pushes updated wires.signed to wire A.
        let rev = client
            .post(format!("{base}/api/wires/revoke"))
            .json(&json!({ "wire_id": pb.wire_id }))
            .send()
            .await
            .unwrap();
        assert_eq!(rev.status(), StatusCode::OK);
        let rev_body: Value = rev.json().await.unwrap();
        assert_eq!(rev_body["wire_id"], pb.wire_id);
        let v3 = rev_body["wires_version"].as_u64().unwrap();
        assert!(v3 > v2);

        let _ = tokio::time::timeout(Duration::from_secs(5), wires_rx.recv())
            .await
            .expect("revoke wires push timed out")
            .unwrap();

        // Revoking an unknown wire returns 400.
        let bad_rev = client
            .post(format!("{base}/api/wires/revoke"))
            .json(&json!({ "wire_id": pb.wire_id }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_rev.status(), StatusCode::BAD_REQUEST);

        let _ = mw_close.send(true);
        let _ = gw_shutdown.send(true);
        let _ = http_shutdown.send(true);
        http_server.await.unwrap();
        ctrl.close();
    }

    #[tokio::test]
    async fn http_backhaul_dpp_delivery_relay_deny_macs_and_meshing_toggle() {
        const SITE_ID: &str = "http-backhaul-site";
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: SITE_ID.to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let dev_a = gateway::generate_keypair();
        let dev_a_dpp = headwire_proto::dpp::DppKeypair::generate();
        let pa = ctrl
            .registry
            .report_pending(&dev_a.public, "seed", "cli")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&pa.wire_id, "tester").unwrap();

        let dev_b = gateway::generate_keypair();
        let pb = ctrl
            .registry
            .report_pending(&dev_b.public, &pa.wire_id, "lan2")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&pb.wire_id, "tester").unwrap();
        ctrl.registry
            .record_revoked_mac("02:aa:bb:cc:dd:ee", &pb.wire_id)
            .unwrap();

        let it = Intent {
            site: Site {
                site_id: SITE_ID.to_string(),
                name: "MeshSite".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 99,
                meshing: false,
                ..Default::default()
            },
            wires: vec![Wire {
                wire_id: pa.wire_id.clone(),
                pubkey: hex::encode(dev_a.public),
                name: "ap-a".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let gen1 = ctrl.intent.propose(&it, "tester", "initial").unwrap();

        let gw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw_listener.local_addr().unwrap();
        let (gw_shutdown, gw_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(gw_listener, gw_rx).await;
        });

        let (base, http_shutdown, http_server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        let (installed_tx, mut installed_rx) = mpsc::channel::<(String, String, String)>(4);
        let (reload_tx, mut reload_rx) = mpsc::channel::<()>(4);
        let (deny_tx, mut deny_rx) = mpsc::channel::<Vec<String>>(4);
        let (note_tx, note_rx) = mpsc::channel::<(String, String, Map<String, Value>)>(8);

        let dpp_pub_a = dev_a_dpp.public_spki_hex();
        let mut running_gen = gen1;
        let mw = MockWire::dial(gw_addr, &dev_a, &ctrl.static_key.public, SITE_ID).await;
        let mw_close = mw.close_tx.clone();
        tokio::spawn(async move {
            mw.serve_mock_ubus_with_backhaul(note_rx, move |obj, method, args| {
                match (obj, method) {
                    ("headwire.device", "info") => {
                        let mut m = Map::new();
                        m.insert("board".to_string(), json!("glinet,gl-mt3000"));
                        m.insert("ports".to_string(), json!([]));
                        m.insert(
                            "radios".to_string(),
                            json!([
                                { "name": "radio0", "path": "soc/w0", "band": "2g" },
                                { "name": "radio1", "path": "soc/w1", "band": "5g" }
                            ]),
                        );
                        m.insert("dpp_netaccesskey_pub".to_string(), json!(dpp_pub_a));
                        (Some(m), false)
                    }
                    ("headwire.device", "install_dpp") => {
                        let conn = args
                            .and_then(|a| a.get("connector"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let csign = args
                            .and_then(|a| a.get("csign"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let site = args
                            .and_then(|a| a.get("site_id"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let _ = installed_tx.try_send((conn, csign, site));
                        let mut m = Map::new();
                        m.insert("installed".to_string(), json!(true));
                        (Some(m), false)
                    }
                    ("headwire.backhaul", "reload") => {
                        let _ = reload_tx.try_send(());
                        let mut m = Map::new();
                        m.insert("reloaded".to_string(), json!(true));
                        (Some(m), false)
                    }
                    ("headwire.backhaul", "status") => {
                        let mut m = Map::new();
                        m.insert("meshing".to_string(), json!(true));
                        m.insert(
                            "ssid".to_string(),
                            json!(headwire_proto::dpp::backhaul_ssid(SITE_ID)),
                        );
                        (Some(m), false)
                    }
                    ("headwire.backhaul", "set_deny_macs") => {
                        let macs = args
                            .and_then(|a| a.get("macs"))
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_string)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let _ = deny_tx.try_send(macs);
                        let mut m = Map::new();
                        m.insert("ok".to_string(), json!(true));
                        (Some(m), false)
                    }
                    ("headwire.fabric", "update_wires") => {
                        let mut m = Map::new();
                        m.insert("updated".to_string(), json!(true));
                        (Some(m), false)
                    }
                    ("headwire.fabric", "pending") => {
                        let mut m = Map::new();
                        m.insert("pending".to_string(), json!([]));
                        (Some(m), false)
                    }
                    ("headwire.safety", "status") => {
                        let mut m = Map::new();
                        m.insert("generation".to_string(), json!(running_gen));
                        m.insert("confirm_pending".to_string(), json!(false));
                        (Some(m), false)
                    }
                    ("headwire.safety", "apply") => {
                        running_gen += 1;
                        let mut m = Map::new();
                        m.insert("ok".to_string(), json!(true));
                        (Some(m), false)
                    }
                    ("headwire.safety", "confirm") => {
                        let mut m = Map::new();
                        m.insert("ok".to_string(), json!(true));
                        (Some(m), false)
                    }
                    _ => (None, false),
                }
            })
            .await;
        });

        // 1. Verify install_dpp delivered a valid connector signed by HEAD's csign + triggered reload.
        let (conn, csign, site) = tokio::time::timeout(Duration::from_secs(5), installed_rx.recv())
            .await
            .expect("install_dpp not called on connect")
            .unwrap();
        assert_eq!(site, SITE_ID);
        assert_eq!(csign, ctrl.registry.dpp_csign_hex());
        let verified = headwire_proto::dpp::verify_connector(&conn, &csign, SITE_ID).unwrap();
        assert_eq!(verified.pub_spki_hex, dev_a_dpp.public_spki_hex());
        assert_eq!(verified.roles, vec!["ap", "sta"]);

        tokio::time::timeout(Duration::from_secs(5), reload_rx.recv())
            .await
            .expect("headwire.backhaul reload not called after install_dpp")
            .unwrap();

        // 2. Emit dpp_relay_rx notification and verify GET /api/backhaul reports it.
        let mut frame = Map::new();
        frame.insert("enrollee_mac".to_string(), json!("aa:bb:cc:11:22:33"));
        frame.insert("freq_mhz".to_string(), json!(5180));
        frame.insert("frame_type".to_string(), json!(0));
        frame.insert("bootstrap_method".to_string(), json!("qr"));
        frame.insert("payload_b64".to_string(), json!("AQID"));
        note_tx
            .send((
                "headwire.backhaul".to_string(),
                "dpp_relay_rx".to_string(),
                frame,
            ))
            .await
            .unwrap();

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let bh: Value = client
                    .get(format!("{base}/api/backhaul"))
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if bh["dpp_relay_events"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
                {
                    assert_eq!(bh["dpp_csign"], ctrl.registry.dpp_csign_hex());
                    assert_eq!(bh["meshing"], false);
                    assert_eq!(bh["wires"][&pa.wire_id]["meshing"], true);
                    assert_eq!(
                        bh["dpp_relay_events"][0]["frame"]["enrollee_mac"],
                        "aa:bb:cc:11:22:33"
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("dpp_relay_rx not observed in GET /api/backhaul");

        // 3. POST /api/fabric/meshing toggles site-level and per-WIRE override.
        let m_site = client
            .post(format!("{base}/api/fabric/meshing"))
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(m_site.status(), StatusCode::OK);
        let (cur, g2) = ctrl.intent.current().unwrap();
        assert!(g2 > gen1);
        assert!(cur.site.meshing);

        let bh_on: Value = client
            .get(format!("{base}/api/backhaul"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bh_on["meshing"], true);

        let m_wire = client
            .post(format!("{base}/api/fabric/meshing"))
            .json(&json!({ "enabled": false, "wire_id": pa.wire_id }))
            .send()
            .await
            .unwrap();
        assert_eq!(m_wire.status(), StatusCode::OK);
        let (cur3, g3) = ctrl.intent.current().unwrap();
        assert!(g3 > g2);
        assert!(cur3.site.meshing);
        assert_eq!(cur3.wires[0].meshing, Some(false));

        // 4. revoke_wire pushes recorded revoked_macs via headwire.backhaul set_deny_macs.
        ctrl.revoke_wire(&pb.wire_id, "tester").await.unwrap();
        let denied = tokio::time::timeout(Duration::from_secs(5), deny_rx.recv())
            .await
            .expect("set_deny_macs not pushed on revoke_wire")
            .unwrap();
        assert_eq!(denied, vec!["02:aa:bb:cc:dd:ee".to_string()]);

        let _ = mw_close.send(true);
        let _ = gw_shutdown.send(true);
        let _ = http_shutdown.send(true);
        http_server.await.unwrap();
        ctrl.close();
    }

    #[tokio::test]
    async fn http_rf_status_redacts_ft_keys_and_replan_handles_optional_body() {
        const SITE_ID: &str = "http-rf-site";
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: SITE_ID.to_string(),
                device: Some(crate::render::Device {
                    board: "mock-ap".to_string(),
                    ports: vec![],
                    radios: vec![
                        crate::render::Radio {
                            name: "radio0".to_string(),
                            path: "soc/w0".to_string(),
                            band: "2g".to_string(),
                        },
                        crate::render::Radio {
                            name: "radio1".to_string(),
                            path: "soc/w1".to_string(),
                            band: "5g".to_string(),
                        },
                    ],
                    degraded: false,
                    memtotal_kb: None,
                    ..Default::default()
                }),
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let (base, http_shutdown, http_server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        // Before any intent generation: GET /api/rf succeeds empty, POST /api/rf/replan returns 409.
        let pre: Value = client
            .get(format!("{base}/api/rf"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(pre["plan"].is_null());
        assert_eq!(pre["telemetry"], json!([]));
        assert_eq!(pre["roaming_summary"], json!({}));

        let pre_replan = client
            .post(format!("{base}/api/rf/replan"))
            .send()
            .await
            .unwrap();
        assert_eq!(pre_replan.status(), StatusCode::CONFLICT);

        // Propose intent with two WIREs and one SSID.
        let wa = "010203040501";
        let wb = "010203040502";
        let it = Intent {
            site: Site {
                site_id: SITE_ID.to_string(),
                name: "RF".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 4094,
                meshing: true,
                ..Default::default()
            },
            ssids: vec![crate::intent::Ssid {
                name: "GuestNet".to_string(),
                vlan: 0,
                passphrase: "password123".to_string(),
                security: "sae-mixed".to_string(),
                bands: vec![],
                isolate: false,
                ..Default::default()
            }],
            wires: vec![
                Wire {
                    wire_id: wa.to_string(),
                    pubkey: "k1".to_string(),
                    name: "ap-a".to_string(),
                    ..Default::default()
                },
                Wire {
                    wire_id: wb.to_string(),
                    pubkey: "k2".to_string(),
                    name: "ap-b".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        ctrl.intent.propose(&it, "tester", "initial").unwrap();

        // Malformed JSON returns 400.
        let bad = client
            .post(format!("{base}/api/rf/replan"))
            .header("content-type", "application/json")
            .body("{not-json")
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

        // Empty body defaults force=false and creates plan v1.
        let r1 = client
            .post(format!("{base}/api/rf/replan"))
            .send()
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        let r1_body: Value = r1.json().await.unwrap();
        assert_eq!(r1_body["changed"], true);
        assert_eq!(r1_body["plan"]["version"], 1);
        assert_eq!(r1_body["telemetry_count"], 0);

        // Explicit { "force": true } works and returns unchanged when already optimal.
        let r2 = client
            .post(format!("{base}/api/rf/replan"))
            .json(&json!({ "force": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        let r2_body: Value = r2.json().await.unwrap();
        assert_eq!(r2_body["changed"], false);
        assert_eq!(r2_body["plan"]["version"], 1);

        // GET /api/rf returns plan and roaming_summary without leaking any FT key material.
        let st_raw = client
            .get(format!("{base}/api/rf"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let k_ab = crate::rf::pairwise_ft_key(&ctrl.rf.ft_secret(), SITE_ID, "GuestNet", wa, wb);
        let k_ba = crate::rf::pairwise_ft_key(&ctrl.rf.ft_secret(), SITE_ID, "GuestNet", wb, wa);
        assert!(!st_raw.contains(&k_ab), "GET /api/rf leaked FT key k_ab");
        assert!(!st_raw.contains(&k_ba), "GET /api/rf leaked FT key k_ba");
        assert!(
            !st_raw.contains(&hex::encode(ctrl.rf.ft_secret())),
            "GET /api/rf leaked FT master secret"
        );
        let st: Value = serde_json::from_str(&st_raw).unwrap();
        assert_eq!(st["plan"]["version"], 1);
        assert_eq!(
            st["roaming_summary"][wa]["bss"]["radio1"]["GuestNet"]["r0kh_count"],
            4
        );
        assert_eq!(
            st["roaming_summary"][wa]["bss"]["radio1"]["GuestNet"]["r1kh_count"],
            4
        );
        assert_eq!(
            st["roaming_summary"][wa]["bss"]["radio1"]["GuestNet"]["rrm_neighbors_count"],
            3
        );
        assert!(st["roaming_summary"][wa]["bss"]["radio1"]["GuestNet"]
            .get("r0kh")
            .is_none());
        assert!(st["roaming_summary"][wa]["bss"]["radio1"]["GuestNet"]
            .get("r1kh")
            .is_none());

        let _ = http_shutdown.send(true);
        http_server.await.unwrap();
        ctrl.close();
    }

    #[tokio::test]
    async fn http_telemetry_metrics_alerts_and_upgrades_routes() {
        use sha2::{Digest, Sha256};

        const SITE_ID: &str = "http-phase6-site";
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: SITE_ID.to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let dev_key = gateway::generate_keypair();
        let p = ctrl
            .registry
            .report_pending(&dev_key.public, "self", "lan1")
            .unwrap()
            .unwrap();
        ctrl.registry.approve(&p.wire_id, "tester").unwrap();

        let (base, http_shutdown, http_server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        // Seed 2 alerts directly to exercise GET /api/alerts and POST /api/alerts/ack.
        let a1 = ctrl
            .telemetry
            .record_alert(
                &p.wire_id,
                crate::telemetry::AlertSeverity::Warning,
                "low_memory",
                "mem low",
            )
            .unwrap();
        let _a2 = ctrl
            .telemetry
            .record_alert(
                &p.wire_id,
                crate::telemetry::AlertSeverity::Critical,
                "watchdog_rollback",
                "rolled back",
            )
            .unwrap();

        let active_alerts: Value = client
            .get(format!("{base}/api/alerts"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(active_alerts["alerts"].as_array().unwrap().len(), 2);

        let bad_ack = client
            .post(format!("{base}/api/alerts/ack"))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_ack.status(), StatusCode::BAD_REQUEST);

        let ack_one: Value = client
            .post(format!("{base}/api/alerts/ack"))
            .json(&json!({ "id": a1.id }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ack_one["acked"], 1);

        let remaining_active: Value = client
            .get(format!("{base}/api/alerts"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(remaining_active["alerts"].as_array().unwrap().len(), 1);

        let all_alerts: Value = client
            .get(format!("{base}/api/alerts?all=true"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(all_alerts["alerts"].as_array().unwrap().len(), 2);

        let ack_all: Value = client
            .post(format!("{base}/api/alerts/ack"))
            .json(&json!({ "all": true }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(ack_all["acked"], 1);

        // Connect a mock WIRE serving device.telemetry, fabric.status, backhaul.status, and upgrade.
        let gw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw_listener.local_addr().unwrap();
        let (gw_shutdown, gw_rx) = watch::channel(false);
        let gw = Arc::clone(&ctrl.gateway);
        tokio::spawn(async move {
            let _ = gw.serve(gw_listener, gw_rx).await;
        });

        let (_note_tx, note_rx) = mpsc::channel::<(String, String, Map<String, Value>)>(4);
        let mw = MockWire::dial(gw_addr, &dev_key, &ctrl.static_key.public, SITE_ID).await;
        let mw_close = mw.close_tx.clone();
        tokio::spawn(async move {
            mw.serve_mock_ubus_full(note_rx, move |obj, method, _args| match (obj, method) {
                ("headwire.device", "info") => {
                    let mut m = Map::new();
                    m.insert("board".to_string(), json!("mock-gw"));
                    m.insert("ports".to_string(), json!([]));
                    m.insert("radios".to_string(), json!([]));
                    m.insert("firmware_version".to_string(), json!("25.12.5"));
                    (Some(m), 0, false)
                }
                ("headwire.device", "telemetry") => {
                    let mut m = Map::new();
                    m.insert("memavailable_kb".to_string(), json!(32_768));
                    m.insert("oom_kill_count".to_string(), json!(0));
                    m.insert("rstp_tc_count".to_string(), json!(1));
                    m.insert("firmware_version".to_string(), json!("25.12.5"));
                    (Some(m), 0, false)
                }
                ("headwire.fabric", "status") => {
                    let mut m = Map::new();
                    m.insert("is_root".to_string(), json!(true));
                    m.insert("path_cost".to_string(), json!(0));
                    m.insert("hop_count".to_string(), json!(0));
                    m.insert("uplink_state".to_string(), json!("wired"));
                    (Some(m), 0, false)
                }
                ("headwire.safety", "status") => {
                    let mut m = Map::new();
                    m.insert("confirm_pending".to_string(), json!(false));
                    (Some(m), 0, false)
                }
                ("headwire.upgrade", "stage_begin")
                | ("headwire.upgrade", "stage_chunk")
                | ("headwire.upgrade", "stage_finish") => {
                    let mut m = Map::new();
                    m.insert("path".to_string(), json!("/tmp/headwire-upgrade.bin"));
                    (Some(m), 0, false)
                }
                ("headwire.upgrade", "flash") => (Some(Map::new()), 0, false),
                _ => (None, 0, false),
            })
            .await;
        });

        tokio::time::timeout(Duration::from_secs(5), async {
            while ctrl.connected_wires().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("wire did not connect");

        // GET /api/telemetry?collect=true polls live data and persists snapshot.
        let tel: Value = client
            .get(format!("{base}/api/telemetry?collect=true"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(tel["snapshots"].as_array().unwrap().len(), 1);
        assert_eq!(tel["snapshots"][0]["wire_id"], p.wire_id);
        assert_eq!(tel["snapshots"][0]["memavailable_kb"], 32_768);

        // GET /metrics returns Prometheus 0.0.4 text.
        let metrics_resp = client.get(format!("{base}/metrics")).send().await.unwrap();
        assert_eq!(metrics_resp.status(), StatusCode::OK);
        assert_eq!(
            metrics_resp
                .headers()
                .get(header::CONTENT_TYPE)
                .unwrap()
                .to_str()
                .unwrap(),
            "text/plain; version=0.0.4; charset=utf-8"
        );
        let metrics_text = metrics_resp.text().await.unwrap();
        assert!(metrics_text.contains(&format!(
            "headwire_mem_available_bytes{{wire_id=\"{}\"}} 33554432",
            p.wire_id
        )));

        // GET /api/upgrades and 404 on unknown run_id.
        let list_empty: Value = client
            .get(format!("{base}/api/upgrades"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(list_empty["runs"], json!([]));

        let missing = client
            .get(format!("{base}/api/upgrades/no-such-run"))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        // POST /api/upgrades/start returns 202 Accepted; second concurrent start returns 409 Conflict;
        // POST /api/upgrades/abort aborts the active run cleanly.
        let (sk, pub_pem) = headwire_proto::cosign::generate_test_cosign_keypair();
        let img_bytes = b"http-test-image-bytes";
        let img_path = dir.path().join("fw-http.bin");
        std::fs::write(&img_path, img_bytes).unwrap();
        let sha = hex::encode(Sha256::digest(img_bytes));
        let bundle = headwire_proto::cosign::sign_cosign_bundle(&sk, img_bytes).unwrap();
        let bundle_path = dir.path().join("fw-http.bin.sigstore.json");
        std::fs::write(&bundle_path, bundle.as_bytes()).unwrap();

        let start_resp = client
            .post(format!("{base}/api/upgrades/start"))
            .json(&json!({
                "target_release": "25.12.6",
                "cosign_pub_pem": pub_pem,
                "health_gate_secs": 30,
                "reconnect_timeout_secs": 60,
                "local_images": {
                    "default": {
                        "path": img_path,
                        "sha256": sha,
                        "bundle_path": bundle_path
                    }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(start_resp.status(), StatusCode::ACCEPTED);
        let started: Value = start_resp.json().await.unwrap();
        let run_id = started["run_id"].as_str().unwrap().to_string();

        // Second start while active must return 409 Conflict.
        let conflict_resp = client
            .post(format!("{base}/api/upgrades/start"))
            .json(&json!({ "target_release": "25.12.6" }))
            .send()
            .await
            .unwrap();
        assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);

        // GET /api/upgrades/:run_id returns the run.
        let fetched = client
            .get(format!("{base}/api/upgrades/{run_id}"))
            .send()
            .await
            .unwrap();
        assert_eq!(fetched.status(), StatusCode::OK);
        let fetched_body: Value = fetched.json().await.unwrap();
        assert_eq!(fetched_body["run_id"], run_id);

        // POST /api/upgrades/abort aborts the active run (since mock stays on 25.12.5 during health gate).
        let abort_resp: Value = client
            .post(format!("{base}/api/upgrades/abort"))
            .json(&json!({ "run_id": run_id }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(abort_resp["aborted"], true);

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let run: Value = client
                    .get(format!("{base}/api/upgrades/{run_id}"))
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if run["state"] == "aborted" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("upgrade run did not transition to aborted");

        let list_after: Value = client
            .get(format!("{base}/api/upgrades"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(list_after["runs"].as_array().unwrap().len(), 1);

        let _ = mw_close.send(true);
        let _ = gw_shutdown.send(true);
        let _ = http_shutdown.send(true);
        http_server.await.unwrap();
        ctrl.close();
    }

    #[tokio::test]
    async fn http_cluster_error_mappings_and_single_node_routes() {
        let no_quorum = anyhow::Error::from(crate::raft::NoQuorumError("no leader".to_string()))
            .context("approve wire abc");
        let err_503 = ApiError::from_anyhow(no_quorum, StatusCode::BAD_REQUEST);
        assert_eq!(err_503.0, StatusCode::SERVICE_UNAVAILABLE);

        let bad_size = anyhow::Error::from(crate::raft::InvalidClusterSizeError(
            "must be 1, 3, or 5".to_string(),
        ))
        .context("promote voters");
        let err_400 = ApiError::from_anyhow(bad_size, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(err_400.0, StatusCode::BAD_REQUEST);

        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: "single-cluster-http".to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );
        let (base, http_shutdown, http_server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        let st: Value = client
            .get(format!("{base}/api/cluster"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(st["enabled"], false);
        assert_eq!(st["clustered"], false);
        assert_eq!(st["is_leader"], true);
        assert_eq!(st["role"], "single");

        let add = client
            .post(format!("{base}/api/cluster/add-member"))
            .json(&json!({
                "node_id": 2,
                "pubkey": "00".repeat(32),
                "mgmt_endpoint": "127.0.0.1:7788",
                "raft_addr": "127.0.0.1:7789",
                "http_addr": "127.0.0.1:8080"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(add.status(), StatusCode::BAD_REQUEST);

        let promote = client
            .post(format!("{base}/api/cluster/promote-voters"))
            .json(&json!({ "voter_ids": [1, 2, 3] }))
            .send()
            .await
            .unwrap();
        assert_eq!(promote.status(), StatusCode::BAD_REQUEST);

        let remove = client
            .post(format!("{base}/api/cluster/remove-member"))
            .json(&json!({ "node_id": 2, "head_id": "aabbccddeeff" }))
            .send()
            .await
            .unwrap();
        assert_eq!(remove.status(), StatusCode::BAD_REQUEST);

        let step = client
            .post(format!("{base}/api/cluster/step-down"))
            .send()
            .await
            .unwrap();
        assert_eq!(step.status(), StatusCode::BAD_REQUEST);

        let _ = http_shutdown.send(true);
        http_server.await.unwrap();
        ctrl.close();
    }

    #[tokio::test]
    async fn http_cluster_routes_three_node_lifecycle_and_error_codes() {
        const SITE_ID: &str = "http-cluster-site";

        async fn free_addr() -> String {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().to_string()
        }

        struct Node {
            _dir: TempDir,
            ctrl: Arc<Controller>,
            base: String,
            gw_addr: String,
            raft_addr: String,
            shutdown_tx: watch::Sender<bool>,
            serve_task: tokio::task::JoinHandle<Result<()>>,
            http_task: tokio::task::JoinHandle<()>,
        }

        async fn spawn_node(node_id: u64, bootstrap: bool) -> Node {
            let dir = TempDir::new().unwrap();
            let gw_addr = free_addr().await;
            let raft_addr = free_addr().await;
            let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let http_addr = http_listener.local_addr().unwrap().to_string();

            let ctrl = Arc::new(
                Controller::open(Config {
                    state_dir: dir.path().to_path_buf(),
                    site_id: SITE_ID.to_string(),
                    device: None,
                    device_for: None,
                    disable_discovery: true,
                    cluster: Some(crate::raft::ClusterConfig {
                        node_id,
                        site_id: SITE_ID.to_string(),
                        state_dir: dir.path().to_path_buf(),
                        raft_listen: raft_addr.clone(),
                        raft_advertise: raft_addr.clone(),
                        http_advertise: http_addr.clone(),
                        mgmt_advertise: gw_addr.clone(),
                        head_pubkey: [0u8; 32],
                        bootstrap,
                    }),
                })
                .await
                .unwrap(),
            );

            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            let serve_ctrl = Arc::clone(&ctrl);
            let gw = gw_addr.clone();
            let serve_task = tokio::spawn(async move { serve_ctrl.serve(&gw, shutdown_rx).await });

            let mut http_rx = shutdown_tx.subscribe();
            let app = router(Arc::clone(&ctrl));
            let http_task = tokio::spawn(async move {
                axum::serve(http_listener, app)
                    .with_graceful_shutdown(async move {
                        let _ = http_rx.wait_for(|done| *done).await;
                    })
                    .await
                    .unwrap();
            });

            Node {
                _dir: dir,
                ctrl,
                base: format!("http://{http_addr}"),
                gw_addr,
                raft_addr,
                shutdown_tx,
                serve_task,
                http_task,
            }
        }

        async fn stop_node(n: Node) {
            let _ = n.shutdown_tx.send(true);
            n.ctrl.close();
            let _ = tokio::time::timeout(Duration::from_secs(5), n.serve_task).await;
            let _ = tokio::time::timeout(Duration::from_secs(5), n.http_task).await;
        }

        let n1 = spawn_node(1, true).await;
        let n2 = spawn_node(2, false).await;
        let n3 = spawn_node(3, false).await;
        let client = reqwest::Client::new();

        tokio::time::timeout(Duration::from_secs(5), async {
            while !n1.ctrl.is_leader() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("node 1 did not bootstrap as leader");

        let st1: Value = client
            .get(format!("{}/api/cluster", n1.base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(st1["enabled"], true);
        assert_eq!(st1["clustered"], true);
        assert_eq!(st1["is_leader"], true);
        assert_eq!(st1["node_id"], 1);
        assert_eq!(st1["voters"], json!([1]));

        for (id, node) in [(2u64, &n2), (3u64, &n3)] {
            let r = client
                .post(format!("{}/api/cluster/add-member", n1.base))
                .json(&json!({
                    "node_id": id,
                    "pubkey": hex::encode(node.ctrl.static_key.public),
                    "mgmt_endpoint": node.gw_addr,
                    "raft_addr": node.raft_addr,
                    "http_addr": node.base.trim_start_matches("http://"),
                    "by": "http-test"
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK);
        }

        // Even voter count must return 400 Bad Request.
        let bad_promote = client
            .post(format!("{}/api/cluster/promote-voters", n1.base))
            .json(&json!({ "voter_ids": [1, 2] }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_promote.status(), StatusCode::BAD_REQUEST);

        // Odd voter count (3) succeeds.
        let ok_promote = client
            .post(format!("{}/api/cluster/promote-voters", n1.base))
            .json(&json!({ "voter_ids": [1, 2, 3] }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_promote.status(), StatusCode::OK);
        let promoted: Value = ok_promote.json().await.unwrap();
        assert_eq!(promoted["voters"], json!([1, 2, 3]));

        // Removing a voter that would leave 2 voters must return 400 Bad Request.
        let hid3 = hex::encode(crate::registry::wire_id(&n3.ctrl.static_key.public));
        let bad_remove = client
            .post(format!("{}/api/cluster/remove-member", n1.base))
            .json(&json!({
                "node_id": 3,
                "head_id": hid3,
                "by": "http-test"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_remove.status(), StatusCode::BAD_REQUEST);

        // Step down transfers leadership cleanly.
        let step = client
            .post(format!("{}/api/cluster/step-down", n1.base))
            .send()
            .await
            .unwrap();
        assert_eq!(step.status(), StatusCode::OK);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !n2.ctrl.is_leader() && !n3.ctrl.is_leader() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("no new leader after step-down");

        // Lose quorum (stop 2 of 3 nodes): replicated writes must return 503 Service Unavailable.
        stop_node(n2).await;
        stop_node(n3).await;
        let no_quorum = client
            .post(format!("{}/api/wires/approve", n1.base))
            .json(&json!({ "wire_id": "aabbccddeeff" }))
            .send()
            .await
            .unwrap();
        assert_eq!(no_quorum.status(), StatusCode::SERVICE_UNAVAILABLE);

        stop_node(n1).await;
    }

    #[tokio::test]
    async fn http_intent_history_and_rollback() {
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: "history-test".to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let (base, shutdown_tx, server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        // Before setup: empty history and null current_generation.
        let empty_resp = client
            .get(format!("{base}/api/intent/history"))
            .send()
            .await
            .unwrap();
        assert_eq!(empty_resp.status(), StatusCode::OK);
        let empty_body: Value = empty_resp.json().await.unwrap();
        assert!(empty_body["current_generation"].is_null());
        assert_eq!(empty_body["generations"], json!([]));

        // Propose initial intent and apply two HTTP updates.
        let it = Intent {
            site: Site {
                site_id: "history-test".to_string(),
                name: "Initial Site".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 99,
                ..Default::default()
            },
            wires: vec![Wire {
                wire_id: "a1b2c3d4e5f6".to_string(),
                pubkey: "k1".to_string(),
                name: "gw-1".to_string(),
                wan_port: "eth1".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let gen1 = ctrl.intent.propose(&it, "tester", "initial setup").unwrap();

        let join_resp = client
            .post(format!("{base}/api/wifi/join"))
            .json(&json!({
                "device": "5g",
                "ssid": "CafeNet",
                "security": "psk2",
                "passphrase": "cafe-passphrase-123",
                "untrusted": true,
                "captive_portal": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(join_resp.status(), StatusCode::OK);
        let gen2 = join_resp.json::<Value>().await.unwrap()["generation"]
            .as_i64()
            .unwrap();
        assert!(gen2 > gen1);

        let cp_resp = client
            .post(format!("{base}/api/wifi/captive-portal"))
            .json(&json!({ "enabled": true }))
            .send()
            .await
            .unwrap();
        assert_eq!(cp_resp.status(), StatusCode::OK);
        let gen3 = cp_resp.json::<Value>().await.unwrap()["generation"]
            .as_i64()
            .unwrap();
        assert!(gen3 > gen2);

        // History lists all 3 generations newest-first.
        let hist_resp = client
            .get(format!("{base}/api/intent/history"))
            .send()
            .await
            .unwrap();
        assert_eq!(hist_resp.status(), StatusCode::OK);
        let hist: Value = hist_resp.json().await.unwrap();
        assert_eq!(hist["current_generation"], gen3);
        let gens = hist["generations"].as_array().unwrap();
        assert_eq!(gens.len(), 3);
        assert_eq!(gens[0]["generation"], gen3);
        assert_eq!(gens[1]["generation"], gen2);
        assert_eq!(gens[2]["generation"], gen1);
        assert_eq!(gens[2]["note"], "initial setup");
        assert!(!gens[0]["created_at"].as_str().unwrap().is_empty());

        // ?limit=2 restricts result count, and ?limit=0 clamps to 1.
        let limited: Value = client
            .get(format!("{base}/api/intent/history?limit=2"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(limited["generations"].as_array().unwrap().len(), 2);

        let clamped_min: Value = client
            .get(format!("{base}/api/intent/history?limit=0"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(clamped_min["generations"].as_array().unwrap().len(), 1);

        // Rollback to gen1 bumps current generation to gen4 and restores gen1's state.
        let rb_resp = client
            .post(format!("{base}/api/intent/rollback"))
            .json(&json!({ "generation": gen1 }))
            .send()
            .await
            .unwrap();
        assert_eq!(rb_resp.status(), StatusCode::OK);
        let rb_body: Value = rb_resp.json().await.unwrap();
        let gen4 = rb_body["generation"].as_i64().unwrap();
        assert!(gen4 > gen3);
        assert_eq!(rb_body["rolled_back_to"], gen1);
        assert_eq!(rb_body["status"], "ok");

        let (cur_intent, cur_gen) = ctrl.intent.current().unwrap();
        assert_eq!(cur_gen, gen4);
        assert!(cur_intent.wires[0].uplinks.is_empty());

        let post_hist: Value = client
            .get(format!("{base}/api/intent/history"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(post_hist["current_generation"], gen4);
        let post_gens = post_hist["generations"].as_array().unwrap();
        assert_eq!(post_gens.len(), 4);
        assert_eq!(post_gens[0]["generation"], gen4);
        assert_eq!(
            post_gens[0]["note"],
            format!("rollback to generation {gen1}")
        );

        // Rolling back to a nonexistent generation returns 400 Bad Request.
        let bad_rb = client
            .post(format!("{base}/api/intent/rollback"))
            .json(&json!({ "generation": 9999 }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_rb.status(), StatusCode::BAD_REQUEST);

        let _ = shutdown_tx.send(true);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn http_networks_multi_ssid_enterprise_open_txpower_and_ports() {
        const SITE_ID: &str = "http-networks-site";
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: SITE_ID.to_string(),
                device: Some(crate::render::Device {
                    board: "test-ap".to_string(),
                    ports: vec![
                        crate::render::Port {
                            name: "eth0".to_string(),
                            role: "wan".to_string(),
                        },
                        crate::render::Port {
                            name: "lan1".to_string(),
                            role: "lan".to_string(),
                        },
                        crate::render::Port {
                            name: "lan2".to_string(),
                            role: "lan".to_string(),
                        },
                        crate::render::Port {
                            name: "eth1".to_string(),
                            role: "lan".to_string(),
                        },
                    ],
                    radios: vec![
                        crate::render::Radio {
                            name: "radio0".to_string(),
                            path: "p0".to_string(),
                            band: "2g".to_string(),
                        },
                        crate::render::Radio {
                            name: "radio1".to_string(),
                            path: "p1".to_string(),
                            band: "5g".to_string(),
                        },
                    ],
                    ..Default::default()
                }),
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let (base, http_shutdown, http_server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        // Before any intent generation: GET /api/networks returns empty snapshot.
        let empty: Value = client
            .get(format!("{base}/api/networks"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(empty["generation"].is_null());
        assert_eq!(empty["networks"], json!([]));
        assert_eq!(empty["wires"], json!([]));

        // Seed initial single-LAN intent with one SSID (vlan=0) and one uplink device eth1.
        let wid = "a1b2c3d4e5f6";
        let initial = Intent {
            site: Site {
                site_id: SITE_ID.to_string(),
                name: "Office".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 4094,
                ..Default::default()
            },
            ssids: vec![crate::intent::Ssid {
                name: "HomeNet".to_string(),
                vlan: 0,
                passphrase: "home-password-123".to_string(),
                security: "sae-mixed".to_string(),
                ..Default::default()
            }],
            wires: vec![Wire {
                wire_id: wid.to_string(),
                pubkey: "pk-1".to_string(),
                name: "gw-1".to_string(),
                uplinks: vec![crate::intent::Uplink {
                    name: "wan".to_string(),
                    kind: UplinkKind::Ethernet,
                    device: "eth1".to_string(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let gen1 = ctrl.intent.propose(&initial, "tester", "initial").unwrap();

        let snap1: Value = client
            .get(format!("{base}/api/networks"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(snap1["generation"], gen1);
        assert_eq!(snap1["networks"].as_array().unwrap().len(), 1);
        assert_eq!(snap1["networks"][0]["name"], "HomeNet");
        assert_eq!(snap1["networks"][0]["vlan"], 0);
        assert_eq!(snap1["networks"][0]["has_passphrase"], true);
        assert_eq!(snap1["networks"][0]["txpower"], "auto");
        assert!(snap1["networks"][0].get("passphrase").is_none());
        assert_eq!(snap1["wires"][0]["wan_port"], "eth1");
        // eth0 has role=wan and eth1 is the uplink device, so only lan1/lan2 are available.
        assert_eq!(
            snap1["wires"][0]["available_ports"],
            json!(["lan1", "lan2"])
        );

        // Add 2nd SSID (Enterprise RADIUS): promotes HomeNet to VLAN 10 and allocates VLAN 20.
        let r_ent = client
            .post(format!("{base}/api/networks"))
            .json(&json!({
                "name": "Corp 802.1X",
                "security": "wpa3",
                "radius_server": "192.0.2.20",
                "radius_port": 1812,
                "radius_secret": "super-radius-secret",
                "txpower": "medium",
                "bands": ["5g"],
                "isolate": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_ent.status(), StatusCode::OK);
        let ent_body: Value = r_ent.json().await.unwrap();
        assert_eq!(ent_body["name"], "Corp 802.1X");
        assert_eq!(ent_body["status"], "ok");

        // Add 3rd SSID (Open) with expert dBm.
        let r_open = client
            .post(format!("{base}/api/networks"))
            .json(&json!({
                "name": "Guest Open",
                "security": "none",
                "txpower_dbm": 12,
                "bands": ["2g"],
                "isolate": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_open.status(), StatusCode::OK);

        // Inspect GET /api/networks: no raw secrets/passphrases leaked.
        let snap2_raw = client
            .get(format!("{base}/api/networks"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(!snap2_raw.contains("home-password-123"));
        assert!(!snap2_raw.contains("super-radius-secret"));
        let snap2: Value = serde_json::from_str(&snap2_raw).unwrap();
        let nets = snap2["networks"].as_array().unwrap();
        assert_eq!(nets.len(), 3);
        assert_eq!(nets[0]["name"], "HomeNet");
        assert_eq!(nets[0]["vlan"], 10);
        assert_eq!(nets[1]["name"], "Corp 802.1X");
        assert_eq!(nets[1]["vlan"], 20);
        assert_eq!(nets[1]["has_radius_secret"], true);
        assert_eq!(nets[1]["radius_server"], "192.0.2.20");
        assert_eq!(nets[1]["radius_port"], 1812);
        assert_eq!(nets[1]["txpower"], "medium");
        assert_eq!(nets[2]["name"], "Guest Open");
        assert_eq!(nets[2]["vlan"], 21);
        assert_eq!(nets[2]["has_passphrase"], false);
        assert_eq!(nets[2]["has_radius_secret"], false);
        assert_eq!(nets[2]["txpower_dbm"], 12);
        assert_eq!(nets[2]["isolate"], true);

        // Edit Enterprise SSID omitting radius_secret: preserves secret.
        let r_edit_ent = client
            .post(format!("{base}/api/networks"))
            .json(&json!({
                "original_name": "Corp 802.1X",
                "name": "Corp Staff",
                "security": "wpa3-mixed",
                "radius_server": "192.0.2.21",
                "radius_secret": ""
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_edit_ent.status(), StatusCode::OK);
        let (cur_it, _) = ctrl.intent.current().unwrap();
        let edited_ent = cur_it
            .ssids
            .iter()
            .find(|s| s.name == "Corp Staff")
            .unwrap();
        assert_eq!(
            edited_ent.radius_secret.as_deref(),
            Some("super-radius-secret")
        );
        assert_eq!(edited_ent.radius_server.as_deref(), Some("192.0.2.21"));
        assert_eq!(edited_ent.radius_port, Some(1812));
        assert_eq!(edited_ent.txpower.as_deref(), Some("medium"));

        // Edit PSK SSID omitting passphrase: preserves passphrase and updates txpower to auto.
        let r_edit_psk = client
            .post(format!("{base}/api/networks"))
            .json(&json!({
                "original_name": "HomeNet",
                "name": "HomeNet",
                "security": "sae",
                "txpower": "auto"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_edit_psk.status(), StatusCode::OK);
        let (cur_it2, _) = ctrl.intent.current().unwrap();
        let edited_psk = cur_it2.ssids.iter().find(|s| s.name == "HomeNet").unwrap();
        assert_eq!(edited_psk.passphrase, "home-password-123");
        assert_eq!(edited_psk.security, "sae");

        // Assign lan1 -> Corp Staff and lan2 -> Guest Open.
        let p1 = client
            .post(format!("{base}/api/networks/ports"))
            .json(&json!({
                "wire_id": wid,
                "port": "lan1",
                "network": "Corp Staff"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(p1.status(), StatusCode::OK);
        let p1_body: Value = p1.json().await.unwrap();
        assert_eq!(p1_body["network"], "Corp Staff");

        let p2 = client
            .post(format!("{base}/api/networks/ports"))
            .json(&json!({
                "wire_id": wid,
                "port": "lan2",
                "network": "Guest Open"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(p2.status(), StatusCode::OK);

        let snap3: Value = client
            .get(format!("{base}/api/networks"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            snap3["wires"][0]["port_assignments"],
            json!({ "lan1": "Corp Staff", "lan2": "Guest Open" })
        );
        let corp_net = snap3["networks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == "Corp Staff")
            .unwrap();
        assert_eq!(
            corp_net["assigned_ports"],
            json!([{ "wire_id": wid, "wire_name": "gw-1", "port": "lan1" }])
        );

        // Unassign lan1.
        let p_unassign = client
            .post(format!("{base}/api/networks/ports"))
            .json(&json!({
                "wire_id": wid,
                "port": "lan1",
                "network": ""
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(p_unassign.status(), StatusCode::OK);
        let p_unassign_body: Value = p_unassign.json().await.unwrap();
        assert!(p_unassign_body["network"].is_null());

        // Delete Guest Open: detaches lan2 automatically.
        let r_del = client
            .post(format!("{base}/api/networks/delete"))
            .json(&json!({ "name": "Guest Open" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_del.status(), StatusCode::OK);
        let del_body: Value = r_del.json().await.unwrap();
        assert_eq!(del_body["deleted"], "Guest Open");
        assert_eq!(del_body["status"], "ok");

        let snap4: Value = client
            .get(format!("{base}/api/networks"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(snap4["networks"].as_array().unwrap().len(), 2);
        assert_eq!(snap4["wires"][0]["port_assignments"], json!({}));

        // Reject assigning a port to the WAN uplink device.
        let bad_port = client
            .post(format!("{base}/api/networks/ports"))
            .json(&json!({
                "wire_id": wid,
                "port": "eth1",
                "network": "Corp Staff"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_port.status(), StatusCode::BAD_REQUEST);

        let _ = http_shutdown.send(true);
        http_server.await.unwrap();
        ctrl.close();
    }

    #[tokio::test]
    async fn http_networks_iot_and_guest_defaults_toggle_ports_render_and_delete() {
        const SITE_ID: &str = "http-iot-guest-site";
        let dir = TempDir::new().unwrap();
        let dev = crate::render::Device {
            board: "test-gw".to_string(),
            ports: vec![
                crate::render::Port {
                    name: "eth0".to_string(),
                    role: "wan".to_string(),
                },
                crate::render::Port {
                    name: "lan1".to_string(),
                    role: "lan".to_string(),
                },
                crate::render::Port {
                    name: "lan2".to_string(),
                    role: "lan".to_string(),
                },
            ],
            radios: vec![
                crate::render::Radio {
                    name: "radio0".to_string(),
                    path: "p0".to_string(),
                    band: "2g".to_string(),
                },
                crate::render::Radio {
                    name: "radio1".to_string(),
                    path: "p1".to_string(),
                    band: "5g".to_string(),
                },
            ],
            ..Default::default()
        };
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: SITE_ID.to_string(),
                device: Some(dev.clone()),
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );

        let (base, http_shutdown, http_server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        let wid = "a1b2c3d4e5f6";
        let initial = Intent {
            site: Site {
                site_id: SITE_ID.to_string(),
                name: "Home".to_string(),
                domain: "lan".to_string(),
                country: "US".to_string(),
                mgmt_vlan: 99,
                ..Default::default()
            },
            ssids: vec![crate::intent::Ssid {
                name: "HomeMain".to_string(),
                vlan: 0,
                passphrase: "main-password-123".to_string(),
                security: "sae-mixed".to_string(),
                ..Default::default()
            }],
            wires: vec![Wire {
                wire_id: wid.to_string(),
                pubkey: "pk-1".to_string(),
                name: "gw-1".to_string(),
                wan_port: "eth0".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        ctrl.intent.propose(&initial, "tester", "initial").unwrap();

        // Create IoT network with minimal fields -> automagical defaults.
        let r_iot = client
            .post(format!("{base}/api/networks"))
            .json(&json!({
                "name": "SmartHome",
                "kind": "iot",
                "security": "psk2",
                "passphrase": "iot-password-123"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_iot.status(), StatusCode::OK);

        // Create Guest network with minimal fields (and attempt mdns_reflect: true -> forced false).
        let r_guest = client
            .post(format!("{base}/api/networks"))
            .json(&json!({
                "name": "Visitors",
                "kind": "guest",
                "security": "none",
                "mdns_reflect": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_guest.status(), StatusCode::OK);

        let snap: Value = client
            .get(format!("{base}/api/networks"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let nets = snap["networks"].as_array().unwrap();
        assert_eq!(nets.len(), 3);

        let main = nets.iter().find(|n| n["name"] == "HomeMain").unwrap();
        let iot = nets.iter().find(|n| n["name"] == "SmartHome").unwrap();
        let guest = nets.iter().find(|n| n["name"] == "Visitors").unwrap();

        assert_eq!(main["kind"], "main");
        assert_eq!(main["vlan"], 10);
        assert_eq!(main["internet"], true);
        assert_eq!(main["mdns_reflect"], false);
        assert_eq!(main["allow_from_main"], false);
        assert_eq!(main["isolate"], false);
        assert_eq!(main["ipv4_subnet"], crate::render::ipv4_subnet(SITE_ID, 10));

        let iot_vlan = iot["vlan"].as_i64().unwrap() as i32;
        assert!(iot_vlan >= 30, "expected iot vlan >= 30, got {iot_vlan}");
        assert_eq!(iot["kind"], "iot");
        assert_eq!(iot["internet"], true);
        assert_eq!(iot["mdns_reflect"], true);
        assert_eq!(iot["allow_from_main"], true);
        assert_eq!(iot["isolate"], false);
        assert_eq!(
            iot["ipv4_subnet"],
            crate::render::ipv4_subnet(SITE_ID, iot_vlan)
        );

        let guest_vlan = guest["vlan"].as_i64().unwrap() as i32;
        assert!(
            guest_vlan >= 40,
            "expected guest vlan >= 40, got {guest_vlan}"
        );
        assert_eq!(guest["kind"], "guest");
        assert_eq!(guest["internet"], true);
        assert_eq!(guest["mdns_reflect"], false);
        assert_eq!(guest["allow_from_main"], false);
        assert_eq!(guest["isolate"], true);
        assert_eq!(
            guest["ipv4_subnet"],
            crate::render::ipv4_subnet(SITE_ID, guest_vlan)
        );

        // Toggle IoT to local-only (internet: false), preserving other IoT defaults.
        let r_toggle = client
            .post(format!("{base}/api/networks"))
            .json(&json!({
                "original_name": "SmartHome",
                "name": "SmartHome",
                "security": "psk2",
                "internet": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r_toggle.status(), StatusCode::OK);

        let snap_after_toggle: Value = client
            .get(format!("{base}/api/networks"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let iot2 = snap_after_toggle["networks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == "SmartHome")
            .unwrap();
        assert_eq!(iot2["kind"], "iot");
        assert_eq!(iot2["internet"], false);
        assert_eq!(iot2["mdns_reflect"], true);
        assert_eq!(iot2["allow_from_main"], true);
        assert_eq!(iot2["isolate"], false);

        // Assign Ethernet ports lan1 -> SmartHome (IoT), lan2 -> Visitors (Guest).
        let p_iot = client
            .post(format!("{base}/api/networks/ports"))
            .json(&json!({
                "wire_id": wid,
                "port": "lan1",
                "network": "SmartHome"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(p_iot.status(), StatusCode::OK);
        let p_guest = client
            .post(format!("{base}/api/networks/ports"))
            .json(&json!({
                "wire_id": wid,
                "port": "lan2",
                "network": "Visitors"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(p_guest.status(), StatusCode::OK);

        // Render and verify firewall, mDNS reflector, Wi-Fi isolation, and port isolation.
        let (cur, cur_gen) = ctrl.intent.current().unwrap();
        let files = crate::render::render(&cur, &cur.wires[0], &dev, cur_gen).unwrap();
        let fw = std::str::from_utf8(files.get("gateway/firewall").unwrap()).unwrap();
        let iot_zone = cur
            .zones
            .iter()
            .find(|z| z.vlans.contains(&iot_vlan))
            .unwrap();
        let guest_zone = cur
            .zones
            .iter()
            .find(|z| z.vlans.contains(&guest_vlan))
            .unwrap();
        let main_zone = cur.zones.iter().find(|z| z.vlans.contains(&10)).unwrap();

        assert!(fw.contains(&format!(
            "option src '{}'\n\toption dest '{}'",
            main_zone.name, iot_zone.name
        )));
        assert!(!fw.contains(&format!(
            "option src '{}'\n\toption dest '{}'",
            iot_zone.name, main_zone.name
        )));
        assert!(!fw.contains(&format!(
            "option src '{}'\n\toption dest 'wan'",
            iot_zone.name
        )));
        assert!(fw.contains(&format!(
            "option name 'Reject-Guest-to-Private-{}-v4'",
            guest_zone.name
        )));
        assert!(fw.contains(&format!(
            "option name 'Reject-Guest-to-Private-{}-v6'",
            guest_zone.name
        )));
        assert!(fw.contains(&format!("option name 'allow-mdns-{}'", main_zone.name)));
        assert!(fw.contains(&format!("option name 'allow-mdns-{}'", iot_zone.name)));
        assert!(!fw.contains(&format!("allow-mdns-{}", guest_zone.name)));

        let avahi = std::str::from_utf8(files.get("gateway/avahi-daemon.conf").unwrap()).unwrap();
        assert!(avahi.contains(&format!(
            "allow-interfaces=br-fabric.10,br-fabric.{iot_vlan}\n"
        )));
        assert!(!avahi.contains(&format!("br-fabric.{guest_vlan}")));

        let hw = std::str::from_utf8(files.get("config/headwire").unwrap()).unwrap();
        let guest_prof_name = cur
            .port_profiles
            .iter()
            .find(|p| p.pvid == guest_vlan)
            .unwrap()
            .name
            .clone();
        let iot_prof_name = cur
            .port_profiles
            .iter()
            .find(|p| p.pvid == iot_vlan)
            .unwrap()
            .name
            .clone();
        let guest_prof_blk = hw
            .split(&format!("config profile '{guest_prof_name}'"))
            .nth(1)
            .unwrap()
            .split("config profile")
            .next()
            .unwrap();
        assert!(guest_prof_blk.contains("option isolated '1'"));
        let iot_prof_blk = hw
            .split(&format!("config profile '{iot_prof_name}'"))
            .nth(1)
            .unwrap()
            .split("config profile")
            .next()
            .unwrap();
        assert!(!iot_prof_blk.contains("option isolated"));

        let wifi = std::str::from_utf8(files.get("config/wireless").unwrap()).unwrap();
        let guest_wifi_blk = wifi
            .split("option ssid 'Visitors'")
            .nth(1)
            .unwrap()
            .split("config wifi-iface")
            .next()
            .unwrap();
        assert!(guest_wifi_blk.contains("option isolate '1'"));

        // Delete IoT and Guest networks: orphaned Zones and PortProfiles cleaned up, main intact.
        for del_name in ["SmartHome", "Visitors"] {
            let r_del = client
                .post(format!("{base}/api/networks/delete"))
                .json(&json!({ "name": del_name }))
                .send()
                .await
                .unwrap();
            assert_eq!(r_del.status(), StatusCode::OK);
        }
        let (after_del, _) = ctrl.intent.current().unwrap();
        assert_eq!(after_del.ssids.len(), 1);
        assert_eq!(after_del.ssids[0].name, "HomeMain");
        assert_eq!(after_del.zones.len(), 1);
        assert_eq!(after_del.zones[0].vlans, vec![10]);
        assert!(!after_del
            .port_profiles
            .iter()
            .any(|p| p.pvid == iot_vlan || p.pvid == guest_vlan));
        assert!(after_del.port_profiles.iter().any(|p| p.pvid == 10));
        assert!(after_del.wires[0].ports.is_empty());

        let _ = http_shutdown.send(true);
        http_server.await.unwrap();
        ctrl.close();
    }

    #[tokio::test]
    async fn http_security_headers_body_limit_and_wire_pending() {
        let dir = TempDir::new().unwrap();
        let ctrl = Arc::new(
            Controller::open(Config {
                state_dir: dir.path().to_path_buf(),
                site_id: "http-hardening".to_string(),
                device: None,
                device_for: None,
                disable_discovery: true,
                cluster: None,
            })
            .await
            .unwrap(),
        );
        let (base, shutdown_tx, server) = spawn_http(Arc::clone(&ctrl)).await;
        let client = reqwest::Client::new();

        for path in ["/", "/api/status"] {
            let resp = client.get(format!("{base}{path}")).send().await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "GET {path}");
            let h = resp.headers();
            assert_eq!(
                h.get("x-content-type-options")
                    .and_then(|v| v.to_str().ok()),
                Some("nosniff")
            );
            assert_eq!(
                h.get("x-frame-options").and_then(|v| v.to_str().ok()),
                Some("DENY")
            );
            assert_eq!(
                h.get("content-security-policy")
                    .and_then(|v| v.to_str().ok()),
                Some("default-src 'self'")
            );
            assert_eq!(
                h.get("cache-control").and_then(|v| v.to_str().ok()),
                Some("no-store")
            );
        }

        // Payload over 256 KiB is rejected with 413 Payload Too Large and still carries security headers.
        let oversized = format!(
            r#"{{"wire_id":"{}"}}"#,
            "a".repeat(MAX_HTTP_BODY_BYTES + 1024)
        );
        let resp = client
            .post(format!("{base}/api/wires/approve"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(oversized)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            resp.headers()
                .get("x-content-type-options")
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );

        // POST /api/wires/pending validates hex pubkey and registers pending WIRE.
        let bad = client
            .post(format!("{base}/api/wires/pending"))
            .json(&json!({ "pubkey": "not-hex" }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

        let dev_key = gateway::generate_keypair();
        let pub_hex = hex::encode(dev_key.public);
        let ok = client
            .post(format!("{base}/api/wires/pending"))
            .json(&json!({
                "pubkey": pub_hex,
                "reported_by": "neighbor",
                "observed_port": "lan1"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let body: Value = ok.json().await.unwrap();
        let wid = body["wire_id"].as_str().unwrap();
        assert_eq!(wid.len(), 12);

        let fab: Value = client
            .get(format!("{base}/api/fabric"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(fab["pending"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["wire_id"] == wid && p["pubkey"] == pub_hex));

        let _ = shutdown_tx.send(true);
        server.await.unwrap();
        ctrl.close();
    }
}
