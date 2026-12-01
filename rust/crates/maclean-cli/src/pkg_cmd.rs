//! `maclean pkg` — list, inspect and forget installer receipts.
use super::{human_bytes, print_json, CliError, ParsedArgs};
use maclean_core::pkg;
use serde::Serialize;

const HELP: &str = "\
maclean pkg — manage installer receipts (pkgutil)

USAGE
  maclean pkg [--list] [--json]
  maclean pkg --files <id> [--json]
  maclean pkg --forget <id> --apply --yes [--json]

  --forget only removes the receipt; files installed by the package stay.";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PkgListPayload {
    receipts: Vec<pkg::PkgReceipt>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PkgFilesPayload {
    id: String,
    files: Vec<String>,
    bytes: u64,
}

pub fn run(args: &ParsedArgs) -> Result<i32, CliError> {
    if args.has("--help") {
        println!("{HELP}");
        return Ok(0);
    }
    let json = args.has("--json");
    let apply = args.has("--apply");
    if apply && !args.has("--yes") {
        return Err(CliError::new("--apply requires --yes", 2));
    }

    if let Some(id) = args.last_value("--files") {
        let result = pkg::files(id).map_err(|error| CliError::new(error, 1))?;
        if json {
            print_json(&PkgFilesPayload {
                id: id.to_string(),
                files: result.files,
                bytes: result.bytes,
            })?;
            return Ok(0);
        }
        println!("{} · {}", crate::tui::amount(result.files.len(), "file"), human_bytes(result.bytes as i64));
        for file in &result.files {
            println!("  {file}");
        }
        return Ok(0);
    }

    if let Some(id) = args.last_value("--forget") {
        let action = pkg::forget(id, apply).map_err(|error| CliError::new(error, 1))?;
        if json {
            print_json(&action)?;
        } else if action.apply {
            println!("forgot {id}");
        } else {
            println!("Would run: {}", action.command);
        }
        return Ok(0);
    }

    let receipts = pkg::list().map_err(|error| CliError::new(error, 1))?;
    if json {
        print_json(&PkgListPayload { receipts })?;
        return Ok(0);
    }
    println!("{}", crate::tui::amount(receipts.len(), "package receipt"));
    for receipt in &receipts {
        println!(
            "  {:<60} {}",
            receipt.id,
            receipt.version.as_deref().unwrap_or("—")
        );
    }
    Ok(0)
}
