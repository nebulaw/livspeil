// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `cargo xtask api`: an index of each library crate's public API, written
//! to `docs/api/<crate>.md`, so a reader (an agent above all) finds names,
//! signatures and what they are for without opening the source.
//!
//! The source is parsed with `syn`; nothing is compiled. An item is listed
//! when it is reachable by path from outside the crate: public items of
//! public modules, and items that a `pub use` re-exports from a private
//! module of the same crate. Bodies are dropped and each doc comment is
//! cut to its first sentence. Inherent `pub` methods are listed under their
//! type, with the traits it implements on one line. Re-exports from other
//! crates are listed as they are written.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use syn::{
    Attribute, Fields, File, ImplItem, Item, ItemImpl, ItemUse, Meta, Type, UseTree, Visibility,
};

/// Where the indexes go, from the workspace root.
const OUT: &str = "docs/api";
/// The first sentence of a doc comment is cut at this many characters.
const SENTENCE: usize = 240;

/// A module of a crate: its items and its child modules, by name.
struct Module {
    items: Vec<Item>,
    children: BTreeMap<String, (bool, Module)>,
    /// Child module names in the order they are declared.
    order: Vec<String>,
}

/// Write every index, or with `check`, compare them with what is on disk.
/// Returns whether all is well.
pub fn run(check: bool) -> bool {
    let root = workspace_root();
    let mut crates: Vec<(String, String, PathBuf)> = Vec::new();
    let Ok(dirs) = fs::read_dir(root.join("crates")) else {
        eprintln!("api: cannot read crates/");
        return false;
    };
    let mut dirs: Vec<PathBuf> = dirs.filter_map(|d| d.ok().map(|d| d.path())).collect();
    dirs.sort();
    for dir in dirs {
        let lib = dir.join("src/lib.rs");
        if !lib.is_file() {
            continue;
        }
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let description = cargo_description(&dir.join("Cargo.toml"));
        crates.push((name, description, lib));
    }

    let mut wanted: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut summary = Vec::new();
    for (name, description, lib) in &crates {
        let module = match load_module(lib, true) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("api: {name}: {e}");
                return false;
            }
        };
        let (text, count) = render_crate(name, description, &module);
        summary.push((name.clone(), description.clone(), count));
        wanted.insert(root.join(OUT).join(format!("{name}.md")), text);
    }
    wanted.insert(root.join(OUT).join("README.md"), render_readme(&summary));

    if check {
        let mut ok = true;
        for (path, text) in &wanted {
            if fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
                eprintln!("api: {} is out of date", rel(&root, path));
                ok = false;
            }
        }
        if let Ok(existing) = fs::read_dir(root.join(OUT)) {
            for e in existing.flatten() {
                if !wanted.contains_key(&e.path()) {
                    eprintln!("api: {} has no crate any more", rel(&root, &e.path()));
                    ok = false;
                }
            }
        }
        if !ok {
            eprintln!("api: run `cargo xtask api` to bring docs/api/ up to date");
        }
        ok
    } else {
        if let Err(e) = fs::create_dir_all(root.join(OUT)) {
            eprintln!("api: {e}");
            return false;
        }
        if let Ok(existing) = fs::read_dir(root.join(OUT)) {
            for e in existing.flatten() {
                if !wanted.contains_key(&e.path()) {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        for (path, text) in &wanted {
            if fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
                if let Err(e) = fs::write(path, text) {
                    eprintln!("api: {}: {e}", rel(&root, path));
                    return false;
                }
                println!("api: wrote {}", rel(&root, path));
            }
        }
        true
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// The `description` of a crate's manifest, or nothing.
fn cargo_description(manifest: &Path) -> String {
    let text = fs::read_to_string(manifest).unwrap_or_default();
    text.lines()
        .find_map(|l| {
            let l = l.trim();
            l.strip_prefix("description")
                .map(|rest| rest.trim_start().trim_start_matches('=').trim())
                .map(|v| v.trim_matches('"').to_owned())
        })
        .unwrap_or_default()
}

/// Parse the module whose file is `path`, with its children. `is_root`
/// tells where child files are looked for.
fn load_module(path: &Path, is_root: bool) -> Result<Module, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file: File = syn::parse_file(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let dir = if is_root || path.file_name().is_some_and(|n| n == "mod.rs") {
        path.parent().map(Path::to_path_buf).unwrap_or_default()
    } else {
        path.with_extension("")
    };
    build_module(file.items, &dir)
}

fn build_module(items: Vec<Item>, dir: &Path) -> Result<Module, String> {
    let mut module = Module {
        items: Vec::new(),
        children: BTreeMap::new(),
        order: Vec::new(),
    };
    for item in items {
        match item {
            Item::Mod(m) => {
                let name = m.ident.to_string();
                let public = is_pub(&m.vis);
                let child = match m.content {
                    Some((_, items)) => build_module(items, &dir.join(&name))?,
                    None => {
                        let file = [
                            dir.join(format!("{name}.rs")),
                            dir.join(&name).join("mod.rs"),
                        ]
                        .into_iter()
                        .find(|p| p.is_file());
                        match file {
                            Some(f) => load_module(&f, false)?,
                            // A module behind a path attribute or generated:
                            // nothing to list.
                            None => continue,
                        }
                    }
                };
                module.order.push(name.clone());
                module.children.insert(name, (public, child));
            }
            other => module.items.push(other),
        }
    }
    Ok(module)
}

/// Only plain `pub` is public outside the crate.
fn is_pub(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

/// What the `pub use`s of a module bring.
#[derive(Default)]
struct Found<'a> {
    /// Items of this crate, listed here.
    items: Vec<Item>,
    /// Paths of other crates, or made by macros, as written.
    foreign: Vec<String>,
    /// Items listed in their own public module.
    pointers: Vec<String>,
    /// Modules re-exported here, listed as sections of their own.
    modules: Vec<(String, &'a Module)>,
}

/// One section of an index: a module path and what it shows.
struct Section {
    path: String,
    items: Vec<Item>,
    /// `pub use` of other crates, as written.
    foreign: Vec<String>,
    /// `pub use` of items listed in their own public module.
    pointers: Vec<String>,
}

fn render_crate(name: &str, description: &str, root: &Module) -> (String, usize) {
    // Inherent methods and trait names by type, from the whole crate.
    let mut impls: BTreeMap<String, (Vec<ItemImpl>, Vec<String>)> = BTreeMap::new();
    collect_impls(root, &mut impls);

    let mut sections = Vec::new();
    collect_sections(root, root, &[], &mut sections);

    let mut out = String::new();
    let _ = writeln!(
        out,
        "<!--\nSPDX-FileCopyrightText: 2026 Livspeil contributors\nSPDX-License-Identifier: CC-BY-4.0\n-->\n"
    );
    let _ = writeln!(out, "# `{name}` API\n");
    let _ = writeln!(
        out,
        "Generated by `cargo xtask api` from the source; do not edit. `cargo xtask check` fails when it is out of date."
    );
    if !description.is_empty() {
        let _ = writeln!(out, "\n{description}");
    }
    let _ = writeln!(
        out,
        "\nWhat the crate is for, its main types and the rules it keeps are in its crate docs (`crates/{name}/src/lib.rs`). Below: every public item with its signature and the first sentence of its docs. Methods are listed under their type."
    );
    let mut count = 0;
    for s in sections {
        if s.items.is_empty() && s.foreign.is_empty() && s.pointers.is_empty() {
            continue;
        }
        let title = if s.path.is_empty() {
            "Crate root".to_owned()
        } else {
            format!("`{}`", s.path)
        };
        let _ = writeln!(out, "\n## {title}\n");
        if !s.pointers.is_empty() {
            let _ = writeln!(out, "Also here, listed in their own module below:\n");
            for f in &s.pointers {
                let _ = writeln!(out, "- `{f}`");
            }
            let _ = writeln!(out);
        }
        if !s.foreign.is_empty() {
            let _ = writeln!(
                out,
                "Also re-exported here, not expanded (from another crate, or made by a macro):\n"
            );
            for f in &s.foreign {
                let _ = writeln!(out, "- `{f}`");
            }
            let _ = writeln!(out);
        }
        if s.items.is_empty() {
            continue;
        }
        let _ = writeln!(out, "```rust");
        let mut first = true;
        for item in &s.items {
            let Some(text) = render_item(item, &impls) else {
                continue;
            };
            if !first {
                let _ = writeln!(out);
            }
            first = false;
            count += 1;
            out.push_str(&text);
        }
        let _ = writeln!(out, "```");
    }
    (out, count)
}

/// Walk the public modules of `module` (at `path`), listing what each shows.
fn collect_sections<'a>(
    root: &'a Module,
    module: &'a Module,
    path: &[String],
    out: &mut Vec<Section>,
) {
    let mut found = Found::default();
    for item in &module.items {
        match item {
            Item::Use(u) if is_pub(&u.vis) => {
                resolve_use(root, module, path, u, &mut found);
            }
            Item::Impl(_) | Item::Use(_) => {}
            Item::Macro(m) => {
                if m.attrs.iter().any(|a| a.path().is_ident("macro_export")) {
                    found.items.push(item.clone());
                }
            }
            other => {
                if item_vis(other).is_some_and(is_pub) {
                    found.items.push(other.clone());
                }
            }
        }
    }
    let Found {
        items,
        foreign,
        pointers,
        modules,
    } = found;
    out.push(Section {
        path: path.join("::"),
        items,
        foreign,
        pointers,
    });
    for name in &module.order {
        if let Some((true, child)) = module.children.get(name) {
            let mut p = path.to_vec();
            p.push(name.clone());
            collect_sections(root, child, &p, out);
        }
    }
    for (name, child) in modules {
        let mut p = path.to_vec();
        p.push(name);
        collect_sections(root, child, &p, out);
    }
}

/// Add what `pub use` brings: items of this crate found by path, the rest
/// as written.
fn resolve_use<'a>(
    root: &'a Module,
    here: &'a Module,
    path: &[String],
    u: &ItemUse,
    found: &mut Found<'a>,
) {
    let Found {
        items,
        foreign,
        pointers,
        modules,
    } = found;
    let mut leaves = Vec::new();
    flatten_use(&u.tree, &mut Vec::new(), &mut leaves);
    for (segments, rename) in leaves {
        let shown = match &rename {
            Some(r) => format!("{} as {r}", segments.join("::")),
            None => segments.join("::"),
        };
        // Where the path starts: this crate, a parent or a child module.
        let (start, rest): (Option<&'a Module>, &[String]) =
            match segments.first().map(String::as_str) {
                Some("crate") => (Some(root), &segments[1..]),
                Some("self") => (Some(here), &segments[1..]),
                Some("super") => (parent_of(root, path), &segments[1..]),
                Some(first) if here.children.contains_key(first) => (Some(here), &segments[..]),
                _ => (None, &segments[..]),
            };
        let Some(start) = start else {
            foreign.push(shown);
            continue;
        };
        let Some((last, dirs)) = rest.split_last() else {
            foreign.push(shown);
            continue;
        };
        let Some(module) = walk(start, dirs) else {
            foreign.push(shown);
            continue;
        };
        // Already listed in its own public module: point there instead.
        if !dirs.is_empty() && walk_public(start, dirs) && std::ptr::eq(start, root) {
            pointers.push(shown);
            continue;
        }
        if last == "*" {
            for item in &module.items {
                if !matches!(item, Item::Use(_) | Item::Impl(_))
                    && item_vis(item).is_some_and(is_pub)
                {
                    items.push(item.clone());
                }
            }
            continue;
        }
        if let Some((_, child)) = module.children.get(last) {
            modules.push((rename.clone().unwrap_or_else(|| last.clone()), child));
            continue;
        }
        match module
            .items
            .iter()
            .find(|i| item_name(i).as_deref() == Some(last))
        {
            Some(found) => {
                let mut found = found.clone();
                if let Some(r) = &rename {
                    rename_item(&mut found, r);
                }
                items.push(found);
            }
            None => foreign.push(shown),
        }
    }
}

fn walk<'a>(start: &'a Module, dirs: &[String]) -> Option<&'a Module> {
    dirs.iter()
        .try_fold(start, |m, d| m.children.get(d).map(|(_, c)| c))
}

/// Whether every module on `dirs` from `start` is public.
fn walk_public(start: &Module, dirs: &[String]) -> bool {
    let mut m = start;
    for d in dirs {
        match m.children.get(d) {
            Some((true, child)) => m = child,
            _ => return false,
        }
    }
    true
}

fn parent_of<'a>(root: &'a Module, path: &[String]) -> Option<&'a Module> {
    let (_, up) = path.split_last()?;
    walk(root, up)
}

/// The paths a use tree names, each with its rename.
fn flatten_use(
    tree: &UseTree,
    prefix: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, Option<String>)>,
) {
    match tree {
        UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            flatten_use(&p.tree, prefix, out);
            prefix.pop();
        }
        UseTree::Name(n) => {
            let mut v = prefix.clone();
            v.push(n.ident.to_string());
            out.push((v, None));
        }
        UseTree::Rename(r) => {
            let mut v = prefix.clone();
            v.push(r.ident.to_string());
            out.push((v, Some(r.rename.to_string())));
        }
        UseTree::Glob(_) => {
            let mut v = prefix.clone();
            v.push("*".to_owned());
            out.push((v, None));
        }
        UseTree::Group(g) => {
            for t in &g.items {
                flatten_use(t, prefix, out);
            }
        }
    }
}

fn item_vis(item: &Item) -> Option<&Visibility> {
    Some(match item {
        Item::Const(i) => &i.vis,
        Item::Enum(i) => &i.vis,
        Item::Fn(i) => &i.vis,
        Item::Static(i) => &i.vis,
        Item::Struct(i) => &i.vis,
        Item::Trait(i) => &i.vis,
        Item::Type(i) => &i.vis,
        Item::Union(i) => &i.vis,
        _ => return None,
    })
}

fn item_name(item: &Item) -> Option<String> {
    Some(match item {
        Item::Const(i) => i.ident.to_string(),
        Item::Enum(i) => i.ident.to_string(),
        Item::Fn(i) => i.sig.ident.to_string(),
        Item::Static(i) => i.ident.to_string(),
        Item::Struct(i) => i.ident.to_string(),
        Item::Trait(i) => i.ident.to_string(),
        Item::Type(i) => i.ident.to_string(),
        Item::Union(i) => i.ident.to_string(),
        Item::Macro(i) => i.ident.as_ref()?.to_string(),
        _ => return None,
    })
}

fn rename_item(item: &mut Item, to: &str) {
    let ident = syn::Ident::new(to, proc_macro2::Span::call_site());
    match item {
        Item::Const(i) => i.ident = ident,
        Item::Enum(i) => i.ident = ident,
        Item::Fn(i) => i.sig.ident = ident,
        Item::Static(i) => i.ident = ident,
        Item::Struct(i) => i.ident = ident,
        Item::Trait(i) => i.ident = ident,
        Item::Type(i) => i.ident = ident,
        Item::Union(i) => i.ident = ident,
        _ => {}
    }
}

/// Every impl block of the crate, by the name of the type it is for:
/// inherent ones with their public methods, and the names of the traits.
fn collect_impls(module: &Module, out: &mut BTreeMap<String, (Vec<ItemImpl>, Vec<String>)>) {
    for item in &module.items {
        let Item::Impl(imp) = item else {
            continue;
        };
        let Some(ty) = type_name(&imp.self_ty) else {
            continue;
        };
        let entry = out.entry(ty).or_default();
        match &imp.trait_ {
            Some((_, path, _)) => {
                if let Some(last) = path.segments.last() {
                    let t = last.ident.to_string();
                    if !entry.1.contains(&t) {
                        entry.1.push(t);
                    }
                }
            }
            None => entry.0.push(imp.clone()),
        }
    }
    for name in &module.order {
        if let Some((_, child)) = module.children.get(name) {
            collect_impls(child, out);
        }
    }
}

fn type_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

/// An item as the index shows it, with its type's methods and traits.
fn render_item(
    item: &Item,
    impls: &BTreeMap<String, (Vec<ItemImpl>, Vec<String>)>,
) -> Option<String> {
    let mut item = item.clone();
    let mut private_fields = false;
    match &mut item {
        Item::Fn(f) => {
            *f.block = syn::parse_quote!({});
        }
        Item::Struct(s) => {
            private_fields = strip_fields(&mut s.fields);
        }
        Item::Enum(e) => {
            for v in &mut e.variants {
                v.attrs = keep_docs(&v.attrs);
                strip_field_docs(&mut v.fields);
                v.discriminant = None;
            }
        }
        Item::Trait(t) => {
            for ti in &mut t.items {
                match ti {
                    syn::TraitItem::Fn(f) => {
                        f.attrs = keep_docs(&f.attrs);
                        f.default = None;
                        f.semi_token = Some(Default::default());
                    }
                    syn::TraitItem::Const(c) => {
                        c.attrs = keep_docs(&c.attrs);
                        c.default = None;
                    }
                    syn::TraitItem::Type(t) => {
                        t.attrs = keep_docs(&t.attrs);
                        t.default = None;
                    }
                    _ => {}
                }
            }
        }
        Item::Const(c) => {
            // A long value says little; a short one is the point.
            let value = quote::ToTokens::to_token_stream(&*c.expr).to_string();
            if value.len() > 60 {
                *c.expr = syn::parse_quote!(_);
            }
        }
        Item::Static(s) => {
            *s.expr = syn::parse_quote!(_);
        }
        Item::Macro(m) => {
            let name = m.ident.as_ref()?.to_string();
            let docs = first_sentence(&m.attrs);
            let mut text = String::new();
            if let Some(d) = docs {
                let _ = writeln!(text, "/// {d}");
            }
            let _ = writeln!(text, "macro_rules! {name} {{ ... }}");
            return Some(text);
        }
        Item::Type(_) | Item::Union(_) => {}
        _ => return None,
    }
    set_attrs(&mut item);
    let name = item_name(&item)?;
    let mut text = unparse(item);
    if private_fields {
        // A struct with no public fields reads as rustdoc shows it.
        let opaque = text
            .lines()
            .any(|l| l.starts_with("pub struct") && l.ends_with(" {}"));
        if opaque {
            text = text.replacen(" {}\n", " { /* private fields */ }\n", 1);
        } else {
            let _ = writeln!(text, "// (and private fields)");
        }
    }
    if let Some((inherent, traits)) = impls.get(&name) {
        for imp in inherent {
            if let Some(block) = render_impl(imp) {
                text.push_str(&block);
            }
        }
        if !traits.is_empty() {
            let _ = writeln!(text, "// impl {}", traits.join(", "));
        }
    }
    Some(text)
}

/// The public methods, constants and types of an inherent impl.
fn render_impl(imp: &ItemImpl) -> Option<String> {
    let mut imp = imp.clone();
    imp.attrs = keep_cfg(&imp.attrs);
    imp.items.retain_mut(|ii| match ii {
        ImplItem::Fn(f) if is_pub(&f.vis) => {
            f.attrs = keep_docs(&f.attrs);
            f.block = syn::parse_quote!({});
            true
        }
        ImplItem::Const(c) if is_pub(&c.vis) => {
            c.attrs = keep_docs(&c.attrs);
            true
        }
        _ => false,
    });
    if imp.items.is_empty() {
        return None;
    }
    Some(unparse(Item::Impl(imp)))
}

/// Drop private fields (returns whether any were) and cut field docs.
fn strip_fields(fields: &mut Fields) -> bool {
    let mut dropped = false;
    match fields {
        Fields::Named(n) => {
            let kept: syn::punctuated::Punctuated<syn::Field, syn::Token![,]> = n
                .named
                .iter()
                .filter(|f| {
                    let public = is_pub(&f.vis);
                    dropped |= !public;
                    public
                })
                .cloned()
                .collect();
            n.named = kept;
        }
        Fields::Unnamed(u) => {
            for f in &mut u.unnamed {
                if !is_pub(&f.vis) {
                    dropped = true;
                    f.ty = syn::parse_quote!(_);
                }
            }
        }
        Fields::Unit => {}
    }
    strip_field_docs(fields);
    dropped
}

fn strip_field_docs(fields: &mut Fields) {
    for f in fields.iter_mut() {
        f.attrs = keep_docs(&f.attrs);
    }
}

/// The item's attributes as the index keeps them: the first sentence of
/// its docs, derives, `cfg`, `non_exhaustive`, `must_use`.
fn set_attrs(item: &mut Item) {
    let attrs = match item {
        Item::Const(i) => &mut i.attrs,
        Item::Enum(i) => &mut i.attrs,
        Item::Fn(i) => &mut i.attrs,
        Item::Static(i) => &mut i.attrs,
        Item::Struct(i) => &mut i.attrs,
        Item::Trait(i) => &mut i.attrs,
        Item::Type(i) => &mut i.attrs,
        Item::Union(i) => &mut i.attrs,
        _ => return,
    };
    let mut kept = keep_docs(attrs);
    kept.extend(
        attrs
            .iter()
            .filter(|a| {
                ["derive", "cfg", "non_exhaustive"]
                    .iter()
                    .any(|n| a.path().is_ident(n))
            })
            .cloned(),
    );
    *attrs = kept;
}

fn keep_cfg(attrs: &[Attribute]) -> Vec<Attribute> {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("cfg"))
        .cloned()
        .collect()
}

/// The first sentence of the docs, as one doc attribute, and `cfg`.
fn keep_docs(attrs: &[Attribute]) -> Vec<Attribute> {
    let mut kept = Vec::new();
    if let Some(s) = first_sentence(attrs) {
        let s = format!(" {s}");
        kept.push(syn::parse_quote!(#[doc = #s]));
    }
    kept.extend(keep_cfg(attrs));
    kept
}

/// The first sentence of an item's doc comment, on one line.
fn first_sentence(attrs: &[Attribute]) -> Option<String> {
    let mut lines = Vec::new();
    for a in attrs {
        if !a.path().is_ident("doc") {
            continue;
        }
        if let Meta::NameValue(nv) = &a.meta
            && let syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) = &nv.value
        {
            lines.push(s.value());
        }
    }
    let text = lines.join("\n");
    let paragraph = text.split("\n\n").next().unwrap_or("");
    let flat: String = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    let mut end = flat.len();
    let mut ticks = 0;
    let bytes = flat.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'`' {
            ticks += 1;
        }
        if b == b'.' && ticks % 2 == 0 && bytes.get(i + 1).is_none_or(|n| *n == b' ') {
            end = i + 1;
            break;
        }
    }
    let mut s = flat[..end].to_owned();
    if s.chars().count() > SENTENCE {
        s = s.chars().take(SENTENCE).collect::<String>() + "...";
    }
    Some(s)
}

/// `item` printed as Rust, with empty function bodies shown as `;`.
fn unparse(item: Item) -> String {
    let file = File {
        shebang: None,
        attrs: Vec::new(),
        items: vec![item],
    };
    let text = prettyplease::unparse(&file);
    let mut out = String::new();
    for line in text.lines() {
        match line.strip_suffix(" {}") {
            Some(sig) if is_fn_line(sig) => {
                out.push_str(sig);
                out.push(';');
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Whether a line ending in `{}` closes a function signature.
fn is_fn_line(line: &str) -> bool {
    let t = line.trim_start();
    t.contains("fn ") || t.starts_with(')') || t.starts_with("where") || t.contains("->")
}

fn render_readme(summary: &[(String, String, usize)]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "<!--\nSPDX-FileCopyrightText: 2026 Livspeil contributors\nSPDX-License-Identifier: CC-BY-4.0\n-->\n"
    );
    let _ = writeln!(out, "# API indexes\n");
    let _ = writeln!(
        out,
        "Generated by `cargo xtask api`; do not edit. One file per library crate: every public item with its signature and the first sentence of its docs, methods under their type. Read the index (and the crate docs in `src/lib.rs`) before the source; open the source for how something is done, not for what exists.\n"
    );
    let _ = writeln!(out, "| Crate | Items | What it is |");
    let _ = writeln!(out, "| --- | --- | --- |");
    for (name, description, count) in summary {
        let _ = writeln!(out, "| [`{name}`]({name}.md) | {count} | {description} |");
    }
    out
}
