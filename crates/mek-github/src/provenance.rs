//! What the pipeline's `provenance()` reads: mek's provenance log (docs/verification/provenance.md),
//! kept by the server. A trait here, so this crate needn't know the server; `mek-server` implements it.

use mek_core::cache::BoxFut;
use mek_provenance::proof::ProvenCall;
use mek_provenance::record::Edit;

/// One logged record, and the tool call its proof proved.
pub type Logged = (Edit, Option<ProvenCall>);

/// The provenance log, as the pipeline asks it.
pub trait ProvenanceLog: Send + Sync {
    /// Every record logged for `path` in `repository`, in log order, with the tool call its proof
    /// proved (only the first record a call backed has it).
    fn records<'a>(&'a self, repository: &'a str, path: &'a str) -> BoxFut<'a, Result<Vec<Logged>, String>>;
}
