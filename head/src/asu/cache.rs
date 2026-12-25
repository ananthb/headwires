//! Content-addressed atomic on-disk cache for ASU sysupgrade images.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::client::{BuildRequest, BuildResult, Client, Image};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Identifies a built image by hashing the full stateless build request.
///
/// Length-prefixed rather than delimiter-joined so a package name containing
/// the delimiter cannot collide with a different package set.
pub fn cache_key(req: &BuildRequest) -> String {
    let mut pkgs = req.packages.clone();
    pkgs.sort();

    let mut hasher = Sha256::new();
    for s in [&req.version, &req.target, &req.profile] {
        hasher.update(format!("{}:{}", s.len(), s).as_bytes());
    }
    for p in &pkgs {
        hasher.update(format!("{}:{}", p.len(), p).as_bytes());
    }

    hex::encode(hasher.finalize())
}

/// Computes §3's `package_set_hash` on its own (first 16 hex chars of SHA-256),
/// for reporting and the HCL.
pub fn package_set_hash(packages: &[String]) -> String {
    let mut pkgs = packages.to_vec();
    pkgs.sort();

    let mut hasher = Sha256::new();
    for p in &pkgs {
        hasher.update(format!("{}:{}", p.len(), p).as_bytes());
    }

    hex::encode(hasher.finalize())[..16].to_string()
}

/// Cached sysupgrade image path paired with its ASU metadata (including SHA-256).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedImage {
    pub path: PathBuf,
    pub image: Image,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    key: String,
    request: BuildRequest,
    result: BuildResult,
    image: Image,
    file: String,
}

/// Stores built images on disk, keyed by [`cache_key`].
#[derive(Debug, Clone)]
pub struct Cache {
    pub dir: PathBuf,
}

impl Cache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self, key: &str, suffix: &str) -> PathBuf {
        self.dir.join(format!("{key}{suffix}"))
    }

    /// Returns the cached image path for a request, if present on disk.
    pub fn lookup(&self, req: &BuildRequest) -> Option<PathBuf> {
        self.lookup_with_meta(req).map(|c| c.path)
    }

    /// Returns the cached image path and ASU metadata for a request, if present on disk.
    pub fn lookup_with_meta(&self, req: &BuildRequest) -> Option<CachedImage> {
        let key = cache_key(req);
        let raw = fs::read(self.path(&key, ".json")).ok()?;
        let entry: Entry = serde_json::from_slice(&raw).ok()?;
        let file = PathBuf::from(&entry.file);
        if fs::metadata(&file).is_err() {
            // Metadata without the image it describes: treat as a miss.
            return None;
        }
        Some(CachedImage {
            path: file,
            image: entry.image,
        })
    }

    /// Writes an image and its metadata under the request's key. The image is
    /// written to a temporary file and renamed atomically, and metadata is
    /// written last so a crash between the two is a miss, not a corrupt hit.
    pub fn store<R: Read>(
        &self,
        req: &BuildRequest,
        res: &BuildResult,
        img: &Image,
        r: &mut R,
    ) -> Result<PathBuf> {
        self.ensure_dir()?;

        let key = cache_key(req);
        let final_path = self.path(&key, &format!("-{}", headwires_filename(&img.name)));
        let tmp_path = self.temp_path();

        let copy_res = (|| -> Result<()> {
            let mut tmp = fs::File::create(&tmp_path)?;
            io::copy(r, &mut tmp).context("write cached image")?;
            tmp.sync_all()?;
            Ok(())
        })();

        if let Err(err) = copy_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        if let Err(err) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }

        self.write_meta(&key, req, res, img, &final_path)?;
        Ok(final_path)
    }

    fn ensure_dir(&self) -> Result<()> {
        fs::create_dir_all(&self.dir).context("create cache dir")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    fn temp_path(&self) -> PathBuf {
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        self.dir.join(format!(".partial-{pid}-{n}"))
    }

    fn write_meta(
        &self,
        key: &str,
        req: &BuildRequest,
        res: &BuildResult,
        img: &Image,
        final_path: &Path,
    ) -> Result<()> {
        let meta = serde_json::to_vec_pretty(&Entry {
            key: key.to_string(),
            request: req.clone(),
            result: res.clone(),
            image: img.clone(),
            file: final_path.to_string_lossy().into_owned(),
        })?;

        let meta_path = self.path(key, ".json");
        fs::write(&meta_path, meta)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&meta_path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

impl Client {
    /// Returns a path to the sysupgrade image for `req`, building and
    /// downloading it only on a cache miss.
    pub async fn build_cached(&self, cache: &Cache, req: &BuildRequest) -> Result<PathBuf> {
        self.build_cached_with_meta(cache, req)
            .await
            .map(|c| c.path)
    }

    /// Returns the cached sysupgrade image path and ASU metadata (including
    /// its verified `sha256`), building and downloading only on a cache miss.
    pub async fn build_cached_with_meta(
        &self,
        cache: &Cache,
        req: &BuildRequest,
    ) -> Result<CachedImage> {
        if let Some(cached) = cache.lookup_with_meta(req) {
            return Ok(cached);
        }

        let res = self.build(req).await?;
        let Some(img) = res.sysupgrade().cloned() else {
            bail!(
                "{}/{} built but produced no sysupgrade image",
                req.target,
                req.profile
            );
        };

        cache.ensure_dir()?;
        let key = cache_key(req);
        let final_path = cache.path(&key, &format!("-{}", headwires_filename(&img.name)));
        let tmp_path = cache.temp_path();

        let dl_res = async {
            let mut file = tokio::fs::File::create(&tmp_path).await?;
            self.download(&res, &img, &mut file).await?;
            file.sync_all().await?;
            Ok::<(), anyhow::Error>(())
        }
        .await;

        if let Err(err) = dl_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        if let Err(err) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }

        cache.write_meta(&key, req, &res, &img, &final_path)?;
        Ok(CachedImage {
            path: final_path,
            image: img,
        })
    }
}

/// Renames an upstream OpenWrt image filename (`openwrt-...`) to `headwires-...`
/// after sanitizing path characters.
pub fn headwires_filename(name: &str) -> String {
    let clean = sanitize(name);
    if let Some(rest) = clean.strip_prefix("openwrt-") {
        format!("headwires-{rest}")
    } else if clean.starts_with("headwires-") {
        clean
    } else {
        format!("headwires-{clean}")
    }
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_key_is_package_order_independent() {
        let r1 = BuildRequest {
            version: "24.10.0".into(),
            target: "mediatek/filogic".into(),
            profile: "glinet_gl-mt3000".into(),
            packages: vec!["wireguard-tools".into(), "luci".into()],
        };
        let r2 = BuildRequest {
            packages: vec!["luci".into(), "wireguard-tools".into()],
            ..r1.clone()
        };
        assert_eq!(cache_key(&r1), cache_key(&r2));
        assert_eq!(cache_key(&r1).len(), 64);
        assert_eq!(
            package_set_hash(&r1.packages),
            package_set_hash(&r2.packages)
        );
        assert_eq!(package_set_hash(&r1.packages).len(), 16);
    }

    #[test]
    fn cache_store_and_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let req = BuildRequest {
            version: "24.10.0".into(),
            target: "mediatek/filogic".into(),
            profile: "glinet_gl-mt3000".into(),
            packages: vec!["luci".into()],
        };
        assert!(cache.lookup(&req).is_none());

        let img = Image {
            name: "openwrt-sysupgrade.bin".into(),
            r#type: "sysupgrade".into(),
            sha256: "deadbeef".into(),
        };
        let res = BuildResult {
            request_hash: "abc".into(),
            bin_dir: "bin".into(),
            images: vec![img.clone()],
            ..Default::default()
        };

        let mut payload = io::Cursor::new(b"firmware-bytes");
        let stored = cache.store(&req, &res, &img, &mut payload).unwrap();
        assert!(
            stored
                .file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with("-headwires-sysupgrade.bin"),
            "expected headwires-prefixed filename, got {}",
            stored.display()
        );
        assert_eq!(cache.lookup(&req), Some(stored.clone()));
        assert_eq!(
            cache.lookup_with_meta(&req),
            Some(CachedImage {
                path: stored.clone(),
                image: img.clone(),
            })
        );
        assert_eq!(fs::read(&stored).unwrap(), b"firmware-bytes");

        // Removing the image file turns lookup into a miss.
        fs::remove_file(&stored).unwrap();
        assert!(cache.lookup(&req).is_none());
        assert!(cache.lookup_with_meta(&req).is_none());
    }

    #[test]
    fn headwires_filename_rebrands_openwrt_prefix() {
        assert_eq!(
            headwires_filename(
                "openwrt-25.12.5-mediatek-filogic-glinet_gl-mt3000-squashfs-sysupgrade.bin"
            ),
            "headwires-25.12.5-mediatek-filogic-glinet_gl-mt3000-squashfs-sysupgrade.bin"
        );
        assert_eq!(
            headwires_filename("headwires-25.12.5-sysupgrade.bin"),
            "headwires-25.12.5-sysupgrade.bin"
        );
        assert_eq!(
            headwires_filename("custom-image.bin"),
            "headwires-custom-image.bin"
        );
    }
}
