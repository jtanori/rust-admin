//! `cargo-admin` — sub-5ms resource scaffolding for Rust-Admin.

mod args;
mod generator;
mod patcher;

use clap::{Args, Parser, Subcommand};
use colored::Colorize;
use std::path::PathBuf;
use std::time::Instant;

use crate::args::ResourceSpec;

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
    }
}
