//! The process that runs one program. It has no secret, opens nothing and is killed with its program.

use crate::functions::{FUNCTIONS, short};
use crate::message::{End, Reply, Said, Start};
use crate::runner::MAX_CODE;
use mek_core::clock::lock;
use psychoscript::{
    Clock, Diagnostic, DisabledClock, DisabledRandom, HostError, HostFunction, HostValue, Limits, ProgramOptions, Returned, Runtime,
};
use rustix::process::{Resource, Rlimit, nice, setrlimit};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

/// docs/design.md, "Limits". The time for a whole run, with its waits, is the runner's.
fn limits() -> Limits {
    Limits {
        // CPU time: on a machine that is busy with something else, a program gets as far as on any other.
        clock: Clock::ThreadCpu,
        slice_ms: Some(500),
        max_steps: Some(1_000_000),
        max_heap_bytes: Some(16 << 20),
        max_source_bytes: Some(MAX_CODE),
        max_output_bytes: Some(64 << 10),
        ..Limits::default()
    }
}

/// What the kernel stops, whatever the interpreter does. A program that keeps to [`limits`] gets nowhere near.
pub(crate) const CPU_SECONDS: u64 = 1;
/// Linux counts every page that can be written. macOS counts none and refuses the limit, so there it isn't set.
pub(crate) const MEMORY: u64 = 128 << 20;

/// Can't be undone, so nothing the program does later gets around it.
fn confine() -> std::io::Result<()> {
    let limit = |resource, most| setrlimit(resource, Rlimit { current: Some(most), maximum: Some(most) });
    // At the first limit the kernel's signal says why, at the second it doesn't.
    setrlimit(Resource::Cpu, Rlimit { current: Some(CPU_SECONDS), maximum: Some(CPU_SECONDS.saturating_add(1)) })?;
    if cfg!(target_os = "linux") {
        limit(Resource::Data, MEMORY)?;
    }
    limit(Resource::Core, 0)?;
    limit(Resource::Fsize, 0)?;
    // It keeps the two pipes to mek and opens nothing more: no file, no socket.
    limit(Resource::Nofile, 0)?;
    // mek's own work goes first.
    nice(19)?;
    Ok(())
}

/// A call that has no answer yet, or that nothing has waited for yet.
struct Open {
    function: &'static str,
    answer: Option<oneshot::Sender<Result<Value, String>>>,
    waited: bool,
}

/// By the program's number for the call.
type Calls = Arc<Mutex<BTreeMap<u32, Open>>>;

/// Forgets the calls that have both.
fn settle(calls: &Calls, id: u32, change: impl FnOnce(&mut Open)) {
    let mut calls = lock(calls);
    if let Some(call) = calls.get_mut(&id) {
        change(call);
        if call.waited && call.answer.is_none() {
            calls.remove(&id);
        }
    }
}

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
    let calls = Calls::default();
    let answers = calls.clone();
    std::thread::Builder::new().spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Some(reply) = line.ok().and_then(|l| serde_json::from_str::<Reply>(&l).ok()) else { break };
            settle(&answers, reply.id, |call| {
                if let Some(answer) = call.answer.take() {
                    let _ = answer.send(reply.value);
                }
            });
        }
        // mek has stopped, or was killed and couldn't stop this.
        std::process::exit(1);
    })?;

    let options = ProgramOptions::new().bindings([("change", start.change)]);
    let no_clock = "a pipeline has no clock: after a restart of mek it has to do the same again";
    let no_random = "a pipeline has no random numbers: after a restart of mek it has to do the same again";
    let names: Vec<&str> = FUNCTIONS.iter().map(|f| f.name).collect();
    let code = format!("const NAMES = {};\n{}", serde_json::json!(names), include_str!("functions.js"));
    let functions = Runtime::make().compile_module(&code, "mek").map_err(|e| std::io::Error::other(e.message_lossy()))?;
    let made = calls.clone();
    let engine = Runtime::make()
        .limits(limits())
        .offload(false)
        .clock(DisabledClock::new(no_clock))
        .random(DisabledRandom::new(no_random))
        .boot_modules([functions])
        .globals(move |_| globals(&made));
    let outcome = runtime.block_on(engine.program(start.code.as_str(), &options).run_async());
    let forgotten = lock(&calls).values().map(|call| call.function.to_owned()).collect();
    let (error, logs) = match outcome {
        Ok(outcome) => (outcome.result.as_ref().err().map(shown), outcome.log_lines()),
        Err(interrupted) => (Some(interrupted.to_string()), Vec::new()),
    };
    say(&Said::End(End { error, forgotten, logs }));
    std::process::exit(0);
}

fn shown(error: &Diagnostic) -> String {
    let (kind, message) = (error.kind.name(), short(&error.message_lossy()));
    let line = error.location.map(|(line, _)| format!(" (line {line})")).unwrap_or_default();
    format!("{kind}: {message}{line}")
}

/// What functions.js is made of. A program that calls these itself can only fool itself.
fn globals(calls: &Calls) -> Vec<(&'static str, HostValue)> {
    let (made, waits) = (calls.clone(), calls.clone());
    // Not `new_async`: that one would note the call only after something already waits for it.
    let call = HostFunction::new(move |arguments, _| {
        let (answer, answered) = oneshot::channel();
        if let Err(why) = ask(&made, &arguments, answer) {
            return Returned::Now(Err(refuse(why)));
        }
        Returned::Pending(Box::pin(async move {
            match answered.await {
                Ok(Ok(value)) => Ok(HostValue::from_json(&value)),
                Ok(Err(why)) => Err(refuse(why)),
                Err(_) => Err(HostValue::Interrupt),
            }
        }))
    });
    let waits = HostFunction::new(move |arguments, _| {
        if let Some(id) = arguments.first().and_then(number) {
            settle(&waits, id, |call| call.waited = true);
        }
        Ok(HostValue::Undefined)
    });
    vec![("__call", HostValue::from(call)), ("__waits", HostValue::from(waits))]
}

fn refuse(why: String) -> HostValue {
    HostError::located("TypeError", why)
}

fn number(value: &HostValue) -> Option<u32> {
    value.to_json()?.as_u64()?.try_into().ok()
}

/// Tells mek of one call.
fn ask(calls: &Calls, arguments: &[HostValue], answer: oneshot::Sender<Result<Value, String>>) -> Result<(), String> {
    let [id, name, HostValue::Array(arguments)] = arguments else { return Err("call mek's functions by their names".to_owned()) };
    let function = FUNCTIONS.iter().find(|f| name.as_str() == Some(f.name));
    let (Some(id), Some(function)) = (number(id), function) else { return Err("call mek's functions by their names".to_owned()) };
    lock(calls).insert(id, Open { function: function.name, answer: Some(answer), waited: false });
    say(&Said::Call { id, function: function.name.to_owned(), arguments: data(function.name, arguments) });
    Ok(())
}

/// The arguments as JSON. `undefined` isn't in JSON, and leaving it out would hide a misspelled name.
fn data(name: &str, arguments: &[Option<HostValue>]) -> Result<String, String> {
    fn missing(value: &HostValue) -> Option<String> {
        match value {
            HostValue::Object(fields) => fields.iter().find_map(|(key, value)| match value {
                HostValue::Undefined => Some(key.to_string()),
                value => missing(value),
            }),
            HostValue::Array(items) => items.iter().flatten().find_map(missing),
            _ => None,
        }
    }
    if let Some(key) = arguments.iter().flatten().find_map(missing) {
        return Err(format!("{name}: `{key}` has no value"));
    }
    let json = |argument: &Option<HostValue>| argument.as_ref().and_then(HostValue::to_json);
    let data: Option<Vec<Value>> = arguments.iter().map(json).collect();
    data.map(|data| Value::Array(data).to_string()).ok_or_else(|| format!("{name}: takes only data"))
}
