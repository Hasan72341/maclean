//! Homebrew manager commands. Everything here is JSON in and JSON out; the
//! app never runs brew itself, and every mutation has a dry-run.

use super::{print_json, CliError, ParsedArgs};
use maclean_core::brew::{
    Brew, BrewAction, BrewInfo, BrewList, BrewPackage, BrewSearch, BrewServices, BrewTaps,
};

const HELP: &str = "\
maclean brew — manage Homebrew packages

USAGE
  maclean brew [--installed] [--json]          installed formulae and casks
  maclean brew --outdated [--json]             packages with a newer version
  maclean brew --search <query> [--json]       search formulae and casks
  maclean brew --info <name> [--json]          one package's details
  maclean brew --services [--json]             brew services and their state
  maclean brew --taps [--json]                 installed taps
  maclean brew --install <name> [--cask] --apply --yes [--json]
  maclean brew --uninstall <name> [--cask] [--zap] --apply --yes [--json]
  maclean brew --upgrade <name> [--cask] --apply --yes [--json]
  maclean brew --upgrade-all --apply --yes [--json]
  maclean brew --service-start <name> | --service-stop <name> --apply --yes [--json]
  maclean brew --tap-add <name> | --tap-remove <name> --apply --yes [--json]
  maclean brew --cleanup | --update --apply --yes [--json]
  maclean brew --doctor [--json]

Without --apply --yes, a mutation prints the brew command it would run.
";

pub fn run(args: &ParsedArgs) -> Result<i32, CliError> {
    if args.has("--help") {
        println!("{}", HELP);
        return Ok(0);
    }
    let apply = args.has("--apply");
    if apply && !args.has("--yes") {
        return Err(CliError::new("--apply requires --yes", 2));
    }
    let json = args.has("--json");
    let brew = Brew::locate().ok_or_else(|| {
        CliError::new(
            "Homebrew is not installed. Install it from https://brew.sh and run again.",
            1,
        )
    })?;

    if let Some(name) = args.last_value("--install") {
        return action(brew.install(name, args.has("--cask"), apply), json);
    }
    if let Some(name) = args.last_value("--uninstall") {
        return action(
            brew.uninstall(name, args.has("--cask"), args.has("--zap"), apply),
            json,
        );
    }
    if let Some(name) = args.last_value("--upgrade") {
        return action(brew.upgrade(name, args.has("--cask"), apply), json);
    }
    if args.has("--upgrade-all") {
        return action(brew.upgrade_all(apply), json);
    }
    if let Some(name) = args.last_value("--service-start") {
        return action(brew.start_service(name, apply), json);
    }
    if let Some(name) = args.last_value("--service-stop") {
        return action(brew.stop_service(name, apply), json);
    }
    if let Some(name) = args.last_value("--tap-add") {
        return action(brew.add_tap(name, apply), json);
    }
    if let Some(name) = args.last_value("--tap-remove") {
        return action(brew.remove_tap(name, apply), json);
    }
    if args.has("--cleanup") {
        return action(brew.cleanup(apply), json);
    }
    if args.has("--update") {
        return action(brew.update(apply), json);
    }
    if args.has("--doctor") {
        return action(brew.doctor(), json);
    }

    if args.has("--outdated") {
        let list = brew
            .outdated()
            .map_err(|error| CliError::new(error, 1))?;
        return show_list(list, json);
    }
    if let Some(query) = args.last_value("--search") {
        let result = brew
            .search(query)
            .map_err(|error| CliError::new(error, 1))?;
        return show_search(result, json);
    }
    if args.has("--services") {
        let services = brew
            .services()
            .map_err(|error| CliError::new(error, 1))?;
        return show_services(BrewServices { services }, json);
    }
    if args.has("--taps") {
        let taps = brew.taps().map_err(|error| CliError::new(error, 1))?;
        return show_taps(BrewTaps { taps }, json);
    }
    if let Some(name) = args.last_value("--info") {
        let info = brew.info(name).map_err(|error| CliError::new(error, 1))?;
        return show_info(info, json);
    }

    let list = brew
        .installed()
        .map_err(|error| CliError::new(error, 1))?;
    show_list(list, json)
}

fn action(result: Result<BrewAction, String>, json: bool) -> Result<i32, CliError> {
    let action = result.map_err(|error| CliError::new(error, 1))?;
    if json {
        print_json(&action)?;
    } else if action.apply {
        let output = action.output.trim_end();
        if !output.is_empty() {
            println!("{}", output);
        }
    } else {
        println!("Would run: {}", action.command);
    }
    Ok(0)
}

fn show_list(list: BrewList, json: bool) -> Result<i32, CliError> {
    if json {
        print_json(&list)?;
        return Ok(0);
    }
    println!("{}  ·  {}", list.brew_version, list.prefix);
    print_packages("Formulae", &list.formulae);
    print_packages("Casks", &list.casks);
    Ok(0)
}

fn print_packages(title: &str, packages: &[BrewPackage]) {
    println!("\n{} ({})", title, packages.len());
    if packages.is_empty() {
        println!("  —");
        return;
    }
    for package in packages {
        let version = package.version.as_deref().unwrap_or("—");
        if package.outdated {
            println!(
                "  {:<30} {:<18} → {}",
                package.name,
                version,
                package.latest_version.as_deref().unwrap_or("newer")
            );
        } else {
            println!("  {:<30} {}", package.name, version);
        }
    }
}

fn show_search(result: BrewSearch, json: bool) -> Result<i32, CliError> {
    if json {
        print_json(&result)?;
        return Ok(0);
    }
    print_packages("Formulae", &result.formulae);
    print_packages("Casks", &result.casks);
    Ok(0)
}

fn show_services(services: BrewServices, json: bool) -> Result<i32, CliError> {
    if json {
        print_json(&services)?;
        return Ok(0);
    }
    println!("Services ({})", services.services.len());
    for service in &services.services {
        println!(
            "  {:<30} {:<12} {}",
            service.name,
            service.status,
            service.user.as_deref().unwrap_or("")
        );
    }
    Ok(0)
}

fn show_taps(taps: BrewTaps, json: bool) -> Result<i32, CliError> {
    if json {
        print_json(&taps)?;
        return Ok(0);
    }
    println!("Taps ({})", taps.taps.len());
    for tap in &taps.taps {
        println!("  {}", tap.name);
    }
    Ok(0)
}

fn show_info(info: BrewInfo, json: bool) -> Result<i32, CliError> {
    if json {
        print_json(&info)?;
        return Ok(0);
    }
    let package = &info.package;
    println!("{} ({})", package.name, package.kind);
    if let Some(description) = &package.description {
        println!("{}", description);
    }
    if let Some(version) = &package.version {
        println!("Installed: {}", version);
    }
    if let Some(latest) = &package.latest_version {
        println!("Latest: {}", latest);
    }
    if let Some(tap) = &package.tap {
        println!("Tap: {}", tap);
    }
    if let Some(homepage) = &info.homepage {
        println!("Homepage: {}", homepage);
    }
    if let Some(license) = &info.license {
        println!("License: {}", license);
    }
    if !info.dependencies.is_empty() {
        println!("Depends on: {}", info.dependencies.join(", "));
    }
    if !info.required_by.is_empty() {
        println!("Required by: {}", info.required_by.join(", "));
    }
    if !info.artifacts.is_empty() {
        println!("Artifacts: {}", info.artifacts.join(", "));
    }
    if let Some(caveats) = &info.caveats {
        let caveats = caveats.trim();
        if !caveats.is_empty() {
            println!("\n{}", caveats);
        }
    }
    Ok(0)
}
