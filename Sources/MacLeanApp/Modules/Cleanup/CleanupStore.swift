import Darwin
import Foundation
import MacLeanCore
import SwiftUI

// MARK: - Settings

struct CleanupSettings: Codable, Equatable, Sendable {
    var minSizeMB: Int = 0
    var largeThresholdMB: Int = 500
    var enabled: [String] = JunkCategory.allCases.map(\.rawValue)
    var includeCaution: Bool = true
    // Saved settings from before may still hold `permanent`; it is ignored.
    // How items are removed is Settings → General (RemovalPreference).

    static let key = "cleanup.settings.v1"

    static func load() -> CleanupSettings {
        guard let data = UserDefaults.standard.data(forKey: key),
              let value = try? JSONDecoder().decode(CleanupSettings.self, from: data) else {
            return CleanupSettings()
        }
        return value
    }

    func save() {
        if let data = try? JSONEncoder().encode(self) {
            UserDefaults.standard.set(data, forKey: CleanupSettings.key)
        }
    }

    var enabledCategories: [JunkCategory] {
        JunkCategory.allCases.filter { enabled.contains($0.rawValue) }
    }
}

// MARK: - Models

enum CleanupPhase: Equatable, Sendable {
    case pending, scanning, done
}

struct CleanupCategoryProgress: Identifiable, Equatable, Sendable {
    let category: JunkCategory
    var phase: CleanupPhase = .pending
    var items = 0
    var files = 0
    var bytes: Int64 = 0
    var seconds: Double = 0
    var id: String { category.rawValue }
}

struct CleanupTally: Identifiable, Sendable {
    let category: JunkCategory
    var count: Int
    var bytes: Int64
    var id: String { category.rawValue }
}

struct CleanupRun: Sendable {
    let date: Date
    let title: String
    let permanent: Bool
    let requested: Int
    let removed: [JunkItem]
    let bytes: Int64
    let tallies: [CleanupTally]
    let failures: [(path: String, reason: String)]
}

struct CleanupScanRecord: Codable, Identifiable, Sendable {
    var id = UUID()
    var date: Date
    var duration: Double
    var items: Int
    var files: Int
    var bytes: Int64
    var recommendedBytes: Int64
    // Missing in scans from older versions and in stopped ones, which can then
    // not be compared with others.
    var scope: ScanScope?
    var sizes: [String: RuleSize]?
    /// What was still there after the last cleanup that followed this scan.
    var left: [String: RuleSize]?
    /// When that cleanup was.
    var cleaned: Date?

    /// What it held in the end.
    var found: Int64 { left.map { $0.values.reduce(0) { $0 + $1.bytes } } ?? bytes }
}

struct CleanupChild: Identifiable, Sendable {
    let path: String
    let bytes: Int64
    let files: Int
    let isDirectory: Bool
    let modified: Date?
    let device: UInt64?
    let inode: UInt64?
    var id: String { path }
    var name: String { (path as NSString).lastPathComponent }
}

struct CleanupRootEstimate: Identifiable, Sendable {
    let ruleID: String
    let title: String
    let root: String
    let readable: Bool
    let entries: Int
    let files: Int
    let bytes: Int64
    var id: String { ruleID + root }
}

enum CleanupSort: String, CaseIterable, Identifiable {
    case size = "Size"
    case name = "Name"
    case date = "Date"
    var id: String { rawValue }

    func apply(_ items: [JunkItem]) -> [JunkItem] {
        switch self {
        case .size: return items.sorted { $0.bytes > $1.bytes }
        case .name: return items.sorted { CleanupText.name($0.path).localizedStandardCompare(CleanupText.name($1.path)) == .orderedAscending }
        case .date: return items.sorted { ($0.modified ?? .distantPast) < ($1.modified ?? .distantPast) }
        }
    }
}

// MARK: - Store

@MainActor
final class CleanupStore: ObservableObject {
    static let shared = CleanupStore()

    @Published var settings: CleanupSettings {
        didSet { settings.save() }
    }

    @Published private(set) var items: [JunkItem] = []
    @Published private(set) var scanState: LoadState = .idle
    @Published private(set) var progress: [CleanupCategoryProgress] = []
    @Published private(set) var currentCategory: JunkCategory?
    @Published private(set) var scanStarted: Date?
    @Published private(set) var scanFinished: Date?
    @Published private(set) var foundHistory: [Double] = []
    @Published private(set) var diskReadHistory: [Double] = []
    @Published private(set) var itemsHistory: [Double] = []
    @Published var selection: Set<String> = []

    @Published private(set) var cleaning = false
    @Published private(set) var lastClean: CleanupRun?

    @Published private(set) var trashItems: [JunkItem] = []
    @Published private(set) var trashState: LoadState = .idle

    @Published private(set) var children: [String: [CleanupChild]] = [:]
    @Published private(set) var childState: [String: LoadState] = [:]

    @Published private(set) var rootEstimates: [CleanupRootEstimate] = []
    @Published private(set) var rootState: LoadState = .idle
    @Published private(set) var adminOutput: String?
    @Published private(set) var adminStatus: Int32?
    @Published private(set) var adminRunning = false

    @Published private(set) var scanLog: [CleanupScanRecord] = []

    let trace = ScanTrace.shared
    private var buffer = ScanEventBuffer()
    private var scanTask: Task<Void, Never>?
    private var samplerTask: Task<Void, Never>?
    private static let scanLogKey = "cleanup.scanlog.v1"

    init() {
        settings = CleanupSettings.load()
        if let data = UserDefaults.standard.data(forKey: Self.scanLogKey) {
            let decoder = JSONDecoder()
            decoder.dateDecodingStrategy = .iso8601
            scanLog = (try? decoder.decode([CleanupScanRecord].self, from: data)) ?? []
        }
    }

    // MARK: Derived

    var hasResults: Bool { scanState.loadedAt != nil || !items.isEmpty }

    /// Items honouring the "include caution" option.
    var visibleItems: [JunkItem] {
        settings.includeCaution ? items : items.filter { $0.risk == .safe }
    }

    var totalBytes: Int64 { visibleItems.reduce(0) { $0 + $1.bytes } }
    var totalFiles: Int { visibleItems.reduce(0) { $0 + $1.files } }

    var recommended: [JunkItem] {
        visibleItems.filter { isRecommended($0) }
    }

    var recommendedBytes: Int64 { recommended.reduce(0) { $0 + $1.bytes } }

    var selectedItems: [JunkItem] {
        visibleItems.filter { selection.contains($0.path) }
    }

    var selectedBytes: Int64 { selectedItems.reduce(0) { $0 + $1.bytes } }

    var cautionItems: [JunkItem] { items.filter { $0.risk == .caution } }

    func isRecommended(_ item: JunkItem) -> Bool {
        guard item.autoselect, !item.requiresRoot else { return false }
        if let rule = EngineRules.rule(id: item.ruleID) {
            if rule.scanOnly || !rule.autoselect { return false }
        }
        return true
    }

    func items(in category: JunkCategory) -> [JunkItem] {
        visibleItems.filter { $0.category == category }
    }

    func items(rule id: String) -> [JunkItem] {
        items.filter { $0.ruleID == id }
    }

    func bytes(_ list: [JunkItem]) -> Int64 { list.reduce(0) { $0 + $1.bytes } }
    func files(_ list: [JunkItem]) -> Int { list.reduce(0) { $0 + $1.files } }

    func tallies(_ list: [JunkItem]) -> [CleanupTally] {
        var map: [JunkCategory: CleanupTally] = [:]
        for item in list {
            map[item.category, default: CleanupTally(category: item.category, count: 0, bytes: 0)].count += 1
            map[item.category]?.bytes += item.bytes
        }
        return map.values.sorted { $0.category.order < $1.category.order }
    }

    struct RuleTally: Identifiable {
        let id: String
        let title: String
        let count: Int
        let bytes: Int64
    }

    func ruleTallies(_ list: [JunkItem]) -> [RuleTally] {
        Dictionary(grouping: list, by: \.ruleID).map { id, group in
            RuleTally(id: id, title: group.first?.ruleTitle ?? id, count: group.count, bytes: group.reduce(0) { $0 + $1.bytes })
        }
        .sorted { $0.bytes > $1.bytes }
    }

    // MARK: Selection

    func binding(_ path: String) -> Binding<Bool> {
        Binding(
            get: { CleanupStore.shared.selection.contains(path) },
            set: { on in
                if on { CleanupStore.shared.selection.insert(path) } else { CleanupStore.shared.selection.remove(path) }
            }
        )
    }

    func select(_ list: [JunkItem]) { selection.formUnion(list.map(\.path)) }
    func deselect(_ list: [JunkItem]) { selection.subtract(list.map(\.path)) }
    func selectRecommended() { selection = Set(recommended.map(\.path)) }

    var confirmMessage: String {
        RemovalPreference.permanent
            ? "Items are deleted permanently and cannot be recovered."
            : "Items move to the Trash. Items already in a Trash are deleted permanently."
    }

    // MARK: Scanning

    func scan() {
        guard !scanState.isLoading else { return }
        let categories = settings.enabledCategories
        guard !categories.isEmpty else {
            scanState = .failed("No categories enabled in Scan Options")
            return
        }
        progress = categories.map { CleanupCategoryProgress(category: $0) }
        items = []
        selection = []
        children = [:]
        childState = [:]
        scanStarted = Date()
        scanFinished = nil
        foundHistory = []
        diskReadHistory = []
        itemsHistory = []
        scanState = .loading("Preparing scan")
        scanFailure = nil
        startSampler()
        let minBytes = Int64(max(0, settings.minSizeMB)) * 1_048_576
        let threshold = Int64(max(1, settings.largeThresholdMB)) * 1_048_576
        buffer = ScanEventBuffer()
        scanTask = Task {
            await EngineRules.load()
            let set = Set(categories)
            trace.begin(rulesTotal: EngineRules.all.filter { set.contains($0.category) }.count, categories: categories, minBytes: minBytes, threshold: threshold)
            await runScan(categories, minBytes: minBytes, threshold: threshold)
        }
    }

    func stopScan() {
        buffer.cancel()
        scanTask?.cancel()
        trace.note("Stop requested", level: .warn)
    }

    private var stopped: Bool { Task.isCancelled || buffer.isCancelled }

    /// Scans one category in the engine binary, whose steps reach the scan
    /// console through `buffer` as they happen. A scan that could not run is
    /// reported in the console and counts as having found nothing.
    private func scanCategory(_ category: JunkCategory, minBytes: Int64, threshold: Int64) async -> ScanReport {
        let observer = buffer.observer
        var report = ScanReport(items: [])
        do {
            report = try await RustBackend.scan(categories: [category], minBytes: minBytes, largeBytes: threshold, observer: observer)
        } catch {
            scanFailure = error.localizedDescription
            trace.note("\(category.title) could not be scanned: \(error.localizedDescription)", level: .warn)
        }
        trace.ingest(buffer.drain())
        return report
    }

    /// Why the engine could not scan, when it could not.
    private var scanFailure: String?

    private func runScan(_ categories: [JunkCategory], minBytes: Int64, threshold: Int64) async {
        for (index, category) in categories.enumerated() {
            if stopped { break }
            currentCategory = category
            progress[index].phase = .scanning
            scanState = .loading("Scanning \(category.title.lowercased()) (\(index + 1)/\(categories.count))")
            trace.note("── Category \(index + 1)/\(categories.count): \(category.title) · \(EngineRules.all.filter { $0.category == category }.count) rules", level: .info)
            let started = Date()
            let report = await scanCategory(category, minBytes: minBytes, threshold: threshold)
            let fresh = merge(report.items)
            let overlap = report.items.count - fresh.count
            trace.note(String(format: "── %@ done in %.2fs · %@ new items · %@", category.title, Date().timeIntervalSince(started), Format.count(fresh.count), Format.bytes(fresh.reduce(0) { $0 + $1.bytes })) + (overlap > 0 ? " · \(overlap) already reported by earlier categories" : ""))
            progress[index].phase = .done
            progress[index].items = fresh.count
            progress[index].files = fresh.reduce(0) { $0 + $1.files }
            progress[index].bytes = fresh.reduce(0) { $0 + $1.bytes }
            progress[index].seconds = Date().timeIntervalSince(started)
        }
        currentCategory = nil
        stopSampler()
        sample()
        let finished = Date()
        scanFinished = finished
        selection = Set(recommended.map(\.path))
        let wasStopped = stopped
        trace.ingest(buffer.drain())
        trace.note("Pre-selected \(Format.count(selection.count)) recommended items (safe, auto-select, no admin)")
        trace.finish(cancelled: wasStopped, items: items.count, bytes: bytes(items), recommended: recommendedBytes)
        if wasStopped {
            scanState = .loaded(finished)
            ToastCenter.shared.show("Scan stopped · \(Format.bytes(totalBytes)) found so far")
        } else if let scanFailure, items.isEmpty {
            // Nothing was scanned at all: say why instead of "nothing found".
            scanState = .failed(scanFailure)
            return
        } else {
            scanState = .loaded(finished)
        }
        let record = CleanupScanRecord(
            date: finished,
            duration: finished.timeIntervalSince(scanStarted ?? finished),
            items: items.count,
            files: files(items),
            bytes: bytes(items),
            recommendedBytes: recommendedBytes,
            scope: wasStopped ? nil : ScanScope(categories: categories, minBytes: minBytes, largeBytes: threshold),
            sizes: wasStopped ? nil : RuleSize.measure(items)
        )
        scanLog.insert(record, at: 0)
        if scanLog.count > 60 { scanLog.removeLast(scanLog.count - 60) }
        saveScanLog()
    }

    /// Rescans a single category and replaces its items in the report.
    func rescan(_ category: JunkCategory) async {
        guard !scanState.isLoading else { return }
        scanState = .loading("Rescanning \(category.title.lowercased())")
        let minBytes = Int64(max(0, settings.minSizeMB)) * 1_048_576
        let threshold = Int64(max(1, settings.largeThresholdMB)) * 1_048_576
        buffer = ScanEventBuffer()
        await EngineRules.load()
        trace.begin(rulesTotal: EngineRules.all.filter { $0.category == category }.count, categories: [category], minBytes: minBytes, threshold: threshold)
        startSampler()
        let report = await scanCategory(category, minBytes: minBytes, threshold: threshold)
        stopSampler()
        let old = Set(items.filter { $0.category == category }.map(\.path))
        items.removeAll { $0.category == category }
        selection.subtract(old)
        let fresh = merge(report.items)
        selection.formUnion(fresh.filter { isRecommended($0) }.map(\.path))
        if let index = progress.firstIndex(where: { $0.category == category }) {
            progress[index].items = fresh.count
            progress[index].bytes = bytes(fresh)
            progress[index].files = files(fresh)
            progress[index].phase = .done
        }
        scanState = .loaded(Date())
        trace.finish(cancelled: false, items: fresh.count, bytes: bytes(fresh), recommended: bytes(fresh.filter { isRecommended($0) }))
    }

    @discardableResult
    private func merge(_ incoming: [JunkItem]) -> [JunkItem] {
        var claimed = Set(items.map(\.path))
        var fresh: [JunkItem] = []
        for item in incoming {
            if claimed.contains(item.path) || Self.isUnder(item.path, claimed) { continue }
            claimed.insert(item.path)
            fresh.append(item)
        }
        items.append(contentsOf: fresh)
        items.sort { lhs, rhs in
            if lhs.category != rhs.category { return lhs.category.order < rhs.category.order }
            return lhs.bytes > rhs.bytes
        }
        return fresh
    }

    private static func isUnder(_ path: String, _ claimed: Set<String>) -> Bool {
        var current = (path as NSString).deletingLastPathComponent
        while current.count > 1 {
            if claimed.contains(current) { return true }
            current = (current as NSString).deletingLastPathComponent
        }
        return false
    }

    private func startSampler() {
        samplerTask?.cancel()
        samplerTask = Task {
            while !Task.isCancelled {
                self.trace.ingest(self.buffer.drain())
                self.sample()
                try? await Task.sleep(nanoseconds: 500_000_000)
            }
        }
    }

    private func stopSampler() {
        samplerTask?.cancel()
        samplerTask = nil
    }

    private func sample() {
        func push(_ value: Double, _ list: inout [Double]) {
            list.append(value)
            if list.count > SystemMonitor.historyLength { list.removeFirst(list.count - SystemMonitor.historyLength) }
        }
        push(Double(bytes(items)) / 1_048_576, &foundHistory)
        push(SystemMonitor.shared.latest.disk.readPerSec / 1_048_576, &diskReadHistory)
        push(Double(items.count), &itemsHistory)
    }

    private func saveScanLog() {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        if let data = try? encoder.encode(scanLog) {
            UserDefaults.standard.set(data, forKey: Self.scanLogKey)
        }
    }

    // MARK: Cleaning

    /// Runs the backend cleaner on the given items, records the result and
    /// drops removed items from every cached dataset.
    func clean(_ targets: [JunkItem], title: String) async {
        guard !targets.isEmpty, !cleaning else { return }
        cleaning = true
        defer { cleaning = false }
        let permanent = RemovalPreference.permanent
        let summary = await EngineActions.cleanJunk(targets, permanent: permanent)
        let failurePaths = Set(summary.failures.map(\.path))
        let removed = targets.filter { !failurePaths.contains($0.path) }
        let tallies = tallies(removed)
        lastClean = CleanupRun(
            date: Date(),
            title: title,
            permanent: permanent,
            requested: targets.count,
            removed: removed,
            bytes: summary.bytes,
            tallies: tallies,
            failures: summary.failures
        )
        let removedPaths = Set(removed.map(\.path))
        items.removeAll { item in removedPaths.contains(item.path) || removedPaths.contains(where: { item.path.hasPrefix($0 + "/") }) }
        trashItems.removeAll { removedPaths.contains($0.path) }
        selection.subtract(removedPaths)
        for path in removedPaths {
            children[path] = nil
            childState[path] = nil
        }
        for (parent, kids) in children where kids.contains(where: { removedPaths.contains($0.path) }) {
            children[parent] = kids.filter { !removedPaths.contains($0.path) }
        }
        for index in progress.indices {
            let list = items.filter { $0.category == progress[index].category }
            progress[index].items = list.count
            progress[index].bytes = bytes(list)
            progress[index].files = files(list)
        }
        let detail = tallies.map { "\($0.category.title): \($0.count) · \(Format.bytes($0.bytes))" }.joined(separator: "\n")
        ActivityLog.shared.record("Cleanup", title, summary, detail: detail)
        // So that the next scan can say what came back.
        if !removed.isEmpty, hasResults, scanLog.first?.sizes != nil {
            scanLog[0].left = RuleSize.measure(items)
            scanLog[0].cleaned = Date()
            saveScanLog()
        }
    }

    // MARK: Item lookup + children

    func item(at path: String) -> JunkItem? {
        if let item = items.first(where: { $0.path == path }) ?? trashItems.first(where: { $0.path == path }) {
            return item
        }
        for (parentPath, kids) in children {
            guard let child = kids.first(where: { $0.path == path }), let parent = item(at: parentPath) else { continue }
            return JunkItem(
                path: child.path,
                bytes: child.bytes,
                files: child.files,
                ruleID: parent.ruleID,
                ruleTitle: parent.ruleTitle,
                category: parent.category,
                risk: parent.risk,
                autoselect: parent.autoselect,
                requiresRoot: parent.requiresRoot,
                isDirectory: child.isDirectory,
                modified: child.modified,
                device: child.device,
                inode: child.inode
            )
        }
        return nil
    }

    func parentItem(of path: String) -> JunkItem? {
        (items + trashItems).first { path.hasPrefix($0.path + "/") }
    }

    func loadChildren(_ path: String, force: Bool = false) async {
        if !force, children[path] != nil { return }
        if childState[path]?.isLoading == true { return }
        childState[path] = .loading("Measuring contents")
        let target = path
        let list = await engine { () -> [CleanupChild] in
            return EngineFiles.entries(of: URL(fileURLWithPath: target), top: 1_500).entries.map { entry in
                let size = entry.size
                let url = entry.url
                return CleanupChild(
                    path: url.standardizedFileURL.path,
                    bytes: size.bytes,
                    files: size.files,
                    isDirectory: size.isDirectory,
                    modified: size.modified,
                    device: size.device,
                    inode: size.inode
                )
            }
            .sorted { $0.bytes > $1.bytes }
        }
        children[path] = list
        childState[path] = .loaded(Date())
    }

    // MARK: Trash

    func loadTrash() async {
        guard !trashState.isLoading else { return }
        trashState = .loading("Measuring Trash bins")
        do {
            trashItems = try await RustBackend.scan(categories: [.trash]).items
            trashState = .loaded(Date())
        } catch {
            trashState = .failed(error.localizedDescription)
        }
    }

    func emptyUserTrash() async {
        guard !cleaning else { return }
        cleaning = true
        let summary = await EngineActions.emptyTrash()
        cleaning = false
        let trashed = trashItems.filter { CleanupText.isUserTrash($0.path) }
        lastClean = CleanupRun(
            date: Date(),
            title: "Empty Trash",
            permanent: true,
            requested: trashed.count,
            removed: [],
            bytes: summary.bytes,
            tallies: [CleanupTally(category: .trash, count: summary.removed, bytes: summary.bytes)],
            failures: summary.failures
        )
        ActivityLog.shared.record("Cleanup", "Empty Trash", summary)
        items.removeAll { CleanupText.isUserTrash($0.path) }
        await loadTrash()
    }

    // MARK: Root-only rules

    var rootRules: [JunkRule] { EngineRules.all.filter(\.requiresRoot) }

    func loadRootEstimates() async {
        guard !rootState.isLoading else { return }
        rootState = .loading("Measuring protected locations (read-only)")
        // The engine names the folders each rule looks in and says what is
        // there; it then measures the ones it could read, in one call.
        await EngineRules.load()
        if let failure = EngineRules.failure {
            rootState = .failed(failure)
            return
        }
        let rules = rootRules.map { ($0.id, $0.title) }
        let roots = (try? await EngineRules.roots(of: rules.map(\.0))) ?? [:]
        let estimates = await engine { () -> [CleanupRootEstimate] in
            let readable = rules.flatMap { roots[$0.0] ?? [] }.filter(\.readable).map(\.path)
            let sizes = Dictionary(EngineFiles.measure(readable).map { ($0.path, $0) }, uniquingKeysWith: { first, _ in first })
            var out: [CleanupRootEstimate] = []
            for (id, title) in rules {
                for root in roots[id] ?? [] {
                    let size = sizes[root.path]
                    out.append(CleanupRootEstimate(ruleID: id, title: title, root: root.path, readable: root.readable, entries: root.entries,
                                                   files: size?.files ?? 0, bytes: size?.bytes ?? 0))
                }
            }
            return out
        }
        rootEstimates = estimates
        rootState = .loaded(Date())
    }

    var rootCategories: [JunkCategory] {
        let set = Set(rootRules.map(\.category))
        return JunkCategory.allCases.filter { set.contains($0) }
    }

    func rootCommand(cliPath: String, apply: Bool) -> String {
        var parts = [CleanupText.shellQuote(cliPath), "clean", "--category", rootCategories.map(\.rawValue).joined(separator: ","), "--include-caution"]
        if apply {
            // Run as root, the environment does not carry the mode: say it.
            parts += ["--apply", "--yes", RemovalPreference.flag]
        }
        return parts.joined(separator: " ")
    }

    func runAdmin(apply: Bool) async {
        guard !adminRunning else { return }
        guard let cli = CLI.locate() else {
            adminOutput = "The maclean engine binary was not found inside the app. Build it with `scripts/build-rust.sh`."
            adminStatus = 127
            return
        }
        adminRunning = true
        adminOutput = nil
        adminStatus = nil
        let command = rootCommand(cliPath: cli.path, apply: apply)
        let result = await engine { AdminRunner.run(command, timeout: 1_800) }
        adminRunning = false
        adminStatus = result.status
        let text = [result.stdout, result.stderr].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: "\n")
        adminOutput = text.isEmpty ? "(no output)" : text
        if apply, result.status == 0 {
            ActivityLog.shared.add(ActivityEntry(module: "Cleanup", title: "Admin clean (system, updates)", items: 0, bytes: 0, failures: 0, detail: text))
            ToastCenter.shared.show("Administrator clean finished")
            await loadRootEstimates()
        }
    }
}

// MARK: - Text helpers

enum CleanupText {
    static func name(_ path: String) -> String { (path as NSString).lastPathComponent }

    static func isUserTrash(_ path: String) -> Bool {
        path.hasPrefix(EngineActions.home.appendingPathComponent(".Trash").path + "/")
    }

    static func shellQuote(_ value: String) -> String {
        "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    static func icon(_ category: JunkCategory) -> String { Glyph(category).rawValue }

    /// One or two words, for a tile.
    static func shortName(_ category: JunkCategory) -> String {
        switch category {
        case .system: return "System"
        case .dev: return "Developer"
        case .browser: return "Browsers"
        case .ai: return "AI data"
        case .updates: return "Updates"
        case .trash: return "Trash"
        case .large: return "Large files"
        }
    }

    static func tint(_ category: JunkCategory) -> Color {
        switch category {
        case .system: return Theme.ramp[1]
        case .dev: return Theme.ramp[0]
        case .browser: return Theme.ramp[4]
        case .ai: return Theme.ramp[3]
        case .updates: return Theme.ramp[5]
        case .trash: return Theme.ramp[2]
        case .large: return Theme.muted
        }
    }

    static func blurb(_ category: JunkCategory) -> String {
        switch category {
        case .system: return "Caches, logs, saved app state, crash reports and device backups. Apps rebuild their caches."
        case .dev: return "Xcode build data, archives, device support and package-manager caches. Build caches come back on the next build."
        case .browser: return "Caches of Chrome, Firefox, Brave, Edge, Safari and Arc. History, cookies and passwords are in Privacy."
        case .ai: return "Model and app caches of local AI tools. Removed models have to be downloaded again."
        case .updates: return "Update downloads left behind after installing."
        case .trash: return "Your Trash and the Trash of mounted local volumes. Removing these deletes them permanently."
        case .large: return "Large files in Downloads, Desktop, Documents and Movies. Never selected for you."
        }
    }

    static func cautionReason(_ ruleID: String) -> String {
        switch ruleID {
        case "xcode-archives": return "Archives hold the dSYMs needed to symbolicate crash reports of shipped builds."
        case "ios-device-support", "watchos-device-support", "tvos-device-support", "visionos-device-support":
            return "Xcode downloads these again when that device is next connected."
        case "ios-backups": return "These may be the only backup of an iPhone or iPad. Remove only backups of devices you no longer own."
        case "sandbox-autosave": return "Autosaved, possibly unsaved documents of sandboxed apps."
        case "simulator-runtimes": return "Simulator runtimes must be re-downloaded from Xcode Settings › Platforms."
        case "gradle-cache": return "Gradle will re-download every dependency on the next build."
        case "system-logs", "system-caches", "system-updates": return "Shared system locations; requires administrator rights and affects every user."
        default:
            if ruleID.hasPrefix("large-") { return "Personal files: the engine only reports these. Review before removing." }
            if let rule = EngineRules.rule(id: ruleID), rule.category == .ai { return "Downloaded models or app data that must be fetched again if removed." }
            return "Not auto-selected by the engine; review before removing."
        }
    }

    static func location(_ rule: JunkRule) -> String {
        switch rule.location {
        case .home(let relative): return "~/" + relative
        case .homeEach(let relatives): return relatives.map { "~/" + $0 }.joined(separator: ", ")
        case .absolute(let path): return path
        case .volumeTrashes: return "/Volumes/*/.Trashes/<uid>"
        case .containerCaches: return "~/Library/Containers/*/Data/Library/Caches"
        case .containerSubpath(let relative): return "~/Library/Containers/*/" + relative
        case .tool(let id): return "\(id)'s own cleanup"
        }
    }

    static func mode(_ rule: JunkRule) -> String {
        switch rule.mode {
        case .contents: return "Each entry inside the folder"
        case .whole: return "The folder as a whole"
        case .largeFiles(let days):
            if let days { return "Large files older than \(days) days" }
            return "Large files (above threshold)"
        }
    }
}
