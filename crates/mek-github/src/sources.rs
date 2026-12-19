//! What each source file says for one-unit's `platforms` ([`Source`]), kept for the life of the process by the
//! file's blob id. A blob id names the bytes, so a scan holds for every repository and every commit that has them:
//! the plan of a pull request reads and scans only the files no earlier plan saw, which on a change of a few files
//! is a few files, not the workspace (#232).

use one_unit::platforms::Source;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Mutex};

/// The most scans kept. Past it the cache starts again empty: a scan is a few hundred bytes, so this is tens of MB
/// at most, and one plan of the largest workspace mek reads ([`crate::pipeline`]'s 5,000 files) fits many times.
const MAX_KEPT: usize = 100_000;

/// The extensions `platforms` asks a [`Source`] for. `Source::read` reads a `.rs` file differently from the rest,
/// so a scan is kept by its blob id and whether it is Rust.
const SCANNED: [&str; 6] = ["rs", "c", "h", "cc", "cpp", "hpp"];

/// A scan, and the size of the file it read.
#[derive(Debug)]
struct Scanned {
    source: Source,
    bytes: usize,
}

type Key = (String, bool);

static KEPT: LazyLock<Mutex<HashMap<Key, Arc<Scanned>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// What a file holds, as the mirror answers for one blob id.
pub(crate) enum Read {
    Bytes(Vec<u8>),
    /// Missing, or too large to read: `platforms` puts its crate in.
    Unread,
}

/// The scans `platforms` will ask for, by path.
#[derive(Debug, Default)]
pub(crate) struct Scans {
    by_path: HashMap<String, Arc<Scanned>>,
    /// How many of them were scanned now, not kept from before.
    pub(crate) scanned: usize,
}

impl Scans {
    /// The scan of `path`, or `None` when it wasn't read.
    pub(crate) fn get(&self, path: &str) -> Option<Source> {
        self.by_path.get(path).map(|scanned| scanned.source.clone())
    }
}

/// The files of `paths` (each with its blob id) that `platforms` will scan: a Rust, C or C++ file whose crate is
/// one of `packages`' directories. A file belongs to the deepest directory with a `Cargo.toml` above it, as in
/// one-unit, so a separate workspace's files are never read.
pub(crate) fn wanted<'a>(paths: &[(&'a str, &'a str)], packages: &[&str]) -> Vec<(&'a str, &'a str)> {
    let manifests: BTreeSet<&str> =
        paths.iter().filter_map(|(p, _)| p.strip_suffix("Cargo.toml")).map(|d| d.trim_end_matches('/')).collect();
    let packages: BTreeSet<&str> = packages.iter().copied().collect();
    paths
        .iter()
        .filter(|(path, _)| path.rsplit_once('.').is_some_and(|(_, ext)| SCANNED.contains(&ext)))
        .filter(|(path, _)| {
            let mut dir = *path;
            loop {
                dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
                if manifests.contains(dir) || packages.contains(dir) {
                    return packages.contains(dir);
                }
                if dir.is_empty() {
                    return false;
                }
            }
        })
        .copied()
        .collect()
}

/// The scans of `files` (path and blob id): kept ones as they are, the rest read with one call of `read` (the blob
/// ids not kept, in order) and scanned on every core. More than `max_bytes` in all is an error, as is `read`'s.
pub(crate) fn scan(
    files: &[(&str, &str)],
    read: impl FnOnce(&[&str]) -> Result<Vec<Read>, String>,
    max_bytes: usize,
) -> Result<Scans, String> {
    let key = |path: &str, id: &str| -> Key { (id.to_owned(), path.rsplit_once('.').is_some_and(|(_, e)| e == "rs")) };
    let mut scans = Scans::default();
    let mut missing: Vec<(&str, &str)> = Vec::new();
    {
        let kept = mek_core::clock::lock(&KEPT);
        for &(path, id) in files {
            match kept.get(&key(path, id)) {
                Some(scanned) => {
                    scans.by_path.insert(path.to_owned(), scanned.clone());
                }
                None => missing.push((path, id)),
            }
        }
    }
    let total = |scans: &Scans| scans.by_path.values().fold(0usize, |sum, s| sum.saturating_add(s.bytes));
    if total(&scans) > max_bytes {
        return Err(format!("the workspace's sources are over {} MiB, the most mek reads", max_bytes >> 20));
    }
    if missing.is_empty() {
        return Ok(scans);
    }
    let ids: Vec<&str> = missing.iter().map(|(_, id)| *id).collect();
    let read = read(&ids)?;
    if read.len() != missing.len() {
        return Err(format!("the mirror answered {} of {} files", read.len(), missing.len()));
    }
    let texts: Vec<(&str, &str, Vec<u8>)> = missing
        .iter()
        .zip(read)
        .filter_map(|(&(path, id), read)| match read {
            Read::Bytes(bytes) => Some((path, id, bytes)),
            Read::Unread => None,
        })
        .collect();
    let new_bytes = texts.iter().fold(0usize, |sum, (_, _, b)| sum.saturating_add(b.len()));
    if total(&scans).saturating_add(new_bytes) > max_bytes {
        return Err(format!("the workspace's sources are over {} MiB, the most mek reads", max_bytes >> 20));
    }
    let scanned = scan_all(&texts);
    let mut kept = mek_core::clock::lock(&KEPT);
    if kept.len().saturating_add(scanned.len()) > MAX_KEPT {
        kept.clear();
    }
    for ((path, id, _), scanned) in texts.iter().zip(scanned) {
        let scanned = Arc::new(scanned);
        kept.insert(key(path, id), scanned.clone());
        scans.by_path.insert((*path).to_owned(), scanned);
        scans.scanned = scans.scanned.saturating_add(1);
    }
    Ok(scans)
}

/// [`Source::read`] of each file, on as many threads as there are cores, in order.
fn scan_all(texts: &[(&str, &str, Vec<u8>)]) -> Vec<Scanned> {
    let one = |(path, _, bytes): &(&str, &str, Vec<u8>)| Scanned {
        source: Source::read(path, &String::from_utf8_lossy(bytes)),
        bytes: bytes.len(),
    };
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    if threads < 2 || texts.len() < 64 {
        return texts.iter().map(one).collect();
    }
    let chunk = texts.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let workers: Vec<_> = texts.chunks(chunk).map(|part| scope.spawn(move || part.iter().map(one).collect::<Vec<_>>())).collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap_or_default()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wanted_is_what_platforms_reads() {
        let paths = [
            ("Cargo.toml", "1"),
            ("crates/a/Cargo.toml", "2"),
            ("crates/a/src/lib.rs", "3"),
            ("crates/a/src/shim.c", "4"),
            ("crates/a/README.md", "5"),
            ("desktop/Cargo.toml", "6"),
            ("desktop/src/main.rs", "7"),
            ("scripts/x.rs", "8"),
        ];
        // The root is a virtual manifest: not a package, so `scripts/x.rs` belongs to no crate.
        assert_eq!(wanted(&paths, &["crates/a"]), [("crates/a/src/lib.rs", "3"), ("crates/a/src/shim.c", "4")]);
        assert_eq!(wanted(&paths, &["", "crates/a"]).len(), 3, "a root package has the files no other manifest has");
    }

    #[test]
    fn scans_are_kept_by_blob_id() {
        // Ids no other test uses: the cache is the process's.
        let files = [("a/lib.rs", "aa01"), ("a/b.rs", "aa02"), ("a/c.h", "aa03"), ("a/gone.rs", "aa04")];
        let mut asked = Vec::new();
        let first = scan(
            &files,
            |ids| {
                asked.push(ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>());
                Ok(vec![
                    Read::Bytes(b"#[cfg(target_os = \"macos\")]\nmod mac;\n".to_vec()),
                    Read::Bytes(b"fn f() {}\n".to_vec()),
                    Read::Bytes(b"#ifdef __APPLE__\n#endif\n".to_vec()),
                    Read::Unread,
                ])
            },
            1 << 20,
        )
        .expect("scan");
        assert_eq!(first.scanned, 3);
        assert!(first.get("a/lib.rs").is_some() && first.get("a/c.h").is_some());
        assert!(first.get("a/gone.rs").is_none(), "an unread file has no scan");

        // The same bytes at another path, and one new file: only the new one is read.
        let moved = [("b/lib.rs", "aa01"), ("b/new.rs", "aa05"), ("b/gone.rs", "aa04")];
        let second = scan(
            &moved,
            |ids| {
                asked.push(ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>());
                Ok(vec![Read::Bytes(b"fn g() {}\n".to_vec()), Read::Unread])
            },
            1 << 20,
        )
        .expect("scan");
        assert_eq!(second.scanned, 1);
        assert!(second.get("b/lib.rs").is_some());
        assert_eq!(asked, [vec!["aa01", "aa02", "aa03", "aa04"], vec!["aa05", "aa04"]]);

        // A `.rs` blob read as C is another scan.
        let as_c = scan(&[("x.c", "aa02")], |_| Ok(vec![Read::Bytes(b"int x;\n".to_vec())]), 1 << 20).expect("scan");
        assert_eq!(as_c.scanned, 1);
    }

    #[test]
    fn too_much_text_and_short_answers_are_errors() {
        let big = scan(&[("big.rs", "bb01")], |_| Ok(vec![Read::Bytes(vec![b' '; 2048])]), 1024);
        assert!(big.expect_err("too big").contains("over"));
        let short = scan(&[("x.rs", "bb02"), ("y.rs", "bb03")], |_| Ok(vec![Read::Unread]), 1024);
        assert!(short.expect_err("short").contains("1 of 2"));
        let failed = scan(&[("x.rs", "bb04")], |_| Err("no mirror".to_owned()), 1024);
        assert_eq!(failed.expect_err("failed"), "no mirror");
    }
}
