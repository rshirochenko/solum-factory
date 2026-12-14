//! Small syn-based codemods for ProviderId / ModelId migration (not a workspace member).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use proc_macro2::TokenStream;
use quote::quote;
use syn::visit_mut::{visit_expr_struct_mut, VisitMut};
use syn::{Expr, ExprStruct, File};
use walkdir::WalkDir;

#[derive(Parser)]
#[command(name = "router-codemod", about = "Router domain-id codemods")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Rewrite `Decision { provider: …, model: … }` fields to add `.into()` where needed.
    WrapIds {
        /// Rust source file to rewrite.
        #[arg(long)]
        path: PathBuf,
        /// Apply changes (default is dry-run).
        #[arg(long)]
        write: bool,
    },
    /// Exit non-zero if `pub struct Decision` still uses `String` for provider/model.
    CheckIds,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::WrapIds { path, write } => wrap_ids(&path, write),
        Commands::CheckIds => check_ids(),
    }
}

fn wrap_ids(path: &Path, write: bool) -> Result<()> {
    let src = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let mut file: File = syn::parse_file(&src).with_context(|| format!("parse {}", path.display()))?;
    let mut visitor = DecisionLiteralVisitor { changed: false };
    visitor.visit_file_mut(&mut file);
    if !visitor.changed {
        println!("wrap-ids: no changes in {}", path.display());
        return Ok(());
    }
    let tokens = quote!(#file);
    let formatted = pretty_print_tokens(tokens);
    if write {
        fs::write(path, formatted).with_context(|| format!("write {}", path.display()))?;
        println!("wrap-ids: wrote {}", path.display());
    } else {
        println!("wrap-ids: would update {} (pass --write)", path.display());
        print!("{formatted}");
    }
    Ok(())
}

fn pretty_print_tokens(tokens: TokenStream) -> String {
    tokens.to_string()
}

struct DecisionLiteralVisitor {
    changed: bool,
}

impl VisitMut for DecisionLiteralVisitor {
    fn visit_expr_struct_mut(&mut self, node: &mut ExprStruct) {
        if is_decision_struct(&node.path) {
            for field in &mut node.fields {
                match field.member {
                    syn::Member::Named(ref ident) => {
                        let name = ident.to_string();
                        if name == "provider" || name == "model" {
                            if maybe_wrap_into(&mut field.expr) {
                                self.changed = true;
                            }
                        }
                    }
                    syn::Member::Unnamed(_) => {}
                }
            }
        }
        visit_expr_struct_mut(self, node);
    }
}

fn is_decision_struct(path: &syn::Path) -> bool {
    path.segments
        .last()
        .is_some_and(|s| s.ident == "Decision")
}

fn maybe_wrap_into(expr: &mut Expr) -> bool {
    if already_into(expr) || is_id_constructor(expr) {
        return false;
    }
    let inner = expr.clone();
    *expr = syn::parse_quote! { #inner.into() };
    true
}

fn already_into(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::MethodCall(call) if call.method == "into" && call.args.is_empty()
    )
}

fn is_id_constructor(expr: &Expr) -> bool {
    match expr {
        Expr::Call(call) => path_is_id_type(&call.func),
        Expr::Path(path) => path
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident == "ProviderId" || s.ident == "ModelId"),
        Expr::Macro(mac) if mac.mac.path.is_ident("ProviderId") || mac.mac.path.is_ident("ModelId") => {
            true
        }
        _ => false,
    }
}

fn path_is_id_type(expr: &Expr) -> bool {
    let Expr::Path(path) = expr else {
        return false;
    };
    path.path
        .segments
        .iter()
        .any(|s| s.ident == "ProviderId" || s.ident == "ModelId")
}

fn check_ids() -> Result<()> {
    let repo_root = repo_root()?;
    let crates_root = repo_root.join("backend/crates");
    if !crates_root.is_dir() {
        bail!("missing backend/crates at {}", crates_root.display());
    }

    let mut violations = Vec::new();
    for entry in WalkDir::new(&crates_root)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
    {
        let path = entry.path();
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(_) => continue,
        };
        if let Some(msg) = decision_string_fields(&text) {
            violations.push(format!("{}: {}", path.strip_prefix(&repo_root).unwrap_or(path).display(), msg));
        }
    }

    if violations.is_empty() {
        println!("check-ids: ok (no Decision {{ provider|model: String }})");
        return Ok(());
    }

    for v in &violations {
        eprintln!("check-ids: {v}");
    }
    bail!("check-ids: {} violation(s)", violations.len());
}

fn decision_string_fields(source: &str) -> Option<String> {
    let file = syn::parse_file(source).ok()?;
    for item in &file.items {
        let syn::Item::Struct(s) = item else {
            continue;
        };
        if s.ident != "Decision" {
            continue;
        }
        let mut bad = Vec::new();
        for field in &s.fields {
            let Some(ident) = &field.ident else {
                continue;
            };
            let name = ident.to_string();
            if name != "provider" && name != "model" {
                continue;
            }
            if type_is_string(&field.ty) {
                bad.push(name);
            }
        }
        if !bad.is_empty() {
            return Some(format!("pub struct Decision has String field(s): {}", bad.join(", ")));
        }
    }
    None
}

fn type_is_string(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Path(p) if p.path.is_ident("String"))
}

fn repo_root() -> Result<PathBuf> {
    let mut dir = std::env::current_dir()?;
    loop {
        if dir.join("factory/tools/router-codemod/Cargo.toml").is_file() {
            return Ok(dir);
        }
        if dir.join("Cargo.toml").is_file() && dir.join("factory/factory.yaml").is_file() {
            return Ok(dir);
        }
        if !dir.pop() {
            bail!("could not locate repo root (factory/factory.yaml)");
        }
    }
}