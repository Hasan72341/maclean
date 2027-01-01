import AppKit
import SwiftUI

/// `MACLEAN_SMOKE_PRESS=<sections>` presses every button of every screen of
/// those sections ("home" adds nothing; "screen" means only the open screen)
/// and reports the ones that do not react.
///
/// A press never becomes a click: the mouse goes down on the button, the
/// button is seen to dim, and the mouse is let go far away from it. Something
/// invisible lying over a button keeps the press from reaching it, which no
/// picture shows.
@MainActor
enum SmokePress {
    private struct Target {
        var name: String
        var frame: CGRect
    }

    static func run(_ sections: String, in window: NSWindow, directory: URL) async {
        window.makeKey()
        // SwiftUI describes its views only once somebody asks for it.
        let switchOn = NSSelectorFromString("accessibilitySetValue:forAttribute:")
        if NSApp.responds(to: switchOn) { _ = NSApp.perform(switchOn, with: true as NSNumber, with: "AXEnhancedUserInterface") }
        let nav = Navigator.shared
        var lines: [String] = []
        var pressed = 0, dead = 0
        func report(_ screen: String, _ result: (pressed: Int, dead: [String])) {
            pressed += result.pressed
            dead += result.dead.count
            lines.append("\(screen): \(result.pressed) buttons" + (result.dead.isEmpty ? "" : ", NOT REACTING: " + result.dead.joined(separator: " | ")))
            // Kept up to date, so that a run cut short still tells something.
            try? (lines.joined(separator: "\n") + "\n").write(to: directory.appendingPathComponent("press.txt"), atomically: true, encoding: .utf8)
        }
        if sections == "screen" {
            try? await Task.sleep(for: .seconds(8))
            SystemMonitor.shared.stop()
            let projects = nav.location.path.last?.title == Route.space(.projectArtifacts).title
            let patience = Date().addingTimeInterval(20)
            while projects, !targets(in: window).contains(where: { $0.name.contains("last active") }), Date() < patience {
                try? await Task.sleep(for: .milliseconds(500))
            }
            if projects { lines.append(contentsOf: await projectClicks(in: window)) }
            report(nav.location.path.last?.title ?? nav.section.title, await page(in: window))
        } else {
            let wanted = Set(sections.split(separator: ",").map(String.init))
            for destination in NavCatalog.all where wanted.contains(destination.section.rawValue) {
                nav.open(destination)
                try? await Task.sleep(for: .milliseconds(1_200))
                SystemMonitor.shared.stop()
                report("\(destination.section.title) / \(destination.title)", await page(in: window))
            }
        }
        lines.append("presses: \(tally.sorted { $0.key < $1.key }.map { "\($0.value) \($0.key)" }.joined(separator: ", "))")
        lines.append("press: \(pressed) buttons pressed, \(dead) not reacting")
        try? (lines.joined(separator: "\n") + "\n").write(to: directory.appendingPathComponent("press.txt"), atomically: true, encoding: .utf8)
    }

    /// Every button of the open screen, down to a few windows' length of it.
    private static func page(in window: NSWindow) async -> (pressed: Int, dead: [String]) {
        guard let content = window.contentView else { return (0, []) }
        var works: [String: Bool] = [:]
        // Rows of a list are all alike: some of each column will do.
        var column: [Int: Int] = [:]
        for scroll in scrollViews(in: content) {
            scroll.contentView.scroll(to: .zero)
            scroll.reflectScrolledClipView(scroll.contentView)
        }
        try? await Task.sleep(for: .milliseconds(300))
        for step in 0..<6 {
            let scroll = scrollViews(in: content).filter { ($0.documentView?.frame.height ?? 0) > $0.contentView.bounds.height + 4 }
                .max { $0.frame.width * $0.frame.height < $1.frame.width * $1.frame.height }
            if step > 0 {
                // Half a window at a time: what a floating bar covers at one
                // place is clear of it at the next.
                guard let scroll, let document = scroll.documentView else { break }
                let now = scroll.contentView.bounds.minY
                let next = min(now + scroll.contentView.bounds.height * 0.5, document.frame.height - scroll.contentView.bounds.height + scroll.contentInsets.bottom)
                guard next > now + 1 else { break }
                scroll.contentView.scroll(to: NSPoint(x: 0, y: next))
                scroll.reflectScrolledClipView(scroll.contentView)
                try? await Task.sleep(for: .milliseconds(250))
            }
            let offset = scroll?.contentView.bounds.minY ?? 0
            let sight = scroll.map { $0.convert($0.contentView.frame, to: nil) }
            for target in targets(in: window) {
                let inside = sight.map { $0.contains(CGPoint(x: target.frame.midX, y: target.frame.midY)) } ?? false
                // Part of the page, but scrolled out under the header or the strip.
                if let sight, !inside, target.frame.midX > sight.minX, step > 0 || target.frame.midY < sight.minY { continue }
                // The same button, wherever the page is scrolled to.
                let place = inside ? Int((sight!.maxY - target.frame.midY + offset) / 4) : Int(target.frame.midY / 4)
                let key = "\(target.name) @\(Int(target.frame.midX)),\(place * 4)\(inside ? "" : " fixed")"
                if works[key] == true { continue }
                // Partly out of sight: it comes by again.
                if let sight, inside, !sight.insetBy(dx: -40, dy: 0).contains(target.frame) { continue }
                // The sidebar and the tabs are on every screen of a section.
                if !inside, framework.contains(key) { continue }
                let alike = Int(target.frame.midX) * 10_000 + Int(target.frame.width)
                if inside, works[key] == nil {
                    column[alike, default: 0] += 1
                    if column[alike]! > 10 { continue }
                }
                var reacts = await press(target.frame, in: window)
                // A list may have moved since the buttons were looked up.
                if !reacts {
                    // The page may have grown since the buttons were looked
                    // up: then this pressed the place the button had left.
                    guard let again = targets(in: window).filter({ $0.name == target.name })
                        .min(by: { abs($0.frame.midY - target.frame.midY) < abs($1.frame.midY - target.frame.midY) }) else { continue }
                    reacts = await press(again.frame, in: window)
                }
                works[key] = reacts
                if reacts { lastGood = "\(target.name) on \(Navigator.shared.location.path.last?.title ?? "overview")" }
                if !reacts, target.name.hasPrefix("Back to") {
                    // Is the app stuck, or only its picture? Back is safe to click.
                    let before = Navigator.shared.location
                    let point = NSPoint(x: target.frame.midX, y: target.frame.midY)
                    send(.leftMouseDown, at: point, in: window)
                    send(.leftMouseUp, at: point, in: window)
                    try? await Task.sleep(for: .milliseconds(900))
                    print("STUCK? a real click on \(target.name): \(Navigator.shared.location == before ? "nothing happened" : "went back"); last reaction: \(lastGood); buttons down \(NSEvent.pressedMouseButtons); reduce motion \(NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)")
                    if Navigator.shared.location != before { Navigator.shared.forward() }
                    try? await Task.sleep(for: .milliseconds(900))
                }
                if reacts, !inside { framework.insert(key) }
            }
        }
        return (works.count, works.filter { !$0.value }.keys.sorted())
    }

    /// Real clicks on Project Build Files, at several places of the list: the
    /// name of a project opens it, a folder's tick changes the selection by
    /// one and back, and the name folds the project again.
    private static func projectClicks(in window: NSWindow) async -> [String] {
        guard let content = window.contentView,
              let scroll = scrollViews(in: content).max(by: { $0.frame.width < $1.frame.width }), let document = scroll.documentView else { return [] }
        func click(_ frame: CGRect) async {
            let point = NSPoint(x: frame.midX, y: frame.midY)
            send(.leftMouseDown, at: point, in: window)
            send(.leftMouseUp, at: point, in: window)
            try? await Task.sleep(for: .milliseconds(450))
        }
        func rows(_ part: String) -> [Target] {
            let sight = scroll.convert(scroll.contentView.frame, to: nil).insetBy(dx: 0, dy: 90)
            return targets(in: window).filter { $0.name.contains(part) && sight.contains($0.frame) }.sorted { $0.frame.midY > $1.frame.midY }
        }
        var lines: [String] = []
        for part in [0.06, 0.3, 0.6, 0.9] {
            scroll.contentView.scroll(to: NSPoint(x: 0, y: (document.frame.height - scroll.contentView.bounds.height) * part))
            scroll.reflectScrolledClipView(scroll.contentView)
            try? await Task.sleep(for: .milliseconds(600))
            guard let project = rows("last active").first else { lines.append("clicks at \(Int(part * 100))%: no project in sight"); continue }
            await click(project.frame)
            // Its arrow says what a press would do now.
            func arrow(_ word: String) -> Target? {
                let name = project.name.prefix { $0 != "," }
                return rows("\(word) \(name)").min { abs($0.frame.midY - project.frame.midY) < abs($1.frame.midY - project.frame.midY) }
            }
            let opened = arrow("Fold")
            var ticked: [String] = []
            for row in rows(" · ").filter({ !$0.name.contains("last active") }) {
                let start = SpaceStore.shared.purgeSelection
                await click(row.frame)
                let on = SpaceStore.shared.purgeSelection.symmetricDifference(start).count
                await click(row.frame)
                let off = SpaceStore.shared.purgeSelection.symmetricDifference(start).count
                ticked.append(on == 1 && off == 0 ? "ok" : "FAILED \(on),\(off)")
            }
            // Folded again with the arrow beside the name.
            await click(opened?.frame ?? .zero)
            let folded = arrow("Open") != nil
            let good = opened != nil && folded && !ticked.isEmpty && ticked.allSatisfy { $0 == "ok" }
            lines.append("clicks at \(Int(part * 100))%: \(good ? "ok" : "FAILED"), opened \(opened != nil), folded again \(folded), ticks \(ticked)")
        }
        return lines
    }

    /// Whether the button under the middle of `frame` shows that it is held down.
    private static func press(_ frame: CGRect, in window: NSWindow) async -> Bool {
        let point = NSPoint(x: frame.midX, y: frame.midY)
        // macOS does not draw a window that others cover, so nothing would dim.
        let visible = window.occlusionState.contains(.visible)
        // The corner of the window: nothing to press there.
        let away = NSPoint(x: 3, y: 3)
        send(.mouseMoved, at: point, in: window)
        // What hovering changes is not an answer to the press: let it settle.
        var before = picture(of: frame, in: window)
        for _ in 0..<8 {
            try? await Task.sleep(for: .milliseconds(90))
            let next = picture(of: frame, in: window)
            if next == before { break }
            before = next
        }
        send(.leftMouseDown, at: point, in: window)
        var reacts = false
        for wait in [50, 100, 200, 300] where !reacts {
            try? await Task.sleep(for: .milliseconds(wait))
            reacts = picture(of: frame, in: window) != before
        }
        tally["\(visible ? "visible" : "covered") \(reacts ? "reacted" : "dead")", default: 0] += 1
        if !reacts {
            print("dead at \(Int(frame.midX)),\(Int(frame.midY)): visible \(window.occlusionState.contains(.visible)), sheet \(window.attachedSheet != nil), modal \(NSApp.modalWindow != nil), hit \(window.contentView?.superview?.hitTest(point).map { String(describing: Swift.type(of: $0)).prefix(50) } ?? "none")")
        }
        if !reacts, let folder = SmokeTest.directory, let view = window.contentView,
           let image = view.bitmapImageRepForCachingDisplay(in: view.convert(frame.insetBy(dx: -60, dy: -20), from: nil)) {
            view.cacheDisplay(in: view.convert(frame.insetBy(dx: -60, dy: -20), from: nil), to: image)
            try? image.representation(using: .png, properties: [:])?.write(to: folder.appendingPathComponent("dead-\(Int(frame.midX))-\(Int(frame.midY)).png"))
        }
        send(.leftMouseDragged, at: away, in: window)
        try? await Task.sleep(for: .milliseconds(20))
        send(.leftMouseUp, at: away, in: window)
        try? await Task.sleep(for: .milliseconds(20))
        return reacts
    }

    /// What was pressed outside the page itself and works.
    private static var framework: Set<String> = []

    private static var lastGood = ""
    private static var tally: [String: Int] = [:]

    /// Every press has its own number, as the system gives them.
    private static var number = 0

    private static func send(_ kind: NSEvent.EventType, at point: NSPoint, in window: NSWindow) {
        if kind == .leftMouseDown { number += 1 }
        guard let event = NSEvent.mouseEvent(
            with: kind, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, eventNumber: number, clickCount: kind == .mouseMoved ? 0 : 1,
            pressure: kind == .leftMouseDown || kind == .leftMouseDragged ? 1 : 0
        ) else { return }
        window.sendEvent(event)
    }

    private static func picture(of frame: CGRect, in window: NSWindow) -> Data? {
        guard let view = window.contentView else { return nil }
        let rect = view.convert(frame, from: nil).integral.intersection(view.bounds)
        guard !rect.isEmpty, let image = view.bitmapImageRepForCachingDisplay(in: rect) else { return nil }
        view.cacheDisplay(in: rect, to: image)
        return image.tiffRepresentation
    }

    /// The buttons VoiceOver finds, in the window's coordinates. Menus and
    /// pickers are the system's own and open at a press, so they are left out.
    private static func targets(in window: NSWindow) -> [Target] {
        guard let content = window.contentView else { return [] }
        var found: [Target] = []
        // SwiftUI's entries answer the accessibility methods without declaring
        // the protocol, so they are asked by name.
        func ask(_ object: NSObject, _ what: String) -> Any? {
            object.responds(to: NSSelectorFromString(what)) ? object.value(forKey: what) : nil
        }
        func walk(_ object: NSObject, depth: Int) {
            guard depth < 60 else { return }
            if ask(object, "accessibilityRole") as? String == NSAccessibility.Role.button.rawValue, !(object is NSButton),
               ask(object, "isAccessibilityEnabled") as? Bool != false,
               let screen = ask(object, "accessibilityFrame") as? NSRect {
                let frame = window.convertFromScreen(screen)
                if frame.width >= 4, frame.height >= 4, content.bounds.contains(CGPoint(x: frame.midX, y: frame.midY)) {
                    let name = ["accessibilityLabel", "accessibilityTitle", "accessibilityHelp"]
                        .compactMap { ask(object, $0) as? String }.first { !$0.isEmpty } ?? "no name"
                    found.append(Target(name: String(name.prefix(60)), frame: frame))
                }
            }
            for child in ask(object, "accessibilityChildren") as? [NSObject] ?? [] { walk(child, depth: depth + 1) }
        }
        walk(content, depth: 0)
        return found
    }

    private static func scrollViews(in view: NSView) -> [NSScrollView] {
        (view as? NSScrollView).map { [$0] } ?? view.subviews.flatMap { scrollViews(in: $0) }
    }
}
