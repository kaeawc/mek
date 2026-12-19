#!/usr/bin/env python3
"""Census of clippy's lints by what they need. Usage: census.py <rust-clippy checkout> > census.tsv
Columns: lint, group, pass (early|late|both|none), tier, file."""
import re, sys, os, glob
root = sys.argv[1]
src = os.path.join(root, "clippy_lints/src")
files = [p for p in glob.glob(src + "/**/*.rs", recursive=True)]
decl = re.compile(r'declare_clippy_lint!\s*\{(.*?)\n\}', re.S)
head = re.compile(r'(?m)^\s*pub\s+([A-Z0-9_]+)\s*,\s*\n?\s*([a-z_]+)\s*,')
# lint_const -> (group, file)
lints = {}
for f in files:
    t = open(f).read()
    for m in decl.finditer(t):
        h = head.search(m.group(1))
        if h: lints[h.group(1)] = (h.group(2), f)
# per file: which pass kinds it implements
def passes(t):
    e = bool(re.search(r'impl(<[^>]*>)?\s+(rustc_lint::)?EarlyLintPass\s+for', t))
    l = bool(re.search(r'LateLintPass<[^>]*>\s+for', t))
    return e, l
TYPE = re.compile(r'typeck_results|expr_ty|pat_ty|node_type|type_of\(|implements_trait|is_type_diagnostic_item|is_type_lang_item|is_copy|is_trait_method|is_diag_item|adjusted|fn_sig|predicates_of|ParamEnv|TypingEnv|ConstEvalCtxt|ty_based_def|is_must_use|ExprUseVisitor|expr_adjustments|qpath_res|path_res|type_is_|ty_is_|ty::TyKind|rustc_middle::ty')
MIR = re.compile(r'optimized_mir|mir_promoted|mir_borrowck|rustc_mir_dataflow|visit_mir|MirLintPass|rustc_borrowck|MaybeStorageLive')
RES = re.compile(r'qpath_res|path_res|res\(|def_id|DefId|Res::|is_diag_item|match_def_path|paths::|get_diagnostic_name|item_name|def_path|lang_item|opt_def_id|is_from_proc_macro|cx\.tcx')
rows = []
for name, (grp, f) in sorted(lints.items()):
    # the file (or its directory's mod.rs) holding the pass
    d = os.path.dirname(f)
    # The pass that runs a lint is declared in the module's mod.rs (or its one file); the check itself sits in the
    # lint's own file when it has one (methods/unwrap_used.rs).
    module = [f]
    own = [f]
    if os.path.basename(f) == "mod.rs":
        module = [p for p in files if os.path.dirname(p) == d]
        cand = os.path.join(d, name.lower() + ".rs")
        own = [cand] if cand in files else module
    e, l = passes("\n".join(open(p).read() for p in module))
    txt = "\n".join(open(p).read() for p in own)
    kind = "both" if e and l else "early" if e else "late" if l else "none"
    if grp == "cargo": tier = "manifest"
    elif kind == "early": tier = "syntax"
    elif kind in ("late", "both"):
        if MIR.search(txt): tier = "mir"
        elif TYPE.search(txt): tier = "types"
        else: tier = "items"
    else: tier = "unknown"
    rows.append((name.lower(), grp, kind, tier, os.path.relpath(f, root)))
for r in rows: print("\t".join(r))
