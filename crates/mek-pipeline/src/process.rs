//! mek's end of a program's process.

use crate::COMMAND;
use crate::message::{Reply, Said, Start};
use crate::program::{CPU_SECONDS, MEMORY};
use serde::Serialize;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

/// The longest line mek reads. A call's arguments may have 64 KiB, and the log at the end too; JSON can write a
/// character in six.
const MAX_LINE: usize = 1 << 20;

/// Dropping it kills the process.
pub(crate) struct Process {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

impl Process {
    /// Starts `mek` again for one program. The environment has mek's secrets, so the process gets none of it.
    pub(crate) async fn start(mek: &Path, start: &Start) -> std::io::Result<Process> {
        #[expect(clippy::disallowed_methods, reason = "nothing else can stop a stranger's program: see the crate's documentation")]
        let mut command = tokio::process::Command::new(mek);
        command.arg(COMMAND).env_clear().current_dir("/").kill_on_drop(true);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(std::io::Error::other("no pipes"));
        };
        let mut process = Process { child, input, output: Lines::new(BufReader::new(output)) };
        process.write(start).await;
        Ok(process)
    }

    /// A process that has ended doesn't read. [`next`](Process::next) says how it did.
    async fn write(&mut self, message: &impl Serialize) {
        let mut line = serde_json::to_vec(message).unwrap_or_default();
        line.push(b'\n');
        let _ = self.input.write_all(&line).await;
    }

    pub(crate) async fn reply(&mut self, reply: &Reply) {
        self.write(reply).await;
    }

    /// The next thing the program says. The error is how its process ended without saying how the program did.
    /// Can be dropped and called again without losing anything.
    pub(crate) async fn next(&mut self) -> Result<Said, String> {
        match self.output.next().await {
            Ok(Some(line)) => {
                serde_json::from_slice(&line).map_err(|_| "its process said something that mek doesn't understand".to_owned())
            }
            Ok(None) => Err(self.child.wait().await.map_or_else(|e| e.to_string(), how)),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// How a process ended that didn't say so.
fn how(status: ExitStatus) -> String {
    // The same numbers on Linux and macOS.
    const ABORT: i32 = 6;
    const KILL: i32 = 9;
    const CPU: i32 = 24;
    match status.signal() {
        // What Rust does when there is no memory, and when a stack is full.
        Some(ABORT) => format!("it needed more than {} MiB of memory", MEMORY >> 20),
        Some(CPU) => format!("it computed for more than {CPU_SECONDS} seconds"),
        Some(KILL) => "its process was killed: perhaps the server has no memory left".to_owned(),
        _ => format!("its process ended by itself ({status})"),
    }
}

/// Lines of at most [`MAX_LINE`] bytes.
struct Lines<R> {
    from: R,
    line: Vec<u8>,
}

impl<R: AsyncBufRead + Unpin> Lines<R> {
    fn new(from: R) -> Self {
        Lines { from, line: Vec::new() }
    }

    /// `None` at the end. What came after the last line's end isn't a line.
    async fn next(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        loop {
            let some = self.from.fill_buf().await?;
            if some.is_empty() {
                return Ok(None);
            }
            let end = some.iter().position(|b| *b == b'\n');
            let part = end.and_then(|end| some.get(..end)).unwrap_or(some);
            if self.line.len().saturating_add(part.len()) > MAX_LINE {
                return Err(std::io::Error::other("it said more at once than mek reads"));
            }
            self.line.extend_from_slice(part);
            let used = part.len().saturating_add(usize::from(end.is_some()));
            self.from.consume(used);
            if end.is_some() {
                return Ok(Some(std::mem::take(&mut self.line)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_line_has_a_limit() {
        // A small buffer, so that a line comes in parts.
        let lines = |text: Vec<u8>| Lines::new(BufReader::with_capacity(7, std::io::Cursor::new(text)));
        let mut some = lines(b"a line\n\nanother line\nnot a line".to_vec());
        for expected in [Some(&b"a line"[..]), Some(b""), Some(b"another line"), None] {
            assert_eq!(some.next().await.expect("read").as_deref(), expected);
        }
        for (length, fits) in [(MAX_LINE, true), (MAX_LINE + 1, false)] {
            let mut line = vec![b'x'; length];
            line.push(b'\n');
            assert_eq!(lines(line).next().await.is_ok(), fits, "{length}");
        }
        assert!(lines(vec![b'x'; 2 * MAX_LINE]).next().await.is_err(), "a line without an end");
    }
}
