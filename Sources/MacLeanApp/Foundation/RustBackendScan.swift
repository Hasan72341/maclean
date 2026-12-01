import Foundation
import MacLeanCore

/// The junk scan, run by the engine binary. It reports each step as a line of
/// JSON while it works, which is what the scan console and its counters show.
extension RustBackend {
    /// A rule to scan with that is not in the rule book as it stands.
    enum RuleDraft: Sendable {
        /// The rule as the book has it, switched off or not.
        case saved(String)
        /// A built-in rule with edits that are not saved yet.
        case edited(String, RuleOverride)
        /// A custom rule being written.
        case custom(CustomRule)

        var id: String {
            switch self {
            case .saved(let id), .edited(let id, _): return id
            case .custom(let rule): return rule.id
            }
        }

        func encoded() throws -> Data {
            struct Body: Encodable {
                var custom: CustomRule?
                var id: String?
                var override: RuleOverride?
            }
            let body: Body
            switch self {
            case .saved(let id): body = Body(id: id)
            case .edited(let id, let edits): body = Body(id: id, override: edits)
            case .custom(let rule): body = Body(custom: rule)
            }
            return try RustBackend.makeEncoder().encode(body)
        }
    }

    /// One line of the scan's output.
    enum ScanLine: Sendable {
        case event(ScanEvent)
        /// The last line: everything found.
        case report([JunkItem])
    }

    static func scanArguments(categories: [JunkCategory]?, minBytes: Int64, largeBytes: Int64, draft: Bool) -> [String] {
        var arguments = ["scan", "--events", "--min-bytes", String(max(0, minBytes)), "--large-bytes", String(max(1, largeBytes))]
        if let categories, !categories.isEmpty {
            arguments += ["--category", categories.map(\.rawValue).joined(separator: ",")]
        }
        if draft { arguments.append("--rule-draft") }
        return arguments
    }

    static func scanLine(_ data: Data) -> ScanLine? {
        struct Wire: Decodable {
            let event: String
            let ruleID: String?
            let title: String?
            let category: JunkCategory?
            let roots: Int?
            let reason: String?
            let path: String?
            let entries: Int?
            let minimum: Int64?
            let item: JunkItem?
            let items: IntOrItems?
            let files: Int?
            let bytes: Int64?
            let examined: Int?
            let seconds: Double?
        }
        // `items` is a count on a rule's last line and the list on the report's.
        enum IntOrItems: Decodable {
            case count(Int)
            case list([JunkItem])

            init(from decoder: Decoder) throws {
                let value = try decoder.singleValueContainer()
                if let count = try? value.decode(Int.self) {
                    self = .count(count)
                } else {
                    // An item in a shape this app does not know is left out;
                    // the rest of the report stands.
                    self = .list(try value.decode([Readable].self).compactMap(\.item))
                }
            }
        }
        struct Readable: Decodable {
            let item: JunkItem?
            init(from decoder: Decoder) throws { item = try? JunkItem(from: decoder) }
        }
        guard let wire = try? makeDecoder().decode(Wire.self, from: data) else { return nil }
        let id = wire.ruleID ?? ""
        switch wire.event {
        case "ruleStarted":
            guard let category = wire.category else { return nil }
            return .event(.ruleStarted(ruleID: id, title: wire.title ?? id, category: category, roots: wire.roots ?? 0))
        case "ruleSkipped":
            return .event(.ruleSkipped(ruleID: id, title: wire.title ?? id, reason: wire.reason ?? ""))
        case "rootMissing":
            return .event(.rootMissing(ruleID: id, path: wire.path ?? ""))
        case "rootEntered":
            return .event(.rootEntered(ruleID: id, path: wire.path ?? "", entries: wire.entries ?? 0))
        case "measuring":
            return .event(.measuring(ruleID: id, path: wire.path ?? ""))
        case "entrySkipped":
            let reason: ScanEvent.SkipReason
            switch wire.reason {
            case "excluded": reason = .excluded
            case "claimed": reason = .claimed
            case "symbolicLink": reason = .symbolicLink
            case "empty": reason = .empty
            case "belowMinimum": reason = .belowMinimum(wire.minimum ?? 0)
            case "timeLimit": reason = .timeLimit
            case "unreadable": reason = .unreadable
            case "tooRecent": reason = .tooRecent
            default: return nil
            }
            return .event(.entrySkipped(ruleID: id, path: wire.path ?? "", reason: reason))
        case "itemFound":
            return wire.item.map { .event(.itemFound($0)) }
        case "ruleFinished":
            var count = 0
            if case .count(let value)? = wire.items { count = value }
            return .event(.ruleFinished(ruleID: id, title: wire.title ?? id, items: count, files: wire.files ?? 0,
                                        bytes: wire.bytes ?? 0, examined: wire.examined ?? 0, seconds: wire.seconds ?? 0))
        case "cancelled":
            return .event(.cancelled)
        case "report":
            if case .list(let items)? = wire.items { return .report(items) }
            return nil
        default:
            return nil
        }
    }

    private final class Found: @unchecked Sendable {
        private let lock = NSLock()
        private var items: [JunkItem] = []
        private var report: [JunkItem]?

        func add(_ item: JunkItem) { lock.lock(); items.append(item); lock.unlock() }
        func finish(_ all: [JunkItem]) { lock.lock(); report = all; lock.unlock() }
        var soFar: [JunkItem] { lock.lock(); defer { lock.unlock() }; return items }
        var whole: [JunkItem]? { lock.lock(); defer { lock.unlock() }; return report }
    }

    /// Scans for junk. `observer` hears each step as the engine takes it.
    ///
    /// Cancelling the task stops the engine; the scan then ends with what it
    /// had found, after a `.cancelled` event.
    static func scan(
        categories: [JunkCategory]? = nil,
        minBytes: Int64 = 0,
        largeBytes: Int64 = 500 * 1_048_576,
        draft: RuleDraft? = nil,
        observer: (@Sendable (ScanEvent) -> Void)? = nil,
        binary: URL? = nil
    ) async throws -> ScanReport {
        let found = Found()
        do {
            try await lines(
                scanArguments(categories: categories, minBytes: minBytes, largeBytes: largeBytes, draft: draft != nil),
                stdin: try draft?.encoded(),
                binary: binary
            ) { line in
                switch scanLine(line) {
                case .event(let event)?:
                    if case .itemFound(let item) = event { found.add(item) }
                    observer?(event)
                case .report(let items)?:
                    found.finish(items)
                case nil:
                    break
                }
            }
        } catch RustBackendError.cancelled {
            observer?(.cancelled)
            return ScanReport(items: found.soFar)
        }
        guard let items = found.whole else {
            throw RustBackendError.decode("the scan ended without its report")
        }
        return ScanReport(items: items)
    }
}
