// Prints owner names of on-screen windows that look like the emoji & symbols picker.
import CoreGraphics
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list {
    let owner = w[kCGWindowOwnerName as String] as? String ?? ""
    if owner.contains("Character") || owner.contains("Emoji") || owner.contains("Palette") { print(owner) }
}
