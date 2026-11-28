import Combine
import Foundation
import MacLeanCore

@MainActor
final class PkgStore: ObservableObject {
    static let shared = PkgStore()

    @Published private(set) var receipts: [PkgReceipt] = []
    @Published private(set) var state: LoadState = .idle
    @Published private(set) var files: [String] = []
    @Published private(set) var filesState: LoadState = .idle
    @Published private(set) var selectedID: String?
    @Published private(set) var busy: Set<String> = []
    @Published private(set) var lastError: String?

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
            } catch {
                state = .failed(error.localizedDescription)
                lastError = error.localizedDescription
            }
        }
    }

    func loadFiles(_ id: String) {
        selectedID = id
        files = []
        filesState = .loading("Reading files for \(id)…")
        Task {
            do {
                files = try await RustBackend.pkgFiles(id)
                filesState = .loaded(Date())
            } catch {
                filesState = .failed(error.localizedDescription)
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
                }
                ToastCenter.shared.show("Forgot receipt \(receipt.id)")
            } else {
                ToastCenter.shared.show(action.command)
            }
            lastError = nil
        } catch {
            lastError = error.localizedDescription
            ToastCenter.shared.show(error.localizedDescription, error: true)
        }
    }
}
