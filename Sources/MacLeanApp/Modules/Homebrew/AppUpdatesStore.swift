import Combine
import Foundation
import MacLeanCore

@MainActor
final class AppUpdatesStore: ObservableObject {
    static let shared = AppUpdatesStore()

    @Published private(set) var updates: [AppUpdate] = []
    @Published private(set) var state: LoadState = .idle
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
        state = .loading("Checking Sparkle feeds, App Store and Homebrew…")
        Task {
            do {
                updates = try await RustBackend.appUpdates()
                state = .loaded(Date())
                lastError = nil
            } catch {
                state = .failed(error.localizedDescription)
                lastError = error.localizedDescription
            }
        }
    }
}
