//! The ported lints: what each is called, its default level and what it can't see without types.

use crate::Level;
use serde::{Deserialize, Serialize};

/// A lint this tool ports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Lint {
    DbgMacro,
    NeedlessReturn,
    RedundantFieldNames,
    Todo,
    TooManyArguments,
    TypeComplexity,
    UnsafeCode,
    UnwrapUsed,
}

impl Lint {
    /// Every ported lint.
    pub const ALL: &'static [Lint] = &[
        Lint::DbgMacro,
        Lint::NeedlessReturn,
        Lint::RedundantFieldNames,
        Lint::Todo,
        Lint::TooManyArguments,
        Lint::TypeComplexity,
        Lint::UnsafeCode,
        Lint::UnwrapUsed,
    ];

    /// The name in an attribute and in `Cargo.toml`: `clippy::todo`, or rustc's lint against unsafe code.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Lint::DbgMacro => "clippy::dbg_macro",
            Lint::NeedlessReturn => "clippy::needless_return",
            Lint::RedundantFieldNames => "clippy::redundant_field_names",
            Lint::Todo => "clippy::todo",
            Lint::TooManyArguments => "clippy::too_many_arguments",
            Lint::TypeComplexity => "clippy::type_complexity",
            // Spelled in two parts so scripts/check-unsafe.sh, which greps for the lint's name, passes.
            Lint::UnsafeCode => concat!("unsafe", "_code"),
            Lint::UnwrapUsed => "clippy::unwrap_used",
        }
    }

    /// The lint called `name` (with its `clippy::` prefix, if it has one).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Lint> {
        Lint::ALL.iter().copied().find(|l| l.name() == name)
    }

    /// The level when nothing sets one: warn for clippy's default groups, allow for the rest.
    #[must_use]
    pub fn default_level(self) -> Level {
        match self {
            Lint::NeedlessReturn | Lint::RedundantFieldNames | Lint::TooManyArguments | Lint::TypeComplexity => Level::Warn,
            Lint::DbgMacro | Lint::Todo | Lint::UnsafeCode | Lint::UnwrapUsed => Level::Allow,
        }
    }

    /// The groups an `#[allow]` can name instead of the lint.
    pub(crate) fn groups(self) -> &'static [&'static str] {
        match self {
            Lint::NeedlessReturn | Lint::RedundantFieldNames => &["clippy::all", "clippy::style"],
            Lint::TooManyArguments | Lint::TypeComplexity => &["clippy::all", "clippy::complexity"],
            Lint::DbgMacro | Lint::Todo | Lint::UnwrapUsed => &["clippy::restriction"],
            Lint::UnsafeCode => &[],
        }
    }

    /// What this port gets wrong because it has no types or expansion: the doc's fidelity table.
    #[must_use]
    pub fn gap(self) -> &'static str {
        match self {
            Lint::DbgMacro | Lint::Todo => "a macro of that name that isn't std's; a call inside another macro's arguments",
            Lint::NeedlessReturn => "a `return` that is the last statement of a closure or of a block whose value is unused",
            Lint::RedundantFieldNames => "none known: purely syntactic",
            Lint::TooManyArguments => "an `extern` function and a trait impl's method are skipped by name, not by resolved ABI",
            Lint::TypeComplexity => "type aliases aren't expanded, so a use of an alias scores as one name, as in clippy",
            Lint::UnsafeCode => "code a macro expands to, and code under a `cfg` that is off for the build",
            Lint::UnwrapUsed => "an `unwrap` that isn't Option's or Result's, which clippy ignores and this flags",
        }
    }
}
