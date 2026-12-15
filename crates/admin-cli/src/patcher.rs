//! Idempotent source patching driven by explicit, stable anchors.
//!
//! Every target file declares anchors such as `// <admin:sidebar>`. The patcher
//! inserts generated snippets immediately before the anchor and never touches
//! anything else, so running the command twice is a no-op.

use crate::args::ResourceSpec;
use crate::generator::{binding_name, generate_resource_code};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchTarget {
    /// Shared models crate: append the struct definition.
    Shared,
    /// Axum server: seed collection + router registration.
    Server,
    /// Leptos app: sidebar entry, route arm, command palette item.
    Frontend,
}

pub struct PatchResult {
    pub file_path: String,
    pub changes: Vec<String>,
}

fn insert_before(
    content: &mut String,
    anchor: &str,
    snippet: &str,
    dedupe_needle: &str,
    change: String,
    changes: &mut Vec<String>,
) -> Result<(), String> {
    if content.contains(dedupe_needle) {
        return Ok(());
    }

    let Some(position) = content.find(anchor) else {
        return Err(format!("anchor `{anchor}` not found"));
    };

    content.insert_str(position, snippet);
    changes.push(change);
    Ok(())
}

/// Patches one file for one target.
pub fn patch_file(
    path: &Path,
    target: PatchTarget,
    spec: &ResourceSpec,
) -> Result<PatchResult, String> {
    let mut content = fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;

    let mut changes = Vec::new();
    let binding = binding_name(spec);

    match target {
        PatchTarget::Shared => {
            let anchor = "// <admin:models>";
            if !content.contains(anchor) {
                if !content.ends_with('\n') {
                    content.push('\n');
                }
                content.push_str("\n// <admin:models>\n");
            }

            let block = format!("\n{}\n", generate_resource_code(spec));
            insert_before(
                &mut content,
                anchor,
                &block,
                &format!("pub struct {} {{", spec.name),
                format!(
                    "Added `{}` model with generated validation and mock data",
                    spec.name
                ),
                &mut changes,
            )?;
        }
        PatchTarget::Server => {
            let seed_anchor = "// <admin:seeds>";
            let seed = format!(
                "    let {binding}: Vec<{name}> = (1..=150).map({name}::mock_sample).collect();\n",
                name = spec.name
            );
            insert_before(
                &mut content,
                seed_anchor,
                &seed,
                &format!("let {binding}: Vec<{}> =", spec.name),
                format!("Seeded 150 `{}` records", spec.plural),
                &mut changes,
            )?;

            let route_anchor = "// <admin:registrations>";
            let route = format!("        .register_resource({binding})\n");
            insert_before(
                &mut content,
                route_anchor,
                &route,
                &format!(".register_resource({binding})"),
                format!("Mounted `/api/{}` REST endpoints", spec.endpoint),
                &mut changes,
            )?;
        }
        PatchTarget::Frontend => {
            let sidebar_anchor = "// <admin:sidebar>";
            let sidebar = format!("        {}::meta(),\n", spec.name);
            insert_before(
                &mut content,
                sidebar_anchor,
                &sidebar,
                &format!("{}::meta()", spec.name),
                format!("Added sidebar entry: `{}`", spec.plural),
                &mut changes,
            )?;

            let route_anchor = "// <admin:routes>";
            let route = format!(
                "        \"{endpoint}\" => view! {{ <{name}Page /> }}.into_any(),\n",
                endpoint = spec.endpoint,
                name = spec.name
            );
            insert_before(
                &mut content,
                route_anchor,
                &route,
                &format!("\"{}\" =>", spec.endpoint),
                format!("Added route `/{}`", spec.endpoint),
                &mut changes,
            )?;

            let command_anchor = "// <admin:commands>";
            let command = format!(
                "        CommandItem::new(\"nav:{endpoint}\", \"Go to {plural}\", \"Navigation\"),\n",
                endpoint = spec.endpoint,
                plural = spec.plural
            );
            insert_before(
                &mut content,
                command_anchor,
                &command,
                &format!("\"nav:{}\"", spec.endpoint),
                format!("Registered ⌘K command: `Go to {}`", spec.plural),
                &mut changes,
            )?;
        }
    }

    if !changes.is_empty() {
        fs::write(path, &content)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
    }

    Ok(PatchResult {
        file_path: path.display().to_string(),
        changes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn spec() -> ResourceSpec {
        ResourceSpec::new(
            "Invoice",
            "title:string:required,status:select(Draft,Paid)",
            None,
        )
        .unwrap()
    }

    fn temp_file(name: &str, content: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let mut file = fs::File::create(&path).unwrap();
        file.write_all(content.as_bytes()).unwrap();
        (dir, path)
    }

    #[test]
    fn shared_patch_is_idempotent() {
        let (_dir, path) = temp_file(
            "lib.rs",
            "use serde::{Deserialize, Serialize};\nuse admin_leptos::AdminResource;\n\n// <admin:models>\n",
        );

        let first = patch_file(&path, PatchTarget::Shared, &spec()).unwrap();
        assert_eq!(first.changes.len(), 1);

        let second = patch_file(&path, PatchTarget::Shared, &spec()).unwrap();
        assert!(second.changes.is_empty());

        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(content.matches("pub struct Invoice {").count(), 1);
    }

    #[test]
    fn server_patch_adds_seed_and_route_once() {
        let (_dir, path) = temp_file(
            "main.rs",
            "let app = AdminAxumRouter::new()\n    // <admin:seeds>\n    // <admin:registrations>\n    .with_live_stream();\n",
        );

        patch_file(&path, PatchTarget::Server, &spec()).unwrap();
        patch_file(&path, PatchTarget::Server, &spec()).unwrap();

        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(content.matches("let invoices: Vec<Invoice> =").count(), 1);
        assert_eq!(content.matches(".register_resource(invoices)").count(), 1);
    }

    #[test]
    fn frontend_patch_adds_sidebar_route_and_command() {
        let (_dir, path) = temp_file(
            "main.rs",
            "let resources = vec![\n    // <admin:sidebar>\n];\nlet view = move || match x {\n    // <admin:routes>\n    _ => (),\n};\nlet items = vec![\n    // <admin:commands>\n];\n",
        );

        patch_file(&path, PatchTarget::Frontend, &spec()).unwrap();
        patch_file(&path, PatchTarget::Frontend, &spec()).unwrap();

        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(content.matches("Invoice::meta()").count(), 1);
        assert_eq!(content.matches("\"invoices\" =>").count(), 1);
        assert_eq!(content.matches("nav:invoices").count(), 1);
    }

    #[test]
    fn missing_anchor_is_reported() {
        let (_dir, path) = temp_file("main.rs", "fn main() {}\n");
        assert!(patch_file(&path, PatchTarget::Frontend, &spec()).is_err());
    }
}
