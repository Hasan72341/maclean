use super::{print_json, CliError, ParsedArgs};
use maclean_core::app_updates::{self, AppUpdate};
use serde::Serialize;

const HELP: &str = "\
maclean app-updates — check third-party app updates

Scans /Applications and ~/Applications for Sparkle feeds and App Store
receipts, plus Homebrew casks that are outdated. It only reports; it does
not install updates.

USAGE
  maclean app-updates [--json]";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppUpdatesPayload {
    updates: Vec<AppUpdate>,
}

pub fn run(args: &ParsedArgs) -> Result<i32, CliError> {
    if args.has("--help") {
        println!("{HELP}");
        return Ok(0);
    }
    let updates = app_updates::updates().map_err(|error| CliError::new(error, 1))?;
    if args.has("--json") {
        print_json(&AppUpdatesPayload { updates })?;
        return Ok(0);
    }
    if updates.is_empty() {
        println!("No third-party app updates found.");
        return Ok(0);
    }
    for update in &updates {
        println!(
            "{:<32} {:<10} {} → {}",
            update.name,
            update.source,
            update.current_version.as_deref().unwrap_or("—"),
            update.latest_version.as_deref().unwrap_or("newer")
        );
    }
    Ok(0)
}
