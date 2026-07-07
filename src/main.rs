use std::fs;
use std::path::PathBuf;

use gpui::{
    App, Bounds, Context, Entity, FontWeight, KeyBinding, SharedString, Window, WindowBounds,
    WindowOptions, actions, div, prelude::*, px, size,
};
use gpui_component::{
    ActiveTheme as _, Root, Sizable as _,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};

actions!(writer, [SaveChapter, NewChapter]);

struct Chapter {
    title: SharedString,
    path: PathBuf,
}

struct WriterApp {
    dir: PathBuf,
    chapters: Vec<Chapter>,
    current_path: Option<PathBuf>,
    title_input: Entity<InputState>,
    editor: Entity<InputState>,
    saved_title: SharedString,
    saved_body: SharedString,
}

impl WriterApp {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dir = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Documents")
            .join("gpui_writer");
        fs::create_dir_all(&dir).expect("failed to create story directory");

        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("Chapter title"));
        let editor = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .soft_wrap(true)
                .searchable(true)
                .placeholder("Start writing…")
        });

        // Re-render on edits so the dirty indicator and word count stay current.
        cx.subscribe(&title_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&editor, |_, _, event: &InputEvent, cx| {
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
            saved_title: SharedString::default(),
            saved_body: SharedString::default(),
        };
        this.rescan();
        if let Some(path) = this.chapters.first().map(|c| c.path.clone()) {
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
                    let (title, _) = parse_markdown(&content, &path);
                    self.chapters.push(Chapter {
                        title: title.into(),
                        path,
                    });
                }
            }
        }
        self.chapters
            .sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    }

    fn load(&mut self, path: &PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(content) = fs::read_to_string(path) else {
            return;
        };
        let (title, body) = parse_markdown(&content, path);
        self.title_input
            .update(cx, |state, cx| state.set_value(title.clone(), window, cx));
        self.editor
            .update(cx, |state, cx| state.set_value(body.clone(), window, cx));
        self.saved_title = title.into();
        self.saved_body = body.into();
        self.current_path = Some(path.clone());
        self.editor.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut title = self.title_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            title = "Untitled".to_string();
            self.title_input
                .update(cx, |state, cx| state.set_value(title.clone(), window, cx));
        }
        let body = self.editor.read(cx).value();
        let content = format!("# {}\n\n{}", title, body);

        let target = self.unique_path(&slugify(&title));
        if let Err(err) = fs::write(&target, content) {
            eprintln!("failed to save {}: {}", target.display(), err);
            return;
        }
        // Title changed -> the file moved to a new slug; drop the old file.
        if let Some(old) = &self.current_path {
            if old != &target {
                let _ = fs::remove_file(old);
            }
        }
        self.current_path = Some(target);
        self.saved_title = title.into();
        self.saved_body = body;
        self.rescan();
        cx.notify();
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
    }

    fn open_chapter(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_dirty(cx) {
            self.save(window, cx);
        }
        if let Some(path) = self.chapters.get(ix).map(|c| c.path.clone()) {
            self.load(&path, window, cx);
        }
    }

    fn new_chapter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_dirty(cx) {
            self.save(window, cx);
        }
        self.current_path = None;
        self.saved_title = SharedString::default();
        self.saved_body = SharedString::default();
        self.title_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.editor
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.title_input
            .update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    fn on_save(&mut self, _: &SaveChapter, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    fn on_new(&mut self, _: &NewChapter, window: &mut Window, cx: &mut Context<Self>) {
        self.new_chapter(window, cx);
    }

    fn render_sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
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
                        Button::new("new-chapter")
                            .label("New")
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_chapter(window, cx);
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("chapter-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_2()
                    .gap_1()
                    .children(self.chapters.iter().enumerate().map(|(ix, chapter)| {
                        let active = Some(&chapter.path) == self.current_path.as_ref();
                        div()
                            .id(ix)
                            .px_2()
                            .py_1p5()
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
                            .child(chapter.title.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_chapter(ix, window, cx);
                            }))
                    })),
            )
    }

    fn render_status_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let words = self.editor.read(cx).value().split_whitespace().count();
        let status = if self.is_dirty(cx) {
            "Unsaved changes — Ctrl+S to save"
        } else {
            "Saved"
        };
        h_flex()
            .px_8()
            .py_1p5()
            .justify_between()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(status)
            .child(format!("{words} words"))
    }
}

impl Render for WriterApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_new))
            .child(self.render_sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .child(
                        div().px_8().pt_6().pb_2().child(
                            Input::new(&self.title_input)
                                .appearance(false)
                                .text_size(px(28.))
                                .font_weight(FontWeight::BOLD),
                        ),
                    )
                    .child(
                        div().flex_1().px_8().pb_4().min_h_0().child(
                            Input::new(&self.editor)
                                .h_full()
                                .appearance(false)
                                .text_size(px(16.)),
                        ),
                    )
                    .child(self.render_status_bar(cx)),
            )
    }
}

/// Split a markdown file into (title, body). The title is the leading `# ` heading
/// if present, otherwise the file stem; the body is everything after it.
fn parse_markdown(content: &str, path: &PathBuf) -> (String, String) {
    let mut lines = content.lines();
    if let Some(first) = lines.next() {
        if let Some(title) = first.strip_prefix("# ") {
            let rest: Vec<&str> = lines.collect();
            let skip = rest
                .iter()
                .take_while(|line| line.trim().is_empty())
                .count();
            return (title.trim().to_string(), rest[skip..].join("\n"));
        }
    }
    let title = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "Untitled".to_string());
    (title, content.to_string())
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

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        gpui_component::init(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-s", SaveChapter, None),
            KeyBinding::new("ctrl-n", NewChapter, None),
        ]);
        cx.activate(true);

        let bounds = Bounds::centered(None, size(px(1100.), px(750.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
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
