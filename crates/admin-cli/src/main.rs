//! `cargo-admin` — sub-5ms resource scaffolding for Rust-Admin.

mod args;
mod generator;
mod infer;
mod patcher;

use clap::{Args, Parser, Subcommand};
use colored::Colorize;
use std::path::PathBuf;
use std::time::Instant;

use crate::args::ResourceSpec;
use crate::infer::{InferError, InferRequest, OutputMode};

#[derive(Parser)]
#[command(
    name = "cargo-admin",
    bin_name = "cargo admin",
    version = "0.1.0",
    about = "Lightning-fast code scaffolding for Rust-Admin",
    long_about = "Generates AdminResource structs, Axum REST routers and reactive Leptos UI views in milliseconds."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Scaffold a new resource across the shared models, backend and frontend
    New(NewCommand),
    /// Generate a resource module from a JSON sample, an OpenAPI document, or a live API
    Infer(InferCommand),
}

#[derive(Args)]
struct NewCommand {
    /// Subcommand target (must be 'resource')
    #[arg(value_parser = ["resource"])]
    target: String,

    /// Singular PascalCase name of the resource (Invoice, Project, Order…)
    name: String,

    /// Colon-separated field description
    #[arg(
        short,
        long,
        default_value = "title:string:required:searchable,status:select(Draft,Active,Archived)"
    )]
    fields: String,

    /// Icon glyph shown in the sidebar
    #[arg(short, long, default_value = "▤")]
    icon: String,

    /// Path to the shared models crate `lib.rs`
    #[arg(long)]
    shared_path: Option<PathBuf>,

    /// Path to the Axum server `main.rs`
    #[arg(long)]
    server_path: Option<PathBuf>,

    /// Path to the Leptos app `main.rs`
    #[arg(long)]
    app_path: Option<PathBuf>,

    /// Preview generated code without touching any file
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

#[derive(Args)]
struct InferCommand {
    /// Subcommand target (must be 'resource')
    #[arg(value_parser = ["resource"])]
    target: String,

    /// Resource name: source of the struct, route, and API path segment
    name: String,

    /// JSON sample: a record array, a single record, or a {"data": [...]} envelope
    #[arg(long, value_name = "FILE")]
    sample: Option<PathBuf>,

    /// OpenAPI 3.0/3.1 JSON document
    #[arg(long, value_name = "FILE")]
    schema: Option<PathBuf>,

    /// Base URL of a running admin API (plain http); reads {base}/api/{name}
    #[arg(long, value_name = "BASE_URL")]
    api: Option<String>,

    /// Print the generated module on stdout and touch nothing
    #[arg(long, default_value_t = false)]
    dry_run: bool,

    /// Write the generated module to --out
    #[arg(long, default_value_t = false)]
    generate: bool,

    /// Destination file for --generate (never overwritten without --force)
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,

    /// Replace an existing --out file
    #[arg(long, default_value_t = false)]
    force: bool,

    /// Field that carries the record identity (defaults to the conventional `id`)
    #[arg(long, value_name = "KEY")]
    id_field: Option<String>,
}

fn find_workspace_root() -> Option<PathBuf> {
    let mut current = std::env::current_dir().ok()?;
    loop {
        if current.join("Cargo.toml").exists()
            && current.join("crates").is_dir()
            && current.join("examples").is_dir()
        {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

fn main() {
    let started = Instant::now();
    let cli = Cli::parse();

    match cli.command {
        Commands::New(cmd) => {
            println!(
                "\n{} {} {}",
                "⚡".truecolor(250, 204, 21),
                "cargo-admin".bold().bright_white(),
                "scaffolding engine".dimmed()
            );

            if cmd.target != "resource" {
                eprintln!("{} Unknown target '{}'", "✖".red(), cmd.target);
                std::process::exit(1);
            }

            let spec = match ResourceSpec::new(&cmd.name, &cmd.fields, Some(&cmd.icon)) {
                Ok(spec) => spec,
                Err(error) => {
                    eprintln!("{} Failed to parse resource fields: {error}", "✖".red());
                    std::process::exit(1);
                }
            };

            println!(
                "{} Resource: {} (plural: {}, endpoint: /api/{})",
                "→".cyan(),
                spec.name.bold(),
                spec.plural.bold(),
                spec.endpoint.bold()
            );

            if cmd.dry_run {
                println!(
                    "\n{}",
                    "--- DRY RUN PREVIEW: Struct Model ---".yellow().bold()
                );
                println!("{}", generator::generate_resource_code(&spec));
                println!(
                    "{}",
                    "--- END PREVIEW (no files modified) ---".yellow().bold()
                );
                return;
            }

            let root = find_workspace_root().unwrap_or_else(|| PathBuf::from("."));
            let shared_path = cmd
                .shared_path
                .unwrap_or_else(|| root.join("examples/crm-shared/src/lib.rs"));
            let server_path = cmd
                .server_path
                .unwrap_or_else(|| root.join("examples/crm-server/src/main.rs"));
            let app_path = cmd
                .app_path
                .unwrap_or_else(|| root.join("examples/crm-demo/src/main.rs"));

            for (label, path, patch) in [
                ("Shared models", &shared_path, patcher::PatchTarget::Shared),
                ("Axum backend", &server_path, patcher::PatchTarget::Server),
                ("Leptos WASM app", &app_path, patcher::PatchTarget::Frontend),
            ] {
                if !path.exists() {
                    println!(
                        "{} Skipped {label}: {} not found",
                        "⚠".yellow(),
                        path.display()
                    );
                    continue;
                }

                match patcher::patch_file(path, patch, &spec) {
                    Ok(result) => {
                        println!(
                            "\n{} {} ({})",
                            "✓".green(),
                            label,
                            result.file_path.dimmed()
                        );
                        if result.changes.is_empty() {
                            println!("   {} already up to date", "=".dimmed());
                        }
                        for change in result.changes {
                            println!("   {} {}", "+".green(), change);
                        }
                    }
                    Err(error) => eprintln!("{} {label} patch error: {error}", "✖".red()),
                }
            }

            println!(
                "\n{} Scaffolding complete in {}{}\n",
                "✨".green(),
                format!("{:.2?}", started.elapsed()).bold().green(),
                " ⚡".truecolor(250, 204, 21)
            );
        }
        Commands::Infer(cmd) => {
            let request = match InferRequest::new(
                &cmd.name,
                cmd.sample,
                cmd.schema,
                cmd.api,
                cmd.dry_run,
                cmd.generate,
                cmd.out,
                cmd.force,
                cmd.id_field.as_deref(),
            ) {
                Ok(request) => request,
                Err(error) => fail(&error),
            };

            match infer::run(&request) {
                Ok(outcome) => {
                    if let OutputMode::DryRun = request.output {
                        print!("{}", outcome.source);
                    }
                    for warning in &outcome.warnings {
                        eprintln!("{} {warning}", "⚠".yellow());
                    }
                    if let Some(path) = outcome.written {
                        eprintln!(
                            "{} Wrote {} ({})",
                            "✓".green(),
                            path.display(),
                            format!("{:.2?}", started.elapsed()).dimmed()
                        );
                    }
                }
                Err(error) => fail(&error),
            }
        }
    }
}

/// Reports an `infer` failure on stderr and exits; usage errors use code 2.
fn fail(error: &InferError) -> ! {
    let status = if error.is_usage() { "usage" } else { "error" };
    eprintln!("{} cargo admin infer {status}: {error}", "✖".red());
    std::process::exit(if error.is_usage() { 2 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(args)
    }

    #[test]
    fn infer_accepts_required_flags() {
        let cli = parse(&[
            "cargo-admin",
            "infer",
            "resource",
            "customers",
            "--sample",
            "sample.json",
            "--dry-run",
        ])
        .unwrap();
        match cli.command {
            Commands::Infer(cmd) => {
                assert_eq!(cmd.target, "resource");
                assert_eq!(cmd.name, "customers");
                assert!(cmd.dry_run);
                assert!(!cmd.generate);
            }
            Commands::New(_) => panic!("expected infer"),
        }
    }

    #[test]
    fn infer_rejects_unknown_targets_and_missing_arguments() {
        assert!(parse(&[
            "cargo-admin",
            "infer",
            "resources",
            "customers",
            "--sample",
            "a.json",
            "--dry-run"
        ])
        .is_err());
        assert!(parse(&["cargo-admin", "infer", "resource"]).is_err());
    }

    #[test]
    fn infer_validation_rejects_conflicting_modes_after_parsing() {
        let cli = parse(&[
            "cargo-admin",
            "infer",
            "resource",
            "customers",
            "--sample",
            "a.json",
            "--schema",
            "b.json",
            "--dry-run",
        ])
        .unwrap();
        let Commands::Infer(cmd) = cli.command else {
            panic!("expected infer");
        };
        let error = InferRequest::new(
            &cmd.name,
            cmd.sample,
            cmd.schema,
            cmd.api,
            cmd.dry_run,
            cmd.generate,
            cmd.out,
            cmd.force,
            cmd.id_field.as_deref(),
        )
        .unwrap_err();
        assert!(error.is_usage());
    }
}
