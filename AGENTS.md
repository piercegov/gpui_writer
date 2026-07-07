# gpui_writer

Lightweight writing app for web novels, built with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) (Zed's UI framework) and [gpui-component](https://github.com/longbridge/gpui-component) for widgets. Deliberately writing-focused: no LSP, no code features.

## Build & run

```sh
cargo build        # debug build
cargo run          # launches the app window
```

There are no tests yet. Verifying changes means launching the app and exercising it — for visual behavior (rendering, focus, caret), ask Pierce to check rather than relying on screenshots; his multi-monitor setup has mixed scales that make screenshot coordinate math unreliable.

## Critical: dependency pinning (do not "simplify" back to crates.io)

`gpui`, `gpui_platform`, and `gpui-component` MUST come from git (see `Cargo.toml`), not crates.io:

- crates.io `gpui 0.2.2` has a Blade/Vulkan swapchain bug on this machine (niri compositor + NVIDIA RTX 5090): the window renders exactly one frame and never redraws, while input keeps working invisibly. Same bug as zed-industries/zed#44814 / #40481. Zed's git main has the fix.
- `gpui-component` git main tracks zed git main; the published 0.5.x only supports gpui 0.2.x.
- The newer gpui split platform code into the `gpui_platform` crate: apps bootstrap with `gpui_platform::application().run(...)` (there is no `gpui::Application::new()` anymore).
- `Cargo.lock` pins working revs of both git repos. `cargo update` on these deps risks API churn (gpui is pre-1.0 and moves fast) — update deliberately, then build and hand to Pierce for a visual check.

## Architecture (single file: `src/main.rs`)

- `WriterApp` — the one root view. Owns the chapter list, current file path, and two `gpui_component::input::InputState` entities: a single-line title input and the multi-line body editor (`.multi_line(true).soft_wrap(true).searchable(true)` — `searchable` provides the built-in Ctrl+F search bar).
- Window tree: `Root` (gpui-component's required top-level view) wraps `WriterApp`.
- Dirty tracking: no flags — `is_dirty()` compares live input values against `saved_title`/`saved_body` snapshots; subscriptions to `InputEvent::Change` just call `cx.notify()`. Don't switch this to an event-set dirty flag: `set_value` emits `Change` asynchronously (during effect flush), so a flag gets corrupted on programmatic loads.
- Actions (bound globally in `main()`, handled via `.on_action` on the root div): `SaveChapter` (Ctrl+S), `NewChapter` (Ctrl+N), `ToggleFocusMode` (Ctrl+Shift+F), `ToggleSidebar` (Ctrl+B, also `«`/`»` buttons), `FontSizeUp`/`FontSizeDown`/`FontSizeReset` (Ctrl+=/Ctrl+-/Ctrl+0).
- Autosave: edits arm a 2.5s debounced timer (`schedule_autosave`, generation-counter invalidation); it skips blank chapters. Cross-chapter search filters the sidebar against `Chapter::search_text` (lowercased title+body, rebuilt on `rescan`).
- Layout prefs (focus mode, sidebar collapsed, font size) and the last-opened chapter persist to `~/Documents/gpui_writer/.state.json` (`PersistedState`), written eagerly on every change.

## Data model

- Chapters are markdown files in `~/Documents/gpui_writer/`, one file per chapter.
- Format: `# Title` heading, blank line, body. Files without a heading fall back to the filename stem as title.
- Filename is a slug of the title; retitling moves the file to the new slug on save (old file removed).
- Auto-save on chapter switch and on New; there is intentionally no "discard changes" path in P0.
- Chapter list sorts alphabetically by title (known limitation: "Chapter 10" sorts before "Chapter 2").
