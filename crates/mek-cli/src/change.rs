//! Changing a run: starting it again and cancelling it. A person at a terminal may do it as often as the
//! host allows, everybody else only within [`Writes`]: agents have shells too.

use crate::answer::ChangeView;
use crate::error::Error;
use crate::host::{Repository, Surroundings};
use crate::model::{Run, State, Verdict};
use crate::private;
use crate::table::Context;
use crate::time;
use crate::wait::Sleep;
use std::fs::{File, TryLockError};
use std::io::{Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often an agent may change what `same` calls the same thing.
struct Limit {
    of: &'static str,
    times: usize,
    /// In seconds.
    within: u64,
    same: fn(&Change, &Change) -> bool,
}

const HOUR: u64 = 3_600;

/// Reruns and cancels count together, so that an agent can't go round in a circle of both.
const LIMITS: &[Limit] = &[
    // A run's number is the host's, whatever name the repository is asked for by. Another host can have the same: then
    // they share this limit.
    Limit { of: "one run", times: 3, within: 24 * HOUR, same: |a, b| a.run == b.run },
    Limit { of: "the runs of one repository", times: 10, within: HOUR, same: |a, b| a.repo == b.repo },
    Limit { of: "all runs together", times: 20, within: HOUR, same: |_, _| true },
];

/// The most attempts a run may have had for an agent to start another. The host counts them, so this
/// holds also for an agent that starts mek again and again.
const ATTEMPTS: u64 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Change {
    at: u64,
    run: u64,
    /// Stands for the repository, see [`Change::new`].
    repo: u64,
}

impl Change {
    fn new(at: u64, host: &str, repo: &Repository, run: u64) -> Change {
        // In lower case: GitHub takes a name in any.
        let name = format!("{host}/{repo}").to_ascii_lowercase();
        // FNV-1a, which is the same in every version of mek. If two names have one number, they share a limit.
        let repo = name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
        Change { at, run, repo }
    }

    fn line(self) -> String {
        format!("{} {} {:016x}\n", self.at, self.run, self.repo)
    }

    /// Only exactly what [`Change::line`] writes, without its end.
    fn parse(line: &str) -> Option<Change> {
        let mut fields = line.split(' ');
        let (at, run, repo) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?, u64::from_str_radix(fields.next()?, 16).ok()?);
        let change = Change { at, run, repo };
        (change.line().trim_end() == line).then_some(change)
    }
}

/// The changes that agents and scripts asked for, in one file for this user on this machine: each session
/// starts an MCP server of its own, and a new one, or a shell, must not start the count anew. The file has a time, a
/// run's number and a number for the repository in each line. Whoever can't count can't allow: without the
/// file there are no changes. No parameter of a tool reaches it.
pub struct Writes {
    /// None if the surroundings don't say where this user's state is.
    file: Option<PathBuf>,
}

/// How often and how long apart mek tries to lock the file, which others hold for some milliseconds.
const TRIES: usize = 100;
const TRY_AGAIN: Duration = Duration::from_millis(20);

/// Far more than the limits let into it.
const MAX_FILE: u64 = 1 << 20;

/// Where programs keep what they must remember, on the system `os`.
fn state_dir(os: &str, around: &dyn Surroundings) -> Option<PathBuf> {
    // A relative path would be another file in each directory.
    let dir = |name: &str| around.var(name).map(PathBuf::from).filter(|path| path.is_absolute());
    let base = match os {
        "macos" => dir("HOME")?.join("Library/Application Support"),
        "windows" => dir("LOCALAPPDATA")?,
        _ => dir("XDG_STATE_HOME").or_else(|| Some(dir("HOME")?.join(".local/state")))?,
    };
    Some(base.join("mek"))
}

impl Writes {
    /// This user's.
    pub fn of_user(around: &dyn Surroundings) -> Writes {
        Writes { file: state_dir(std::env::consts::OS, around).map(|dir| dir.join("agent-changes")) }
    }

    /// The limits in words.
    pub(crate) fn rules() -> String {
        let rules: Vec<String> =
            LIMITS.iter().map(|limit| format!("{} at most {} times in {}", limit.of, limit.times, time::span(limit.within))).collect();
        format!(
            "All agents and scripts of this user on this machine together may rerun or cancel {}. They can't rerun a run that has had {ATTEMPTS} attempts.",
            rules.join(", ")
        )
    }

    /// Whether `new` is allowed at its time, and counts it if `count`.
    async fn one_more(&self, new: Change, count: bool, sleeper: &dyn Sleep) -> Result<(), Error> {
        let path = self.file.as_deref().ok_or_else(|| uncounted(None, "no home directory is set".to_owned()))?;
        for tried in 0..TRIES {
            if tried > 0 {
                sleeper.sleep_for(TRY_AGAIN).await;
            }
            // The lock ends with the file, at the latest when this process does.
            if let Some(mut file) = locked(path).map_err(|e| uncounted(Some(path), e.to_string()))? {
                let broken = |why: String| uncounted(Some(path), why);
                let mut changes = read(&mut file).map_err(broken)?;
                let (allowed, changed) = judge(&mut changes, new, count);
                if changed {
                    write(&mut file, &changes).map_err(|e| broken(e.to_string()))?;
                }
                return allowed;
            }
        }
        Err(uncounted(Some(path), "another program keeps it locked".to_owned()))
    }
}

fn uncounted(path: Option<&Path>, why: String) -> Error {
    Error::Uncounted { path: path.map(|path| path.display().to_string()), why }
}

/// The file, locked for this process, or none if another one has the lock.
fn locked(path: &Path) -> std::io::Result<Option<File>> {
    // To be read and written, also when it will only be read: so it is known before any request.
    let file = private::open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Whether `new` is allowed at its time after these `changes`, and whether they changed: `new` is added if
/// it is allowed and `count`.
fn judge(changes: &mut Vec<Change>, new: Change, count: bool) -> (Result<(), Error>, bool) {
    // Counted by a clock that was ahead. They are taken as made now, and stay so: no limit is lifted, and
    // none lasts until that clock's time.
    let mut ahead = false;
    for change in changes.iter_mut().filter(|change| change.at > new.at) {
        (change.at, ahead) = (new.at, true);
    }
    // The limit that ends last is the one to wait for.
    let full = LIMITS.iter().filter_map(|limit| Some((limit.full_until(changes, &new)?, limit))).max_by_key(|(until, _)| *until);
    if let Some((at, limit)) = full {
        return (Err(Error::TooOften { of: limit.of, times: limit.times, within: limit.within, at, now: new.at }), ahead);
    }
    if count {
        let longest = LIMITS.iter().map(|limit| limit.within).max().unwrap_or_default();
        changes.retain(|change| change.at.saturating_add(longest) > new.at);
        changes.push(new);
    }
    (Ok(()), ahead || count)
}

fn read(file: &mut File) -> Result<Vec<Change>, String> {
    let mut text = String::new();
    let strange = || "it holds something that mek didn't write".to_owned();
    match file.take(MAX_FILE + 1).read_to_string(&mut text) {
        Ok(length) if length as u64 <= MAX_FILE => {}
        Err(e) if e.kind() != std::io::ErrorKind::InvalidData => return Err(e.to_string()),
        _ => return Err(strange()),
    }
    if text.is_empty() {
        return Ok(Vec::new());
    }
    // A line without its end is one that was cut off.
    let lines = text.strip_suffix('\n').ok_or_else(strange)?.split('\n');
    lines.map(Change::parse).collect::<Option<_>>().ok_or_else(strange)
}

/// Over the old text, which is cut off only then: if this ends in the middle, the file has too many changes
/// or is none that [`read`] takes, and never too few.
fn write(file: &mut File, changes: &[Change]) -> std::io::Result<()> {
    let text: String = changes.iter().map(|change| change.line()).collect();
    file.rewind()?;
    file.write_all(text.as_bytes())?;
    file.set_len(text.len() as u64)?;
    file.sync_all()
}

impl Limit {
    /// When this limit allows `new`, if it doesn't now.
    fn full_until(&self, changes: &[Change], new: &Change) -> Option<u64> {
        let ends = |change: &Change| change.at.saturating_add(self.within);
        let mut ends: Vec<u64> = changes.iter().filter(|change| (self.same)(change, new)).map(ends).filter(|end| *end > new.at).collect();
        ends.sort_unstable();
        ends.len().checked_sub(self.times).map(|over| ends[over])
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wish {
    Rerun { only_failed: bool },
    Cancel,
}

/// How often and how long apart mek looks whether the host shows the change.
const LOOKS: usize = 5;
const PAUSE: Duration = Duration::from_secs(2);

impl Wish {
    /// Whether the run is one that this can be done to. What mek can't tell, the host decides.
    fn fits(self, run: &Run) -> Result<(), Error> {
        let only = match (self, run.state) {
            (Wish::Rerun { .. }, State::Queued | State::Running) => "a finished run can start again",
            (Wish::Rerun { only_failed: true }, state) if state == State::Skipped || state.verdict() == Verdict::Green => {
                "a run with a failed job can repeat those"
            }
            (Wish::Cancel, state) if !matches!(state.verdict(), Verdict::Pending) && state != State::Unknown => {
                "a run that isn't finished can be cancelled"
            }
            _ => return Ok(()),
        };
        Err(Error::WrongState { only, state: run.state.word() })
    }

    /// Whether `now` shows what was done to the run `before`.
    fn shows(self, before: &Run, now: &Run) -> bool {
        match self {
            Wish::Rerun { .. } => now.attempt > before.attempt,
            Wish::Cancel => now.state.verdict() != Verdict::Pending,
        }
    }
}

/// Does it, once, and gives the run as the host shows it some seconds later. The old state can stay for
/// a moment, and who then waits for the run would get the last attempt's result.
///
/// `attempt` is the one that the caller looked at. If the run has another one, somebody started it again,
/// and nothing happens. The host takes no attempt with the request, so this can still change between mek's
/// look and the request, some milliseconds later.
pub(crate) async fn change(ctx: &Context, repo: &Repository, id: u64, attempt: Option<u64>, wish: Wish) -> Result<ChangeView, Error> {
    let allowed = async |count| match &ctx.writes {
        Some(writes) => {
            let new = Change::new(ctx.clock.unix().as_secs(), ctx.backend.host(), repo, id);
            writes.one_more(new, count, &*ctx.sleeper).await
        }
        None => Ok(()),
    };
    // Before any request: who asks too often costs nothing.
    allowed(false).await?;
    ctx.admit_change()?;
    let before = ctx.backend.run(repo, id).await?;
    if let Some(asked) = attempt.filter(|asked| *asked != before.attempt) {
        return Err(Error::OtherAttempt { asked, now: before.attempt });
    }
    wish.fits(&before)?;
    if ctx.writes.is_some() && wish != Wish::Cancel && before.attempt >= ATTEMPTS {
        return Err(Error::TooManyAttempts { attempts: before.attempt });
    }
    // The look may have been the last request: then nothing is sent, and nothing counts.
    ctx.any_left()?;
    // From here it counts, whatever the host answers: it may have done it all the same.
    allowed(true).await?;
    match wish {
        Wish::Rerun { only_failed } => ctx.backend.rerun(repo, id, only_failed).await?,
        Wish::Cancel => ctx.backend.cancel(repo, id).await?,
    }
    let mut run = before.clone();
    for look in 0..LOOKS {
        if ctx.any_left().is_err() {
            break;
        }
        if look > 0 {
            ctx.sleeper.sleep_for(PAUSE).await;
        }
        // It is done. That a look failed isn't worth an error, which would read as if it weren't.
        if let Ok(now) = ctx.backend.run(repo, id).await {
            run = now;
        }
        if wish.shows(&before, &run) {
            break;
        }
    }
    let note = (!wish.shows(&before, &run)).then(|| match wish {
        Wish::Rerun { .. } => {
            format!("{} took the request but doesn't show the new attempt yet: look again before you wait for it", ctx.backend.host())
        }
        Wish::Cancel => format!("{} took the request; the run ends when its jobs have stopped", ctx.backend.host()),
    });
    let asked = if wish == Wish::Cancel { "cancel" } else { "rerun" };
    Ok(ChangeView {
        asked,
        repository: repo.to_string(),
        workflow: run.workflow,
        event: run.event,
        branch: run.branch,
        run: run.id,
        attempt: run.attempt,
        state: run.state,
        url: run.url,
        note,
    })
}

#[cfg(test)]
mod tests;
