//! `bd_ui_build`: compiles `.svelte` components (Svelte 5 syntax, Rust
//! scripts) to Rust against the `bd_ui` runtime (docs/ui-framework.md).
//!
//! In `build.rs`:
//! ```ignore
//! fn main() { bd_ui_build::compile("ui"); }
//! ```
//! and in the crate: `mod ui { bd_ui::include_ui!(); }`. A folder is a module,
//! `Name.svelte` is the component `Name` (with its typed props builder
//! `Name::props()`), `name.svelte.rs` is a plain Rust module (shared state).

mod codegen;
pub mod css;
pub mod format;
pub mod ide;
pub mod sourcemap;
mod parse;
mod script;

use std::fmt;
use std::path::{Path, PathBuf};

/// A compile error at a position in a `.svelte` file.
#[derive(Debug, Clone)]
pub struct Error {
    pub file: Option<PathBuf>,
    pub line: usize,
    pub col: usize,
    pub message: String,
}

impl Error {
    /// Error at byte `at` of `text`.
    pub fn at(text: &str, at: usize, message: impl Into<String>) -> Self {
        let at = at.min(text.len());
        let before = &text[..at];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().map(|l| l.chars().count()).unwrap_or(0) + 1;
        Error { file: None, line, col, message: message.into() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.file {
            Some(p) => write!(f, "{}:{}:{}: {}", p.display(), self.line, self.col, self.message),
            None => write!(f, "{}:{}: {}", self.line, self.col, self.message),
        }
    }
}

impl std::error::Error for Error {}

/// One component's source compiled to its module's items.
/// `path`: its Rust type path (gives its CSS classes, like a Phoenix view).
pub fn compile_component(text: &str, name: &str, path: &str) -> Result<(String, Vec<String>), Error> {
    let tokens = compile_tokens(text, &format!("{name}.svelte"), name, path)?;
    Ok((tokens.0.to_string(), tokens.1))
}

/// (module tokens, CSS warnings as "line:col: message")
fn compile_tokens(text: &str, label: &str, name: &str, path: &str) -> Result<(proc_macro2::TokenStream, Vec<String>), Error> {
    let f = parse::parse(text)?;
    let sc = script::process(text, label, f.instance.as_ref())?;
    let mut warnings = vec![];
    let (scope_class, css) = match &f.style {
        Some(st) if !st.code.trim().is_empty() => {
            let class = format!("s-{:08x}", fnv(path) as u32);
            // check the author's CSS (positions as written)
            let mut engine = bd_css::StyleEngine::new();
            for e in engine.add_sheet(bd_css::Origin::Base, name, &st.code).1 {
                let pos = Error::at(text, st.at, "");
                let (line, col) = if e.line <= 1 { (pos.line, pos.col + e.column as usize - 1) } else { (pos.line + e.line as usize - 1, e.column as usize) };
                warnings.push(format!("{line}:{col}: {}", e.message));
            }
            (Some(class.clone()), Some(css::scope(&st.code, &class)))
        }
        _ => (None, None),
    };
    let c = codegen::Component { name, label, path, css };
    let tokens = codegen::component(text, &f, &sc, &c, scope_class)?;
    Ok((tokens, warnings))
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// `ElementRow` → `element_row`
fn snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Compile every `.svelte` under `dir` (relative to the crate) into
/// `$OUT_DIR/bd_ui.rs`. For `build.rs`: on an error it prints
/// `file:line:col: message` and fails the build.
pub fn compile(dir: &str) {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("run from build.rs"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("run from build.rs"));
    let krate = std::env::var("CARGO_PKG_NAME").unwrap_or_default().replace('-', "_");
    let root = manifest.join(dir);
    println!("cargo:rerun-if-changed={}", root.display());
    let module = Path::new(dir).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    match compile_dir(&root, &format!("{krate}::{module}"), 0) {
        Ok((tokens, warnings)) => {
            for w in warnings {
                println!("cargo:warning={w}");
            }
            let text = match syn::parse2::<syn::File>(tokens.clone()) {
                // tabs, like the rest of the repo
                Ok(f) => format::retab(&prettyplease::unparse(&f), 4),
                Err(_) => tokens.to_string(),
            };
            std::fs::write(out.join("bd_ui.rs"), text).expect("write bd_ui.rs");
        }
        Err(e) => {
            eprintln!("error: {e}");
            println!("cargo:warning={e}");
            std::process::exit(1);
        }
    }
}

fn compile_dir(dir: &Path, path: &str, depth: usize) -> Result<(proc_macro2::TokenStream, Vec<String>), Error> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| Error { file: Some(dir.into()), line: 0, col: 0, message: e.to_string() })?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    let mut out = proc_macro2::TokenStream::new();
    let mut warnings = vec![];
    for p in entries {
        let fname = p.file_name().unwrap().to_string_lossy().into_owned();
        println!("cargo:rerun-if-changed={}", p.display());
        if p.is_dir() {
            let m = quote::format_ident!("{}", fname);
            let (inner, w) = compile_dir(&p, &format!("{path}::{fname}"), depth + 1)?;
            warnings.extend(w);
            out.extend(quote::quote!(pub mod #m { #inner }));
        } else if let Some(name) = fname.strip_suffix(".svelte") {
            let text = std::fs::read_to_string(&p).map_err(|e| Error { file: Some(p.clone()), line: 0, col: 0, message: e.to_string() })?;
            let with_file = |mut e: Error| {
                e.file = Some(p.clone());
                e
            };
            let label = p.display().to_string();
            let (tokens, w) = compile_tokens(&text, &label, name, &format!("{path}::{name}")).map_err(with_file)?;
            warnings.extend(w.into_iter().map(|w| format!("{}:{w}", p.display())));
            let m = quote::format_ident!("{}", snake(name));
            let n = quote::format_ident!("{}", name);
            // rust-analyzer's view of the file (IntelliSense; see `ide`)
            if let Ok(manifest) = std::env::var("CARGO_MANIFEST_DIR")
                && let Ok(sh) = ide::shadow_for(&text, name, &p.display().to_string())
            {
                let (rs, map) = shadow_paths(Path::new(&manifest), &p);
                // only the dev profile's OUT_DIR is the one rust-analyzer reads
                // (a release build must not point the editor elsewhere)
                let dev = std::env::var("PROFILE").map(|p| p == "debug").unwrap_or(true);
                write_shadow(&rs, if dev { Some(&map) } else { None }, &p, &sh);
                let ide_mod = quote::format_ident!("__ide_{}", snake(name));
                // A `#[path]` module, relative to this generated file: rust-analyzer
                // maps a file back to its module only for real module files (not
                // `include!`d ones), and resolves `#[path]` against the file the
                // `mod` item is written in ($OUT_DIR/bd_ui.rs). rustc never sees it.
                // (inline `mod dir { }` levels count as directories, like rustc's rule)
                let out_dir = std::env::var_os("OUT_DIR").map(PathBuf::from);
                if let Some(rel) = out_dir.and_then(|o| relative_path(&o, &rs)) {
                    let rel = format!("{}{}", "../".repeat(depth), rel.to_string_lossy().replace('\\', "/"));
                    out.extend(quote::quote! {
                        #[cfg(rust_analyzer)]
                        #[allow(dead_code, unused)]
                        #[path = #rel]
                        mod #ide_mod;
                    });
                }
            }
            out.extend(quote::quote! {
                #[allow(dead_code, noop_method_call, suspicious_double_ref_op, unused_variables, unused_mut, unused_imports, unused_braces, unused_parens, non_snake_case, clippy::all)]
                pub mod #m { #tokens }
                #[allow(unused_imports)]
                pub use self::#m::#n;
            });
        } else if let Some(stem) = fname.strip_suffix(".svelte.rs") {
            // plain Rust with rune call sugar (reads stay explicit: `.get()`, `.access()`)
            let text = std::fs::read_to_string(&p).map_err(|e| Error { file: Some(p.clone()), line: 0, col: 0, message: e.to_string() })?;
            let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_else(|_| ".".into())).join("svelte_rs");
            let _ = std::fs::create_dir_all(&out_dir);
            let dest = out_dir.join(format!("{}.rs", path.replace("::", "__") + "__" + stem));
            std::fs::write(&dest, desugar_runes(&text)).map_err(|e| Error { file: Some(dest.clone()), line: 0, col: 0, message: e.to_string() })?;
            let m = quote::format_ident!("{}", stem);
            let abs = dest.display().to_string();
            out.extend(quote::quote!(pub mod #m { include!(#abs); }));
        }
    }
    Ok((out, warnings))
}

/// Where a component's rust-analyzer shadow file and its offset map live:
/// `<crate>/.bd-ui/<path relative to the crate, '/' → '__'>.rs` / `.map.json`.
/// `build.rs` and `bd ide-gen` both use this.
pub fn shadow_paths(crate_dir: &Path, svelte: &Path) -> (PathBuf, PathBuf) {
    let flat = shadow_name(crate_dir, svelte);
    let map = crate_dir.join(".bd-ui").join(format!("{flat}.map.json"));
    let rs = crate_dir.join(".bd-ui").join(format!("{flat}.rs"));
    (rs, map)
}

/// `to` relative to directory `from` (`../../x/y.rs`); both made absolute first.
fn relative_path(from: &Path, to: &Path) -> Option<PathBuf> {
    let abs = |p: &Path| std::fs::canonicalize(p).ok().or_else(|| Some(std::env::current_dir().ok()?.join(p)));
    let from = abs(from)?;
    let to = match to.parent().and_then(|d| std::fs::canonicalize(d).ok()) {
        Some(d) => d.join(to.file_name()?),
        None => abs(to)?,
    };
    let (f, t): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let common = f.iter().zip(&t).take_while(|(a, b)| a == b).count();
    if common == 0 {
        return None;
    }
    let mut rel = PathBuf::new();
    for _ in common..f.len() {
        rel.push("..");
    }
    for c in &t[common..] {
        rel.push(c);
    }
    Some(rel)
}

/// `ui/tabs/Row.svelte` → `ui__tabs__Row.svelte`: a component's file name for its shadow.
pub fn shadow_name(crate_dir: &Path, svelte: &Path) -> String {
    let rel = svelte.strip_prefix(crate_dir).unwrap_or(svelte);
    rel.to_string_lossy().replace(['/', '\\'], "__")
}

/// Write the shadow file and its map (only when they changed).
pub fn write_shadow(rs: &Path, map: Option<&Path>, svelte: &Path, sh: &ide::Shadow) {
    if let Some(d) = rs.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if std::fs::read_to_string(rs).ok().as_deref() != Some(sh.code.as_str()) {
        let _ = std::fs::write(rs, &sh.code);
    }
    let segs: Vec<String> = sh.map.iter().map(|(a, b, l)| format!("[{a},{b},{l}]")).collect();
    let props: Vec<String> = sh.props.iter().map(|(n, t, r)| format!("[{n:?},{t:?},{r}]")).collect();
    let component = svelte.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let json = format!(
        "{{\"svelte\":{:?},\"shadow\":{:?},\"component\":{component:?},\"props\":[{}],\"rest\":{},\"map\":[{}]}}",
        svelte.display().to_string(),
        rs.display().to_string(),
        props.join(","),
        sh.rest,
        segs.join(",")
    );
    if let Some(map) = map {
        if let Some(d) = map.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::read_to_string(map).ok().as_deref() != Some(json.as_str()) {
            let _ = std::fs::write(map, json);
        }
    }
}

/// Runes in `.svelte.rs` files as calls into the runtime.
fn desugar_runes(s: &str) -> String {
    // the file is `include!`d inside a module: inner doc comments can't stay
    let s: String = s.lines().map(|l| if l.trim_start().starts_with("//!") { l.replacen("//!", "//", 1) } else { l.to_string() }).collect::<Vec<_>>().join("\n");
    s.replace("$state.raw(", "::bd_ui::State::new(")
        .replace("$state(", "::bd_ui::State::new(")
        .replace("$derived.by(", "::bd_ui::Derived::new(")
        .replace("$derived(", "::bd_ui::Derived::new(move || ")
        .replace("$effect.pre(", "::bd_ui::effect_with(")
        .replace("$effect(", "::bd_ui::effect_with(")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undeclared_attributes_only_with_rest() {
        let setters = |src: &str| {
            let (t, _) = compile_tokens(src, "t.svelte", "T", "c::T").unwrap();
            let t = t.to_string();
            (t.contains("pub fn onclick"), t.contains("pub fn class ("))
        };
        // like Svelte: a component without `..rest` takes only its props
        assert_eq!(setters("<script lang=\"rust\">\n\tstruct Props { icon: String }\n\tlet Props { icon } = $props();\n</script>\n<div>{icon}</div>"), (false, false));
        assert_eq!(
            setters("<script lang=\"rust\">\n\tstruct Props { icon: String }\n\tlet Props { icon, ..rest } = $props();\n</script>\n<div {...rest}>{icon}</div>"),
            (true, true)
        );
    }

    #[test]
    fn whole_component_compiles_to_rust() {
        let src = r#"<script lang="rust" module>
  use super::Row;
</script>
<script lang="rust">
  struct Props { items: Vec<String>, title: Option<String>, onpick: Callback<usize> }
  let Props { items, title, onpick } = $props();
  let mut filter = $state(String::new());
  let shown = $derived(items.iter().filter(|i| i.contains(&*filter)).cloned().collect::<Vec<_>>());
</script>

<div class="list">
  {#if let Some(t) = title}<text class="title">{t}</text>{/if}
  <input bind:value={filter} placeholder="Filter" />
  {#each shown as item, i (i)}
    <Row label={item} onclick={|_| onpick.call(i)} />
  {:else}
    <text>Nothing</text>
  {/each}
</div>

<style>
  .list { display: flex; }
  .title:hover { color: red; }
</style>"#;
        let (code, warnings) = compile_component(src, "List", "app::ui::List").unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let f: syn::File = syn::parse_str(&code).expect("valid Rust");
        let pretty = prettyplease::unparse(&f);
        for want in ["pub struct List", "impl ::bd_ui::Component for List", "const PATH: &'static str = \"app::ui::List\"", ".bind_value(filter)", "::bd_ui::El::block", ".title:hover.s-", "use ::bd_ui::prelude::*", "pub fn onpick(self, v: Callback<usize>)"] {
            assert!(pretty.contains(want), "missing {want:?} in\n{pretty}");
        }
    }

    #[test]
    fn errors_point_into_the_file() {
        let e = compile_component("<div>\n  {a +}\n</div>", "X", "x::X").unwrap_err();
        assert_eq!(e.line, 2, "{e}");
        let e = compile_component("<span>x</span>", "X", "x::X").unwrap_err();
        assert!(e.message.contains("unknown element <span>"), "{e}");
    }
}
