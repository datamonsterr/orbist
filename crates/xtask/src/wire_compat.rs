use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::{
    Attribute, GenericArgument, ItemEnum, ItemMod, ItemStruct, Lit, Meta, PathArguments, Token,
    Type,
};

const FIXTURE_PATH: &str = "crates/protocol/tests/fixtures/v0_1_0_wire_enums.toml";
const PROTOCOL_SRC: &str = "crates/protocol/src";

#[derive(Deserialize)]
struct Baseline {
    enums: BTreeMap<String, Vec<String>>,
}

#[derive(Default)]
struct WithModules {
    names: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for WithModules {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        if !attr.path().is_ident("serde") {
            return;
        }
        if let Some(module) = serde_with_module(attr) {
            let segment = module.rsplit("::").next().unwrap_or(&module);
            self.names.insert(segment.to_owned());
        }
    }
}

struct EnumCollector {
    baseline: BTreeMap<String, BTreeSet<String>>,
    added: BTreeMap<String, BTreeSet<String>>,
}

impl<'ast> Visit<'ast> for EnumCollector {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        if is_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_item_enum(&mut self, node: &'ast ItemEnum) {
        let name = node.ident.to_string();
        if let Some(known) = self.baseline.get(&name) {
            let extra: BTreeSet<String> = node
                .variants
                .iter()
                .map(|variant| variant.ident.to_string())
                .filter(|variant| !known.contains(variant))
                .collect();
            if !extra.is_empty() {
                self.added.entry(name).or_default().extend(extra);
            }
        }
        visit::visit_item_enum(self, node);
    }
}

struct FieldChecker {
    rel_path: String,
    added: BTreeMap<String, BTreeSet<String>>,
    with_modules: BTreeSet<String>,
    violations: Vec<String>,
}

impl<'ast> Visit<'ast> for FieldChecker {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        if is_cfg_test(&node.attrs) || self.with_modules.contains(&node.ident.to_string()) {
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_item_struct(&mut self, node: &'ast ItemStruct) {
        if !derives_serde(&node.attrs) {
            return;
        }
        let struct_name = node.ident.to_string();
        for (index, field) in node.fields.iter().enumerate() {
            if has_serde_with(&field.attrs) {
                continue;
            }
            let field_name = field
                .ident
                .as_ref()
                .map_or_else(|| index.to_string(), ToString::to_string);
            let mut matched = BTreeSet::new();
            collect_matching_enums(&field.ty, &self.added, &mut matched);
            for enum_name in matched {
                let variants: Vec<_> = self.added[&enum_name].iter().cloned().collect();
                self.violations.push(format!(
                    "{}: {struct_name}.{field_name} uses {enum_name} (new variant(s): {}) without a #[serde(..., with = \"...\")] fallback",
                    self.rel_path,
                    variants.join(", ")
                ));
            }
        }
    }
}

pub(super) fn check(root: &Path) -> Result<bool, String> {
    match verify(root) {
        Ok(()) => Ok(true),
        Err(violations) => {
            eprintln!("{violations}");
            Ok(false)
        }
    }
}

pub(super) fn verify(root: &Path) -> Result<(), String> {
    let fixture_file = root.join(FIXTURE_PATH);
    let fixture_text = super::read_text(&fixture_file)?;
    let baseline: Baseline = toml::from_str(&fixture_text)
        .map_err(|error| format!("{}: {error}", fixture_file.display()))?;
    let baseline_map: BTreeMap<String, BTreeSet<String>> = baseline
        .enums
        .into_iter()
        .map(|(name, variants)| (name, variants.into_iter().collect()))
        .collect();

    let src_dir = root.join(PROTOCOL_SRC);
    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files)?;
    files.sort();

    let mut parsed = Vec::with_capacity(files.len());
    let mut with_modules = WithModules::default();
    let mut collector = EnumCollector {
        baseline: baseline_map,
        added: BTreeMap::new(),
    };
    for path in files {
        let source = super::read_text(&path)?;
        let file =
            syn::parse_file(&source).map_err(|error| format!("{}: {error}", path.display()))?;
        with_modules.visit_file(&file);
        collector.visit_file(&file);
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        parsed.push((rel, file));
    }

    if collector.added.is_empty() {
        return Ok(());
    }

    let mut checker = FieldChecker {
        rel_path: String::new(),
        added: collector.added,
        with_modules: with_modules.names,
        violations: Vec::new(),
    };
    for (rel, file) in &parsed {
        checker.rel_path.clone_from(rel);
        checker.visit_file(file);
    }

    if checker.violations.is_empty() {
        Ok(())
    } else {
        Err(checker.violations.join("\n"))
    }
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for entry in entries {
        let path = entry
            .map_err(|error| format!("{}: {error}", dir.display()))?
            .path();
        if path.is_dir() {
            collect_rs_files(&path, out)?;
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(())
}

fn is_cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        let Ok(nested) = attr.parse_args::<Meta>() else {
            return false;
        };
        nested.path().is_ident("test")
    })
}

fn derives_serde(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("derive") {
            return false;
        }
        let Ok(paths) = attr.parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
        else {
            return false;
        };
        paths.iter().any(|path| {
            path.segments.last().is_some_and(|seg| {
                matches!(seg.ident.to_string().as_str(), "Serialize" | "Deserialize")
            })
        })
    })
}

fn serde_with_module(attr: &Attribute) -> Option<String> {
    let metas = attr
        .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
        .ok()?;
    for meta in metas {
        if let Meta::NameValue(name_value) = meta
            && name_value.path.is_ident("with")
            && let syn::Expr::Lit(expr_lit) = name_value.value
            && let Lit::Str(lit_str) = expr_lit.lit
        {
            return Some(lit_str.value());
        }
    }
    None
}

fn has_serde_with(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().is_ident("serde") && serde_with_module(attr).is_some())
}

fn collect_matching_enums(
    ty: &Type,
    added: &BTreeMap<String, BTreeSet<String>>,
    out: &mut BTreeSet<String>,
) {
    match ty {
        Type::Path(type_path) => {
            if let Some(last) = type_path.path.segments.last() {
                let name = last.ident.to_string();
                if added.contains_key(&name) {
                    out.insert(name);
                }
                if let PathArguments::AngleBracketed(args) = &last.arguments {
                    for arg in &args.args {
                        if let GenericArgument::Type(inner) = arg {
                            collect_matching_enums(inner, added, out);
                        }
                    }
                }
            }
        }
        Type::Reference(inner) => collect_matching_enums(&inner.elem, added, out),
        Type::Slice(inner) => collect_matching_enums(&inner.elem, added, out),
        Type::Array(inner) => collect_matching_enums(&inner.elem, added, out),
        Type::Tuple(tuple) => {
            for elem in &tuple.elems {
                collect_matching_enums(elem, added, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_wire_enums_have_fallbacks() -> Result<(), String> {
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        verify(root)
    }

    #[test]
    fn fails_when_baseline_enum_gains_variant_without_fallback() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let fixture_dir = dir.path().join("crates/protocol/tests/fixtures");
        let src_dir = dir.path().join("crates/protocol/src");
        fs::create_dir_all(&fixture_dir).map_err(|error| error.to_string())?;
        fs::create_dir_all(&src_dir).map_err(|error| error.to_string())?;
        fs::write(
            fixture_dir.join("v0_1_0_wire_enums.toml"),
            "[enums]\nCrewStatus = [\"Queued\", \"Working\"]\n",
        )
        .map_err(|error| error.to_string())?;
        fs::write(
            src_dir.join("local.rs"),
            "#[derive(Serialize, Deserialize)]\npub enum CrewStatus { Queued, Working, Paused }\n#[derive(Serialize, Deserialize)]\npub struct TaskView { pub status: Option<CrewStatus> }\n",
        )
        .map_err(|error| error.to_string())?;

        let error = verify(dir.path()).err().ok_or("expected violation")?;
        assert!(error.contains("CrewStatus"), "{error}");
        assert!(error.contains("Paused"), "{error}");
        assert!(error.contains("TaskView.status"), "{error}");
        Ok(())
    }
}
