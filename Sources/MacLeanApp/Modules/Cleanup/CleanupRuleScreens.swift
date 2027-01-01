import AppKit
import MacLeanCore
import SwiftUI

// MARK: - Shared bits

enum RuleText {
    static func originBadge(_ rule: JunkRule, enabled: Bool) -> (String, Color)? {
        if !enabled { return ("Off", Theme.faint) }
        switch rule.origin {
        case .custom: return ("Custom", Theme.accent)
        case .edited: return ("Edited", Theme.info)
        case .bundled: return nil
        }
    }

    static func flags(_ rule: JunkRule) -> String {
        var parts: [String] = [rule.scanOnly ? "report only" : (rule.autoselect ? "auto-select" : "manual")]
        if rule.risk == .caution { parts.append("caution") }
        if rule.requiresRoot { parts.append("admin") }
        if !rule.excludes.isEmpty { parts.append("\(rule.excludes.count) excludes") }
        return parts.joined(separator: ", ")
    }
}

/// Catalog row: on/off switch plus a navigating row.
private struct CatalogRuleRow: View {
    let rule: JunkRule
    let enabled: Bool
    let findings: String
    @EnvironmentObject private var nav: Navigator
    @State private var hovering = false

    var body: some View {
        HStack(spacing: 10) {
            Toggle("", isOn: RuleLab.shared.enabledBinding(rule.id))
                .toggleStyle(.switch)
                .controlSize(.mini)
                .labelsHidden()
                .help(enabled ? "Disable this rule" : "Enable this rule")
            Button {
                nav.push(.cleanup(.ruleDetail(rule.id)))
            } label: {
                HStack(spacing: 10) {
                    Image(icon: rule.requiresRoot ? "lock" : (rule.risk == .caution ? "exclamationmark.triangle" : CleanupText.icon(rule.category)))
                        .foregroundStyle(enabled ? (rule.risk == .caution ? Theme.look : CleanupText.tint(rule.category)) : Theme.faint)
                        .frame(width: 18)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(rule.title).font(Type.text(13, weight: .medium)).foregroundStyle(enabled ? Theme.ink : Theme.muted).lineLimit(1)
                            if let badge = RuleText.originBadge(rule, enabled: enabled) {
                                RiskBadge(text: badge.0, tint: badge.1)
                            }
                        }
                        Text(CleanupText.location(rule))
                            .font(Type.text(11)).foregroundStyle(Theme.muted).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer(minLength: 8)
                    Text(findings)
                        .font(Type.number(12, weight: .semibold)).foregroundStyle(Theme.ink).monospacedDigit()
                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Theme.faint)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(Box().fill(hovering ? Theme.line.opacity(0.45) : Theme.canvas))
        .overlay(Box().stroke(Theme.line, lineWidth: 1))
        .onHover { hovering = $0 }
    }
}

/// Editable list of name patterns (`name` or `prefix*`).
struct ExcludesEditor: View {
    @Binding var excludes: [String]
    @State private var draft = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if excludes.isEmpty {
                Text("No exclusions. Every entry in the folder is considered.").font(Type.text(11)).foregroundStyle(Theme.muted)
            }
            FlowChips(items: excludes) { item in
                excludes.removeAll { $0 == item }
            }
            HStack(spacing: 8) {
                TextField("Name or prefix* to exclude (e.g. com.apple.Safari or Google*)", text: $draft)
                    .textFieldStyle(EditorialTextFieldStyle())
                    .onSubmit(add)
                Button("Add", action: add)
                    .buttonStyle(EditorialButtonStyle(kind: .secondary))
                    .disabled(draft.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            Text("Matches an entry's name. End with * to match by prefix.")
                .font(Type.text(10)).foregroundStyle(Theme.faint)
        }
    }

    private func add() {
        let value = draft.trimmingCharacters(in: .whitespaces)
        guard !value.isEmpty, !excludes.contains(value) else { draft = ""; return }
        excludes.append(value)
        draft = ""
    }
}

private struct FlowChips: View {
    let items: [String]
    let remove: (String) -> Void

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 6, alignment: .leading)], alignment: .leading, spacing: 6) {
            ForEach(items, id: \.self) { item in
                HStack(spacing: 4) {
                    Text(item).font(Type.number(10)).foregroundStyle(Theme.ink).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 0)
                    Button { remove(item) } label: {
                        Image(systemName: "xmark").font(.system(size: 8, weight: .bold)).foregroundStyle(Theme.muted)
                    }
                    .buttonStyle(IconButtonStyle())
                    .help("Remove \(item)")
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(Box().fill(Theme.line.opacity(0.6)))
            }
        }
    }
}

/// Dry-run result of a rule: what it would find right now.
struct RuleTestCard: View {
    let ruleID: String
    /// What to test when it is not the rule as saved: unsaved edits, or a
    /// custom rule still being written.
    var draft: RustBackend.RuleDraft? = nil
    @ObservedObject private var lab = RuleLab.shared
    @State private var error: String?

    var body: some View {
        let result = lab.tests[ruleID]
        Card("Test rule", trailing: result.map { "\(Format.relative($0.date))" } ?? "nothing is removed") {
            HStack(spacing: 10) {
                Text("Runs only this rule now and lists what it would find. Nothing is removed.")
                    .font(Type.text(11)).foregroundStyle(Theme.muted)
                Spacer()
                if lab.testing.contains(ruleID) { ProgressView().controlSize(.small) }
                Button(result == nil ? "Run test" : "Run again") { run() }
                    .buttonStyle(EditorialButtonStyle(kind: .secondary))
                    .disabled(lab.testing.contains(ruleID))
            }
            if let error {
                Text(error).font(Type.text(11)).foregroundStyle(Theme.danger)
            }
            if let result {
                TileGrid(minWidth: 130) {
                    StatTile(label: "Would find", value: Format.bytes(result.bytes), tint: Theme.accent)
                    StatTile(label: "Items", value: Format.count(result.items.count))
                    StatTile(label: "Files", value: Format.count(result.items.reduce(0) { $0 + $1.files }))
                }
                ForEach(result.items.sorted { $0.bytes > $1.bytes }.prefix(25), id: \.path) { item in
                    HStack {
                        Text(Format.abbreviated(item.path)).font(Type.mono(10)).lineLimit(1).truncationMode(.middle)
                        Spacer()
                        Text(item.sizeText).font(Type.number(10, weight: .semibold)).monospacedDigit()
                        Button("Reveal") { EngineActions.reveal(item.path) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                    }
                }
                if result.items.count > 25 {
                    Text("\(Format.count(result.items.count - 25)) more items").font(Type.text(11)).foregroundStyle(Theme.faint)
                }
            }
        }
    }

    private func run() {
        error = nil
        let draft = draft ?? .saved(ruleID)
        Task { error = await lab.test(draft) }
    }
}

// MARK: - Catalog

struct CleanupRulesCatalogScreen: View {
    @ObservedObject private var store = CleanupStore.shared
    @ObservedObject private var lab = RuleLab.shared
    @EnvironmentObject private var nav: Navigator
    @State private var query = ""
    @State private var filter: Filter = .all

    enum Filter: String, CaseIterable, Identifiable {
        case all = "All", matched = "With findings", custom = "Custom", edited = "Edited", off = "Off"
        var id: String { rawValue }
    }

    var body: some View {
        let catalog = EngineRules.catalog
        let all = catalog.rules
        let findings = Dictionary(uniqueKeysWithValues: store.ruleTallies(store.items).map { ($0.id, $0) })
        let rules = all.filter { rule in
            let text = query.isEmpty || rule.title.localizedCaseInsensitiveContains(query) || rule.id.localizedCaseInsensitiveContains(query) || CleanupText.location(rule).localizedCaseInsensitiveContains(query)
            guard text else { return false }
            switch filter {
            case .all: return true
            case .matched: return findings[rule.id] != nil
            case .custom: return rule.origin == .custom
            case .edited: return rule.origin == .edited
            case .off: return !catalog.enabled.contains(rule.id)
            }
        }
        let active = all.filter { catalog.enabled.contains($0.id) }
        ScreenScaffold("Rules", subtitle: "Every location a scan covers") {
            HStack(spacing: 8) {
                Button("New Rule") { nav.push(.cleanup(.newRule)) }.buttonStyle(EditorialButtonStyle(kind: .primary))
            }
        } content: {
            TileGrid(minWidth: 130) {
                StatTile(label: "Active", value: Format.count(active.count), detail: "of \(Format.count(all.count))", tint: Theme.success, icon: "list.bullet.rectangle.portrait")
                StatTile(label: "Off", value: Format.count(all.count - active.count), tint: Theme.muted)
                StatTile(label: "Custom", value: Format.count(lab.customCount), tint: Theme.accent)
                StatTile(label: "Edited", value: Format.count(lab.editedCount), tint: Theme.info)
                StatTile(label: "Matched last scan", value: Format.count(all.filter { findings[$0.id] != nil }.count))
                StatTile(label: "Caution", value: Format.count(active.filter { $0.risk == .caution }.count), tint: Theme.look)
                StatTile(label: "Admin", value: Format.count(active.filter(\.requiresRoot).count), tint: Theme.ink)
            }
            HStack(spacing: 10) {
                SearchField(text: $query, prompt: "Search rules")
                Picker("Filter", selection: $filter) {
                    ForEach(Filter.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .flexibleWidth(400)
                Spacer()
                Text("\(Format.count(rules.count)) shown").font(Type.text(11)).foregroundStyle(Theme.muted)
            }
            Text("Changes apply from the next scan.")
                .font(Type.text(11)).foregroundStyle(Theme.faint)
            let custom = rules.filter { $0.origin == .custom }
            let byCategory = Dictionary(grouping: rules.filter { $0.origin != .custom }, by: \.category)
            LazyVStack(alignment: .leading, spacing: 8) {
                if !custom.isEmpty {
                    Section {
                        ForEach(custom) { rule in
                            row(rule, enabled: catalog.enabled.contains(rule.id), tally: findings[rule.id])
                        }
                    } header: {
                        SectionHeader(title: "Custom rules", detail: "\(custom.count) rules")
                    }
                }
                ForEach(JunkCategory.allCases, id: \.self) { category in
                    if let group = byCategory[category] {
                        Section {
                            ForEach(group) { rule in
                                row(rule, enabled: catalog.enabled.contains(rule.id), tally: findings[rule.id])
                            }
                        } header: {
                            let enabledCount = group.count { catalog.enabled.contains($0.id) }
                            let bytes = group.reduce(Int64(0)) { $0 + (findings[$1.id]?.bytes ?? 0) }
                            SectionHeader(title: category.title, detail: "\(enabledCount)/\(group.count) on · \(Format.bytes(bytes))")
                        }
                    }
                }
            }
            if rules.isEmpty {
                EmptyPanel(icon: "magnifyingglass", title: "No rules match", message: filter == .custom ? "You have not created any rules yet." : nil, actionTitle: filter == .custom ? "New Rule" : nil) {
                    nav.push(.cleanup(.newRule))
                }
            }
            Card("Your rules") {
                Text("Take your own rules and changes to another Mac, or go back to the built-in ones.")
                    .font(Type.text(12)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
                WrapRow(spacing: 10, lineSpacing: 8) {
                    Button("Import…") { lab.importRules() }.buttonStyle(EditorialButtonStyle(kind: .secondary))
                    Button("Export…") { lab.exportRules() }.buttonStyle(EditorialButtonStyle(kind: .secondary))
                    ConfirmButton(title: "Undo My Changes", message: "Built-in rules you changed go back to how they were. Rules you made are kept.",
                                  kind: .secondary, disabled: lab.editedCount == 0) { lab.resetEdits() }
                    ConfirmButton(title: "Reset All Rules", message: "Removes the rules you made and every change to the built-in ones.",
                                  kind: .destructive) { lab.resetEverything() }
                }
            }
        }
    }

    private func row(_ rule: JunkRule, enabled: Bool, tally: CleanupStore.RuleTally?) -> some View {
        let findings = tally.map { "\(Format.count($0.count)) · \(Format.bytes($0.bytes))" }
        return CatalogRuleRow(rule: rule, enabled: enabled, findings: findings ?? (store.hasResults ? "0" : "—"))
    }
}

// MARK: - Rule detail

struct CleanupRuleDetailScreen: View {
    let ruleID: String
    @ObservedObject private var store = CleanupStore.shared
    @ObservedObject private var lab = RuleLab.shared
    @EnvironmentObject private var nav: Navigator
    @State private var roots: [(path: String, exists: Bool, entries: Int)] = []

    var body: some View {
        ScreenScaffold(lab.rule(ruleID)?.title ?? "Rule", subtitle: lab.rule(ruleID)?.category.title) {
            HStack(spacing: 8) {
                if lab.rule(ruleID) != nil {
                    Button("Edit") { nav.push(.cleanup(.ruleEditor(ruleID))) }.buttonStyle(EditorialButtonStyle(kind: .primary))
                }
                RefreshLine(state: store.scanState) { store.scan() }
            }
        } content: {
            if let rule = lab.rule(ruleID) {
                let found = store.items(rule: rule.id)
                let enabled = lab.isEnabled(rule.id)
                Card {
                    HStack(spacing: 12) {
                        Toggle("", isOn: lab.enabledBinding(rule.id)).toggleStyle(.switch).labelsHidden()
                        VStack(alignment: .leading, spacing: 2) {
                            Text(enabled ? "Rule is on" : "Rule is off").font(Type.text(13, weight: .semibold)).foregroundStyle(Theme.ink)
                            Text(enabled ? "Included in every scan." : "Skipped by scans. Items already found stay in the current results.")
                                .font(Type.text(11)).foregroundStyle(Theme.muted)
                        }
                        Spacer()
                        if let badge = RuleText.originBadge(rule, enabled: enabled) { RiskBadge(text: badge.0, tint: badge.1) }
                        if rule.origin == .edited {
                            ConfirmButton(title: "Reset", message: "Restore the built-in definition of \(rule.title)?", kind: .ghost) { lab.resetRule(rule.id) }
                        }
                    }
                }
                TileGrid {
                    StatTile(label: "Found", value: Format.bytes(store.bytes(found)), detail: store.hasResults ? "last scan" : "not scanned", tint: CleanupText.tint(rule.category))
                    StatTile(label: "Items", value: Format.count(found.count), detail: "\(Format.count(store.files(found))) files")
                }
                Card("About this rule") {
                    KeyValueRow(key: "Category", value: rule.category.title)
                    KeyValueRow(key: "Location", value: CleanupText.location(rule), mono: true)
                    KeyValueRow(key: "Risk", value: rule.risk == .safe ? "Safe" : "Caution")
                    KeyValueRow(key: "Requires administrator", value: rule.requiresRoot ? "Yes" : "No")
                    if rule.risk == .caution || rule.scanOnly || rule.requiresRoot {
                        Text(CleanupText.cautionReason(rule.id)).font(Type.text(11)).foregroundStyle(Theme.look)
                    }
                }
                let roots = roots.filter(\.exists)
                Card("Folders on this Mac", trailing: "\(roots.count)") {
                    if roots.isEmpty {
                        Text("Nothing of this kind is on this Mac.").font(Type.text(11)).foregroundStyle(Theme.muted)
                    }
                    ForEach(Array(roots.prefix(40).enumerated()), id: \.offset) { entry in
                        HStack {
                            Image(systemName: entry.element.exists ? "checkmark.circle.fill" : "circle.dashed")
                                .foregroundStyle(entry.element.exists ? Theme.success : Theme.faint)
                            Text(Format.abbreviated(entry.element.path)).font(Type.mono(10)).lineLimit(1).truncationMode(.middle)
                            Spacer()
                            if entry.element.exists {
                                Text("\(Format.count(entry.element.entries)) entries").font(Type.text(10)).foregroundStyle(Theme.muted)
                                Button("Reveal") { EngineActions.reveal(entry.element.path) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                            } else {
                                Text("missing").font(Type.text(10)).foregroundStyle(Theme.faint)
                            }
                        }
                    }
                    if roots.count > 40 {
                        Text("\(Format.count(roots.count - 40)) more").font(Type.text(11)).foregroundStyle(Theme.faint)
                    }
                }
                Card("Excluded names", trailing: "\(rule.excludes.count)") {
                    if rule.excludes.isEmpty {
                        Text("None").font(Type.text(11)).foregroundStyle(Theme.muted)
                    } else {
                        Text(rule.excludes.joined(separator: ", ")).font(Type.number(10)).foregroundStyle(Theme.muted).textSelection(.enabled)
                    }
                    Button("Edit exclusions") { nav.push(.cleanup(.ruleEditor(rule.id))) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                }
                RuleTestCard(ruleID: rule.id)
                NavRow(icon: "list.bullet", title: "Items found by this rule", subtitle: found.isEmpty ? "Nothing in the last scan" : "\(Format.count(found.count)) items", value: Format.bytes(store.bytes(found)), route: .cleanup(.ruleGroup(rule.id)))
                NavRow(icon: CleanupText.icon(rule.category), title: rule.category.title, subtitle: "Open category", route: .cleanup(.category(rule.category.rawValue)))
            } else {
                ErrorPanel(message: "This rule no longer exists.")
            }
        }
        .task(id: lab.revision) {
            guard let rule = lab.rule(ruleID) else { roots = []; return }
            let found = (try? await EngineRules.roots(of: [rule.id]))?[rule.id] ?? []
            roots = found.map { (path: $0.path, exists: $0.exists, entries: $0.entries) }
        }
    }
}

// MARK: - Editor (built-in rules)

struct CleanupRuleEditorScreen: View {
    let ruleID: String
    @ObservedObject private var lab = RuleLab.shared

    var body: some View {
        if lab.isCustom(ruleID), let custom = lab.custom(ruleID) {
            CustomRuleEditorScreen(existing: custom)
        } else if let base = lab.bundled(ruleID) {
            BundledRuleEditor(base: base)
        } else {
            ScreenScaffold("Edit rule") { ErrorPanel(message: "Unknown rule \(ruleID)") }
        }
    }
}

private struct BundledRuleEditor: View {
    let base: JunkRule
    @ObservedObject private var lab = RuleLab.shared
    @EnvironmentObject private var nav: Navigator
    @State private var loaded = false
    @State private var enabled = true
    @State private var title = ""
    @State private var risk: Risk = .safe
    @State private var autoselect = true
    @State private var excludes: [String] = []
    @State private var days = 0

    private var largeDays: Int? {
        if case .largeFiles(let d) = base.mode { return d ?? 0 }
        return nil
    }

    private var override: RuleOverride {
        RuleOverride(
            enabled: enabled ? nil : false,
            title: title == base.title || title.trimmingCharacters(in: .whitespaces).isEmpty ? nil : title,
            risk: risk == base.risk ? nil : risk,
            autoselect: autoselect == base.autoselect ? nil : autoselect,
            excludes: excludes == base.excludes ? nil : excludes,
            olderThanDays: largeDays.flatMap { $0 == days ? nil : days }
        )
    }

    private var dirty: Bool { override != (lab.savedEdits(base.id) ?? RuleOverride()) }

    var body: some View {
        ScreenScaffold("Edit \(base.title)", subtitle: "Built-in rule · \(base.id)") {
            HStack(spacing: 8) {
                Button("Revert") { load() }.buttonStyle(EditorialButtonStyle(kind: .ghost)).disabled(!dirty)
                Button("Save") { lab.saveOverride(base.id, override); nav.pop() }
                    .buttonStyle(EditorialButtonStyle(kind: .primary))
                    .disabled(!dirty)
            }
        } content: {
            Card("State") {
                Toggle("Rule is on (included in scans)", isOn: $enabled).toggleStyle(EditorialToggleStyle())
                HStack {
                    Text("Display name").font(Type.text(12)).foregroundStyle(Theme.muted).frame(width: 120, alignment: .leading)
                    TextField(base.title, text: $title).textFieldStyle(EditorialTextFieldStyle())
                }
            }
            Card("Behaviour") {
                HStack {
                    Text("Risk").font(Type.text(12)).foregroundStyle(Theme.muted).frame(width: 120, alignment: .leading)
                    Picker("Risk", selection: $risk) {
                        Text("Safe").tag(Risk.safe)
                        Text("Caution").tag(Risk.caution)
                    }
                    .pickerStyle(.segmented).labelsHidden().flexibleWidth(220)
                    Spacer()
                }
                if base.scanOnly {
                    Text("This rule is report only: its items are listed but never pre-selected. That cannot be changed.")
                        .font(Type.text(11)).foregroundStyle(Theme.muted)
                } else {
                    Toggle("Pre-select items found by this rule (auto-select)", isOn: $autoselect).toggleStyle(EditorialToggleStyle())
                    if autoselect && risk == .caution {
                        Text("Caution items are pre-selected when auto-select is on. Make sure that is what you want.")
                            .font(Type.text(11)).foregroundStyle(Theme.look)
                    }
                }
                if let _ = largeDays {
                    Stepper(value: $days, in: 0...3_650, step: 30) {
                        KeyValueRow(key: "Only files not modified for", value: days == 0 ? "Any age" : "\(days) days")
                    }
                }
                if base.requiresRoot {
                    Text("Needs administrator rights: runs only from Administrator Items.")
                        .font(Type.text(11)).foregroundStyle(Theme.look)
                }
            }
            Card("Excluded names", trailing: "\(excludes.count)") {
                ExcludesEditor(excludes: $excludes)
                if excludes != base.excludes {
                    Button("Restore built-in exclusions (\(base.excludes.count))") { excludes = base.excludes }
                        .buttonStyle(EditorialButtonStyle(kind: .inline))
                }
            }
            Card("Can't be changed") {
                KeyValueRow(key: "Category", value: base.category.title)
                KeyValueRow(key: "Location", value: CleanupText.location(base), mono: true)
                KeyValueRow(key: "Mode", value: CleanupText.mode(base))
                Text("To clean a different folder, add a custom rule.")
                    .font(Type.text(11)).foregroundStyle(Theme.muted)
            }
            RuleTestCard(ruleID: base.id, draft: .edited(base.id, override))
        }
        .onAppear { if !loaded { load(); loaded = true } }
    }

    private func load() {
        let current = lab.savedEdits(base.id) ?? RuleOverride()
        enabled = current.enabled ?? true
        title = current.title ?? base.title
        risk = current.risk ?? base.risk
        autoselect = current.autoselect ?? base.autoselect
        excludes = current.excludes ?? base.excludes
        days = current.olderThanDays ?? largeDays ?? 0
    }
}

// MARK: - Editor (custom rules)

struct CustomRuleEditorScreen: View {
    let existing: CustomRule?
    @ObservedObject private var lab = RuleLab.shared
    @EnvironmentObject private var nav: Navigator
    @State private var draft = CustomRule()
    @State private var loaded = false
    @State private var preview: (exists: Bool, entries: Int, isDirectory: Bool)?

    @State private var checkedDraft: CustomRule?
    @State private var verdict: Result<String, RustBackendError>?

    var body: some View {
        let validation = checkedDraft == draft ? verdict : nil
        let valid: Bool = { if case .success? = validation { return true }; return false }()
        ScreenScaffold(existing == nil ? "New Rule" : "Edit \(existing?.title ?? "")", subtitle: existing == nil ? "Clean a folder the built-in rules do not cover" : "Custom rule · \(draft.id)") {
            HStack(spacing: 8) {
                if let existing {
                    ConfirmButton(title: "Delete", message: "Delete the custom rule \(existing.title)? Files are not affected.", kind: .destructive) {
                        lab.deleteCustom(existing.id)
                        nav.popToRoot()
                        nav.push(.cleanup(.rulesCatalog))
                    }
                }
                Button(existing == nil ? "Create Rule" : "Save") {
                    if lab.saveCustom(draft) {
                        nav.pop()
                        if existing == nil { nav.push(.cleanup(.ruleDetail(draft.id))) }
                    }
                }
                .buttonStyle(EditorialButtonStyle(kind: .primary))
                .disabled(!valid || draft == existing)
            }
        } content: {
            Card("Rule") {
                field("Name") {
                    TextField("e.g. Figma cache", text: $draft.title).textFieldStyle(EditorialTextFieldStyle())
                }
                field("Category") {
                    Picker("Category", selection: $draft.category) {
                        ForEach(JunkCategory.allCases.filter { $0 != .trash }, id: \.self) { Label($0.title, icon: CleanupText.icon($0)).tag($0) }
                    }
                    .labelsHidden().flexibleWidth(240)
                }
                Toggle("Rule is on", isOn: $draft.enabled).toggleStyle(EditorialToggleStyle())
            }
            Card("Location") {
                field("Folder") {
                    HStack(spacing: 8) {
                        TextField("~/Library/Caches/com.example.app", text: $draft.relativePath)
                            .textFieldStyle(EditorialTextFieldStyle())
                            .font(Type.mono(12))
                        Button("Choose…") { choose() }.buttonStyle(EditorialButtonStyle(kind: .secondary))
                    }
                }
                switch validation {
                case .success(let relative)?:
                    HStack(spacing: 6) {
                        Image(systemName: preview?.exists == true ? "checkmark.circle.fill" : "circle.dashed")
                            .foregroundStyle(preview?.exists == true ? Theme.success : Theme.look)
                        Text("~/" + relative).font(Type.number(11)).foregroundStyle(Theme.ink)
                        if let preview {
                            Text(preview.exists ? (preview.isDirectory ? "· \(Format.count(preview.entries)) entries" : "· is a file, not a folder") : "· does not exist yet (the rule finds nothing)")
                                .font(Type.text(11)).foregroundStyle(preview.exists && preview.isDirectory ? Theme.muted : Theme.look)
                        }
                        Spacer()
                        if preview?.exists == true {
                            Button("Reveal") { EngineActions.reveal(EngineActions.home.appendingPathComponent(relative).path) }
                                .buttonStyle(EditorialButtonStyle(kind: .inline))
                        }
                    }
                case .failure(let error)?:
                    if !draft.relativePath.isEmpty || !draft.title.isEmpty {
                        Label(error.localizedDescription, systemImage: "exclamationmark.octagon")
                            .font(Type.text(11)).foregroundStyle(Theme.danger)
                    }
                case nil:
                    if !draft.relativePath.isEmpty {
                        Text("Checking rule…").font(Type.text(11)).foregroundStyle(Theme.muted)
                    }
                }
                Text("Only folders inside your home folder. Keychains, Mail, Messages, Photos, iCloud Drive, SSH keys and top-level folders are refused.")
                    .font(Type.text(10)).foregroundStyle(Theme.faint)
            }
            Card("What to clean") {
                Picker("Mode", selection: $draft.mode) {
                    ForEach(CustomRuleMode.allCases, id: \.self) { Text($0.title).tag($0) }
                }
                .pickerStyle(.radioGroup)
                .labelsHidden()
                Text(modeHelp).font(Type.text(11)).foregroundStyle(Theme.muted)
                if draft.mode == .largeFiles {
                    Stepper(value: Binding(get: { draft.olderThanDays ?? 0 }, set: { draft.olderThanDays = $0 == 0 ? nil : $0 }), in: 0...3_650, step: 30) {
                        KeyValueRow(key: "Only files not modified for", value: (draft.olderThanDays ?? 0) == 0 ? "Any age" : "\(draft.olderThanDays ?? 0) days")
                    }
                    Text("Uses the large-file threshold from Scan Options (\(Format.megabytes(CleanupStore.shared.settings.largeThresholdMB))).").font(Type.text(10)).foregroundStyle(Theme.faint)
                }
            }
            Card("Safety") {
                field("Risk") {
                    Picker("Risk", selection: $draft.risk) {
                        Text("Safe").tag(Risk.safe)
                        Text("Caution").tag(Risk.caution)
                    }
                    .pickerStyle(.segmented).labelsHidden().flexibleWidth(220)
                }
                Toggle("Pre-select items found by this rule", isOn: $draft.autoselect)
                    .toggleStyle(EditorialToggleStyle())
                    .disabled(draft.mode == .largeFiles)
                Text(draft.mode == .largeFiles ? "Large-file rules are report only and never pre-selected." : "Leave this off until a test shows only what you expect.")
                    .font(Type.text(11)).foregroundStyle(Theme.muted)
            }
            Card("Excluded names", trailing: "\(draft.excludes.count)") {
                ExcludesEditor(excludes: $draft.excludes)
            }
            RuleTestCard(ruleID: draft.id, draft: .custom(draft))
        }
        .onAppear {
            guard !loaded else { return }
            loaded = true
            if let existing {
                draft = existing
                draft.relativePath = "~/" + existing.relativePath
            }
        }
        .task(id: draft) {
            let candidate = draft
            do { try await Task.sleep(for: .milliseconds(200)) } catch { return }
            let result = await EngineRules.validation(of: candidate)
            guard !Task.isCancelled, draft == candidate else { return }
            preview = nil
            verdict = result
            checkedDraft = candidate
            guard case .success(let relative) = result else { return }
            let url = EngineActions.home.appendingPathComponent(relative)
            let measured = await engine {
                var isDir: ObjCBool = false
                let exists = FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir)
                let entries = (try? FileManager.default.contentsOfDirectory(atPath: url.path))?.count ?? 0
                return (exists, entries, isDir.boolValue)
            }
            guard !Task.isCancelled, draft == candidate else { return }
            preview = measured
        }
    }

    private var modeHelp: String {
        switch draft.mode {
        case .contents: return "Each entry inside the folder is one item. The folder is kept."
        case .whole: return "The folder is one item and is removed whole."
        case .largeFiles: return "Lists files above the large-file threshold anywhere inside. Never pre-selected."
        }
    }

    private func field<C: View>(_ label: String, @ViewBuilder _ content: () -> C) -> some View {
        HStack {
            Text(label).font(Type.text(12)).foregroundStyle(Theme.muted).frame(width: 90, alignment: .leading)
            content()
        }
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.directoryURL = EngineActions.home.appendingPathComponent("Library/Caches")
        panel.prompt = "Use Folder"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        draft.relativePath = Format.abbreviated(url.path)
        if draft.title.isEmpty { draft.title = url.lastPathComponent }
    }
}

