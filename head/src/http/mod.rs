//! Local HTTP API and minimal embedded UI for offline Wi-Fi STA joining and
//! captive-portal toggling (design §5.13, §7.3).

use std::sync::Arc;

use anyhow::{Context, Result};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing::info;

use crate::controller::{Controller, NoConnectedWireError, WifiStaUpdate};
use crate::intent::NoGenerationsError;

const INDEX_HTML: &str = include_str!("index.html");

struct ApiError(StatusCode, String);

impl ApiError {
    fn from_anyhow(err: anyhow::Error, default_status: StatusCode) -> Self {
        let status = if err.chain().any(|e| e.is::<NoConnectedWireError>()) {
            StatusCode::SERVICE_UNAVAILABLE
        } else if err.chain().any(|e| e.is::<NoGenerationsError>()) {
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

/// Builds the axum [`Router`] for the local HEAD HTTP UI/API.
pub fn router(ctrl: Arc<Controller>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/status", get(status))
        .route("/api/wifi/scan", get(wifi_scan))
        .route("/api/wifi/join", post(wifi_join))
        .route("/api/wifi/captive-portal", post(wifi_captive_portal))
        .with_state(ctrl)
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

async fn status(State(ctrl): State<Arc<Controller>>) -> Result<impl IntoResponse, ApiError> {
    let snap = ctrl
        .status_snapshot()
        .map_err(|e| ApiError::from_anyhow(e, StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(Json(snap))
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

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::Value;
    use tempfile::TempDir;

    use crate::controller::Config;
    use crate::intent::{Intent, Site, Wire};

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
            })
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

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let app = router(Arc::clone(&ctrl));
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.changed().await;
                })
                .await
                .unwrap();
        });

        let client = reqwest::Client::new();
        let base = format!("http://{addr}");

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
}
