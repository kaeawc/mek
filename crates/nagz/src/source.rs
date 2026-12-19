//! One file: parse it, run every lint that isn't allowed, drop what an attribute allows.

use crate::{Config, Level, Lint};
use ra_ap_syntax::ast::{self, HasArgList, HasAttrs, HasName};
use ra_ap_syntax::{AstNode, AstToken, Edition, SourceFile, SyntaxKind, SyntaxNode, TextSize};
use serde::{Deserialize, Serialize};

/// One thing a lint found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub lint: Lint,
    pub level: Level,
    /// 1-based.
    pub line: u32,
    /// 1-based, in characters.
    pub column: u32,
    pub message: String,
}

/// Lint `text`, the contents of a Rust file in `edition` 2024. Findings are in source order.
#[must_use]
pub fn lint_source(text: &str, config: &Config) -> Vec<Finding> {
    lint_source_in(text, config, false)
}

/// [`lint_source`], where `in_test_file` says the whole file is compiled only for tests.
#[must_use]
pub fn lint_source_in(text: &str, config: &Config, in_test_file: bool) -> Vec<Finding> {
    let parse = SourceFile::parse(text, Edition::Edition2024);
    let file = parse.tree();
    let lines = LineIndex::new(text);
    let mut out = Vec::new();
    let mut at = |lint: Lint, node: &SyntaxNode, message: String| {
        let level = config.level(lint);
        let test = in_test_file || in_test_code(node);
        let allowed = config.allowed_by_crate(lint, test) || allowed_by_attr(node, lint, in_test_file);
        if level == Level::Allow || (level != Level::Forbid && allowed) {
            return;
        }
        let (line, column) = lines.position(text, head_start(node));
        out.push(Finding { lint, level, line, column, message });
    };
    for node in file.syntax().descendants() {
        match node.kind() {
            SyntaxKind::MACRO_CALL => {
                if let Some(call) = ast::MacroCall::cast(node.clone()) {
                    macro_lints(&call, &mut at);
                }
            }
            SyntaxKind::METHOD_CALL_EXPR => {
                if let Some(call) = ast::MethodCallExpr::cast(node.clone()) {
                    let unwrap = call.name_ref().is_some_and(|n| n.text() == "unwrap");
                    let no_args = call.arg_list().is_some_and(|a| a.args().next().is_none());
                    if unwrap && no_args {
                        at(Lint::UnwrapUsed, &node, "used `unwrap()` on an `Option` or a `Result` value".into());
                    }
                }
            }
            SyntaxKind::FN => {
                if let Some(f) = ast::Fn::cast(node.clone()) {
                    fn_lints(&f, config, &mut at);
                }
            }
            SyntaxKind::BLOCK_EXPR => {
                if ast::BlockExpr::cast(node.clone()).is_some_and(|b| b.unsafe_token().is_some()) {
                    at(Lint::UnsafeCode, &node, "usage of an `unsafe` block".into());
                }
            }
            SyntaxKind::IMPL => {
                if ast::Impl::cast(node.clone()).is_some_and(|i| i.unsafe_token().is_some()) {
                    at(Lint::UnsafeCode, &node, "implementation of an `unsafe` trait".into());
                }
            }
            SyntaxKind::TRAIT => {
                if ast::Trait::cast(node.clone()).is_some_and(|t| t.unsafe_token().is_some()) {
                    at(Lint::UnsafeCode, &node, "declaration of an `unsafe` trait".into());
                }
            }
            SyntaxKind::RECORD_EXPR_FIELD => {
                if let Some(f) = ast::RecordExprField::cast(node.clone()) {
                    redundant_field(&f, &node, &mut at);
                }
            }
            SyntaxKind::RECORD_FIELD | SyntaxKind::STATIC | SyntaxKind::CONST | SyntaxKind::LET_STMT => {
                if let Some(ty) = node.children().find_map(ast::Type::cast) {
                    complexity(&ty, config, &mut at);
                }
            }
            _ => {}
        }
    }
    out
}

type Sink<'a> = dyn FnMut(Lint, &SyntaxNode, String) + 'a;

fn macro_lints(call: &ast::MacroCall, at: &mut Sink<'_>) {
    let Some(path) = call.path() else { return };
    let node = call.syntax();
    // `dbg!` and `std::dbg!` are std's; `my::dbg!` isn't.
    let std_path = path.qualifier().is_none_or(|q| matches!(q.to_string().as_str(), "std" | "core" | "::std" | "::core"));
    let name = path.segment().and_then(|s| s.name_ref()).map(|n| n.text().to_string());
    if !std_path {
        return;
    }
    match name.as_deref() {
        Some("dbg") => at(Lint::DbgMacro, node, "the `dbg!` macro is intended as a debugging tool".into()),
        Some("todo") => at(Lint::Todo, node, "`todo` should not be present in production code".into()),
        _ => {}
    }
}

fn fn_lints(f: &ast::Fn, config: &Config, at: &mut Sink<'_>) {
    let node = f.syntax();
    if node.parent().is_some_and(|p| p.kind() == SyntaxKind::EXTERN_ITEM_LIST) {
        return;
    }
    if f.unsafe_token().is_some() {
        at(Lint::UnsafeCode, node, "declaration of an `unsafe` function".into());
    }
    let in_trait_impl = node
        .ancestors()
        .skip(1)
        .find_map(ast::Impl::cast)
        .is_some_and(|i| i.trait_().is_some() && node.parent().and_then(|p| p.parent()).is_some_and(|g| g == *i.syntax()));
    if let Some(params) = f.param_list() {
        let count = params.params().count() + usize::from(params.self_param().is_some());
        if count > config.too_many_arguments_threshold && !in_trait_impl && f.abi().is_none() {
            let message = format!("this function has too many arguments ({count}/{})", config.too_many_arguments_threshold);
            let anchor = f.name().map_or_else(|| node.clone(), |n| n.syntax().clone());
            at(Lint::TooManyArguments, &anchor, message);
        }
        for p in params.params() {
            if let Some(ty) = p.ty() {
                complexity(&ty, config, at);
            }
        }
    }
    if let Some(ty) = f.ret_type().and_then(|r| r.ty()) {
        complexity(&ty, config, at);
    }
    if let Some(stmts) = f.body().and_then(|b| b.stmt_list()) {
        needless_return_in(&stmts, at);
    }
}

/// `return x;` as the last statement, or `return x` as the tail, of a function's body, or in the
/// tail position of an `if`/`else`, `match` arm or block there.
fn needless_return_in(list: &ast::StmtList, at: &mut Sink<'_>) {
    if let Some(tail) = list.tail_expr() {
        needless_return_expr(&tail, at);
    } else if let Some(e) = list.statements().last().and_then(|s| match s {
        ast::Stmt::ExprStmt(s) => s.expr(),
        _ => None,
    }) {
        needless_return_expr(&e, at);
    }
}

fn needless_return_expr(e: &ast::Expr, at: &mut Sink<'_>) {
    match e {
        ast::Expr::ReturnExpr(r) => {
            at(Lint::NeedlessReturn, r.syntax(), "unneeded `return` statement".into());
        }
        ast::Expr::IfExpr(i) => {
            for block in [
                i.then_branch(),
                match i.else_branch() {
                    Some(ast::ElseBranch::Block(b)) => Some(b),
                    _ => None,
                },
            ]
            .into_iter()
            .flatten()
            {
                if let Some(list) = block.stmt_list() {
                    needless_return_in(&list, at);
                }
            }
            if let Some(ast::ElseBranch::IfExpr(inner)) = i.else_branch() {
                needless_return_expr(&ast::Expr::IfExpr(inner), at);
            }
        }
        ast::Expr::MatchExpr(m) => {
            for arm in m.match_arm_list().into_iter().flat_map(|l| l.arms()) {
                if let Some(e) = arm.expr() {
                    needless_return_expr(&e, at);
                }
            }
        }
        ast::Expr::BlockExpr(b) if b.label().is_none() && b.unsafe_token().is_none() && b.const_token().is_none() => {
            if let Some(list) = b.stmt_list() {
                needless_return_in(&list, at);
            }
        }
        _ => {}
    }
}

fn redundant_field(f: &ast::RecordExprField, node: &SyntaxNode, at: &mut Sink<'_>) {
    // `a: a` has a colon; the shorthand `a` is a field with no `name_ref` of its own.
    let (Some(name), Some(ast::Expr::PathExpr(value))) = (f.name_ref(), f.expr()) else { return };
    let Some(path) = value.path() else { return };
    let plain = path.qualifier().is_none() && path.segment().and_then(|s| s.name_ref()).is_some_and(|n| n.text() == name.text());
    let has_colon = f.colon_token().is_some();
    if plain && has_colon {
        at(Lint::RedundantFieldNames, node, format!("redundant field names in struct initialization: `{name}`"));
    }
}

/// clippy's `type_complexity`: a score that grows with the type's size and, for each level of
/// nesting, with the names in it. Types in a signature, a field, a `let`, a `static` or a `const`.
fn complexity(ty: &ast::Type, config: &Config, at: &mut Sink<'_>) {
    let score = score(ty.syntax(), 1, false);
    if score > config.type_complexity_threshold {
        at(Lint::TypeComplexity, ty.syntax(), "very complex type used. Consider factoring parts into `type` definitions".into());
    }
}

fn score(node: &SyntaxNode, nest: u64, direct_bound: bool) -> u64 {
    let mut total = 0;
    let mut next = nest;
    match node.kind() {
        SyntaxKind::INFER_TYPE | SyntaxKind::PTR_TYPE | SyntaxKind::REF_TYPE => total += 1,
        // A trait bound's own path is no type in rustc's tree; its arguments are.
        SyntaxKind::PATH_TYPE if direct_bound => {}
        SyntaxKind::PATH_TYPE | SyntaxKind::SLICE_TYPE | SyntaxKind::TUPLE_TYPE | SyntaxKind::ARRAY_TYPE => {
            total += 10 * nest;
            next += 1;
        }
        SyntaxKind::FN_PTR_TYPE => {
            let rust_abi = ast::FnPtrType::cast(node.clone())
                .is_none_or(|f| f.abi().is_none_or(|a| a.abi_string().is_none_or(|s| s.text() == "\"Rust\"")));
            if rust_abi {
                total += 50 * nest;
                next += 1;
            }
        }
        SyntaxKind::DYN_TRAIT_TYPE => {
            if node.descendants().any(|n| n.kind() == SyntaxKind::FOR_BINDER) {
                total += 50 * nest;
                next += 1;
            } else {
                total += 20 * nest;
            }
        }
        _ => {}
    }
    let is_bound = node.kind() == SyntaxKind::TYPE_BOUND;
    total + node.children().map(|child| score(&child, next, is_bound)).sum::<u64>()
}

/// An attribute as `name(args)` with no space, brackets or `#`: `allow(clippy::todo)`.
fn attr_text(attr: &ast::Attr) -> String {
    let text: String = attr.syntax().text().to_string().chars().filter(|c| !c.is_whitespace()).collect();
    let body = text.trim_start_matches('#').trim_start_matches('!');
    body.strip_prefix('[').and_then(|b| b.strip_suffix(']')).unwrap_or(body).to_string()
}

/// Is `node` in code that only a test build compiles: under `#[cfg(test)]` or `#[test]`?
fn in_test_code(node: &SyntaxNode) -> bool {
    node.ancestors()
        .any(|n| ast::AnyHasAttrs::cast(n).is_some_and(|item| item.attrs().any(|a| matches!(attr_text(&a).as_str(), "test" | "cfg(test)"))))
}

/// The lints an `allow` or `expect` names: `(a, b)` gives `a` and `b`, and the reason is dropped.
fn named_lints(args: &str) -> impl Iterator<Item = &str> {
    args.trim_start_matches('(').trim_end_matches(')').split(',').filter(|w| !w.is_empty() && !w.starts_with("reason"))
}

/// Does this attribute allow `lint`, by its name or by a group's? A `cfg_attr(test, allow(..))`
/// counts in test code, where it applies.
fn attr_allows(attr: &ast::Attr, lint: Lint, test: bool) -> bool {
    let text = attr_text(attr);
    let hit = |list: &str| named_lints(list).any(|w| w == lint.name() || lint.groups().contains(&w));
    let allow = |t: &str| ["allow", "expect"].iter().any(|k| t.strip_prefix(k).is_some_and(|args| args.starts_with('(') && hit(args)));
    if let Some(rest) = text.strip_prefix("cfg_attr(test,") {
        return test && allow(rest);
    }
    allow(&text)
}

/// Does an attribute on `node` or an ancestor allow `lint`? `in_test_file` says the whole file is
/// test code; a `#[cfg(test)] mod x;` in another file isn't seen (a gap).
fn allowed_by_attr(node: &SyntaxNode, lint: Lint, in_test_file: bool) -> bool {
    let test = in_test_file || in_test_code(node);
    node.ancestors().any(|n| ast::AnyHasAttrs::cast(n).is_some_and(|item| item.attrs().any(|a| attr_allows(&a, lint, test))))
}

/// Where a node's own text starts: after the attributes and comments that lead it, which is
/// where clippy points.
fn head_start(node: &SyntaxNode) -> TextSize {
    node.children_with_tokens()
        .find(|c| !matches!(c.kind(), SyntaxKind::ATTR | SyntaxKind::COMMENT | SyntaxKind::WHITESPACE))
        .map_or_else(|| node.text_range().start(), |c| c.text_range().start())
}

struct LineIndex {
    starts: Vec<u32>,
}

impl LineIndex {
    fn new(text: &str) -> LineIndex {
        let mut starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(u32::try_from(i + 1).unwrap_or(u32::MAX));
            }
        }
        LineIndex { starts }
    }

    fn position(&self, text: &str, at: TextSize) -> (u32, u32) {
        let offset = u32::from(at);
        let line = self.starts.partition_point(|&s| s <= offset) - 1;
        let start = self.starts[line] as usize;
        let column = text.get(start..offset as usize).map_or(0, |s| s.chars().count());
        (u32::try_from(line + 1).unwrap_or(u32::MAX), u32::try_from(column + 1).unwrap_or(u32::MAX))
    }
}

/// The lints a crate root allows for its whole crate, and whether that is in test code only.
pub(crate) fn crate_allows(text: &str) -> Vec<(Lint, bool)> {
    let file = SourceFile::parse(text, Edition::Edition2024).tree();
    Lint::ALL
        .iter()
        .filter_map(|&lint| {
            if file.attrs().any(|a| attr_allows(&a, lint, false)) {
                Some((lint, false))
            } else {
                file.attrs().any(|a| attr_allows(&a, lint, true)).then_some((lint, true))
            }
        })
        .collect()
}
