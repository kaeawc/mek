//! A file that only this user can read and write, in a folder that only this user can open.

use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(unix)]
const FOLDER: u32 = 0o700;
#[cfg(unix)]
const FILE: u32 = 0o600;

/// Opens the file at `path` to read and write, and makes it and its folder if they aren't there. One that
/// others may open is closed to them; one that belongs to somebody else is an error.
#[cfg(unix)]
pub(crate) fn open(path: &Path) -> io::Result<File> {
    open_as(path, me()?)
}

/// Windows gives what is made in a user's own folder to that user alone.
#[cfg(not(unix))]
pub(crate) fn open(path: &Path) -> io::Result<File> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    File::options().read(true).write(true).create(true).truncate(false).open(path)
}

/// The user this program runs as. The standard library doesn't say it; a socket's other end does, and here
/// that is this program too.
#[cfg(unix)]
fn me() -> io::Result<u32> {
    let (one, _other) = tokio::net::UnixStream::pair()?;
    Ok(one.peer_cred()?.uid())
}

#[cfg(unix)]
fn open_as(path: &Path, me: u32) -> io::Result<File> {
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    if let Some(folder) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(FOLDER).create(folder)?;
        claim(&File::open(folder)?, me, FOLDER)?;
    }
    let file = File::options().read(true).write(true).create(true).truncate(false).mode(FILE).open(path)?;
    claim(&file, me, FILE)?;
    Ok(file)
}

/// Gives `file` the permissions `mode` if it is the user's.
#[cfg(unix)]
fn claim(file: &File, me: u32, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let now = file.metadata()?;
    if now.uid() != me {
        return Err(io::Error::other("it belongs to another user"));
    }
    if now.mode() & 0o7777 == mode { Ok(()) } else { file.set_permissions(std::fs::Permissions::from_mode(mode)) }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use mek_testkit::Scratch;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).expect("metadata").mode() & 0o7777
    }

    #[tokio::test]
    async fn only_this_user_can_open_it_also_if_it_was_open_before() {
        let dir = Scratch::new("private");
        let folder = dir.join("state/mek");
        let path = folder.join("file");
        for older in [false, true] {
            if older {
                std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).expect("chmod");
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
            }
            open(&path).expect("opened");
            assert_eq!((mode(&folder), mode(&path)), (0o700, 0o600), "{older}");
        }
    }

    #[tokio::test]
    async fn another_users_is_refused_and_left_as_it_is() {
        let dir = Scratch::new("private");
        let path = dir.join("mek/file");
        let me = me().expect("a user");
        assert_eq!(me, std::fs::metadata(&*dir).expect("metadata").uid());
        open(&path).expect("opened");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).expect("chmod");
        // The test can't give a file away, so it is somebody else who asks.
        assert_eq!(open_as(&path, me + 1).expect_err("the folder").to_string(), "it belongs to another user");
        assert_eq!(
            claim(&File::open(&path).expect("opened"), me + 1, FILE).expect_err("the file").to_string(),
            "it belongs to another user"
        );
        assert_eq!(mode(&path), 0o666);
    }
}
