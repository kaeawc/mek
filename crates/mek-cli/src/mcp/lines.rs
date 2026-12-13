//! One message a line, over stdin and stdout, for `rmcp`. Its own transport reads on while a client takes
//! no answers, and keeps all of them; and it says nothing to a line that it can't read.

use super::GRACE;
use crate::wait::Sleep;
use bytes::BytesMut;
use rmcp::RoleServer;
use rmcp::model::{ClientJsonRpcMessage, ClientNotification, ErrorData, JsonRpcMessage, RequestId, ServerJsonRpcMessage};
use rmcp::transport::Transport;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Error, ErrorKind, Result};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;

/// The longest message mek reads.
const MAX_LINE: usize = 1 << 20;

/// How many requests may wait for their answer or for the client to take it. Twice as many as can stay open
/// (32 calls and 32 subscriptions), so a ping is always read. While there are so many, mek answers no more.
pub(super) const MAX_OPEN: usize = 128;

/// A client that takes nothing for this long, while so many answers wait, isn't there any more.
const UNREAD: Duration = Duration::from_mins(1);

/// What is written at once. Small, so that a slow reader is seen to read.
const PART: usize = 1 << 10;

/// A line to write, and the place that is free once it is written. Without a line it only frees the place,
/// after all that was said before.
type Outgoing = (Vec<u8>, Option<OwnedSemaphorePermit>);

type Timer = Pin<Box<dyn Future<Output = ()> + Send>>;

pub(super) struct Lines<R> {
    input: R,
    /// What has been read and not used yet. It is here because `receive` can be dropped at any time.
    ahead: BytesMut,
    /// How much of it has no end of a line.
    searched: usize,
    /// Whether the line is too long, so that the rest of it is only skipped.
    skips: bool,
    /// Whether the client has closed its side. There can still be something in `ahead`.
    ended: bool,
    output: mpsc::UnboundedSender<Outgoing>,
    taken: Arc<AtomicU64>,
    places: Arc<Semaphore>,
    /// For the next request.
    place: Option<OwnedSemaphorePermit>,
    open: HashMap<RequestId, OwnedSemaphorePermit>,
    /// Ends when the client isn't there any more. Only while there is no place.
    idle: Option<Timer>,
    sleeper: Arc<dyn Sleep>,
    gone: watch::Sender<bool>,
}

/// Writes lines until there are no more, or nobody reads them, and counts in `taken` the parts that the
/// client took.
async fn write(mut output: impl AsyncWrite + Unpin, mut lines: mpsc::UnboundedReceiver<Outgoing>, taken: Arc<AtomicU64>) -> Result<()> {
    while let Some((line, _place)) = lines.recv().await {
        for part in line.chunks(PART) {
            output.write_all(part).await?;
            output.flush().await?;
            taken.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// Ends when the client has taken nothing for this long.
async fn idle(taken: Arc<AtomicU64>, sleeper: Arc<dyn Sleep>, time: Duration) {
    loop {
        let before = taken.load(Ordering::Relaxed);
        sleeper.sleep_for(time).await;
        if taken.load(Ordering::Relaxed) == before {
            return;
        }
    }
}

/// What is written. It ends with the [`Lines`], or with the client.
pub(super) struct Writing {
    task: JoinHandle<Result<()>>,
    taken: Arc<AtomicU64>,
    sleeper: Arc<dyn Sleep>,
}

impl Writing {
    /// Waits until the client has taken the rest, as long as it takes anything. If it doesn't, that is an
    /// error: an answer is missing, or only half there.
    pub(super) async fn finish(mut self) -> Result<()> {
        tokio::select! {
            biased;
            done = &mut self.task => done.map_err(Error::other)?,
            () = idle(self.taken, self.sleeper, GRACE) => {
                self.task.abort();
                Err(Error::new(ErrorKind::TimedOut, "the client stopped reading before it had every answer"))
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
        let taken = Arc::new(AtomicU64::new(0));
        let writing = Writing { task: tokio::spawn(write(output, lines, taken.clone())), taken: taken.clone(), sleeper: sleeper.clone() };
        let lines = Lines {
            input,
            ahead: BytesMut::new(),
            searched: 0,
            skips: false,
            ended: false,
            output: sender,
            taken,
            places: Arc::new(Semaphore::new(MAX_OPEN)),
            place: None,
            open: HashMap::new(),
            idle: None,
            sleeper,
            gone,
        };
        (lines, writing)
    }

    fn put(&self, message: &ServerJsonRpcMessage, place: Option<OwnedSemaphorePermit>) -> Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        self.output.send((line, place)).map_err(|_| ErrorKind::BrokenPipe.into())
    }

    /// Waits for a place for the next request, or gives none when nobody takes the answers. Meanwhile it reads
    /// on, as much as one message may have: only so does it see that the client has closed its side.
    async fn room(&mut self) -> Option<()> {
        while self.place.is_none() {
            let time = if self.ended { GRACE } else { UNREAD };
            let idle = self.idle.get_or_insert_with(|| Box::pin(idle(self.taken.clone(), self.sleeper.clone(), time)));
            tokio::select! {
                biased;
                place = self.places.clone().acquire_owned() => self.place = Some(place.ok()?),
                () = self.output.closed() => return None,
                ended = read_on(&mut self.input, &mut self.ahead), if !self.ended && self.ahead.len() <= MAX_LINE => {
                    if ended {
                        (self.ended, self.idle) = (true, None);
                    }
                }
                () = idle => return None,
            }
        }
        self.idle = None;
        Some(())
    }

    /// The next line, without its end, or none when there are no more or nobody takes the answers.
    async fn next(&mut self) -> Option<Read> {
        self.room().await?;
        loop {
            let end = self.ahead[self.searched..].iter().position(|byte| *byte == b'\n').map(|end| self.searched.saturating_add(end));
            let used = end.unwrap_or(self.ahead.len());
            self.skips |= used > MAX_LINE;
            if end.is_some() || (self.ended && (used > 0 || self.skips)) {
                let line = self.ahead.split_to(used);
                // Its end, if it has one.
                let _ = self.ahead.split_to(usize::from(end.is_some()));
                self.searched = 0;
                return Some(if std::mem::take(&mut self.skips) { Read::TooLong } else { Read::Line(line) });
            }
            if self.ended {
                return None;
            }
            if self.skips {
                self.ahead.clear();
            }
            self.searched = self.ahead.len();
            tokio::select! {
                ended = read_on(&mut self.input, &mut self.ahead) => self.ended = ended,
                () = self.output.closed() => return None,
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

/// Reads some more, and gives whether there is no more. What was read stays if this is dropped.
async fn read_on(input: &mut (impl AsyncRead + Unpin), ahead: &mut BytesMut) -> bool {
    ahead.reserve(8 << 10);
    input.read_buf(ahead).await.unwrap_or_default() == 0
}

enum Read {
    Line(BytesMut),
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
                        // It gets no answer, but what was said about it waits for the client too.
                        if let Some(place) = self.open.remove(id) {
                            self.output.send((Vec::new(), Some(place))).ok()?;
                        }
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
