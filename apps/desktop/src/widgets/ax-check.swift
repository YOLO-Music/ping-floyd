// The Mac half of uia-check.ps1: reads the demo window's NSAccessibility tree (what VoiceOver reads)
// and operates each widget through it, plus the text field's cmd- keys. tests/ax.rs builds this as a
// dylib and loads it into widgets_demo with DYLD_INSERT_LIBRARIES: in-process, because AXUIElement
// from outside needs the Accessibility permission (a system setting). Prints ok/FAIL/GAP lines and
// exits the demo with 1 on any FAIL. GAP lines are known limits, not failures.
import AppKit

typealias El = NSAccessibilityProtocol
var failed: Int32 = 0
func check(_ ok: Bool, _ msg: String) {
    print(ok ? "ok   \(msg)" : "FAIL \(msg)")
    if !ok { failed = 1 }
}
func kids(_ e: El?) -> [El] { (e?.accessibilityChildren() ?? []).compactMap { $0 as? El } }
func all(_ e: El) -> [El] { [e] + kids(e).flatMap(all) }
func text(_ v: Any?) -> String { v.map { "\($0)" } ?? "-" }
func line(_ e: El) -> String {
    "\(text(e.accessibilityRole()?.rawValue)) title=\(text(e.accessibilityTitle())) value=\(text(e.accessibilityValue())) selected=\(e.isAccessibilitySelected())"
}
func dump(_ e: El, _ depth: Int = 0) {
    print(String(repeating: "  ", count: depth) + line(e))
    kids(e).forEach { dump($0, depth + 1) }
}

var win: NSWindow?
var view: NSView? // the AX root; GPUI's own view, the NSTextInputClient, is a subview of it
// Names arrive as AXTitle, but AccessKit puts a list row's name in AXValue.
func find(_ role: NSAccessibility.Role, _ name: String) -> El? {
    view.flatMap(all)?.first {
        $0.accessibilityRole() == role && ($0.accessibilityTitle() == name || $0.accessibilityValue() as? String == name)
    }
}
func value(_ e: El?) -> String { text(e?.accessibilityValue()) }
func number(_ e: El?) -> Double? { (e?.accessibilityValue() as? NSNumber)?.doubleValue }
let setValue = #selector(NSAccessibilityProtocol.setAccessibilityValue(_:))
let setSelected = #selector(NSAccessibilityProtocol.setAccessibilitySelected(_:))

// A cmd- key press, sent through NSApp as the window server delivers it.
func cmd(_ ch: String, _ keyCode: UInt16) {
    for type in [NSEvent.EventType.keyDown, .keyUp] {
        if let w = win, let ev = NSEvent.keyEvent(
            with: type, location: .zero, modifierFlags: .command, timestamp: 0, windowNumber: w.windowNumber,
            context: nil, characters: ch, charactersIgnoringModifiers: ch, isARepeat: false, keyCode: keyCode)
        {
            NSApp.sendEvent(ev)
        }
    }
}

// The test copies and cuts through the real clipboard: keep the user's and put it back.
// shortcut: a crash or Ctrl-C during the cmd-key steps (~2 s) leaves "Ping" on the clipboard; fine for a by-hand test.
let pb = NSPasteboard.general
var saved: [NSPasteboardItem] = []
func saveClipboard() {
    saved = (pb.pasteboardItems ?? []).map { item in
        let copy = NSPasteboardItem()
        for t in item.types { if let d = item.data(forType: t) { copy.setData(d, forType: t) } }
        return copy
    }
    pb.clearContents()
}
func restoreClipboard() {
    pb.clearContents()
    pb.writeObjects(saved)
}

let field = { find(.textField, "Name") }
let volume = { find(.slider, "Volume") }
let presets = { find(.list, "Presets") }
let rows = { find(.list, "Rows") }

// Each step runs after the app has had time to handle the previous one and redraw.
var steps: [() -> Void] = [
    {
        // GPUI builds the tree only on display frames: locked or asleep, every redraw check would fail falsely
        let locked = (CGSessionCopyCurrentDictionary() as? [String: Any])?["CGSSessionScreenIsLocked"] as? Bool == true
        if locked || CGDisplayIsAsleep(CGMainDisplayID()) != 0 {
            print("FAIL screen locked or display asleep: no frames, so no results. Unlock and rerun.")
            exit(1)
        }
        win = NSApp.windows.first { $0.title == "Widgets demo" }
        view = win?.contentView
        check(view != nil, "window 'Widgets demo' found")
        NSApp.activate(ignoringOtherApps: true)
        win?.makeKeyAndOrderFront(nil)
        _ = view?.accessibilityChildren() // the first AX read turns AccessKit on; the tree comes with the next frame
    },
    {
        print("--- AX tree ---")
        if let v = view { dump(v) }
        print("---")
        check(NSApp.keyWindow == win, "demo window is key (cmd- keys reach it)")
        // text field: role, name, value; typing and the cmd- keys
        let t = field()
        check(t != nil, "text field 'Name' exposed with role AXTextField")
        check(value(t) == "", "text field starts empty (\(value(t)))")
        check(t?.isAccessibilityFocused() == true, "text field has AX focus (the demo focuses it)")
        if let t, !t.isAccessibilitySelectorAllowed(setValue) { print("GAP  text field AXValue is read-only") }
        if let t, !t.isAccessibilitySelectorAllowed(#selector(NSAccessibilityProtocol.accessibilityNumberOfCharacters)) {
            print("GAP  text field has no text ranges: no caret, selection or per-character reading")
        }
        print("info text field placeholder=\(text(t?.accessibilityPlaceholderValue()))")
        saveClipboard()
        // what typing or an input method does
        (view?.subviews.first { $0 is NSTextInputClient } as? NSTextInputClient)?.insertText("Ping", replacementRange: NSRange(location: NSNotFound, length: 0))
    },
    {
        check(value(field()) == "Ping", "typed 'Ping' -> AXValue \(value(field()))")
        cmd("a", 0)
        cmd("c", 8)
    },
    {
        check(pb.string(forType: .string) == "Ping", "cmd-a, cmd-c copies 'Ping' (\(text(pb.string(forType: .string))))")
        cmd("x", 7)
    },
    {
        check(value(field()) == "", "cmd-x cuts it (AXValue \(value(field())))")
        cmd("v", 9)
        cmd("v", 9)
    },
    {
        check(value(field()) == "PingPing", "cmd-v twice pastes it twice (AXValue \(value(field())))")
        restoreClipboard()
        // slider: role, name, range, AXValue set 50 -> 80, increment, decrement
        let s = volume()
        check(s != nil, "slider 'Volume' exposed with role AXSlider")
        check(number(s) == 50 && (s?.accessibilityMinValue() as? NSNumber) == 0 && (s?.accessibilityMaxValue() as? NSNumber) == 100,
              "slider range 0..100 value 50 (\(value(s)))")
        check(s?.isAccessibilitySelectorAllowed(setValue) == true, "slider AXValue is settable")
        s?.setAccessibilityValue(NSNumber(value: 80))
    },
    {
        check(number(volume()) == 80, "slider set AXValue 80 -> \(value(volume()))")
        _ = volume()?.accessibilityPerformIncrement()
    },
    {
        check(number(volume()) == 85, "slider AXIncrement -> \(value(volume()))")
        _ = volume()?.accessibilityPerformDecrement()
    },
    {
        check(number(volume()) == 80, "slider AXDecrement -> \(value(volume()))")
        // plain list: role, names, selection
        let l = presets()
        check(l != nil, "list 'Presets' exposed with role AXList")
        let names = kids(l).map { value($0) }
        check(names == ["Clean", "Crunch", "Lead"], "list rows named \(names)")
        check(kids(l).allSatisfy { !$0.isAccessibilitySelected() }, "no row selected yet")
        let crunch = find(.staticText, "Crunch")
        check(crunch?.isAccessibilitySelectorAllowed(setSelected) == true, "row 'Crunch' AXSelected is settable")
        crunch?.setAccessibilitySelected(true)
    },
    {
        let sel = kids(presets()).map { $0.isAccessibilitySelected() }
        check(sel == [false, true, false], "set AXSelected on 'Crunch' selects it (\(sel))")
        let selectedRows = (presets()?.accessibilitySelectedRows() ?? []).compactMap { $0 as? El }.map { value($0) }
        check(selectedRows == ["Crunch"], "list AXSelectedRows \(selectedRows)")
        // virtual list: only the visible rows exist, with names
        let v = rows()
        check(v != nil, "virtual list 'Rows' exposed with role AXList")
        let n = kids(v).count
        check(n > 0 && n < 100, "virtual list exposes only visible rows (\(n) of 5000)")
        check(value(kids(v).first) == "Row 0", "first virtual row is 'Row 0' (\(value(kids(v).first)))")
        print("GAP  AccessKit's Mac adapter drops position-in-set and size-of-set: nothing says 'of 5000'")
        find(.staticText, "Row 0")?.setAccessibilitySelected(true)
    },
    {
        check(find(.staticText, "Row 0")?.isAccessibilitySelected() == true, "set AXSelected on 'Row 0' selects it")
        print("--- AX tree after ---")
        if let v = view { dump(v) }
        print(failed == 0 ? "AX RESULT: PASS" : "AX RESULT: FAIL")
        exit(failed)
    },
]
func next() {
    guard !steps.isEmpty else { return }
    steps.removeFirst()()
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.5, execute: next)
}

// Linked with `-init _ax_check_start`: runs when the dylib loads, before the app's main.
@_cdecl("ax_check_start") public func start() {
    setvbuf(stdout, nil, _IOLBF, 0)
    DispatchQueue.main.asyncAfter(deadline: .now() + 5, execute: next) // first frame
}
