import Combine
import Foundation
import MacLeanCore

@MainActor
final class PkgStore: ObservableObject {
    static let shared = PkgStore()

    @Published private(set) var receipts: [PkgReceipt] = []
    @Published private(set) var state: LoadState = .idle
    @Published private(set) var files: [String] = []
    @Published private(set) var filesBytes: Int64 = 0
    @Published private(set) var filesState: LoadState = .idle
    @Published private(set) var selectedID: String?
    @Published private(set) var busy: Set<String> = []
    @Published private(set) var lastError: String?
    @Published private(set) var lastErrorDetails: String?
    @Published private(set) var lastIssue: HomebrewIssue?

    private init() {}

    func loadIfNeeded() {
        if state == .idle {
            load()
        }
    }

    func load(force: Bool = false) {
        if state.isLoading { return }
        if !force, state.loadedAt != nil { return }
        state = .loading("Reading pkgutil receipts…")
        Task {
            do {
                receipts = try await RustBackend.pkgReceipts()
                state = .loaded(Date())
                lastError = nil
                lastErrorDetails = nil
                lastIssue = nil
            } catch {
                let issue = HomebrewIssue.from(error, context: "PKG receipts", brew: false)
                lastIssue = issue
                lastError = issue.message
                lastErrorDetails = issue.details
                state = .failed(issue.message)
            }
        }
    }

    func loadFiles(_ id: String) {
        selectedID = id
        files = []
        filesBytes = 0
        filesState = .loading("Reading files for \(id)…")
        Task {
            do {
                let payload = try await RustBackend.pkgFiles(id)
                // Another receipt was picked while this one was read.
                guard selectedID == id else { return }
                files = payload.files
                filesBytes = payload.bytes ?? 0
                filesState = .loaded(Date())
            } catch {
                guard selectedID == id else { return }
                let issue = HomebrewIssue.from(error, context: "PKG files", brew: false)
                lastIssue = issue
                lastError = issue.message
                lastErrorDetails = issue.details
                filesState = .failed(issue.message)
            }
        }
    }

    func forget(_ receipt: PkgReceipt) async {
        let key = "forget:\(receipt.id)"
        guard !busy.contains(key) else { return }
        busy.insert(key)
        defer { busy.remove(key) }
        do {
            let action = try await RustBackend.pkgForget(receipt.id)
            if action.apply {
                receipts.removeAll { $0.id == receipt.id }
                if selectedID == receipt.id {
                    selectedID = nil
                    files = []
                    filesBytes = 0
                }
                ToastCenter.shared.show("Forgot receipt \(receipt.id)")
            } else {
                ToastCenter.shared.show(action.command)
            }
            lastError = nil
            lastErrorDetails = nil
            lastIssue = nil
        } catch {
            let issue = HomebrewIssue.from(error, context: "PKG receipt", brew: false)
            lastIssue = issue
            lastError = issue.message
            lastErrorDetails = issue.details
        }
    }
}
