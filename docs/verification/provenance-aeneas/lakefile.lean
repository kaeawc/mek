import Lake
open Lake DSL

-- The Aeneas Lean library at the commit of the Aeneas and Charon used to translate matching.rs.
require aeneas from git
  "https://github.com/AeneasVerif/aeneas.git" @ "ab0f2177190919e93e9ad19ede397c239ab229eb" / "backends/lean"

package «provenance-aeneas»

@[default_target] lean_lib Matching {}
@[default_target] lean_lib MatchingProofs {}
