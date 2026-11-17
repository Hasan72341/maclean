import Foundation
import MacLeanCore

/// The cleanup rules, as the engine has them.
///
/// The rule book lives in the engine binary: it resolves the built-in rules
/// against the user's edits and custom rules, and it alone changes the book.
/// The app holds a copy to draw from, read when first needed and after every
/// change it asks for. Reading it takes the binary a few milliseconds.
enum EngineRules {
    struct Catalog: Sendable {
        var bookPath = ""
        /// Every rule with the user's edits applied, switched off or not.
        var rules: [JunkRule] = []
        /// The built-in rules as shipped, before any edit.
        var bundled: [JunkRule] = []
        var enabled: Set<String> = []
        var overrides: [String: RuleOverride] = [:]
        var custom: [CustomRule] = []
        /// Why the engine could not be asked, if it could not.
        var failure: String?
    }

    /// One folder a rule looks in, and what is there now.
    struct Root: Decodable, Sendable, Hashable {
        let path: String
        let exists: Bool
        let readable: Bool
        let entries: Int
    }

    private final class Store: @unchecked Sendable {
        private let lock = NSLock()
        private var catalog: Catalog?
        private var validated: (rule: CustomRule, result: Result<String, RustBackendError>)?

        func current(load: () -> Catalog) -> Catalog {
            lock.lock(); defer { lock.unlock() }
            if let catalog { return catalog }
            let loaded = load()
            // A failure is not kept: the next reader asks again.
            if loaded.failure == nil { catalog = loaded }
            return loaded
        }

        func set(_ value: Catalog?) {
            lock.lock(); catalog = value; validated = nil; lock.unlock()
        }

        func validation(of rule: CustomRule, check: () -> Result<String, RustBackendError>) -> Result<String, RustBackendError> {
            lock.lock(); defer { lock.unlock() }
            if let validated, validated.rule == rule { return validated.result }
            let result = check()
            validated = (rule, result)
            return result
        }
    }

    private static let store = Store()

    // MARK: Reading

    static var catalog: Catalog {
        store.current {
            do {
                return try decode(RustBackend.blocking(["rules", "--json", "--detail"]))
            } catch {
                return Catalog(failure: error.localizedDescription)
            }
        }
    }

    /// The rules a scan uses: every rule that is switched on.
    static var all: [JunkRule] {
        let catalog = catalog
        return catalog.rules.filter { catalog.enabled.contains($0.id) }
    }

    static var resolved: [JunkRule] { catalog.rules }
    static func rule(id: String) -> JunkRule? { catalog.rules.first { $0.id == id } }
    static func bundled(id: String) -> JunkRule? { catalog.bundled.first { $0.id == id } }
    static func isEnabled(_ id: String) -> Bool { catalog.enabled.contains(id) }
    static func isCustom(_ id: String) -> Bool { catalog.custom.contains { $0.id == id } }
    static var customRules: [CustomRule] { catalog.custom }
    static var overrides: [String: RuleOverride] { catalog.overrides }
    static var bookURL: URL { URL(fileURLWithPath: catalog.bookPath) }

    /// Reads the book again, for when it changed outside the app.
    static func reload() { store.set(nil) }

    /// Where the named rules look on this Mac, by rule id.
    static func roots(of ids: [String]) async throws -> [String: [Root]] {
        guard !ids.isEmpty else { return [:] }
        return try await RustBackend.json([String: [Root]].self, ["rules", "--rule-roots", ids.joined(separator: ",")])
    }

    // MARK: Changing

    static func setEnabled(_ on: Bool, for id: String) throws {
        try change(["rules", on ? "--rule-enable" : "--rule-disable", id])
    }

    /// Saves edits to a built-in rule; nil puts the rule back as it shipped.
    static func setOverride(_ edits: RuleOverride?, for id: String) throws {
        try change(["rules", "--rule-override", id], stdin: try edits.map { try RustBackend.makeEncoder().encode($0) } ?? Data())
    }

    static func upsert(_ rule: CustomRule) throws {
        try change(["rules", "--rule-upsert"], stdin: try RustBackend.makeEncoder().encode(rule))
    }

    static func deleteCustom(id: String) throws { try change(["rules", "--rule-delete", id]) }
    static func resetOverrides() throws { try change(["rules", "--rule-reset-edits"]) }
    static func resetAll() throws { try change(["rules", "--rule-reset-all"]) }
    static func importData(_ data: Data) throws { try change(["rules", "--rule-import"], stdin: data) }
    static func exportData() throws -> Data { try RustBackend.blocking(["rules", "--rule-export"]) }

    /// The folder a custom rule would clean, relative to the home folder, or
    /// why the engine will not take the rule. Asked once per draft: a view
    /// that reads it on every redraw starts no process for the same draft.
    static func validation(of rule: CustomRule) -> Result<String, RustBackendError> {
        store.validation(of: rule) {
            struct Answer: Decodable { let relativePath: String }
            do {
                let data = try RustBackend.blocking(["rules", "--rule-validate"], stdin: try RustBackend.makeEncoder().encode(rule))
                return .success(try JSONDecoder().decode(Answer.self, from: data).relativePath)
            } catch let error as RustBackendError {
                return .failure(error)
            } catch {
                return .failure(.decode(error.localizedDescription))
            }
        }
    }

    /// The engine answers a change with the book as it then is.
    private static func change(_ arguments: [String], stdin: Data? = nil) throws {
        store.set(try decode(RustBackend.blocking(arguments, stdin: stdin)))
    }

    // MARK: Wire

    private struct Wire: Decodable {
        struct Place: Decodable { let kind: String; let path: String? }
        struct Mode: Decodable { let kind: String; let olderThanDays: Int? }
        struct Rule: Decodable {
            let id: String
            let title: String
            let category: JunkCategory
            let location: Place
            let mode: Mode
            let excludes: [String]
            let risk: Risk
            let autoselect: Bool
            let requiresRoot: Bool
            let scanOnly: Bool
            let origin: RuleOrigin
            let enabled: Bool
        }

        let bookPath: String
        let rules: [Rule]
        let bundled: [Rule]
        let overrides: [String: RuleOverride]
        let custom: [CustomRule]
    }

    private static func rule(_ rule: Wire.Rule) throws -> JunkRule {
        let location: Location
        switch (rule.location.kind, rule.location.path) {
        case ("home", let path?): location = .home(path)
        case ("absolute", let path?): location = .absolute(path)
        case ("volumeTrashes", _): location = .volumeTrashes
        case ("containerCaches", _): location = .containerCaches
        case ("containerSubpath", let path?): location = .containerSubpath(path)
        default: throw RustBackendError.decode("rule \(rule.id) has an unknown location \(rule.location.kind)")
        }
        let mode: RuleMode
        switch rule.mode.kind {
        case "contents": mode = .contents
        case "whole": mode = .whole
        case "largeFiles": mode = .largeFiles(olderThanDays: rule.mode.olderThanDays)
        default: throw RustBackendError.decode("rule \(rule.id) has an unknown mode \(rule.mode.kind)")
        }
        return JunkRule(id: rule.id, title: rule.title, category: rule.category, location: location, mode: mode,
                        excludes: rule.excludes, risk: rule.risk, autoselect: rule.autoselect,
                        requiresRoot: rule.requiresRoot, scanOnly: rule.scanOnly, origin: rule.origin)
    }

    static func decode(_ data: Data) throws -> Catalog {
        let wire: Wire
        do {
            wire = try RustBackend.makeDecoder().decode(Wire.self, from: data)
        } catch {
            throw RustBackendError.decode(error.localizedDescription)
        }
        var catalog = Catalog(bookPath: wire.bookPath, overrides: wire.overrides, custom: wire.custom)
        catalog.rules = try wire.rules.map(rule)
        catalog.bundled = try wire.bundled.map(rule)
        catalog.enabled = Set(wire.rules.filter(\.enabled).map(\.id))
        return catalog
    }
}
