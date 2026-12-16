import CoreGraphics
let d = CGSessionCopyCurrentDictionary() as? [String: Any] ?? [:]
print("locked:", d["CGSSessionScreenIsLocked"] ?? "no key", "onConsole:", d["kCGSSessionOnConsoleKey"] ?? "?")
print("main display asleep:", CGDisplayIsAsleep(CGMainDisplayID()) != 0, "active displays:", { var n: UInt32 = 0; CGGetActiveDisplayList(0, nil, &n); return n }())
