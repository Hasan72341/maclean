import Foundation

/// How removals are done, everywhere in the app: deleted permanently (the
/// default) or moved to the Trash. Settings → General is the only switch.
///
/// Plain UserDefaults, so it can be read off the main actor. The engine reads
/// the same key from the app's preferences, but every run is also told the
/// mode explicitly (`MACLEAN_REMOVAL`, or `--permanent` / `--to-trash` on a
/// shell command), so a choice just made is never read stale from disk.
enum RemovalPreference {
    /// "delete" (also when unset) or "trash".
    static let key = "maclean.removal"
    private static let legacyKey = "maclean.permanentDelete"
    private static let updateNotificationKey = "update.notified"
    static let deleteValue = "delete"
    static let trashValue = "trash"
    /// The environment variable every engine run gets.
    static let environmentKey = "MACLEAN_REMOVAL"

    static var permanent: Bool { permanent(in: .standard) }

    static func permanent(in defaults: UserDefaults) -> Bool {
        if let selection = defaults.string(forKey: key) { return selection != trashValue }
        if defaults.object(forKey: legacyKey) != nil { return defaults.bool(forKey: legacyKey) }
        // The Swift updater records the offered version before replacing the app.
        return defaults.string(forKey: updateNotificationKey) == nil
    }

    static func initialize(in defaults: UserDefaults = .standard) {
        guard defaults.object(forKey: key) == nil else { return }
        set(permanent: permanent(in: defaults), in: defaults)
    }

    static func set(permanent: Bool, in defaults: UserDefaults = .standard) {
        defaults.set(permanent ? deleteValue : trashValue, forKey: key)
    }

    /// What `MACLEAN_REMOVAL` carries.
    static var engineValue: String { engineValue(permanent: permanent) }

    static func engineValue(permanent: Bool) -> String {
        permanent ? deleteValue : trashValue
    }

    /// The flag for an engine command run through a shell (as administrator,
    /// or copied to Terminal), where the environment does not carry over.
    static var flag: String { flag(permanent: permanent) }

    static func flag(permanent: Bool) -> String {
        permanent ? "--permanent" : "--to-trash"
    }

    /// The wording for the mode in force now.
    static var wording: RemovalWording { RemovalWording(permanent: permanent) }
}

/// What removal screens say, so every confirmation and result matches the
/// mode in Settings → General.
struct RemovalWording: Equatable, Sendable {
    let permanent: Bool

    /// Button title: "Delete" or "Move to Trash".
    var actionTitle: String { permanent ? "Delete" : "Move to Trash" }

    /// "Delete as Administrator" or "Move to Trash as Administrator".
    var adminActionTitle: String { "\(actionTitle) as Administrator" }

    /// Past tense: "deleted permanently" or "moved to the Trash".
    var done: String { permanent ? "deleted permanently" : "moved to the Trash" }

    /// Short past tense for activity titles: "deleted" or "moved to Trash".
    var doneShort: String { permanent ? "deleted" : "moved to Trash" }

    /// Present tense for several items: "are deleted permanently" or "move to the Trash".
    var verbPlural: String { permanent ? "are deleted permanently" : "move to the Trash" }

    /// Present tense for one item: "is deleted permanently" or "moves to the Trash".
    var verbSingular: String { permanent ? "is deleted permanently" : "moves to the Trash" }

    /// One short sentence on whether removed items can come back.
    var recovery: String {
        permanent
            ? "They cannot be recovered."
            : "They can be put back from the Trash until it is emptied."
    }

    /// One sentence for confirmations that removes items in the current mode.
    var sentence: String {
        permanent
            ? "Selected items are deleted permanently and cannot be recovered."
            : "Selected items are moved to the Trash and can be put back until it is emptied."
    }

    /// The dim line shown where a screen used to have its own switch.
    var settingNote: String {
        permanent
            ? "Removed items are deleted permanently. Change this in Settings → General."
            : "Removed items are moved to the Trash. Change this in Settings → General."
    }

    /// Short mode label: "Delete" or "Trash".
    var modeLabel: String { permanent ? "Delete" : "Trash" }
}
