//! One message a line, over stdin and stdout, for `rmcp`. Its own transport reads on while a client takes
//! no answers, and keeps all of them; and it says nothing to a line that it can't read.

use super::GRACE;
use crate::wait::Sleep;
use rmcp::RoleServer;
use rmcp::model::{ClientJsonRpcMessage, ClientNotification, ErrorData, JsonRpcMessage, RequestId, ServerJsonRpcMessage};
use rmcp::transport::Transport;
use serde_json::Value;
use std::collections::HashMap;
use std::io::Result;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;

/// The longest message mek reads.
const MAX_LINE: usize = 1 << 20;

/// How many requests may wait for their answer or for the client to take it. Twice as many as can stay open
/// (32 calls and 32 subscriptions), so a ping is always read. While there are so many, mek reads no more.
pub(super) const MAX_OPEN: usize = 128;

/// A client that takes nothing for this long, while so many answers wait, isn't there any more.
const UNREAD: Duration = Duration::from_mins(1);

/// A line to write, and the place of the request that it answers: free once it is written.
type Outgoing = (Vec<u8>, Option<OwnedSemaphorePermit>);

pub(super) struct Lines<R> {
    input: BufReader<R>,
    /// What has been read of the next line. It is here because `receive` can be dropped at any time.
    line: Vec<u8>,
    /// Whether the line is too long, so that the rest of it is only skipped.
    skips: bool,
    output: mpsc::UnboundedSender<Outgoing>,
    places: Arc<Semaphore>,
    /// For the next request.
    place: Option<OwnedSemaphorePermit>,
    open: HashMap<RequestId, OwnedSemaphorePermit>,
    sleeper: Arc<dyn Sleep>,
    gone: watch::Sender<bool>,
}

/// Writes lines until there are no more, or nobody reads them.
async fn write(mut output: impl AsyncWrite + Unpin, mut lines: mpsc::UnboundedReceiver<Outgoing>) -> Result<()> {
    while let Some((line, _place)) = lines.recv().await {
        output.write_all(&line).await?;
        output.flush().await?;
    }
    Ok(())
}

/// What is written. It ends with the [`Lines`], or with the client.
pub(super) struct Writing(JoinHandle<Result<()>>, Arc<dyn Sleep>);

impl Writing {
    /// Waits until the client has taken the rest, but not for long: it may have stopped reading.
    pub(super) async fn finish(self) -> Result<()> {
        let mut task = self.0;
        tokio::select! {
            biased;
            done = &mut task => done.map_err(std::io::Error::other)?,
            () = self.1.sleep_for(GRACE) => {
                task.abort();
                Ok(())
            }
        }
    }
}

impl<R: AsyncRead + Send + Unpin> Lines<R> {
    /// `gone` becomes true when the client has closed its side.
    pub(super) fn new(
        input: R,
        output: impl AsyncWrite + Send + Unpin + 'static,
        sleeper: Arc<dyn Sleep>,
        gone: watch::Sender<bool>,
    ) -> (Lines<R>, Writing) {
        let (sender, lines) = mpsc::unbounded_channel();
        let writing = Writing(tokio::spawn(write(output, lines)), sleeper.clone());
        let places = Arc::new(Semaphore::new(MAX_OPEN));
        let (input, line, open) = (BufReader::new(input), Vec::new(), HashMap::new());
        (Lines { input, line, skips: false, output: sender, places, place: None, open, sleeper, gone }, writing)
    }

    fn put(&self, message: &ServerJsonRpcMessage, place: Option<OwnedSemaphorePermit>) -> Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        self.output.send((line, place)).map_err(|_| std::io::ErrorKind::BrokenPipe.into())
    }

    /// The next line, without its end, or none when there are no more or nobody takes the answers.
    async fn next(&mut self) -> Option<Read> {
        if self.place.is_none() {
            self.place = self.places.clone().try_acquire_owned().ok();
        }
        if self.place.is_none() {
            tokio::select! {
                place = self.places.clone().acquire_owned() => self.place = Some(place.ok()?),
                () = self.sleeper.sleep_for(UNREAD) => return None,
                () = self.output.closed() => return None,
            }
        }
        loop {
            let read = tokio::select! {
                read = self.input.fill_buf() => read.unwrap_or_default(),
                () = self.output.closed() => return None,
            };
            let end = read.iter().position(|byte| *byte == b'\n');
            let part = &read[..end.unwrap_or(read.len())];
            self.skips |= self.line.len().saturating_add(part.len()) > MAX_LINE;
            if self.skips {
                self.line.clear();
            } else {
                self.line.extend_from_slice(part);
            }
            let (ended, used) = (read.is_empty(), part.len().saturating_add(usize::from(end.is_some())));
            self.input.consume(used);
            if ended && self.line.is_empty() && !self.skips {
                return None;
            }
            if ended || end.is_some() {
                let line = std::mem::take(&mut self.line);
                return Some(if std::mem::take(&mut self.skips) { Read::TooLong } else { Read::Line(line) });
            }
        }
    }

    /// The message in a line, or the error to answer with, and to which request.
    fn understand(&self, read: Read) -> std::result::Result<ClientJsonRpcMessage, (ErrorData, Option<RequestId>)> {
        let Read::Line(line) = read else {
            return Err((ErrorData::parse_error("a message may have at most 1 MB", None), None));
        };
        // Deeper than 128 is an error here too, which keeps the stack from its end.
        let Ok(value) = serde_json::from_slice::<Value>(&line) else {
            return Err((ErrorData::parse_error("not JSON, or nested too deeply", None), None));
        };
        let id = value.get("id").and_then(|id| serde_json::from_value(id.clone()).ok());
        match serde_json::from_value(value) {
            Ok(JsonRpcMessage::Request(request)) if self.open.contains_key(&request.id) => {
                Err((ErrorData::invalid_request("a request with this id has no answer yet", None), None))
            }
            Ok(message) => Ok(message),
            Err(_) => Err((ErrorData::invalid_request("not a message", None), id)),
        }
    }
}

enum Read {
    Line(Vec<u8>),
    TooLong,
}

impl<R: AsyncRead + Send + Unpin> Transport<RoleServer> for Lines<R> {
    type Error = std::io::Error;

    /// Only puts it in the line, where an answer keeps its request's place.
    fn send(&mut self, message: ServerJsonRpcMessage) -> impl Future<Output = Result<()>> + Send + 'static {
        let id = match &message {
            JsonRpcMessage::Response(answer) => Some(&answer.id),
            JsonRpcMessage::Error(answer) => answer.id.as_ref(),
            _ => None,
        };
        let place = id.and_then(|id| self.open.remove(id));
        std::future::ready(self.put(&message, place))
    }

    async fn receive(&mut self) -> Option<ClientJsonRpcMessage> {
        while let Some(read) = self.next().await {
            if matches!(&read, Read::Line(line) if line.trim_ascii().is_empty()) {
                continue;
            }
            match self.understand(read) {
                Ok(JsonRpcMessage::Request(request)) => {
                    self.open.extend(self.place.take().map(|place| (request.id.clone(), place)));
                    return Some(JsonRpcMessage::Request(request));
                }
                // mek asks the client nothing, so there is nothing to answer.
                Ok(JsonRpcMessage::Response(_) | JsonRpcMessage::Error(_)) => {}
                Ok(message) => {
                    if let JsonRpcMessage::Notification(notice) = &message
                        && let ClientNotification::CancelledNotification(cancelled) = &notice.notification
                        && let Some(id) = &cancelled.params.request_id
                    {
                        // It gets no answer.
                        self.open.remove(id);
                    }
                    return Some(message);
                }
                Err((error, id)) => {
                    let place = self.place.take();
                    self.put(&ServerJsonRpcMessage::error(error, id), place).ok()?;
                }
            }
        }
        self.gone.send_replace(true);
        None
    }

    /// The lines that wait are written all the same, see [`Writing::finish`].
    fn close(&mut self) -> impl Future<Output = Result<()>> + Send {
        std::future::ready(Ok(()))
    }
}
