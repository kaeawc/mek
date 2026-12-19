//! A box run's overlay (#278): the developer's files that differ from the source's commit, written over the checkout
//! before anything runs. Each upsert's content is fetched from mek by its SHA-256 with the job's token
//! (`GET /machine/jobs/{id}/blobs/{hash}`) and checked against it; a deletion removes the file.
//!
//! The writes happen as root, before the command, so each is checked to stay in the source: a path mek's spec names
//! is relative with no `..` and nothing under `.git` ([`mek_machines::job::overlay_path`]), and no directory on its way
//! may be a symlink, as the commit's own tree could hold one that points anywhere. Only the changed files get a new
//! time, so cargo rebuilds what they reach and nothing else.

use std::path::{Component, Path, PathBuf};

use anyhow::Context as _;
use mek_machines::job::{OverlayFile, hex_sha256, overlay_path};

/// How many blobs are fetched at once.
const AT_ONCE: usize = 16;

/// Writes `overlay` into `src`, fetching each blob with `fetch`. Answers what it wrote or made, for handing to the
/// job's user, deepest last.
pub(super) async fn apply<F, Fut>(src: &Path, overlay: &[OverlayFile], fetch: F) -> anyhow::Result<Vec<PathBuf>>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<Vec<u8>>>,
{
    use futures_util::StreamExt as _;
    for file in overlay {
        anyhow::ensure!(overlay_path(&file.path), "the overlay's path {:?} isn't one mek writes", file.path);
    }
    // The contents first, all of them, so a fetch that fails leaves the checkout as it was.
    let hashes: Vec<String> = overlay.iter().filter_map(|f| f.sha256.clone()).collect();
    let fetched: Vec<anyhow::Result<(String, Vec<u8>)>> = futures_util::stream::iter(hashes)
        .map(|hash| {
            let got = fetch(hash.clone());
            async move {
                anyhow::ensure!(hex_sha256(&hash), "not a SHA-256: {hash:?}");
                let bytes = got.await.with_context(|| format!("fetching blob {hash}"))?;
                let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
                let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
                anyhow::ensure!(hex == hash, "blob {hash} came back as {hex}");
                Ok((hash, bytes))
            }
        })
        .buffer_unordered(AT_ONCE)
        .collect()
        .await;
    let mut contents = std::collections::BTreeMap::new();
    for got in fetched {
        let (hash, bytes) = got?;
        contents.insert(hash, bytes);
    }
    let mut written = Vec::new();
    for file in overlay {
        let path = src.join(&file.path);
        let made = parents(src, &path)?;
        written.extend(made);
        remove(&path)?;
        let Some(hash) = &file.sha256 else { continue };
        let bytes = contents.get(hash).context("a fetched blob went missing")?;
        match file.mode.as_deref() {
            Some("120000") => link(bytes, &path)?,
            Some(mode @ ("100644" | "100755")) => write(bytes, &path, mode == "100755")?,
            other => anyhow::bail!("the overlay's {:?} has mode {other:?}", file.path),
        }
        written.push(path);
    }
    Ok(written)
}

/// Makes the directories between `src` and `path`'s parent, refusing a symlink or a file on the way. Answers those it
/// made.
fn parents(src: &Path, path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let relative = path.strip_prefix(src).context("a path outside the source")?;
    let mut at = src.to_path_buf();
    let mut made = Vec::new();
    let parts: Vec<Component<'_>> = relative.components().collect();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        let Component::Normal(name) = part else { anyhow::bail!("a path that isn't plain: {}", relative.display()) };
        at.push(name);
        match std::fs::symlink_metadata(&at) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => anyhow::bail!("{} is a link or a file, not a directory: the overlay doesn't write through it", at.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&at).with_context(|| format!("making {}", at.display()))?;
                made.push(at.clone());
            }
            Err(e) => return Err(anyhow::Error::new(e).context(format!("reading {}", at.display()))),
        }
    }
    Ok(made)
}

/// Removes the file or link at `path`, if any; a directory there is refused, as the overlay names files only.
fn remove(path: &Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => anyhow::bail!("{} is a directory", path.display()),
        Ok(_) => std::fs::remove_file(path).with_context(|| format!("removing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::Error::new(e).context(format!("reading {}", path.display()))),
    }
}

/// Writes `bytes` as a new file at `path` (it was just removed, so a link put there can't redirect it).
fn write(bytes: &[u8], path: &Path, executable: bool) -> anyhow::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(if executable { 0o755 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = executable;
    let mut f = options.open(path).with_context(|| format!("writing {}", path.display()))?;
    f.write_all(bytes).with_context(|| format!("writing {}", path.display()))
}

/// Makes `path` a symlink to `target`'s text.
#[cfg(unix)]
fn link(target: &[u8], path: &Path) -> anyhow::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(target), path).with_context(|| format!("linking {}", path.display()))
}

#[cfg(not(unix))]
fn link(_target: &[u8], path: &Path) -> anyhow::Result<()> {
    anyhow::bail!("{}: symlinks are written on unix only", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(bytes: &[u8]) -> String {
        ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn upsert(path: &str, bytes: &[u8], mode: &str) -> OverlayFile {
        OverlayFile { path: path.to_owned(), sha256: Some(sha(bytes)), mode: Some(mode.to_owned()) }
    }

    fn serve(hash: String, blobs: Vec<Vec<u8>>) -> std::future::Ready<anyhow::Result<Vec<u8>>> {
        std::future::ready(blobs.into_iter().find(|b| sha(b) == hash).context("no such blob"))
    }

    #[tokio::test]
    async fn the_overlay_writes_new_and_changed_files_and_removes_deleted_ones() {
        let dir = mek_testkit::Scratch::new("overlay");
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("a")).expect("dir");
        std::fs::write(src.join("a/old.rs"), b"old").expect("old");
        std::fs::write(src.join("a/gone.rs"), b"gone").expect("gone");
        let blobs = vec![b"new".to_vec(), b"#!/bin/sh\n".to_vec(), b"a/old.rs".to_vec()];
        let overlay = vec![
            upsert("a/old.rs", b"new", "100644"),
            OverlayFile { path: "a/gone.rs".to_owned(), sha256: None, mode: None },
            upsert("b/c/run.sh", b"#!/bin/sh\n", "100755"),
            upsert("b/link", b"a/old.rs", "120000"),
        ];
        let written = apply(&src, &overlay, |h| serve(h, blobs.clone())).await.expect("applied");
        assert_eq!(std::fs::read(src.join("a/old.rs")).expect("read"), b"new");
        assert!(!src.join("a/gone.rs").exists());
        assert_eq!(std::fs::read(src.join("b/c/run.sh")).expect("read"), b"#!/bin/sh\n");
        assert_eq!(std::fs::read_link(src.join("b/link")).expect("link"), PathBuf::from("a/old.rs"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(src.join("b/c/run.sh")).expect("meta").permissions().mode() & 0o777, 0o755);
        }
        assert!(written.contains(&src.join("b")) && written.contains(&src.join("b/c")), "made directories are handed over too");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_overlay_never_writes_through_a_link_in_the_tree() {
        let dir = mek_testkit::Scratch::new("overlay");
        let (src, outside) = (dir.path().join("src"), dir.path().join("outside"));
        std::fs::create_dir_all(&src).expect("src");
        std::fs::create_dir_all(&outside).expect("outside");
        std::os::unix::fs::symlink(&outside, src.join("out")).expect("link");
        let blobs = vec![b"x".to_vec()];
        let refused = apply(&src, &[upsert("out/owned", b"x", "100644")], |h| serve(h, blobs.clone())).await;
        assert!(refused.is_err());
        assert!(!outside.join("owned").exists(), "nothing written outside the source");
    }

    #[tokio::test]
    async fn a_blob_that_isnt_its_hash_writes_nothing() {
        let dir = mek_testkit::Scratch::new("overlay");
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).expect("src");
        std::fs::write(src.join("kept.rs"), b"kept").expect("kept");
        let overlay = vec![upsert("kept.rs", b"wanted", "100644")];
        let lied = apply(&src, &overlay, |_| async { Ok(b"something else".to_vec()) }).await;
        assert!(lied.is_err());
        assert_eq!(std::fs::read(src.join("kept.rs")).expect("read"), b"kept", "a bad fetch leaves the checkout as it was");
        assert!(apply(&src, &[upsert("../x", b"x", "100644")], |_| async { Ok(b"x".to_vec()) }).await.is_err(), "out of the tree");
    }
}
