//! The lints themselves: one walk over a parsed file.

use proc_macro2::{Delimiter, Span, TokenStream, TokenTree};
use syn::parse::Parser as _;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, ExprMethodCall, FieldsNamed, File, ImplItemFn, ItemFn, ItemImpl, ItemMacro, Local, Macro, Meta, ReturnType, Signature,
    TraitItemFn, Type,
};

use crate::{Analysis, Config, Finding, Lint, ModDecl, Suppression};

pub(crate) fn check_file(file: &File, config: &Config) -> Analysis {
    let mut walk = Walk { config, found: Vec::new(), suppressed: Vec::new(), in_test: false, in_reference: false, in_trait_impl: false };
    walk.scoped(&file.attrs, |w| visit::visit_file(w, file));
    let (inner, modules) = if config.ignore_suppressions {
        (Vec::new(), Vec::new())
    } else {
        let modules = file
            .items
            .iter()
            .filter_map(|item| match item {
                syn::Item::Mod(m) if m.content.is_none() => {
                    Some(ModDecl { name: m.ident.to_string(), suppressions: suppressions(&m.attrs), test: is_test(&m.attrs) })
                }
                _ => None,
            })
            .collect();
        (suppressions(&file.attrs), modules)
    };
    Analysis { findings: walk.found, inner, modules }
}

struct Walk<'c> {
    config: &'c Config,
    found: Vec<Finding>,
    /// What enclosing items allow or expect, innermost last.
    suppressed: Vec<Suppression>,
    /// Inside code that exists only in a test build.
    in_test: bool,
    /// The next array is the operand of a `&`, which has been checked as a whole.
    in_reference: bool,
    /// Inside `impl Trait for T`: the signatures there are the trait's, and `too_many_arguments` skips them.
    in_trait_impl: bool,
}

impl Walk<'_> {
    /// Run `inner` with what `attrs` suppress in force.
    fn scoped(&mut self, attrs: &[Attribute], inner: impl FnOnce(&mut Self)) {
        let before = self.suppressed.len();
        let was_test = self.in_test;
        if !self.config.ignore_suppressions {
            self.suppressed.extend(suppressions(attrs));
        }
        self.in_test |= is_test(attrs);
        inner(self);
        self.suppressed.truncate(before);
        self.in_test = was_test;
    }

    fn report(&mut self, lint: Lint, at: Span) {
        if self.config.lints.contains(&lint) && !self.suppressed.iter().any(|s| s.lint == lint && (!s.test_only || self.in_test)) {
            let start = at.start();
            self.found.push(Finding {
                line: u32::try_from(start.line).unwrap_or(u32::MAX),
                column: u32::try_from(start.column).unwrap_or(u32::MAX),
                lint,
                in_test: self.in_test,
            });
        }
    }

    /// `too_many_arguments`, for a signature clippy checks.
    fn arguments(&mut self, sig: &Signature) {
        // `extern "C" fn` is checked by clippy only when it isn't exported; the syntax can't say, so it is skipped.
        if sig.abi.is_none() && sig.inputs.len() > self.config.too_many_arguments {
            self.report(Lint::TooManyArguments, sig.ident.span());
        }
    }

    /// `type_complexity` for the types of a signature.
    fn signature_types(&mut self, sig: &Signature) {
        for arg in &sig.inputs {
            if let syn::FnArg::Typed(typed) = arg {
                self.complexity(&typed.ty, true);
            }
        }
        if let ReturnType::Type(_, ty) = &sig.output {
            self.complexity(ty, false);
        }
    }

    fn complexity(&mut self, ty: &Type, parameter: bool) {
        if score(ty, 1, parameter) > self.config.type_complexity {
            self.report(Lint::TypeComplexity, type_start(ty));
        }
    }

    /// What a macro call's tokens show, since `syn` leaves them unparsed and clippy sees them expanded.
    fn tokens(&mut self, tokens: TokenStream) {
        let mut previous: Option<TokenTree> = None;
        let mut iter = tokens.into_iter().peekable();
        while let Some(tree) = iter.next() {
            match &tree {
                TokenTree::Ident(ident) => {
                    let bang = matches!(iter.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '!');
                    let dot = matches!(&previous, Some(TokenTree::Punct(p)) if p.as_char() == '.');
                    let empty_call = matches!(iter.peek(), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis && g.stream().is_empty());
                    if bang && ident == "dbg" {
                        self.report(Lint::DbgMacro, ident.span());
                    } else if bang && ident == "todo" {
                        self.report(Lint::Todo, ident.span());
                    } else if dot && empty_call && (ident == "unwrap" || ident == "unwrap_err") {
                        self.report(Lint::UnwrapUsed, ident.span());
                    }
                }
                TokenTree::Group(group) => self.tokens(group.stream()),
                _ => {}
            }
            previous = Some(tree);
        }
    }
}

impl<'ast> Visit<'ast> for Walk<'_> {
    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        self.scoped(&item.attrs, |w| {
            w.arguments(&item.sig);
            w.signature_types(&item.sig);
            visit::visit_item_fn(w, item);
        });
    }

    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        self.scoped(&item.attrs, |w| {
            if !w.in_trait_impl {
                w.arguments(&item.sig);
            }
            w.signature_types(&item.sig);
            visit::visit_impl_item_fn(w, item);
        });
    }

    fn visit_trait_item_fn(&mut self, item: &'ast TraitItemFn) {
        self.scoped(&item.attrs, |w| {
            w.arguments(&item.sig);
            w.signature_types(&item.sig);
            visit::visit_trait_item_fn(w, item);
        });
    }

    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        let before = std::mem::replace(&mut self.in_trait_impl, item.trait_.is_some());
        self.scoped(&item.attrs, |w| visit::visit_item_impl(w, item));
        self.in_trait_impl = before;
    }

    fn visit_expr_reference(&mut self, reference: &'ast syn::ExprReference) {
        if reference.mutability.is_none()
            && let Expr::Array(array) = &*reference.expr
            && all_byte_chars(array)
        {
            self.report(Lint::ByteCharSlices, reference.and_token.span);
        }
        self.in_reference = reference.mutability.is_none() && matches!(&*reference.expr, Expr::Array(_));
        visit::visit_expr_reference(self, reference);
        self.in_reference = false;
    }

    fn visit_expr_array(&mut self, array: &'ast syn::ExprArray) {
        // `&[b'a']` was reported at the `&`; a bare `[b'a']` is reported where it starts.
        if !std::mem::take(&mut self.in_reference) && all_byte_chars(array) {
            self.report(Lint::ByteCharSlices, array.bracket_token.span.open());
        }
        visit::visit_expr_array(self, array);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        if (call.method == "unwrap" || call.method == "unwrap_err") && call.args.is_empty() {
            self.report(Lint::UnwrapUsed, expr_start(&call.receiver, call.method.span()));
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        let attrs: &[Attribute] = match expr {
            Expr::MethodCall(e) => &e.attrs,
            Expr::Macro(e) => &e.attrs,
            Expr::Call(e) => &e.attrs,
            Expr::Block(e) => &e.attrs,
            Expr::Closure(e) => &e.attrs,
            _ => &[],
        };
        self.scoped(attrs, |w| visit::visit_expr(w, expr));
    }

    fn visit_local(&mut self, local: &'ast Local) {
        self.scoped(&local.attrs, |w| {
            if let syn::Pat::Type(typed) = &local.pat {
                w.complexity(&typed.ty, false);
            }
            visit::visit_local(w, local);
        });
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        let last = mac.path.segments.last().map(|s| &s.ident);
        if last.is_some_and(|i| i == "dbg") {
            self.report(Lint::DbgMacro, macro_start(mac));
        } else if last.is_some_and(|i| i == "todo") {
            self.report(Lint::Todo, macro_start(mac));
        }
        self.tokens(mac.tokens.clone());
        visit::visit_macro(self, mac);
    }

    fn visit_item_macro(&mut self, item: &'ast ItemMacro) {
        // A `macro_rules!` body is checked where it expands, which is not here.
        if item.mac.path.is_ident("macro_rules") {
            return;
        }
        self.scoped(&item.attrs, |w| visit::visit_item_macro(w, item));
    }

    fn visit_fields_named(&mut self, fields: &'ast FieldsNamed) {
        for field in &fields.named {
            self.scoped(&field.attrs, |w| w.complexity(&field.ty, false));
        }
        visit::visit_fields_named(self, fields);
    }

    fn visit_fields_unnamed(&mut self, fields: &'ast syn::FieldsUnnamed) {
        for field in &fields.unnamed {
            self.scoped(&field.attrs, |w| w.complexity(&field.ty, false));
        }
        visit::visit_fields_unnamed(self, fields);
    }

    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        self.scoped(&item.attrs, |w| {
            w.complexity(&item.ty, false);
            visit::visit_item_static(w, item);
        });
    }

    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        self.scoped(&item.attrs, |w| {
            w.complexity(&item.ty, false);
            visit::visit_item_const(w, item);
        });
    }

    // The items below carry attributes (`#[allow(..)]`, `#[expect(..)]`) that cover what is inside them.
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        self.scoped(&item.attrs, |w| visit::visit_item_mod(w, item));
    }

    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        self.scoped(&item.attrs, |w| visit::visit_item_struct(w, item));
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        self.scoped(&item.attrs, |w| visit::visit_item_enum(w, item));
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        self.scoped(&item.attrs, |w| visit::visit_item_trait(w, item));
    }

    fn visit_stmt(&mut self, stmt: &'ast syn::Stmt) {
        // A statement macro (`todo!();`) holds its attributes in the macro.
        if let syn::Stmt::Macro(m) = stmt {
            self.scoped(&m.attrs, |w| visit::visit_stmt(w, stmt));
        } else {
            visit::visit_stmt(self, stmt);
        }
    }
}

/// A non-empty array of byte literals only.
fn all_byte_chars(array: &syn::ExprArray) -> bool {
    !array.elems.is_empty() && array.elems.iter().all(|e| matches!(e, Expr::Lit(l) if matches!(l.lit, syn::Lit::Byte(_))))
}

/// What `#[allow(..)]` and `#[expect(..)]` on `attrs` cover of our lints, and `#[cfg_attr(test, allow(..))]` in a test
/// build.
fn suppressions(attrs: &[Attribute]) -> Vec<Suppression> {
    let mut out = Vec::new();
    for attr in attrs {
        let Meta::List(list) = &attr.meta else { continue };
        let path = attr.path();
        if path.is_ident("allow") || path.is_ident("expect") {
            out.extend(allowed(&list.tokens, false));
        } else if path.is_ident("cfg_attr") {
            // `cfg_attr(test, allow(..))`: the condition is `test` and nothing else.
            let mut tokens = list.tokens.clone().into_iter();
            let is_test = matches!(tokens.next(), Some(TokenTree::Ident(i)) if i == "test");
            let comma = matches!(tokens.next(), Some(TokenTree::Punct(p)) if p.as_char() == ',');
            if is_test && comma {
                let rest: TokenStream = tokens.collect();
                // The rest is `allow(..)`, or `expect(..)`, maybe several, comma separated.
                let mut it = rest.into_iter().peekable();
                while let Some(tree) = it.next() {
                    if let TokenTree::Ident(i) = &tree
                        && (i == "allow" || i == "expect")
                        && let Some(TokenTree::Group(g)) = it.peek()
                    {
                        out.extend(allowed(&g.stream(), true));
                    }
                }
            }
        }
    }
    out
}

/// The lints of ours that the paths in `tokens` (`clippy::unwrap_used, reason = ".."`) name.
fn allowed(tokens: &TokenStream, test_only: bool) -> Vec<Suppression> {
    let Ok(items) = Punctuated::<Meta, syn::Token![,]>::parse_terminated.parse2(tokens.clone()) else { return Vec::new() };
    let mut out = Vec::new();
    for item in items {
        let Meta::Path(p) = item else { continue };
        let name = p.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>().join("::");
        let lints: Vec<Lint> = match name.as_str() {
            "clippy::all" => vec![Lint::ByteCharSlices, Lint::TooManyArguments, Lint::TypeComplexity],
            "clippy::complexity" => vec![Lint::TooManyArguments, Lint::TypeComplexity],
            "clippy::style" => vec![Lint::ByteCharSlices],
            "clippy::restriction" => vec![Lint::DbgMacro, Lint::Todo, Lint::UnwrapUsed],
            other => Lint::from_name(other).into_iter().collect(),
        };
        out.extend(lints.into_iter().map(|lint| Suppression { lint, test_only }));
    }
    out
}

/// Whether `attrs` make an item exist in a test build only: `#[cfg(test)]` or `#[test]`.
fn is_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test") || matches!(&a.meta, Meta::List(l) if a.path().is_ident("cfg") && l.tokens.to_string() == "test")
    })
}

/// Clippy's `type_complexity` score of a type (`clippy_lints::types::type_complexity`): each named type, array, slice
/// and tuple adds ten times its nesting; a function pointer fifty; a trait object twenty, or fifty when it binds a
/// lifetime; a reference, a pointer and `_` one.
fn score(ty: &Type, nest: u64, parameter: bool) -> u64 {
    let (add, deeper) = match ty {
        // Clippy sees `impl Trait` in a parameter as the anonymous type parameter it stands for: a named type.
        Type::ImplTrait(_) if parameter => return 10 * nest,
        Type::Infer(_) | Type::Ptr(_) | Type::Reference(_) => (1, 0),
        Type::Path(_) | Type::Slice(_) | Type::Tuple(_) | Type::Array(_) => (10 * nest, 1),
        Type::FnPtr(f) if f.abi.is_none() => (50 * nest, 1),
        Type::TraitObject(t) if t.bounds.iter().any(binds_lifetime) => (50 * nest, 1),
        Type::TraitObject(_) => (20 * nest, 0),
        _ => (0, 0),
    };
    add + children(ty).map(|child| score(child, nest + deeper, parameter)).sum::<u64>()
}

fn binds_lifetime(bound: &syn::TypeParamBound) -> bool {
    matches!(bound, syn::TypeParamBound::Trait(t) if t.lifetimes.is_some())
}

/// The types directly inside `ty`, as clippy's HIR walk meets them.
fn children(ty: &Type) -> Box<dyn Iterator<Item = &Type> + '_> {
    match ty {
        Type::Array(t) => Box::new(std::iter::once(&*t.elem)),
        Type::Slice(t) => Box::new(std::iter::once(&*t.elem)),
        Type::Ptr(t) => Box::new(std::iter::once(&*t.elem)),
        Type::Reference(t) => Box::new(std::iter::once(&*t.elem)),
        Type::Paren(t) => Box::new(std::iter::once(&*t.elem)),
        Type::Group(t) => Box::new(std::iter::once(&*t.elem)),
        Type::Tuple(t) => Box::new(t.elems.iter()),
        Type::FnPtr(f) => Box::new(f.inputs.iter().map(|a| &a.ty).chain(output(&f.output))),
        Type::Path(p) => Box::new(p.qself.iter().map(|q| &*q.ty).chain(p.path.segments.iter().flat_map(|s| arguments(&s.arguments)))),
        Type::TraitObject(t) => Box::new(t.bounds.iter().flat_map(bound_arguments)),
        // `impl Trait` costs nothing itself, and clippy walks the generic arguments of its bounds.
        Type::ImplTrait(t) => Box::new(t.bounds.iter().flat_map(bound_arguments)),
        _ => Box::new(std::iter::empty()),
    }
}

fn output(ret: &ReturnType) -> impl Iterator<Item = &Type> {
    match ret {
        ReturnType::Type(_, ty) => Some(&**ty),
        ReturnType::Default => None,
    }
    .into_iter()
}

fn arguments(args: &syn::PathArguments) -> Box<dyn Iterator<Item = &Type> + '_> {
    match args {
        syn::PathArguments::None => Box::new(std::iter::empty()),
        syn::PathArguments::AngleBracketed(a) => Box::new(a.args.iter().filter_map(|arg| match arg {
            syn::GenericArgument::Type(t) => Some(t),
            syn::GenericArgument::AssocType(a) => Some(&a.ty),
            _ => None,
        })),
        syn::PathArguments::Parenthesized(p) => Box::new(p.inputs.iter().map(|a| &a.ty).chain(output(&p.output))),
    }
}

fn bound_arguments(bound: &syn::TypeParamBound) -> Box<dyn Iterator<Item = &Type> + '_> {
    match bound {
        syn::TypeParamBound::Trait(t) => Box::new(t.path.segments.iter().flat_map(|s| arguments(&s.arguments))),
        _ => Box::new(std::iter::empty()),
    }
}

/// Where a macro call starts: its path's first name. (`syn` has no `Spanned` here, so a node's start is its first token.)
fn macro_start(mac: &Macro) -> Span {
    mac.path.segments.first().map_or_else(Span::call_site, |s| s.ident.span())
}

/// Where a type starts: its first token, which is where clippy's `type_complexity` points.
fn type_start(ty: &Type) -> Span {
    match ty {
        Type::Path(p) => match &p.qself {
            Some(q) => q.lt_token.span,
            None => p
                .path
                .leading_colon
                .as_ref()
                .map_or_else(|| p.path.segments.first().map_or_else(Span::call_site, |s| s.ident.span()), |c| c.spans[0]),
        },
        Type::Reference(r) => r.and_token.span,
        Type::Ptr(p) => p.star_token.span,
        Type::Tuple(t) => t.paren_token.span.open(),
        Type::Slice(t) => t.bracket_token.span.open(),
        Type::Array(t) => t.bracket_token.span.open(),
        Type::FnPtr(f) => f.fn_token.span,
        Type::Paren(p) => p.paren_token.span.open(),
        Type::Group(g) => type_start(&g.elem),
        Type::Never(n) => n.bang_token.span,
        Type::Infer(i) => i.underscore_token.span,
        Type::TraitObject(t) => t.dyn_token.as_ref().map_or_else(Span::call_site, |d| d.span),
        Type::ImplTrait(t) => t.impl_token.span,
        _ => Span::call_site(),
    }
}

/// Where the expression `e` starts, which is where clippy points a method call on it; `fallback` for a kind of
/// expression whose first token isn't worth chasing.
fn expr_start(e: &Expr, fallback: Span) -> Span {
    match e {
        Expr::MethodCall(c) => expr_start(&c.receiver, c.method.span()),
        Expr::Call(c) => expr_start(&c.func, fallback),
        Expr::Field(f) => expr_start(&f.base, fallback),
        Expr::Index(i) => expr_start(&i.expr, fallback),
        Expr::Try(t) => expr_start(&t.expr, fallback),
        Expr::Await(a) => expr_start(&a.base, fallback),
        Expr::Cast(c) => expr_start(&c.expr, fallback),
        Expr::Binary(b) => expr_start(&b.left, fallback),
        Expr::Paren(p) => p.paren_token.span.open(),
        Expr::Reference(r) => r.and_token.span,
        Expr::Unary(u) => match &u.op {
            syn::UnOp::Deref(t) => t.span,
            syn::UnOp::Not(t) => t.span,
            syn::UnOp::Neg(t) => t.span,
            _ => fallback,
        },
        Expr::Path(p) => p.path.segments.first().map_or(fallback, |s| s.ident.span()),
        Expr::Macro(m) => macro_start(&m.mac),
        Expr::Lit(l) => l.lit.span(),
        Expr::Array(a) => a.bracket_token.span.open(),
        Expr::Tuple(t) => t.paren_token.span.open(),
        Expr::Struct(s) => s.path.segments.first().map_or(fallback, |s| s.ident.span()),
        _ => fallback,
    }
}
