//! The split loaders, one per surface of `mek_ux::SURFACES`, and the descriptor each returns.
//!
//! On the web each loader is a WebAssembly chunk of its own, fetched the first time its surface
//! opens (or when the browser is idle); on the desktop its body runs directly. `crates/mek-ux`'s
//! tests read this file and require exactly one loader per surface, and no others.

use crate::State;
use rune::{Cx, El};

mod agents;
mod billing;
mod change;
mod changes;
mod ci;
mod code;
mod dir;
mod files;
pub(crate) mod inbox;
mod insights;
mod issues;
mod milestones;
mod org;
mod people;
mod pipeline;
mod queue;
mod repo;
pub(crate) mod repos;
mod review;
mod search;
mod security;
mod settings;

/// The inbox's fixed sample decisions: clearing them all (with no live one) empties it.
pub const INBOX_FIXED: usize = 6;

/// Settings: the group that leads the page.
pub const SETTINGS_FIRST_GROUP: usize = 2;

/// What a loaded chunk gives the shell: its name and how to draw it.
#[derive(Clone, Copy)]
pub struct Surface {
    pub chunk: &'static str,
    pub render: fn(&State, &mut Cx<State>) -> El,
}

#[rune::split("billing")]
pub async fn load_billing() -> Surface {
    billing::module()
}

#[rune::split("change")]
pub async fn load_change() -> Surface {
    change::module()
}

#[rune::split("ci")]
pub async fn load_ci() -> Surface {
    ci::module()
}

#[rune::split("code")]
pub async fn load_code() -> Surface {
    code::module()
}

#[rune::split("inbox")]
pub async fn load_inbox() -> Surface {
    inbox::module()
}

#[rune::split("issues")]
pub async fn load_issues() -> Surface {
    issues::module()
}

#[rune::split("milestones")]
pub async fn load_milestones() -> Surface {
    milestones::module()
}

#[rune::split("pipeline")]
pub async fn load_pipeline() -> Surface {
    pipeline::module()
}

#[rune::split("queue")]
pub async fn load_queue() -> Surface {
    queue::module()
}

#[rune::split("repo")]
pub async fn load_repo() -> Surface {
    repo::module()
}

#[rune::split("review")]
pub async fn load_review() -> Surface {
    review::module()
}

#[rune::split("search")]
pub async fn load_search() -> Surface {
    search::module()
}

#[rune::split("security")]
pub async fn load_security() -> Surface {
    security::module()
}

#[rune::split("settings")]
pub async fn load_settings() -> Surface {
    settings::module()
}

#[rune::split("agents")]
pub async fn load_agents() -> Surface {
    agents::module()
}

#[rune::split("changes")]
pub async fn load_changes() -> Surface {
    changes::module()
}

#[rune::split("dir")]
pub async fn load_dir() -> Surface {
    dir::module()
}

#[rune::split("files")]
pub async fn load_files() -> Surface {
    files::module()
}

#[rune::split("insights")]
pub async fn load_insights() -> Surface {
    insights::module()
}

#[rune::split("org")]
pub async fn load_org() -> Surface {
    org::module()
}

#[rune::split("people")]
pub async fn load_people() -> Surface {
    people::module()
}

#[rune::split("repos")]
pub async fn load_repos() -> Surface {
    repos::module()
}
