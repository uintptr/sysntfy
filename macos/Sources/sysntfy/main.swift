import AppKit

let app = NSApplication.shared
// The app only keeps a weak reference to its delegate, so this variable keeps the delegate alive.
let delegate = AppDelegate()
app.delegate = delegate
app.run()
