//! The process that runs one program. It has no secret, opens nothing and is killed with its program.

use crate::functions::FUNCTIONS;
use crate::message::{End, Reply, Said, Start};
use mek_core::clock::lock;
use psychoscript::{Clock, DisabledClock, DisabledRandom, HostError, HostFunction, HostValue, Limits, ProgramOptions, Runtime};
use rustix::process::{Resource, Rlimit, nice, setrlimit};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

/// docs/design.md, "Limits". The time for a whole run, with its waits, is the runner's.
fn limits() -> Limits {
    Limits {
        // CPU time: on a machine that is busy with something else, a program gets as far as on any other.
        clock: Clock::ThreadCpu,
        slice_ms: Some(1000),
        max_steps: Some(1_000_000),
        max_heap_bytes: Some(16 << 20),
        max_source_bytes: Some(64 << 10),
        max_output_bytes: Some(64 << 10),
        ..Limits::default()
    }
}

/// What the kernel stops, whatever the interpreter does. A program that keeps to [`limits`] gets nowhere near.
pub(crate) const CPU_SECONDS: u64 = 5;
/// Linux counts every page that can be written, macOS none.
pub(crate) const MEMORY: u64 = 128 << 20;

/// Can't be undone, so nothing the program does later gets around it.
fn confine() -> std::io::Result<()> {
    let limit = |resource, most| setrlimit(resource, Rlimit { current: Some(most), maximum: Some(most) });
    limit(Resource::Cpu, CPU_SECONDS)?;
    limit(Resource::Data, MEMORY)?;
    limit(Resource::Core, 0)?;
    limit(Resource::Fsize, 0)?;
    // It keeps the two pipes to mek and opens nothing more: no file, no socket.
    limit(Resource::Nofile, 0)?;
    // mek's own work goes first.
    nice(19)?;
    Ok(())
}

/// The calls that wait for their answer. `None` once mek has closed the pipe.
type Waiting = Arc<Mutex<HashMap<u32, oneshot::Sender<Result<Value, String>>>>>;

fn say(said: &Said) {
    let mut line = serde_json::to_vec(said).unwrap_or_default();
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    if out.write_all(&line).and_then(|()| out.flush()).is_err() {
        // mek is gone, or doesn't want to know any more.
        std::process::exit(1);
    }
}

/// Runs the program on standard input, and asks on standard output. Returns only on an error of its own.
pub fn main() -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build()?;
    confine()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let start: Start = serde_json::from_str(&line)?;
    let waiting = Waiting::default();
    let answers = waiting.clone();
    std::thread::Builder::new().spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Some(reply) = line.ok().and_then(|l| serde_json::from_str::<Reply>(&l).ok()) else { break };
            if let Some(call) = lock(&answers).remove(&reply.id) {
                let _ = call.send(reply.value);
            }
        }
        // mek has stopped, or was killed and couldn't stop this.
        std::process::exit(1);
    })?;

    let options = ProgramOptions::new().bindings([("change", start.change)]);
    let no_clock = "a pipeline has no clock: after a restart of mek it has to do the same again";
    let no_random = "a pipeline has no random numbers: after a restart of mek it has to do the same again";
    let calls = waiting.clone();
    let engine = Runtime::make()
        .limits(limits())
        .offload(false)
        .clock(DisabledClock::new(no_clock))
        .random(DisabledRandom::new(no_random))
        .globals(move |_| functions(&calls));
    let outcome = runtime.block_on(engine.program(start.code.as_str(), &options).run_async());
    let unanswered = lock(&waiting).len();
    let (error, logs) = match outcome {
        Ok(outcome) => (outcome.result.as_ref().err().map(ToString::to_string), outcome.log_lines()),
        Err(interrupted) => (Some(interrupted.to_string()), Vec::new()),
    };
    say(&Said::End(End { error, unanswered, logs }));
    std::process::exit(0);
}

/// All that a program can reach, besides the language itself and `change`.
fn functions(waiting: &Waiting) -> Vec<(&'static str, HostValue)> {
    let next = Arc::new(Mutex::new(0_u32));
    let made = FUNCTIONS.iter().map(|function| {
        let (name, waiting, next) = (function.name, waiting.clone(), next.clone());
        let call = HostFunction::new_async(move |arguments, _| {
            let (answer, answered) = oneshot::channel();
            let id = {
                let mut next = lock(&next);
                *next = next.wrapping_add(1);
                *next
            };
            lock(&waiting).insert(id, answer);
            say(&Said::Call { id, function: name.to_owned(), arguments: data(name, &arguments) });
            async move {
                match answered.await {
                    Ok(Ok(value)) => Ok(HostValue::from_json(&value)),
                    Ok(Err(why)) => Err(HostError::located("TypeError", why)),
                    Err(_) => Err(HostValue::Interrupt),
                }
            }
        });
        (name, HostValue::from(call))
    });
    made.collect()
}

/// The arguments as JSON. `undefined` isn't in JSON, and leaving it out would hide a misspelled name.
fn data(name: &str, arguments: &[HostValue]) -> Result<Vec<Value>, String> {
    fn missing(value: &HostValue) -> Option<String> {
        match value {
            HostValue::Object(fields) => fields.iter().find_map(|(key, value)| match value {
                HostValue::Undefined => Some(key.to_string()),
                value => missing(value),
            }),
            HostValue::Array(items) => items.iter().find_map(missing),
            _ => None,
        }
    }
    if let Some(key) = arguments.iter().find_map(missing) {
        return Err(format!("{name}: `{key}` has no value"));
    }
    arguments.iter().map(|a| a.to_json().ok_or_else(|| format!("{name}: takes only data"))).collect()
}
