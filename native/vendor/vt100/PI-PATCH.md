# Pi Desktop vt100 patch

The vendored source is the MIT-licensed vt100 0.16.2 release. Its crates.io archive SHA-256 is `054ff75fb8fa83e609e685106df4faeffdf3a735d3c74ebce97ec557d5d36fd9`.

In `src/screen.rs`, printing a double-width character in the final available column marks the preceding row as wrapped. This preserves xterm's logical text when searching or copying across the unused cell. Explicit carriage returns and line feeds retain their original meaning. The regression lives in `native/desktop/terminal/search.rs`.

The screen exposes its retained scrollback row count for the desktop scrollbar. It tracks focus-reporting requests (DEC 1004) and SGR pixel mouse encoding (DEC 1016), including mode serialization. Clearing mouse tracking or encoding and ignoring the obsolete UTF-8 mouse extension follow the version of xterm bundled with the reference app. Tests in `native/desktop/terminal_ui/pointer.rs` and `native/qa/terminal_pointer.py` exercise these changes.
