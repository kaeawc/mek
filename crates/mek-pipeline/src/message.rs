//! What mek and a program's process say to each other: one JSON object on each line.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The first line the process gets.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Start {
    pub(crate) code: String,
    /// The program's `change`.
    pub(crate) change: Value,
}

/// A line from the process.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Said {
    Call {
        id: u32,
        function: String,
        /// JSON in JSON, so that mek sees how long it is before it reads it: a short text can make a large value. An
        /// error is an argument that isn't data, such as an option without a value.
        arguments: Result<String, String>,
    },
    End(End),
}

#[derive(Debug, Default, Deserialize, Serialize, PartialEq)]
pub(crate) struct End {
    /// Why the program failed. `None` if it ended by itself.
    pub(crate) error: Option<String>,
    /// The functions whose jobs it didn't wait for.
    pub(crate) forgotten: Vec<String>,
    pub(crate) logs: Vec<String>,
}

/// Every other line to the process: the answer to a call. An error is thrown where the program waits.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Reply {
    pub(crate) id: u32,
    pub(crate) value: Result<Value, String>,
}
