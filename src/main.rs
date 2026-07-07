use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Entity, FontWeight, KeyBinding, SharedString, Window, WindowBounds,
    WindowOptions, actions, div, prelude::*, px, rgb, size,
};
use gpui_component::{
    ActiveTheme as _, Root, Sizable as _, Theme, ThemeMode, TitleBar, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use serde::{Deserialize, Serialize};

actions!(
    writer,
    [
        SaveChapter,
        NewChapter,
        ToggleFocusMode,
        ToggleSidebar,
        FontSizeUp,
        FontSizeDown,
        FontSizeReset
    ]
);

const AUTOSAVE_DELAY: Duration = Duration::from_millis(2500);
/// Separates the chapter body from its notes inside the saved markdown.
/// Deliberately more than a bare `---` so ordinary prose can't trigger it.
const NOTES_MARKER: &str = "\n\n---\n\n## Notes\n\n";
const DEFAULT_FONT_SIZE: f32 = 16.0;
const FOCUS_MODE_WIDTH: f32 = 760.0;

/// Per-user app state, stored as `.state.json` next to the chapters.
#[derive(Serialize, Deserialize, Default)]
struct PersistedState {
    last_chapter: Option<PathBuf>,
    font_size: Option<f32>,
    focus_mode: Option<bool>,
    sidebar_collapsed: Option<bool>,
    dark_mode: Option<bool>,
    notes_collapsed: Option<bool>,
}

impl PersistedState {
    fn path(dir: &Path) -> PathBuf {
        dir.join(".state.json")
    }

    fn load(dir: &Path) -> Self {
        fs::read_to_string(Self::path(dir))
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }
}

struct Chapter {
    title: SharedString,
    path: PathBuf,
    /// Lowercased title + body, used for cross-chapter search.
    search_text: String,
}

struct WriterApp {
    dir: PathBuf,
    chapters: Vec<Chapter>,
    current_path: Option<PathBuf>,
    title_input: Entity<InputState>,
    editor: Entity<InputState>,
    notes_input: Entity<InputState>,
    search_input: Entity<InputState>,
    saved_title: SharedString,
    saved_body: SharedString,
    saved_notes: SharedString,
    save_error: Option<String>,
    focus_mode: bool,
    sidebar_collapsed: bool,
    notes_collapsed: bool,
    dark_mode: bool,
    font_size: f32,
    autosave_gen: usize,
}

impl WriterApp {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dir = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Documents")
            .join("gpui_writer");
        fs::create_dir_all(&dir).expect("failed to create story directory");
        let state = PersistedState::load(&dir);
        if state.dark_mode.unwrap_or(false) {
            apply_theme_mode(true, window, cx);
        }

        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("Chapter title"));
        let editor = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .soft_wrap(true)
                .searchable(true)
                .placeholder("Start writing…")
        });
        let notes_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .soft_wrap(true)
                .placeholder("Notes about this chapter (kept out of the manuscript)…")
        });
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search chapters…"));

        // Edits: re-render (dirty indicator, word count) and arm the autosave timer.
        for input in [&title_input, &editor, &notes_input] {
            cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.schedule_autosave(window, cx);
                    cx.notify();
                }
            })
            .detach();
        }
        cx.subscribe(&search_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        let mut this = Self {
            dir,
            chapters: Vec::new(),
            current_path: None,
            title_input,
            editor,
            notes_input,
            search_input,
            saved_title: SharedString::default(),
            saved_body: SharedString::default(),
            saved_notes: SharedString::default(),
            save_error: None,
            focus_mode: state.focus_mode.unwrap_or(false),
            sidebar_collapsed: state.sidebar_collapsed.unwrap_or(false),
            notes_collapsed: state.notes_collapsed.unwrap_or(false),
            dark_mode: state.dark_mode.unwrap_or(false),
            font_size: state
                .font_size
                .unwrap_or(DEFAULT_FONT_SIZE)
                .clamp(10.0, 40.0),
            autosave_gen: 0,
        };
        this.rescan();

        let restore = state
            .last_chapter
            .filter(|path| this.chapters.iter().any(|c| &c.path == path))
            .or_else(|| this.chapters.first().map(|c| c.path.clone()));
        if let Some(path) = restore {
            this.load(&path, window, cx);
        } else {
            this.title_input
                .update(cx, |state, cx| state.focus(window, cx));
        }
        this
    }

    fn rescan(&mut self) {
        self.chapters.clear();
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "md") {
                    let content = fs::read_to_string(&path).unwrap_or_default();
                    let (title, body, notes) = parse_markdown(&content, &path);
                    self.chapters.push(Chapter {
                        search_text: format!(
                            "{}\n{}\n{}",
                            title.to_lowercase(),
                            body.to_lowercase(),
                            notes.to_lowercase()
                        ),
                        title: title.into(),
                        path,
                    });
                }
            }
        }
        self.chapters
            .sort_by(|a, b| natural_cmp(&a.title, &b.title));
    }

    fn persist_state(&self) {
        let state = PersistedState {
            last_chapter: self.current_path.clone(),
            font_size: Some(self.font_size),
            focus_mode: Some(self.focus_mode),
            sidebar_collapsed: Some(self.sidebar_collapsed),
            dark_mode: Some(self.dark_mode),
            notes_collapsed: Some(self.notes_collapsed),
        };
        if let Ok(json) = serde_json::to_string_pretty(&state) {
            let _ = fs::write(PersistedState::path(&self.dir), json);
        }
    }

    fn load(&mut self, path: &PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(content) = fs::read_to_string(path) else {
            return;
        };
        let (title, body, notes) = parse_markdown(&content, path);
        self.title_input
            .update(cx, |state, cx| state.set_value(title.clone(), window, cx));
        self.editor
            .update(cx, |state, cx| state.set_value(body.clone(), window, cx));
        self.notes_input
            .update(cx, |state, cx| state.set_value(notes.clone(), window, cx));
        self.saved_title = title.into();
        self.saved_body = body.into();
        self.saved_notes = notes.into();
        self.current_path = Some(path.clone());
        self.editor.update(cx, |state, cx| state.focus(window, cx));
        self.persist_state();
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw_title = self.title_input.read(cx).value();
        let title = {
            let trimmed = raw_title.trim();
            if trimmed.is_empty() {
                "Untitled"
            } else {
                trimmed
            }
            .to_string()
        };
        let body = self.editor.read(cx).value();
        let notes = self.notes_input.read(cx).value();
        let mut content = format!("# {}\n\n{}", title, body);
        if !notes.trim().is_empty() {
            content.push_str(NOTES_MARKER);
            content.push_str(&notes);
        }

        let target = self.unique_path(&slugify(&title));
        if let Err(err) = fs::write(&target, content) {
            self.save_error = Some(format!("Save failed: {err}"));
            cx.notify();
            return;
        }
        // Title changed -> the file moved to a new slug; drop the old file.
        if let Some(old) = &self.current_path {
            if old != &target {
                let _ = fs::remove_file(old);
            }
        }
        self.current_path = Some(target);
        self.saved_title = raw_title;
        self.saved_body = body;
        self.saved_notes = notes;
        self.save_error = None;
        self.rescan();
        self.persist_state();
        let _ = window;
        cx.notify();
    }

    /// Arm (or re-arm) the autosave timer; the pending timer is invalidated by
    /// bumping the generation, so only the last edit's timer actually fires.
    fn schedule_autosave(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.autosave_gen = self.autosave_gen.wrapping_add(1);
        let generation = self.autosave_gen;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            this.update_in(cx, |this, window, cx| {
                let blank = this.title_input.read(cx).value().trim().is_empty()
                    && this.editor.read(cx).value().trim().is_empty()
                    && this.notes_input.read(cx).value().trim().is_empty();
                if this.autosave_gen == generation && this.is_dirty(cx) && !blank {
                    this.save(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn unique_path(&self, slug: &str) -> PathBuf {
        let mut path = self.dir.join(format!("{slug}.md"));
        let mut n = 2;
        while path.exists() && Some(&path) != self.current_path.as_ref() {
            path = self.dir.join(format!("{slug}-{n}.md"));
            n += 1;
        }
        path
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.title_input.read(cx).value() != self.saved_title
            || self.editor.read(cx).value() != self.saved_body
            || self.notes_input.read(cx).value() != self.saved_notes
    }

    fn open_chapter(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_dirty(cx) {
            self.save(window, cx);
        }
        self.load(&path, window, cx);
    }

    fn new_chapter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_dirty(cx) {
            self.save(window, cx);
        }
        self.current_path = None;
        self.saved_title = SharedString::default();
        self.saved_body = SharedString::default();
        self.saved_notes = SharedString::default();
        self.title_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.editor
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.notes_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.title_input
            .update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    fn confirm_delete_chapter(
        &mut self,
        path: PathBuf,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            let path = path.clone();
            alert
                .title(SharedString::from(format!("Delete “{title}”?")))
                .description("The chapter file will be permanently deleted.")
                .confirm()
                .on_ok(move |_, window, cx| {
                    this.update(cx, |app, cx| app.delete_chapter(path.clone(), window, cx));
                    true
                })
        });
    }

    fn delete_chapter(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(err) = fs::remove_file(&path) {
            self.save_error = Some(format!("Delete failed: {err}"));
            cx.notify();
            return;
        }
        // Invalidate any pending autosave so it can't resurrect the file.
        self.autosave_gen = self.autosave_gen.wrapping_add(1);
        let was_current = self.current_path.as_ref() == Some(&path);
        self.save_error = None;
        self.rescan();
        if was_current {
            self.current_path = None;
            self.saved_title = SharedString::default();
            self.saved_body = SharedString::default();
            self.saved_notes = SharedString::default();
            if let Some(next) = self.chapters.first().map(|c| c.path.clone()) {
                self.load(&next, window, cx);
            } else {
                self.title_input
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.editor
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.notes_input
                    .update(cx, |state, cx| state.set_value("", window, cx));
                self.persist_state();
            }
        } else {
            self.persist_state();
        }
        cx.notify();
    }

    fn on_save(&mut self, _: &SaveChapter, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    fn on_new(&mut self, _: &NewChapter, window: &mut Window, cx: &mut Context<Self>) {
        self.new_chapter(window, cx);
    }

    fn on_toggle_focus(&mut self, _: &ToggleFocusMode, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_focus_mode(cx);
    }

    fn toggle_focus_mode(&mut self, cx: &mut Context<Self>) {
        self.focus_mode = !self.focus_mode;
        self.persist_state();
        cx.notify();
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sidebar(cx);
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        self.persist_state();
        cx.notify();
    }

    fn toggle_notes(&mut self, cx: &mut Context<Self>) {
        self.notes_collapsed = !self.notes_collapsed;
        self.persist_state();
        cx.notify();
    }

    fn toggle_dark_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dark_mode = !self.dark_mode;
        apply_theme_mode(self.dark_mode, window, cx);
        self.persist_state();
        cx.notify();
    }

    fn set_font_size(&mut self, font_size: f32, cx: &mut Context<Self>) {
        self.font_size = font_size.clamp(10.0, 40.0);
        self.persist_state();
        cx.notify();
    }

    fn render_sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let query = self.search_input.read(cx).value().trim().to_lowercase();
        let visible: Vec<_> = self
            .chapters
            .iter()
            .filter(|c| query.is_empty() || c.search_text.contains(&query))
            .collect();
        let searching = !query.is_empty();
        let total = self.chapters.len();
        let shown = visible.len();

        v_flex()
            .w(px(240.))
            .h_full()
            .flex_shrink_0()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().sidebar_foreground)
                            .child("Chapters"),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(Button::new("new-chapter").label("New").small().on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.new_chapter(window, cx);
                                }),
                            ))
                            .child(
                                Button::new("collapse-sidebar")
                                    .label("«")
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_sidebar(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .pb_2()
                    .child(Input::new(&self.search_input).cleanable(true).small()),
            )
            .when(searching, |this| {
                this.child(
                    div()
                        .px_3()
                        .pb_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{shown} of {total} chapters")),
                )
            })
            .child(
                v_flex()
                    .id("chapter-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_2()
                    .gap_1()
                    .children(visible.into_iter().enumerate().map(|(ix, chapter)| {
                        let active = Some(&chapter.path) == self.current_path.as_ref();
                        let path = chapter.path.clone();
                        let delete_path = chapter.path.clone();
                        let delete_title = chapter.title.clone();
                        div()
                            .id(ix)
                            .pl_2()
                            .pr_1()
                            .py_1()
                            .rounded_md()
                            .text_sm()
                            .text_color(cx.theme().sidebar_foreground)
                            .cursor_pointer()
                            .when(active, |this| {
                                this.bg(cx.theme().sidebar_accent)
                                    .text_color(cx.theme().sidebar_accent_foreground)
                            })
                            .when(!active, |this| {
                                this.hover(|this| this.bg(cx.theme().sidebar_accent.opacity(0.5)))
                            })
                            .child(
                                h_flex()
                                    .justify_between()
                                    .items_center()
                                    .gap_1()
                                    .child(div().flex_1().truncate().child(chapter.title.clone()))
                                    .child(
                                        Button::new(("delete-chapter", ix))
                                            .label("×")
                                            .ghost()
                                            .xsmall()
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.confirm_delete_chapter(
                                                    delete_path.clone(),
                                                    delete_title.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_chapter(path.clone(), window, cx);
                            }))
                    })),
            )
    }

    /// The chapter-notes pane below the editor, split off by a dashed rule —
    /// mirroring the `---` divider used in the saved markdown.
    fn render_notes(&self, cx: &Context<Self>) -> impl IntoElement {
        let collapsed = self.notes_collapsed;
        let has_notes = !self.notes_input.read(cx).value().trim().is_empty();
        let notes_size = (self.font_size * 0.9).round();
        v_flex()
            .w_full()
            .flex_shrink_0()
            .mt_2()
            .border_t_1()
            .border_dashed()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .id("notes-header")
                    .py_1()
                    .gap_1()
                    .items_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if collapsed { "▸" } else { "▾" })
                    .child("Chapter notes")
                    .when(collapsed && has_notes, |this| this.child("·").child("…"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_notes(cx))),
            )
            .when(!collapsed, |this| {
                this.child(
                    div().h(px(140.)).w_full().child(
                        Input::new(&self.notes_input)
                            .h_full()
                            .appearance(false)
                            .text_size(px(notes_size))
                            .line_height(px((notes_size * 1.5).round())),
                    ),
                )
            })
    }

    fn render_status_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let words = self.editor.read(cx).value().split_whitespace().count();
        let (status, is_error) = match (&self.save_error, self.is_dirty(cx)) {
            (Some(err), _) => (err.clone(), true),
            (None, true) => ("Unsaved — autosaving…".to_string(), false),
            (None, false) => ("Saved".to_string(), false),
        };

        h_flex()
            .px_4()
            .py_1()
            .justify_between()
            .items_center()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .when(is_error, |this| this.text_color(cx.theme().danger))
                    .child(status),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(format!("{words} words"))
                    .child(
                        Button::new("font-down")
                            .label("A−")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_font_size(this.font_size - 2.0, cx);
                            })),
                    )
                    .child(
                        Button::new("font-up")
                            .label("A+")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_font_size(this.font_size + 2.0, cx);
                            })),
                    )
                    .child(
                        Button::new("dark-mode")
                            .label(if self.dark_mode { "☀" } else { "☾" })
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_dark_mode(window, cx);
                            })),
                    )
                    .child(
                        Button::new("focus-mode")
                            .label(if self.focus_mode {
                                "Exit focus"
                            } else {
                                "Focus"
                            })
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_focus_mode(cx);
                            })),
                    ),
            )
    }
}

impl Render for WriterApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.focus_mode;
        let show_sidebar = !focus && !self.sidebar_collapsed;
        let chapter = self.title_input.read(cx).value();
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                TitleBar::new().child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if chapter.trim().is_empty() {
                            SharedString::from("GPUI Writer")
                        } else {
                            format!("{} — GPUI Writer", chapter.trim()).into()
                        }),
                ),
            )
            .child(self.render_body(show_sidebar, focus, cx))
            // Dialogs opened via WindowExt render into this layer; without it
            // open_alert_dialog() has nowhere to draw.
            .children(Root::render_dialog_layer(window, cx))
    }
}

impl WriterApp {
    fn render_body(
        &mut self,
        show_sidebar: bool,
        focus: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_new))
            .on_action(cx.listener(Self::on_toggle_focus))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(|this, _: &FontSizeUp, _, cx| {
                this.set_font_size(this.font_size + 2.0, cx);
            }))
            .on_action(cx.listener(|this, _: &FontSizeDown, _, cx| {
                this.set_font_size(this.font_size - 2.0, cx);
            }))
            .on_action(cx.listener(|this, _: &FontSizeReset, _, cx| {
                this.set_font_size(DEFAULT_FONT_SIZE, cx);
            }))
            .when(show_sidebar, |this| this.child(self.render_sidebar(cx)))
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .when(focus, |this| this.items_center())
                    .child(
                        h_flex()
                            .px_8()
                            .pt_6()
                            .pb_2()
                            .w_full()
                            .gap_2()
                            .items_center()
                            .when(focus, |this| this.max_w(px(FOCUS_MODE_WIDTH)))
                            .when(!focus && self.sidebar_collapsed, |this| {
                                this.child(
                                    Button::new("expand-sidebar")
                                        .label("»")
                                        .ghost()
                                        .small()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_sidebar(cx);
                                        })),
                                )
                            })
                            .child(
                                div().flex_1().child(
                                    // The input's built-in line height (1.25rem) and row height
                                    // clip descenders at large text sizes; override both.
                                    Input::new(&self.title_input)
                                        .appearance(false)
                                        .text_size(px(28.))
                                        .line_height(px(38.))
                                        .min_h(px(46.))
                                        .font_weight(FontWeight::BOLD),
                                ),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .px_8()
                            .pb_4()
                            .w_full()
                            .min_h_0()
                            .when(focus, |this| this.max_w(px(FOCUS_MODE_WIDTH)))
                            .child(
                                div().flex_1().min_h_0().w_full().child(
                                    Input::new(&self.editor)
                                        .h_full()
                                        .appearance(false)
                                        .text_size(px(self.font_size))
                                        .line_height(px((self.font_size * 1.6).round())),
                                ),
                            )
                            .child(self.render_notes(cx)),
                    )
                    .child(div().w_full().child(self.render_status_bar(cx))),
            )
    }
}

/// Switch light/dark and soften the stock dark theme, which is pitch black:
/// lift the main surfaces to a blue-tinted dark gray.
fn apply_theme_mode(dark: bool, window: &mut Window, cx: &mut App) {
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, Some(window), cx);
    if dark {
        let theme = Theme::global_mut(cx);
        theme.background = rgb(0x1F2127).into();
        theme.sidebar = rgb(0x191B20).into();
        theme.sidebar_border = rgb(0x2E3138).into();
        theme.sidebar_accent = rgb(0x2E3138).into();
        theme.title_bar = rgb(0x191B20).into();
        theme.title_bar_border = rgb(0x2E3138).into();
        theme.border = rgb(0x2E3138).into();
        theme.input = rgb(0x2E3138).into();
        theme.muted = rgb(0x2A2D34).into();
        theme.popover = rgb(0x24262D).into();
        theme.secondary = rgb(0x2A2D34).into();
        theme.secondary_hover = rgb(0x33373F).into();
        theme.secondary_active = rgb(0x3A3E47).into();
        theme.accent = rgb(0x2E3138).into();
    }
}

/// Split a markdown file into (title, body, notes). The title is the leading `# `
/// heading if present, otherwise the file stem; the notes are everything after the
/// last `NOTES_MARKER`; the body is everything in between. The notes split happens
/// on the raw text (before the blank-line skip below the heading) so an empty body
/// can't swallow the marker's newlines.
fn parse_markdown(content: &str, path: &Path) -> (String, String, String) {
    let content = if content.contains('\r') {
        content.replace("\r\n", "\n")
    } else {
        content.to_string()
    };
    let (front, notes) = match content.rfind(NOTES_MARKER) {
        Some(ix) => (
            &content[..ix],
            content[ix + NOTES_MARKER.len()..].to_string(),
        ),
        None => (content.as_str(), String::new()),
    };
    if let Some(after) = front.strip_prefix("# ") {
        let (title, mut body) = after.split_once('\n').unwrap_or((after, ""));
        // Skip the blank line(s) between the heading and the body.
        while let Some(nl) = body.find('\n') {
            if body[..nl].trim().is_empty() {
                body = &body[nl + 1..];
            } else {
                break;
            }
        }
        if body.trim().is_empty() {
            body = "";
        }
        return (title.trim().to_string(), body.to_string(), notes);
    }
    let title = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "Untitled".to_string());
    (title, front.to_string(), notes)
}

/// Case-insensitive ordering that compares digit runs numerically, so
/// "Chapter 2" sorts before "Chapter 10".
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a = a.to_lowercase();
    let b = b.to_lowercase();
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let da = a[si..i].trim_start_matches('0');
            let db = b[sj..j].trim_start_matches('0');
            let ord = da
                .len()
                .cmp(&db.len())
                .then_with(|| da.cmp(db))
                .then_with(|| (i - si).cmp(&(j - sj)));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ord = ab[i].cmp(&bb[j]);
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    (ab.len() - i).cmp(&(bb.len() - j))
}

fn slugify(title: &str) -> String {
    let mut slug = String::new();
    for c in title.to_lowercase().chars() {
        if c.is_alphanumeric() {
            slug.push(c);
        } else if (c.is_whitespace() || c == '-' || c == '_') && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "untitled".to_string()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(title: &str, body: &str, notes: &str) {
        let mut content = format!("# {}\n\n{}", title, body);
        if !notes.trim().is_empty() {
            content.push_str(NOTES_MARKER);
            content.push_str(notes);
        }
        let parsed = parse_markdown(&content, Path::new("x.md"));
        assert_eq!(
            parsed,
            (title.to_string(), body.to_string(), notes.to_string())
        );
    }

    #[test]
    fn parse_roundtrips() {
        roundtrip("Chapter 1", "Some prose.", "");
        roundtrip("Chapter 1", "Some prose.", "a note");
        roundtrip("Chapter 1", "prose with --- dashes\n\n---\n\nmore", "note");
        roundtrip("Chapter 1", "body ends blank\n\n", "multi\n\nline note");
        roundtrip("Chapter 1", "", "note on empty body");
    }

    #[test]
    fn parse_without_heading_or_notes() {
        assert_eq!(
            parse_markdown("just text", Path::new("stem.md")),
            ("stem".to_string(), "just text".to_string(), String::new())
        );
    }
}

fn main() {
    gpui_platform::application()
        .with_assets(gpui_component_assets::Assets)
        .run(|cx: &mut App| {
            gpui_component::init(cx);
            cx.bind_keys([
                KeyBinding::new("ctrl-s", SaveChapter, None),
                KeyBinding::new("ctrl-n", NewChapter, None),
                KeyBinding::new("ctrl-shift-f", ToggleFocusMode, None),
                KeyBinding::new("ctrl-b", ToggleSidebar, None),
                KeyBinding::new("ctrl-=", FontSizeUp, None),
                KeyBinding::new("ctrl--", FontSizeDown, None),
                KeyBinding::new("ctrl-0", FontSizeReset, None),
            ]);
            cx.activate(true);

            let bounds = Bounds::centered(None, size(px(1100.), px(750.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitleBar::title_bar_options()),
                    ..Default::default()
                },
                |window, cx| {
                    window.set_window_title("GPUI Writer");
                    let view = cx.new(|cx| WriterApp::new(window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .expect("failed to open window");
        });
}
