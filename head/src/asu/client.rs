//! HTTP client for OpenWrt Attended Sysupgrade (ASU) servers.

use std::fmt::Write as _;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncWrite, AsyncWriteExt};

/// Maximum JSON response body size read from ASU (8 MiB).
const MAX_JSON_BODY: usize = 8 << 20;

/// Subset of ASU's `POST /api/v1/build` body this client uses.
///
/// Deliberately omits `defaults`: §3 makes images stateless — a pure function
/// of release, target, profile, and package set — so every operator asking for
/// the same profile gets the same bytes and the cache key is the request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildRequest {
    pub version: String,
    pub target: String,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<String>,
}

/// One artefact of a completed build.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub r#type: String,
    #[serde(default)]
    pub sha256: String,
}

/// A completed ASU build response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildResult {
    #[serde(default)]
    pub request_hash: String,
    #[serde(default)]
    pub bin_dir: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub images: Vec<Image>,
    #[serde(default)]
    pub stderr: String,
}

impl BuildResult {
    /// Returns the flashable sysupgrade artefact, which is the only one the
    /// HEAD ever serves.
    pub fn sysupgrade(&self) -> Option<&Image> {
        self.images.iter().find(|img| img.r#type == "sysupgrade")
    }
}

/// A build the server refused or failed, as opposed to a server that could not
/// be reached. §2.5 publishes the former and retries the latter.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.format_message())]
pub struct BuildError {
    pub status: u16,
    pub detail: String,
    pub body: String,
}

impl BuildError {
    fn format_message(&self) -> String {
        if !self.detail.is_empty() {
            format!("build failed (status {}): {}", self.status, self.detail)
        } else {
            format!("build failed (status {}): {}", self.status, self.body)
        }
    }
}

/// Async ASU API client.
#[derive(Debug, Clone)]
pub struct Client {
    pub base_url: String,
    pub http: reqwest::Client,
    /// How often a queued build is checked. ASU returns 202 while building and
    /// 200 when done; there is no push notification.
    pub poll_interval: Duration,
}

struct Response {
    status: u16,
    body: Vec<u8>,
    result: BuildResult,
}

impl Client {
    pub fn new(base_url: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .expect("failed to build reqwest client");
        Self {
            base_url: base_url.into(),
            http,
            poll_interval: Duration::from_secs(5),
        }
    }

    /// Submits a build request and blocks until the server reports a result.
    ///
    /// A build failure is returned as a [`BuildError`] rather than a transport
    /// error: §2.5 needs the distinction because "this profile does not build"
    /// is a fact to publish about a device, while "the ASU server is
    /// unreachable" is not.
    pub async fn build(&self, req: &BuildRequest) -> Result<BuildResult> {
        let url = format!("{}/api/v1/build", self.base_url);
        let builder = self.http.post(&url).json(req);
        let res = self.do_request("POST", "/api/v1/build", builder).await?;

        // 200 means it was already built and cached server-side.
        if res.status == 200 {
            return decode_result(res);
        }

        if res.result.request_hash.is_empty() {
            bail!(
                "asu accepted the build but returned no request_hash (status {})",
                res.status
            );
        }

        self.poll(&res.result.request_hash).await
    }

    async fn poll(&self, hash: &str) -> Result<BuildResult> {
        let mut interval = tokio::time::interval(self.poll_interval);
        // Consume the immediate first tick so we wait one poll_interval first,
        // matching Go's time.NewTicker.
        interval.tick().await;

        let path = format!("/api/v1/build/{}", path_escape(hash));
        let url = format!("{}{}", self.base_url, path);

        loop {
            interval.tick().await;
            let builder = self.http.get(&url);
            let res = self.do_request("GET", &path, builder).await?;
            if res.status == 200 {
                return decode_result(res);
            }
        }
    }

    async fn do_request(
        &self,
        method: &str,
        path: &str,
        builder: reqwest::RequestBuilder,
    ) -> Result<Response> {
        let mut hres = builder
            .send()
            .await
            .with_context(|| format!("{method} {path}"))?;

        let status = hres.status().as_u16();
        let mut body = Vec::new();
        while let Some(chunk) = hres.chunk().await.with_context(|| format!("read {path}"))? {
            let remaining = MAX_JSON_BODY.saturating_sub(body.len());
            if remaining == 0 {
                break;
            }
            let take = chunk.len().min(remaining);
            body.extend_from_slice(&chunk[..take]);
        }

        // A decode failure is not fatal here: 202 and 5xx bodies vary.
        let result: BuildResult = serde_json::from_slice(&body).unwrap_or_default();

        match status {
            200 | 202 => Ok(Response {
                status,
                body,
                result,
            }),
            500..=599 => bail!("asu server error {status} on {path}: {}", truncate(&body)),
            _ => Err(BuildError {
                status,
                detail: result.detail,
                body: truncate(&body),
            }
            .into()),
        }
    }

    /// Streams an image from `/store/<bin_dir>/<name>` into `w`, verifying its
    /// SHA-256 digest against `img.sha256`.
    pub async fn download<W>(&self, res: &BuildResult, img: &Image, w: &mut W) -> Result<()>
    where
        W: AsyncWrite + Unpin,
    {
        if res.bin_dir.is_empty() {
            bail!("build result has no bin_dir, cannot locate {}", img.name);
        }

        let url = format!(
            "{}/store/{}/{}",
            self.base_url,
            path_escape(&res.bin_dir),
            path_escape(&img.name)
        );

        let mut hres = self
            .http
            .get(&url)
            .send()
            .await
            .with_context(|| format!("download {}", img.name))?;

        let status = hres.status().as_u16();
        if status != 200 {
            bail!("download {}: status {status}", img.name);
        }

        let mut hasher = Sha256::new();
        while let Some(chunk) = hres
            .chunk()
            .await
            .with_context(|| format!("download {}", img.name))?
        {
            hasher.update(&chunk);
            w.write_all(&chunk).await?;
        }
        w.flush().await?;

        let got = hex::encode(hasher.finalize());
        if !got.eq_ignore_ascii_case(&img.sha256) {
            bail!(
                "download {}: sha256 {got}, build result says {:?}",
                img.name,
                img.sha256
            );
        }

        Ok(())
    }
}

fn decode_result(res: Response) -> Result<BuildResult> {
    if res.result.images.is_empty() {
        return Err(BuildError {
            status: res.status,
            detail: "build reported complete with no images".to_string(),
            body: truncate(&res.body),
        }
        .into());
    }
    Ok(res.result)
}

fn truncate(b: &[u8]) -> String {
    const MAX: usize = 512;
    let slice = if b.len() > MAX { &b[..MAX] } else { b };
    let mut s = String::from_utf8_lossy(slice).into_owned();
    if b.len() > MAX {
        s.push_str("...");
    }
    s
}

/// Percent-encodes a single URL path segment (matching Go's `url.PathEscape`).
pub(crate) fn path_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        let safe = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_'
                    | b'.'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            );
        if safe {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}
