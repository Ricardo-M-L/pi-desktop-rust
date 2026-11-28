This is the Rust source and normalized Cargo manifest of egui-winit 0.33.3,
from egui commit 44cdd653e2317d300fb8a6c9c36b03f23991e803. The upstream
licenses are included alongside this file.

The keyboard adapter emits one empty egui::Event::Paste on the initial paste
keypress when the clipboard offers no text. A focused native composer uses the
event to request images, files and HTML. The upstream integration already
consumes that keypress, so the application cannot recognize the original chord
after modifiers have been released. Nonempty text follows the upstream path.

The focused terminal registers its pane each frame. On Windows and Linux it
receives ordinary Ctrl+C, Ctrl+X and Ctrl+V as keys. Shifted copy/paste still
use the clipboard, as do the standard shortcuts in text fields. On Windows the
adapter forwards printable AltGr text produced by the active keyboard layout.
