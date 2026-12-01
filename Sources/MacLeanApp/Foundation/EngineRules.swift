import Foundation
import MacLeanCore

/// The cleanup rules, as the engine has them.
///
/// The rule book lives in the engine binary: it resolves the built-in rules
/// against the user's edits and custom rules, and it alone changes the book.
/// The app holds a copy to draw from, read when first needed and after every
/// change it asks for. Reading it takes the binary a few milliseconds.
///
/// Screens draw a cached snapshot while one background request reads the book.
/// Failed reads are retried on demand with increasing delays.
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
        /// Rules the engine has that this app cannot show, and why. The
        /// engine still scans with them.
        var unread: [String] = []
        /// Why the engine could not be asked, if it could not.
        var failure: String?
        /// Where each rule is in `rules`, by id.
        fileprivate var positions: [String: Int] = [:]

        func rule(id: String) -> JunkRule? { positions[id].map { rules[$0] } }
    }

    /// Posted on the main thread when a background read completes.
    static let didLoad = Notification.Name("EngineRules.didLoad")

    /// One folder a rule looks in, and what is there now.
    struct Root: Decodable, Sendable, Hashable {
        let path: String
        let exists: Bool
        let readable: Bool
        let entries: Int
    }

    private final class Store: @unchecked Sendable {
        private let lock = NSLock()
        private var cached = Catalog()
        private var loaded = false
        private var failures = 0
        private var retryAfter = Date.distantPast
        private var pending: (id: UUID, task: Task<Void, Never>)?

        func snapshot() -> (Catalog, Task<Void, Never>?) {
            lock.withLock {
                if pending == nil, !loaded, Date() >= retryAfter {
                    let id = UUID()
                    let task = Task.detached(priority: .utility) { [self] in
                        let result: Catalog
                        do {
                            let data = try await RustBackend.data(["rules", "--json", "--detail"], timeout: 5)
                            result = try EngineRules.decode(data)
                        } catch {
                            result = Catalog(failure: error.localizedDescription)
                        }
                        if finish(result, id: id) {
                            await MainActor.run { NotificationCenter.default.post(name: EngineRules.didLoad, object: nil) }
                        }
                    }
                    pending = (id, task)
                }
                return (cached, pending?.task)
            }
        }

        private func finish(_ result: Catalog, id: UUID) -> Bool {
            lock.withLock {
                guard pending?.id == id else { return false }
                pending = nil
                cached = result
                loaded = result.failure == nil
                if !loaded {
                    failures = min(failures + 1, 6)
                    retryAfter = Date().addingTimeInterval(min(60, pow(2, Double(failures))))
                }
                return true
            }
        }

        func set(_ value: Catalog?) {
            let task = lock.withLock {
                let task = pending?.task
                pending = nil
                cached = value ?? Catalog()
                loaded = value != nil
                failures = 0
                retryAfter = .distantPast
                return task
            }
            task?.cancel()
        }
    }

    private static let store = Store()

    // MARK: Reading

    /// A UI read starts a refresh if needed and immediately returns the snapshot.
    static var catalog: Catalog { store.snapshot().0 }

    /// For operations that need the rules before continuing.
    @discardableResult
    static func load() async -> Catalog {
        while true {
            let (snapshot, task) = store.snapshot()
            guard let task else { return snapshot }
            await task.value
        }
    }

    static func warm() { _ = catalog }

    /// Why the book could not be read, when it could not.
    static var failure: String? { catalog.failure }

    /// The rules a scan uses: every rule that is switched on.
    static var all: [JunkRule] {
        let catalog = catalog
        return catalog.rules.filter { catalog.enabled.contains($0.id) }
    }

    static var resolved: [JunkRule] { catalog.rules }
    static func rule(id: String) -> JunkRule? { catalog.rule(id: id) }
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

    /// The folder a custom rule would clean, or why the engine refuses it.
    static func validation(of rule: CustomRule) async -> Result<String, RustBackendError> {
        struct Answer: Decodable { let relativePath: String }
        do {
            let data = try RustBackend.makeEncoder().encode(rule)
            let answer = try await RustBackend.json(Answer.self, ["rules", "--rule-validate"], stdin: data, timeout: 5)
            return .success(answer.relativePath)
        } catch let error as RustBackendError {
            return .failure(error)
        } catch {
            return .failure(.decode(error.localizedDescription))
        }
    }

    /// The engine answers a change with the book as it then is.
    private static func change(_ arguments: [String], stdin: Data? = nil) throws {
        store.set(try decode(RustBackend.blocking(arguments, stdin: stdin)))
    }

    // MARK: Wire

    private struct Wire: Decodable {
        struct Place: Decodable { let kind: String; let path: String?; let paths: [String]? }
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

        /// A rule, or the reason it could not be read: one rule in a shape
        /// this app does not know must not cost the whole book.
        enum Entry: Decodable {
            case rule(Rule)
            case unread(String)

            init(from decoder: Decoder) throws {
                do {
                    self = .rule(try Rule(from: decoder))
                } catch {
                    struct Name: Decodable { let id: String? }
                    let id = (try? Name(from: decoder))?.id ?? "a rule"
                    self = .unread("\(id): \(RustBackendError.describe(error))")
                }
            }
        }

        let bookPath: String
        let rules: [Entry]
        let bundled: [Entry]
        let overrides: [String: RuleOverride]
        let custom: [CustomRule]
    }

    private static func rule(_ rule: Wire.Rule) throws -> JunkRule {
        let location: Location
        switch (rule.location.kind, rule.location.path) {
        case ("home", let path?): location = .home(path)
        case ("homeEach", _) where rule.location.paths != nil: location = .homeEach(rule.location.paths ?? [])
        case ("absolute", let path?): location = .absolute(path)
        case ("volumeTrashes", _): location = .volumeTrashes
        case ("containerCaches", _): location = .containerCaches
        case ("containerSubpath", let path?): location = .containerSubpath(path)
        case ("tool", let id?): location = .tool(id)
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
        for entry in wire.rules {
            switch entry {
            case .unread(let why): catalog.unread.append(why)
            case .rule(let wired):
                do {
                    let read = try rule(wired)
                    catalog.positions[read.id] = catalog.rules.count
                    catalog.rules.append(read)
                    if wired.enabled { catalog.enabled.insert(read.id) }
                } catch {
                    catalog.unread.append(error.localizedDescription)
                }
            }
        }
        for case .rule(let wired) in wire.bundled {
            if let read = try? rule(wired) { catalog.bundled.append(read) }
        }
        return catalog
    }
}
