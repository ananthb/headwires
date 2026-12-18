//! Hardware compatibility list (HCL) generator (design §2.5).
//!
//! The list is published, not enforced. For every profile it attempts an ASU
//! build and records the outcome; for devices in the CI rig it carries measured
//! free RAM after boot under the Headwire base, and it accepts community
//! figures for the rest. Nothing here filters, excludes, or gates.

use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::sync::Arc;

use anyhow::Result;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::asu::{self, BuildError, BuildRequest};

/// One device profile the list covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub target: String,
    pub profile: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vendor: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
}

/// Outcome of the ASU build attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildStatus {
    Ok,
    Failed,
    /// Server unreachable; not a fact about the device.
    Unknown,
}

impl fmt::Display for BuildStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildStatus::Ok => f.write_str("ok"),
            BuildStatus::Failed => f.write_str("failed"),
            BuildStatus::Unknown => f.write_str("unknown"),
        }
    }
}

/// Records where a free-RAM figure came from, because §2.5 treats measured and
/// community-submitted figures as different kinds of evidence.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RamSource {
    #[serde(rename = "ci")]
    Ci,
    #[serde(rename = "community")]
    Community,
    #[default]
    #[serde(rename = "")]
    Unknown,
}

impl RamSource {
    fn is_unknown(&self) -> bool {
        matches!(self, RamSource::Unknown)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            RamSource::Ci => "ci",
            RamSource::Community => "community",
            RamSource::Unknown => "",
        }
    }
}

impl fmt::Display for RamSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// One row of the published HCL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub profile: Profile,

    pub build: BuildStatus,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub build_error: String,

    #[serde(default, skip_serializing_if = "is_zero")]
    pub free_ram_kb: i64,
    #[serde(default, skip_serializing_if = "RamSource::is_unknown")]
    pub ram_source: RamSource,

    pub version: String,
    pub package_set_hash: String,
    pub attempted_at: String,
}

/// Free-RAM figure fed in from the CI rig or from a community submission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measurement {
    pub target: String,
    pub profile: String,
    pub free_ram_kb: i64,
    #[serde(default)]
    pub source: RamSource,
}

/// Parallel profile build attempter against an [`asu::Client`].
pub struct Generator {
    pub client: asu::Client,
    pub version: String,
    pub packages: Vec<String>,
    /// Bounds parallel build attempts (politeness toward a shared ASU builder).
    pub concurrency: usize,
    /// Injectable clock so generated lists are reproducible in tests.
    pub now: Option<Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>>,
}

impl Generator {
    pub fn new(client: asu::Client, version: impl Into<String>, packages: Vec<String>) -> Self {
        Self {
            client,
            version: version.into(),
            packages,
            concurrency: 1,
            now: None,
        }
    }

    fn current_time(&self) -> DateTime<Utc> {
        match &self.now {
            Some(f) => f(),
            None => Utc::now(),
        }
    }

    /// Attempts an ASU build for every profile in parallel and returns one
    /// sorted entry per profile.
    ///
    /// Failed builds are recorded as rows (`BuildStatus::Failed` or
    /// `BuildStatus::Unknown`) rather than returning an error.
    pub async fn generate(
        &self,
        profiles: &[Profile],
        measured: &[Measurement],
    ) -> Result<Vec<Entry>> {
        let mut ram: HashMap<String, Measurement> = HashMap::with_capacity(measured.len());
        for m in measured {
            ram.insert(format!("{}/{}", m.target, m.profile), m.clone());
        }

        let concurrency = self.concurrency.max(1);
        let sem = Arc::new(Semaphore::new(concurrency));
        let pkg_hash = asu::package_set_hash(&self.packages);

        let mut join_set = JoinSet::new();

        for p in profiles.iter().cloned() {
            let permit = Arc::clone(&sem).acquire_owned().await?;
            let client = self.client.clone();
            let version = self.version.clone();
            let packages = self.packages.clone();
            let pkg_hash = pkg_hash.clone();
            let measurement = ram.get(&format!("{}/{}", p.target, p.profile)).cloned();
            let attempted_at = self
                .current_time()
                .to_rfc3339_opts(SecondsFormat::Secs, true);

            join_set.spawn(async move {
                let _permit = permit;
                attempt(
                    client,
                    version,
                    packages,
                    p,
                    pkg_hash,
                    attempted_at,
                    measurement,
                )
                .await
            });
        }

        let mut entries = Vec::with_capacity(profiles.len());
        while let Some(res) = join_set.join_next().await {
            entries.push(res?);
        }

        entries.sort_by(|a, b| {
            a.profile
                .target
                .cmp(&b.profile.target)
                .then_with(|| a.profile.profile.cmp(&b.profile.profile))
        });

        Ok(entries)
    }
}

async fn attempt(
    client: asu::Client,
    version: String,
    packages: Vec<String>,
    profile: Profile,
    pkg_hash: String,
    attempted_at: String,
    measurement: Option<Measurement>,
) -> Entry {
    let (free_ram_kb, ram_source) = match measurement {
        Some(m) => (m.free_ram_kb, m.source),
        None => (0, RamSource::Unknown),
    };

    let req = BuildRequest {
        version: version.clone(),
        target: profile.target.clone(),
        profile: profile.profile.clone(),
        packages,
    };

    let (build, build_error) = match client.build(&req).await {
        Ok(_) => (BuildStatus::Ok, String::new()),
        Err(err) => {
            if let Some(be) = err.downcast_ref::<BuildError>() {
                // The server built and refused: a fact about the device.
                (BuildStatus::Failed, be.to_string())
            } else {
                // Transport trouble says nothing about the device.
                (BuildStatus::Unknown, err.to_string())
            }
        }
    };

    Entry {
        profile,
        build,
        build_error,
        free_ram_kb,
        ram_source,
        version,
        package_set_hash: pkg_hash,
        attempted_at,
    }
}

/// Emits the machine-readable JSON list.
pub fn write_json<W: Write>(w: &mut W, entries: &[Entry]) -> Result<()> {
    serde_json::to_writer_pretty(&mut *w, entries)?;
    writeln!(w)?;
    Ok(())
}

/// Emits the human-readable Markdown list.
pub fn write_markdown<W: Write>(w: &mut W, entries: &[Entry]) -> Result<()> {
    let (mut ok, mut failed, mut unknown) = (0usize, 0usize, 0usize);
    for e in entries {
        match e.build {
            BuildStatus::Ok => ok += 1,
            BuildStatus::Failed => failed += 1,
            BuildStatus::Unknown => unknown += 1,
        }
    }

    writeln!(w, "# Hardware compatibility\n")?;
    writeln!(
        w,
        "{} profiles attempted: {ok} build, {failed} do not, {unknown} inconclusive.\n",
        entries.len()
    )?;
    writeln!(
        w,
        "This is a published measurement, not a supported-hardware list. \
         A profile that builds and boots ships; the free-RAM column is there so \
         you can make your own call about whether it will be happy.\n"
    )?;
    writeln!(
        w,
        "| Target | Profile | Builds | Free RAM after boot | Source |"
    )?;
    writeln!(w, "|---|---|---|---|---|")?;

    for e in entries {
        let ram = if e.free_ram_kb > 0 {
            format!("{} kB", e.free_ram_kb)
        } else {
            "—".to_string()
        };

        let src = match e.ram_source.as_str() {
            "" => "—",
            s => s,
        };

        writeln!(
            w,
            "| {} | {} | {} | {} | {} |",
            e.profile.target, e.profile.profile, e.build, ram, src
        )?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_and_json_output() {
        let entries = vec![
            Entry {
                profile: Profile {
                    target: "mediatek/filogic".into(),
                    profile: "glinet_gl-mt3000".into(),
                    vendor: "GL.iNet".into(),
                    model: "GL-MT3000".into(),
                },
                build: BuildStatus::Ok,
                build_error: String::new(),
                free_ram_kb: 245000,
                ram_source: RamSource::Ci,
                version: "24.10.0".into(),
                package_set_hash: "0123456789abcdef".into(),
                attempted_at: "2026-01-01T00:00:00Z".into(),
            },
            Entry {
                profile: Profile {
                    target: "ramips/mt7621".into(),
                    profile: "tiny_router".into(),
                    vendor: String::new(),
                    model: String::new(),
                },
                build: BuildStatus::Failed,
                build_error: "build failed (status 422): image too big".into(),
                free_ram_kb: 0,
                ram_source: RamSource::Unknown,
                version: "24.10.0".into(),
                package_set_hash: "0123456789abcdef".into(),
                attempted_at: "2026-01-01T00:00:00Z".into(),
            },
        ];

        let mut md = Vec::new();
        write_markdown(&mut md, &entries).unwrap();
        let md_str = String::from_utf8(md).unwrap();
        assert!(md_str.contains("2 profiles attempted: 1 build, 1 do not, 0 inconclusive."));
        assert!(md_str.contains("| mediatek/filogic | glinet_gl-mt3000 | ok | 245000 kB | ci |"));
        assert!(md_str.contains("| ramips/mt7621 | tiny_router | failed | — | — |"));

        let mut js = Vec::new();
        write_json(&mut js, &entries).unwrap();
        let parsed: Vec<Entry> = serde_json::from_slice(&js).unwrap();
        assert_eq!(parsed, entries);
    }
}
