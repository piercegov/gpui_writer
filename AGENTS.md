# gpui_writer

Lightweight writing app for web novels, built with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) (Zed's UI framework) and [gpui-component](https://github.com/longbridge/gpui-component) for widgets. Deliberately writing-focused: no LSP, no code features.

## Build & run

```sh
cargo build        # debug build
cargo run          # launches the app window
```

There are no tests yet. Verifying changes means launching the app and exercising it — for visual behavior (rendering, focus, caret), ask Pierce to check rather than relying on screenshots; his multi-monitor setup has mixed scales that make screenshot coordinate math unreliable.

## Critical: dependency pinning (do not "simplify" back to crates.io)

`gpui`, `gpui_platform`, `gpui-component`, and `gpui-component-assets` MUST come from git (see `Cargo.toml`), not crates.io:

- crates.io `gpui 0.2.2` has a Blade/Vulkan swapchain bug on this machine (niri compositor + NVIDIA RTX 5090): the window renders exactly one frame and never redraws, while input keeps working invisibly. Same bug as zed-industries/zed#44814 / #40481. Zed's git main has the fix.
- `gpui-component` git main tracks zed git main; the published 0.5.x only supports gpui 0.2.x.
- The newer gpui split platform code into the `gpui_platform` crate: apps bootstrap with `gpui_platform::application().run(...)` (there is no `gpui::Application::new()` anymore).
- `gpui-component-assets` provides the SVG icons for title-bar window controls; it's loaded via `.with_assets(gpui_component_assets::Assets)` in `main()`. Without it, icon buttons render blank.
- `Cargo.lock` pins working revs of both git repos. `cargo update` on these deps risks API churn (gpui is pre-1.0 and moves fast) — update deliberately, then build and hand to Pierce for a visual check.

## gpui-component gotchas (learned the hard way)

- **Dialogs need a render layer in the app's root view.** `Root` does NOT render dialogs itself in the git version. `WriterApp::render` must keep `.children(Root::render_dialog_layer(window, cx))` as its last child or `window.open_alert_dialog(...)` silently does nothing (no error, no popup). Same applies to sheets/notifications if ever used (`render_sheet_layer`, `render_notification_layer`).
- **`Input` hardcodes a 1.25rem line height and size-based row height**, ignoring the text size styled onto it. Large text clips descenders (g/y/p). Fix by overriding via Styled (`.line_height(...)`, `.min_h(...)`) — user styles win because the component applies `refine_style` after its defaults. Note `Input::h()` is an inherent multi-line-only method that shadows Styled's `h()`; use `min_h` for single-line height.
- **Buttons stop click propagation**, so a `Button` inside a clickable sidebar row is safe — the row's `on_click` won't also fire.
- **Theme colors are globally mutable**: `Theme::change(mode, Some(window), cx)` switches light/dark, then `Theme::global_mut(cx)` derefs to `ThemeColor` for per-field overrides. The stock dark theme is pitch black; `apply_theme_mode()` in `main.rs` lifts all surfaces to a blue-gray palette (single place to tune). `theme.list` is a `ListSettings` struct, not a color.

## Architecture (single file: `src/main.rs`)

- `WriterApp` — the one root view. Owns the chapter list, current file path, and three `gpui_component::input::InputState` entities: single-line title input, multi-line body editor (`.multi_line(true).soft_wrap(true).searchable(true)` — `searchable` provides the built-in Ctrl+F search bar), and the sidebar search input.
- Window tree: `Root` (gpui-component's required top-level view) wraps `WriterApp`, whose render is: `TitleBar` (custom client-side decorations with min/max/close; requires `titlebar: Some(TitleBar::title_bar_options())` in `WindowOptions`), then body (sidebar + editor column + status bar), then the dialog layer.
- Dirty tracking: no flags — `is_dirty()` compares live input values against `saved_title`/`saved_body` snapshots; subscriptions to `InputEvent::Change` just call `cx.notify()` (+ arm autosave). Don't switch this to an event-set dirty flag: `set_value` emits `Change` asynchronously (during effect flush), so a flag gets corrupted on programmatic loads. `saved_title` stores the *raw* input value (may be empty), while the file gets an effective "Untitled" — keeps blank-title chapters from looping the autosave.
- Actions (bound globally in `main()`, handled via `.on_action` on the root element): `SaveChapter` (Ctrl+S), `NewChapter` (Ctrl+N), `ToggleFocusMode` (Ctrl+Shift+F), `ToggleSidebar` (Ctrl+B, also `«`/`»` buttons), `FontSizeUp`/`FontSizeDown`/`FontSizeReset` (Ctrl+=/Ctrl+-/Ctrl+0).
- Autosave: edits arm a 2.5s debounced timer (`schedule_autosave`, generation-counter invalidation); it skips blank chapters. Deleting a chapter also bumps the generation so a pending autosave can't resurrect the deleted file.
- Chapter deletion: `×` button per sidebar row → `confirm_delete_chapter` opens an `AlertDialog` via `window.open_alert_dialog`; the on_ok closure captures `Entity<WriterApp>` and calls back into `delete_chapter`. Deleting the current chapter falls back to the first remaining chapter or an empty editor.
- Cross-chapter search filters the sidebar against `Chapter::search_text` (lowercased title+body, rebuilt on `rescan`) — unsaved edits aren't searchable until autosave lands.
- Status bar: save state (`save_error: Option<String>` holds the full user-facing message) / word count / font size / dark mode (`☾`/`☀`) / focus mode controls.
- Prefs (focus mode, sidebar collapsed, dark mode, font size) and the last-opened chapter persist to `~/Documents/gpui_writer/.state.json` (`PersistedState`), written eagerly on every change.

## Data model

- Chapters are markdown files in `~/Documents/gpui_writer/`, one file per chapter.
- Format: `# Title` heading, blank line, body. Files without a heading fall back to the filename stem as title.
- Filename is a slug of the title; retitling moves the file to the new slug on save (old file removed). Slug collisions get `-2`, `-3`, … suffixes.
- Chapter list sorts by `natural_cmp` (case-insensitive, digit runs compare numerically, so "Chapter 2" < "Chapter 10").
- Auto-save on chapter switch, on New, and debounced while typing; there is intentionally no "discard changes" path — deleting the chapter is the only way to drop edits.
