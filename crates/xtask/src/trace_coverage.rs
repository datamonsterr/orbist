use std::{
    collections::BTreeSet,
    env,
    path::Path,
    process::{Command, Stdio},
};

use quote::ToTokens;
use syn::{
    Attribute, Block, Expr, Item, LitStr, Macro, Meta, Stmt, Token,
    punctuated::Punctuated,
    visit::{self, Visit},
    visit_mut::{self, VisitMut},
};

const SOURCES: &str = "crates/*/src/*.rs";

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Cannot run git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| format!("Invalid UTF-8 from git: {error}"))
}

fn base(root: &Path) -> Result<String, String> {
    let base = env::var("CHECK_BASE").unwrap_or_default();
    if base.is_empty() {
        if git(root, &["branch", "-r", "--list", "origin/main"])?.is_empty() {
            return Ok("HEAD".into());
        }
        return git(root, &["merge-base", "HEAD", "origin/main"]);
    }
    if base.bytes().all(|b| b == b'0') {
        return git(root, &["hash-object", "-t", "tree", "--stdin"]);
    }
    git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{tree}}"),
        ],
    )
    .map_err(|error| format!("Invalid CHECK_BASE: {error}"))
}

pub(super) fn check(root: &Path) -> Result<bool, String> {
    let base = base(root)?;
    let diff = git(
        root,
        &[
            "diff",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "-z",
            "--diff-filter=ACMT",
            base.trim(),
            "--",
            SOURCES,
        ],
    )?;
    let new = git(
        root,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            SOURCES,
        ],
    )?;
    let mut files: Vec<_> = new.split_terminator('\0').map(|path| (path, "")).collect();
    let mut fields = diff.split_terminator('\0');
    while let Some(change) = fields.next() {
        let blob = change
            .split_ascii_whitespace()
            .nth(2)
            .ok_or("Invalid git diff metadata")?;
        files.push((fields.next().ok_or("Missing git diff path")?, blob));
    }
    let mut clean = true;
    for (path, blob) in files {
        let file = root.join(path);
        if matches!(path.split('/').nth(1), Some("sim" | "xtask" | "trace")) || test_module(&file)?
        {
            continue;
        }
        let mut before = Functions::default();
        if !blob.bytes().all(|byte| byte == b'0') {
            before.read(path, &git(root, &["cat-file", "blob", blob])?)?;
        }
        let mut after = Functions::default();
        after.read(path, &super::read_text(&file)?)?;
        for (name, _, reason) in after.uncovered.difference(&before.uncovered) {
            eprintln!("{path}: {name}: {reason}");
            clean = false;
        }
    }
    if !clean {
        eprintln!(
            r#"fix: add orbist_trace::event!("domain.action", ...) or orbist_trace::skip!("specific reason") inside each listed function"#
        );
    }
    Ok(clean)
}

fn test_module(path: &Path) -> Result<bool, String> {
    let mut module = path.with_extension("");
    if module.ends_with("mod") {
        module.pop();
    }
    while let Some(parent) = module.parent() {
        let name = module
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("Invalid module path")?;
        let sources = if parent.ends_with("src") {
            [parent.join("lib.rs"), parent.join("main.rs")]
        } else {
            [parent.join("mod.rs"), parent.with_extension("rs")]
        };
        for source in sources
            .iter()
            .filter(|source| source.is_file() && *source != path)
        {
            let text = super::read_text(source)?;
            if !text.contains("cfg") || !text.contains(name) {
                continue;
            }
            let file =
                syn::parse_file(&text).map_err(|error| format!("{}: {error}", source.display()))?;
            if file.items.iter().any(|item| {
                matches!(item, Item::Mod(m) if m.ident == name && m.content.is_none() && tests(&m.attrs))
            }) {
                return Ok(true);
            }
        }
        if parent.ends_with("src") {
            break;
        }
        module.pop();
    }
    Ok(false)
}

fn tests(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|part| part.ident == "test")
            || attr.path().is_ident("cfg")
                && attr.parse_args::<Meta>().is_ok_and(|meta| test_cfg(&meta))
    })
}

fn test_cfg(meta: &Meta) -> bool {
    let Meta::List(list) = meta else {
        return meta.path().is_ident("test");
    };
    list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
        .is_ok_and(|nested| {
            list.path.is_ident("all") && nested.iter().any(test_cfg)
                || list.path.is_ident("any") && nested.iter().all(test_cfg)
        })
}

#[derive(Default)]
struct Functions {
    scope: Vec<String>,
    uncovered: BTreeSet<(String, String, &'static str)>,
}

impl Functions {
    fn read(&mut self, path: &str, text: &str) -> Result<(), String> {
        let mut file = syn::parse_file(text)
            .map_err(|error| format!("{path}: failed to parse Rust file: {error}"))?;
        if !tests(&file.attrs) {
            self.visit_file_mut(&mut file);
        }
        Ok(())
    }

    fn function(&mut self, name: &syn::Ident, attrs: &[Attribute], block: &mut Block) {
        if tests(attrs) {
            return;
        }
        self.scope.push(name.to_string());
        self.visit_block_mut(block);
        let mut decision = Decision::default();
        decision.visit_block(block);
        if let Some(reason) = decision
            .error
            .or((!decision.found).then_some("missing debug trace decision"))
        {
            let body = block
                .stmts
                .iter()
                .filter(|s| {
                    !matches!(
                        s,
                        Stmt::Item(Item::Fn(_) | Item::Impl(_) | Item::Mod(_) | Item::Trait(_))
                    )
                })
                .map(|s| s.to_token_stream().to_string())
                .collect::<String>();
            self.uncovered.insert((self.scope.join("::"), body, reason));
        }
        self.scope.pop();
    }
}

impl VisitMut for Functions {
    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        match expr {
            Expr::Call(call) => {
                call.args.pop_punct();
            }
            Expr::MethodCall(call) => {
                call.args.pop_punct();
            }
            Expr::Array(array) => {
                array.elems.pop_punct();
            }
            Expr::Struct(value) if value.rest.is_none() => {
                value.fields.pop_punct();
            }
            _ => {}
        }
        visit_mut::visit_expr_mut(self, expr);
    }

    fn visit_item_mut(&mut self, item: &mut Item) {
        let name = match item {
            Item::Fn(f) => return self.function(&f.sig.ident, &f.attrs, &mut f.block),
            Item::Mod(m) if !tests(&m.attrs) => m.ident.to_string(),
            Item::Trait(t) if !tests(&t.attrs) => t.ident.to_string(),
            Item::Impl(i) if !tests(&i.attrs) => {
                let ty = i.self_ty.to_token_stream().to_string();
                i.trait_.as_ref().map_or_else(
                    || ty.clone(),
                    |(_, tr, _)| format!("<{ty} as {}>", tr.to_token_stream()),
                )
            }
            _ => return,
        };
        self.scope.push(name);
        visit_mut::visit_item_mut(self, item);
        self.scope.pop();
    }

    fn visit_impl_item_fn_mut(&mut self, f: &mut syn::ImplItemFn) {
        self.function(&f.sig.ident, &f.attrs, &mut f.block);
    }

    fn visit_trait_item_fn_mut(&mut self, f: &mut syn::TraitItemFn) {
        if let Some(block) = &mut f.default {
            self.function(&f.sig.ident, &f.attrs, block);
        }
    }
}

#[derive(Default)]
struct Decision {
    found: bool,
    error: Option<&'static str>,
    excluded: bool,
}

fn trace_path(path: &syn::Path, name: &str) -> bool {
    path.segments.len() == 2
        && path.segments[0].ident == "orbist_trace"
        && path.segments[1].ident == name
}

impl<'a> Visit<'a> for Decision {
    fn visit_item(&mut self, _: &'a Item) {}

    fn visit_attribute(&mut self, attr: &'a Attribute) {
        self.excluded |= tests(std::slice::from_ref(attr));
    }

    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if !self.excluded {
            visit::visit_stmt(self, stmt);
            self.excluded = false;
        }
    }

    fn visit_arm(&mut self, arm: &'a syn::Arm) {
        if !self.excluded && !tests(&arm.attrs) {
            visit::visit_arm(self, arm);
        }
    }

    fn visit_expr_if(&mut self, expr: &'a syn::ExprIf) {
        if tests(&expr.attrs) {
            return;
        }
        match &*expr.cond {
            Expr::Lit(lit) if matches!(&lit.lit, syn::Lit::Bool(b) if b.value) => {
                self.visit_block(&expr.then_branch);
                return;
            }
            Expr::Lit(lit) if matches!(lit.lit, syn::Lit::Bool(_)) => {}
            Expr::Macro(m)
                if m.mac.path.is_ident("cfg")
                    && m.mac.parse_body::<Meta>().is_ok_and(|meta| test_cfg(&meta)) => {}
            _ => return visit::visit_expr_if(self, expr),
        }
        if let Some((_, other)) = &expr.else_branch {
            self.visit_expr(other);
        }
    }

    fn visit_expr_call(&mut self, call: &'a syn::ExprCall) {
        if !self.excluded
            && !tests(&call.attrs)
            && let Expr::Path(p) = &*call.func
            && p.qself.is_none()
            && trace_path(&p.path, "record")
        {
            self.found = true;
            if call.args.len() != 2 {
                self.error = Some("orbist_trace::record requires an event name and fields");
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'a Macro) {
        let event = trace_path(&mac.path, "event");
        if self.excluded || !(event || trace_path(&mac.path, "skip")) {
            return;
        }
        self.found = true;
        let valid = mac.parse_body_with(|args: syn::parse::ParseStream| {
            let name = args.parse::<LitStr>()?.value();
            if !args.is_empty() {
                args.parse::<Token![,]>()?;
            }
            if event {
                while !args.is_empty() {
                    args.parse::<LitStr>()?;
                    args.parse::<Token![:]>()?;
                    args.parse::<Expr>()?;
                    if !args.is_empty() {
                        args.parse::<Token![,]>()?;
                    }
                }
                Ok(name.contains('.')
                    && name.split('.').all(|s| {
                        !s.is_empty()
                            && s.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                    }))
            } else {
                let reason = name
                    .trim_matches(|c: char| !c.is_alphanumeric())
                    .to_ascii_lowercase();
                Ok(reason.chars().any(char::is_alphabetic)
                    && !matches!(
                        reason.as_str(),
                        "skip" | "none" | "placeholder" | "n/a" | "not applicable"
                    )
                    && !matches!(
                        reason.split(|c: char| !c.is_alphanumeric()).next(),
                        Some("todo" | "tbd" | "fixme")
                    ))
            }
        });
        if !matches!(valid, Ok(true)) {
            self.error = Some(if event {
                "event! requires a dotted string literal and named fields"
            } else {
                "skip! requires a specific reason in a string literal"
            });
        }
    }
}
