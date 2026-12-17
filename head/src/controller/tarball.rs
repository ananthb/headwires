use std::collections::BTreeMap;

use anyhow::{Context, Result};
use flate2::{Compression, GzBuilder};

/// Packs `files` into a deterministic `.tar.gz` archive: sorted paths,
/// fixed header `mtime=0`, `uid/gid=0`, mode `0644`.
pub fn pack_tarball(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let gz = GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), Compression::default());
    let mut tw = tar::Builder::new(gz);

    for (path, content) in files {
        let mut hdr = tar::Header::new_gnu();
        hdr.set_mode(0o644);
        hdr.set_uid(0);
        hdr.set_gid(0);
        hdr.set_mtime(0);
        hdr.set_entry_type(tar::EntryType::Regular);
        hdr.set_size(content.len() as u64);

        tw.append_data(&mut hdr, path, content.as_slice())
            .with_context(|| format!("tar write {path}"))?;
    }

    let gz = tw.into_inner().context("tar close")?;
    let bytes = gz.finish().context("gzip close")?;
    Ok(bytes)
}
