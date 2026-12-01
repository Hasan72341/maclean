import AppKit
import Foundation

enum HomebrewIssueAction: Equatable {
    case updateHomebrew
    case openHomebrewSite
    case openMaintenance
    case retry
    case none
}

struct HomebrewIssue: Equatable {
    let message: String
    let solution: String
    let details: String
    let action: HomebrewIssueAction

    /// Classifies a thrown error. The engine's own failures (missing binary,
    /// output it can't read, timeouts) are told apart first so they get advice
    /// about MacLean rather than Homebrew; what the engine reports from the
    /// command it ran goes through the text rules below.
    static func from(_ error: Error, context: String? = nil, brew: Bool = true) -> HomebrewIssue {
        let raw = error.localizedDescription
        if let engine = error as? RustBackendError, let issue = engineIssue(engine, raw: raw, context: context) {
            return issue
        }
        return from(raw, context: context, brew: brew)
    }

    private static func engineIssue(_ error: RustBackendError, raw: String, context: String?) -> HomebrewIssue? {
        let advice: (String, String, HomebrewIssueAction)
        switch error {
        case .binaryNotFound: advice = engineMissing
        case .launch: advice = engineLaunch
        case .decode: advice = engineOutput
        case .timedOut: advice = engineTimeout
        case .cancelled: advice = ("The command was cancelled.", "Retry when you are ready.", .retry)
        case .failed: return nil
        }
        let prefix = context.map { "\($0): " } ?? ""
        return HomebrewIssue(message: prefix + advice.0, solution: advice.1, details: raw, action: advice.2)
    }

    private static let engineMissing = ("MacLean's engine is missing from the app.", "Reinstall MacLean to restore its engine.", HomebrewIssueAction.none)
    private static let engineLaunch = ("MacLean's engine could not start.", "Retry. If it keeps failing, relaunch or reinstall MacLean.", HomebrewIssueAction.retry)
    private static let engineOutput = ("MacLean could not read its engine's answer.", "Retry. If it keeps happening, reinstall MacLean so the app and its engine match.", HomebrewIssueAction.retry)
    private static let engineTimeout = ("MacLean's engine took too long to answer.", "Retry. A busy disk or network can slow it down.", HomebrewIssueAction.retry)

    /// Turns a raw engine/Homebrew failure into a short message, an actionable
    /// fix and the original output for the technical-details disclosure.
    /// `brew` false keeps Homebrew advice (brew update, brew doctor) out of
    /// screens that never ran Homebrew.
    static func from(_ raw: String, context: String? = nil, brew: Bool = true) -> HomebrewIssue {
        func plain(_ value: String) -> String {
            value.replacingOccurrences(of: "\u{1B}\\[[0-9;]*[A-Za-z]", with: "", options: .regularExpression)
        }
        var text = raw
        if let data = raw.data(using: .utf8),
           let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let message = object["error"] as? String {
            text = message
        }
        text = plain(text)
        let raw = plain(raw.replacingOccurrences(of: "\\u001b", with: "\u{1B}"))

        let firstLine = text.split(separator: "\n", maxSplits: 1).first.map(String.init) ?? text
        let cleaned = firstLine
            .replacingOccurrences(of: "Error: ", with: "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let haystack = (cleaned + "\n" + raw).lowercased()
        let prefix = context.map { "\($0): " } ?? ""

        func make(_ summary: String, _ solution: String, _ action: HomebrewIssueAction) -> HomebrewIssue {
            HomebrewIssue(message: prefix + summary, solution: solution, details: raw, action: action)
        }

        // The engine's own failures, as `RustBackendError` words them, when
        // only the text survived.
        for (needle, advice) in [
            ("maclean backend binary could not be found", engineMissing),
            ("could not start the maclean backend", engineLaunch),
            ("could not read the maclean backend output", engineOutput),
            ("maclean backend did not finish within", engineTimeout),
        ] where haystack.contains(needle) {
            return make(advice.0, advice.1, advice.2)
        }

        if brew, haystack.contains("homebrew is not installed")
            || haystack.contains("brew was not found")
            || haystack.contains("could not find brew")
            || haystack.contains("command not found: brew") {
            return make(
                "Homebrew is not installed or MacLean cannot find it.",
                "Install Homebrew from brew.sh, then refresh this screen.",
                .openHomebrewSite
            )
        }

        if brew, haystack.contains("stop_timeout")
            || haystack.contains("undefined method")
            || haystack.contains("formula loader")
            || haystack.contains("tier 1 configuration")
            || haystack.contains("this error was expected") {
            return make(
                "Homebrew's own formula loader is failing.",
                "Run `brew update` to repair Homebrew. If it still fails, reinstall Homebrew.",
                .updateHomebrew
            )
        }

        if haystack.contains("xcode") && haystack.contains("license") {
            return make(
                "Homebrew needs the Xcode license accepted.",
                "Open Xcode once and accept its license, or run `sudo xcodebuild -license accept`.",
                .retry
            )
        }

        if haystack.contains("no space left on device") {
            return make(
                "The disk is full.",
                "Free some space, then retry.",
                .openMaintenance
            )
        }

        if haystack.contains("read-only file system") || haystack.contains("read only file system") {
            return make(
                "The target volume is read-only.",
                "Check the volume's permissions or mount state, then retry.",
                .retry
            )
        }

        if haystack.contains("permission denied")
            || haystack.contains("operation not permitted")
            || haystack.contains("eperm") {
            return make(
                "macOS denied the operation.",
                "Check the folder permissions, or run the same command in Terminal.",
                .retry
            )
        }

        if haystack.contains("timed out") || haystack.contains("timeout") {
            return make(
                "The command took too long to respond.",
                "Retry. If it keeps timing out, run the command in Terminal.",
                .retry
            )
        }

        if brew, haystack.contains("no available formula")
            || haystack.contains("no cask with this name")
            || haystack.contains("no such keg")
            || (haystack.contains("not found")
                && (haystack.contains("formula") || haystack.contains("keg") || haystack.contains("cask"))) {
            return make(
                "The package is no longer available.",
                "Refresh the package list; it may have been uninstalled or renamed.",
                .retry
            )
        }

        if haystack.contains("network")
            || haystack.contains("offline")
            || haystack.contains("could not connect")
            || haystack.contains("internet")
            || haystack.contains("nsurlerror") {
            return make(
                "The network request failed.",
                "Check your internet connection and retry.",
                .retry
            )
        }

        if haystack.contains("could not find the maclean engine")
            || haystack.contains("engine failed")
            || haystack.contains("maclean binary") {
            return make(
                "MacLean's engine could not run.",
                "Relaunch MacLean. If it persists, reinstall MacLean.",
                .none
            )
        }

        if haystack.contains("invalid json")
            || haystack.contains("could not read")
            || haystack.contains("unexpected") {
            return brew
                ? make("Homebrew returned unexpected output.", "Run `brew update` and retry.", .updateHomebrew)
                : make("The command returned unexpected output.", "Retry. If it keeps happening, reinstall MacLean.", .retry)
        }

        if haystack.contains("cancelled") || haystack.contains("canceled") {
            return make(
                "The command was cancelled.",
                "Retry when you are ready.",
                .retry
            )
        }

        let summary = cleaned.isEmpty ? "The command failed." : cleaned
        guard brew else { return make(summary, "Retry. If it keeps failing, see Technical details.", .retry) }
        return make(
            summary,
            "Retry. If it keeps failing, open Maintenance and run `brew doctor`.",
            .openMaintenance
        )
    }
}

@MainActor
enum HomebrewIssueActionRunner {
    static func title(_ issue: HomebrewIssue?) -> String? {
        switch issue?.action {
        case .updateHomebrew: return "Run brew update"
        case .openHomebrewSite: return "Open brew.sh"
        case .openMaintenance: return "Open Maintenance"
        case .retry, .none, .some(.none): return nil
        }
    }

    static func run(_ issue: HomebrewIssue?, store: HomebrewStore, nav: Navigator?) {
        switch issue?.action {
        case .updateHomebrew:
            Task { await store.updateBrew() }
        case .openHomebrewSite:
            if let url = URL(string: "https://brew.sh") {
                NSWorkspace.shared.open(url)
            }
        case .openMaintenance:
            nav?.push(.homebrew(.maintenance))
        case .retry, .none, .some(.none):
            break
        }
    }
}
