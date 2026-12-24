# Veyra Notes

Native Rust/Wayland Notes client for the nested Veyra session. It shares window chrome, font rendering, hit regions, and the light/dark palette with the native Settings app.

Click the editor and type. Enter starts a new line, Backspace removes the last Unicode scalar, Ctrl+A selects the entire note, and Ctrl+S saves explicitly. Unsaved edits are not saved on close. This first slice has one note and a caret at the end of the document; it does not implement arbitrary caret placement, IME, or a clipboard integration.

`VEYRA_SESSION_THEME_FILE` connects Notes to the running Veyra session theme. Notes redraws on Settings theme changes without restarting or touching the note. Auto takes the Veyra theme hint (`VEYRA_SYSTEM_THEME`); no setting is changed outside Veyra. With `VEYRA_NOTES_TRACE=1`, the client prints load/save status and size, without including note contents. For tests, provide a temporary `XDG_DATA_HOME`.
