use std::collections::HashMap;
use std::time::Duration;

use chrono::{Local, Timelike};
use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, ClickEvent, Context, Div, Entity, FontWeight,
    PathPromptOptions, SharedString, Stateful, Task, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};

use super::native_window;
use super::text_input::TextInput;
use super::theme;
use super::tray::{Tray, TrayAction};
use crate::core::config::{AudioFormat, BITRATES, REDIRECT_URI, Settings};
use crate::core::engine::{Command, EngineState, Handle};
use crate::core::model::{SourceKind, TrackStatus};
use crate::core::{autostart, instance, updater};
use crate::i18n::t;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Library,
    Queue,
    Review,
    Settings,
}

pub struct Stash {
    engine: Handle,
    snap: EngineState,
    settings: Settings,
    tab: Tab,
    tray: Option<Tray>,
    window: Option<AnyWindowHandle>,
    client_id_input: Entity<TextInput>,
    review_inputs: HashMap<String, Entity<TextInput>>,
    update_available: Option<String>,
    updating: bool,
    last_schedule_check: Option<std::time::Instant>,
    _poll: Task<()>,
}

impl Stash {
    pub fn new(engine: Handle, settings: Settings, cx: &mut Context<Self>) -> Self {
        let client_id_input = cx.new(|cx| {
            let mut input = TextInput::new("e.g. 3f2a…", cx);
            input.set_text(settings.client_id.clone(), cx);
            input
        });
        let tray = match Tray::new() {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::warn!("tray unavailable: {e:#}");
                None
            }
        };
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                if this.update(cx, |s, cx| s.tick(cx)).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            snap: engine.snapshot(),
            engine,
            settings,
            tab: Tab::Library,
            tray,
            window: None,
            client_id_input,
            review_inputs: HashMap::new(),
            update_available: None,
            updating: false,
            last_schedule_check: None,
            _poll: poll,
        };
        this.check_updates(cx);
        this
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.snap = self.engine.snapshot();

        for track in &self.snap.review {
            if !self.review_inputs.contains_key(&track.spotify_id) {
                let input = cx.new(|cx| TextInput::new(t("review.paste"), cx));
                self.review_inputs.insert(track.spotify_id.clone(), input);
            }
        }
        let ids: Vec<String> = self.snap.review.iter().map(|t| t.spotify_id.clone()).collect();
        self.review_inputs.retain(|k, _| ids.contains(k));

        if let Some(tray) = &self.tray {
            tray.set_status(&self.status_line());
            match tray.poll() {
                Some(TrayAction::Open) => self.open_window(cx),
                Some(TrayAction::Sync) => self.engine.send(Command::Sync),
                Some(TrayAction::Quit) => cx.quit(),
                None => {}
            }
        }

        if instance::show_requested() {
            self.open_window(cx);
        }

        let due_check = self
            .last_schedule_check
            .is_none_or(|i| i.elapsed() > Duration::from_secs(60));
        if due_check {
            self.last_schedule_check = Some(std::time::Instant::now());
            if self.sync_due() {
                self.engine.send(Command::Sync);
            }
        }
        cx.notify();
    }

    /// Daily sync: run once the configured hour has passed today, or if the
    /// last sync is over 24h old (e.g. the computer was asleep).
    fn sync_due(&self) -> bool {
        if !self.settings.auto_sync || self.snap.running || self.snap.user.is_none() {
            return false;
        }
        let now = Local::now();
        match self.snap.last_sync {
            None => true,
            Some(last) => {
                let stale = now.signed_duration_since(last) > chrono::Duration::hours(24);
                let todays_slot = now.hour() >= self.settings.sync_hour && last.date_naive() < now.date_naive();
                stale || todays_slot
            }
        }
    }

    fn status_line(&self) -> String {
        if self.snap.running {
            if self.snap.queued > 0 {
                format!("{} {}/{}", t("sync.running"), self.snap.finished, self.snap.queued)
            } else {
                t("sync.running").to_string()
            }
        } else {
            let last = self
                .snap
                .last_sync
                .map(|d| d.format("%b %d, %H:%M").to_string())
                .unwrap_or_else(|| t("sync.never").to_string());
            format!("{}: {last}", t("sync.last"))
        }
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        if !self.settings.auto_update {
            return;
        }
        let task = cx.background_executor().spawn(async { updater::check().ok().flatten() });
        cx.spawn(async move |this, cx| {
            let v = task.await;
            let _ = this.update(cx, |s, cx| {
                s.update_available = v;
                cx.notify();
            });
        })
        .detach();
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        self.updating = true;
        let task = cx.background_executor().spawn(async { updater::install() });
        cx.spawn(async move |this, cx| match task.await {
            Ok(()) => updater::restart(),
            Err(e) => {
                let _ = this.update(cx, |s, cx| {
                    s.updating = false;
                    s.snap.error = Some(format!("Update failed: {e:#}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn open_window(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.window {
            if handle
                .update(cx, |_, window, _| {
                    native_window::unhide(window);
                    window.activate_window();
                })
                .is_ok()
            {
                cx.activate(true);
                return;
            }
        }
        // Opening the window renders `Stash`, which can't happen while we're
        // inside its own update, so defer to the next effect cycle.
        let this = cx.entity();
        cx.defer(move |cx| {
            let bounds = Bounds::centered(None, size(px(860.), px(580.)), cx);
            let root = this.clone();
            let result = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Stash".into()),
                        ..Default::default()
                    }),
                    window_min_size: Some(size(px(640.), px(420.))),
                    ..Default::default()
                },
                move |window, cx| {
                    let stash = root.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        let s = stash.read(cx);
                        // Without a tray icon there would be no way back.
                        if s.settings.close_to_tray && s.tray.is_some() {
                            return !native_window::hide(window);
                        }
                        cx.quit();
                        true
                    });
                    root
                },
            );
            if let Ok(handle) = result {
                this.update(cx, |s, _| s.window = Some(handle.into()));
                cx.activate(true);
            }
        });
    }

    fn save_settings(&mut self) {
        let _ = self.settings.save();
        let _ = autostart::set(self.settings.launch_at_login);
        self.engine.send(Command::UpdateSettings(self.settings.clone()));
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Use this folder".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |s, cx| {
                        s.settings.music_dir = Some(p);
                        s.save_settings();
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

// ---------- small building blocks ----------

fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, primary: bool) -> Stateful<Div> {
    let id: SharedString = id.into();
    let base = div()
        .id(id)
        .px(px(12.))
        .py(px(6.))
        .rounded(px(6.))
        .text_size(px(12.))
        .cursor_pointer()
        .child(label.into());
    if primary {
        base.bg(theme::accent())
            .text_color(theme::accent_text())
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|s| s.opacity(0.9))
    } else {
        base.bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .hover(|s| s.bg(theme::hover()))
    }
}

fn checkbox(id: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let id: SharedString = id.into();
    div()
        .id(id)
        .size(px(16.))
        .flex_none()
        .rounded(px(4.))
        .border_1()
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .when(on, |d| {
            d.bg(theme::accent())
                .border_color(theme::accent())
                .text_color(theme::accent_text())
                .child("✓")
        })
        .when(!on, |d| d.border_color(theme::muted()))
}

fn segment(id: impl Into<SharedString>, label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    let id: SharedString = id.into();
    div()
        .id(id)
        .px(px(10.))
        .py(px(5.))
        .rounded(px(5.))
        .text_size(px(12.))
        .cursor_pointer()
        .child(label.into())
        .when(active, |d| d.bg(theme::hover()).text_color(theme::text()))
        .when(!active, |d| d.text_color(theme::muted()).hover(|s| s.text_color(theme::text())))
}

fn row(label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .py(px(10.))
        .border_b_1()
        .border_color(theme::border())
        .child(div().text_size(px(13.)).text_color(theme::text()).child(label))
}

fn muted(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).text_color(theme::muted()).child(text.into())
}

fn progress_bar(p: f32) -> Div {
    div()
        .h(px(4.))
        .w_full()
        .rounded(px(2.))
        .bg(theme::border())
        .child(div().h_full().rounded(px(2.)).bg(theme::accent()).w(gpui::relative(p.clamp(0.0, 1.0))))
}

// ---------- rendering ----------

impl Render for Stash {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = if cfg!(target_os = "macos") { ".SystemUIFont" } else { "Segoe UI" };
        div()
            .flex()
            .size_full()
            .bg(theme::bg())
            .text_color(theme::text())
            .font_family(font)
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .children(self.render_banner(cx))
                    .child(
                        div()
                            .id("content")
                            .flex_1()
                            .overflow_y_scroll()
                            .px(px(24.))
                            .py(px(20.))
                            .child(match self.tab {
                                Tab::Library => self.render_library(cx),
                                Tab::Queue => self.render_queue(cx),
                                Tab::Review => self.render_review(cx),
                                Tab::Settings => self.render_settings(cx),
                            }),
                    ),
            )
    }
}

impl Stash {
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let review_count = self.snap.review.len();
        let tab_item = |tab: Tab, label: &'static str, badge: Option<usize>, cx: &mut Context<Self>| {
            let active = self.tab == tab;
            div()
                .id(label)
                .flex()
                .justify_between()
                .items_center()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(6.))
                .text_size(px(13.))
                .cursor_pointer()
                .when(active, |d| d.bg(theme::hover()))
                .when(!active, |d| d.text_color(theme::muted()).hover(|s| s.text_color(theme::text())))
                .child(label)
                .children(badge.filter(|n| *n > 0).map(|n| {
                    div()
                        .px(px(6.))
                        .rounded(px(8.))
                        .bg(theme::warn())
                        .text_color(theme::accent_text())
                        .text_size(px(10.))
                        .child(n.to_string())
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
        };

        div()
            .flex()
            .flex_col()
            .w(px(190.))
            .flex_none()
            .h_full()
            .bg(theme::sidebar())
            .border_r_1()
            .border_color(theme::border())
            .p(px(12.))
            .gap(px(2.))
            .child(
                div()
                    .px(px(10.))
                    .pt(px(18.))
                    .pb(px(14.))
                    .text_size(px(17.))
                    .font_weight(FontWeight::BOLD)
                    .child("Stash"),
            )
            .child(tab_item(Tab::Library, t("tab.library"), None, cx))
            .child(tab_item(Tab::Queue, t("tab.queue"), Some(self.snap.jobs.len()), cx))
            .child(tab_item(Tab::Review, t("tab.review"), Some(review_count), cx))
            .child(tab_item(Tab::Settings, t("tab.settings"), None, cx))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(4.))
                    .child(
                        button("sync", if self.snap.running { t("sync.running") } else { t("sync.now") }, true)
                            .flex()
                            .justify_center()
                            .when(self.snap.running, |b| b.opacity(0.6))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, _| {
                                if !this.snap.running {
                                    this.engine.send(Command::Sync);
                                }
                            })),
                    )
                    .child(muted(if self.snap.phase.is_empty() { self.status_line() } else { self.snap.phase.clone() })),
            )
    }

    fn render_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(err) = &self.snap.error {
            return Some(
                div()
                    .px(px(24.))
                    .py(px(8.))
                    .bg(theme::surface())
                    .border_b_1()
                    .border_color(theme::border())
                    .text_size(px(12.))
                    .text_color(theme::danger())
                    .child(err.clone())
                    .into_any_element(),
            );
        }
        let v = self.update_available.as_ref()?;
        Some(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(24.))
                .py(px(8.))
                .bg(theme::surface())
                .border_b_1()
                .border_color(theme::border())
                .child(muted(format!("{} — v{v}", t("update.available"))))
                .child(
                    button("update", if self.updating { "Updating…" } else { t("update.install") }, true)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if !this.updating {
                                this.install_update(cx);
                            }
                        })),
                )
                .into_any_element(),
        )
    }

    fn heading(&self, title: &'static str) -> Div {
        div()
            .text_size(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .pb(px(14.))
            .child(title)
    }

    fn render_login(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .max_w(px(480.))
            .child(self.heading(t("login.title")))
            .child(muted(t("login.help")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(muted("Redirect URI"))
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(theme::surface())
                            .text_size(px(12.))
                            .child(REDIRECT_URI),
                    ),
            )
            .child(muted(t("settings.client_id")))
            .child(self.client_id_input.clone())
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("login", t("login.button"), true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            let id = this.client_id_input.read(cx).text();
                            this.settings.client_id = id.trim().to_string();
                            this.save_settings();
                            this.engine.send(Command::Login);
                        })),
                    )
                    .child(
                        button("dashboard", "Open Spotify dashboard", false).on_click(|_, _, _| {
                            let _ = open::that("https://developer.spotify.com/dashboard");
                        }),
                    ),
            )
            .into_any_element()
    }

    fn render_library(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.snap.user.is_none() {
            return self.render_login(cx);
        }
        let mut list = div().flex().flex_col();
        if self.snap.sources.is_empty() {
            list = list.child(muted(t("library.empty")));
        }
        for (ix, s) in self.snap.sources.iter().enumerate() {
            let id = s.id.clone();
            let selected = s.selected;
            let kind = match s.kind {
                SourceKind::LikedTracks | SourceKind::LikedAlbums => "Library".to_string(),
                _ => s.owner.clone(),
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("src-{ix}")))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(8.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::surface()))
                    .child(
                        checkbox(format!("chk-{ix}"), selected).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.engine.send(Command::SetSelected(id.clone(), !selected));
                            if let Some(src) = this.snap.sources.iter_mut().find(|x| x.id == id) {
                                src.selected = !selected;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(13.)).truncate().child(s.name.clone()))
                            .child(muted(kind)),
                    )
                    .child(muted(if s.total > 0 {
                        format!("{} / {}", s.downloaded, s.total)
                    } else {
                        String::new()
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_start()
                    .child(self.heading(t("tab.library")))
                    .child(button("refresh", t("library.refresh"), false).on_click(cx.listener(
                        |this, _: &ClickEvent, _, _| this.engine.send(Command::RefreshSources),
                    ))),
            )
            .child(list)
            .into_any_element()
    }

    fn render_queue(&self, _cx: &mut Context<Self>) -> AnyElement {
        let mut col = div().flex().flex_col().gap(px(10.)).child(self.heading(t("tab.queue")));
        if self.snap.queued > 0 {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(muted(format!("{} / {}", self.snap.finished, self.snap.queued)))
                    .child(progress_bar(self.snap.finished as f32 / self.snap.queued.max(1) as f32)),
            );
        }
        if self.snap.jobs.is_empty() {
            col = col.child(muted(t("queue.empty")));
        }
        for job in &self.snap.jobs {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(10.))
                    .rounded(px(6.))
                    .bg(theme::surface())
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(div().text_size(px(13.)).truncate().child(job.label.clone()))
                            .child(muted(job.stage)),
                    )
                    .child(progress_bar(job.progress)),
            );
        }
        if !self.snap.log.is_empty() {
            col = col.child(div().pt(px(16.)).child(muted("Activity")));
            for line in self.snap.log.iter().rev().take(60) {
                col = col.child(div().text_size(px(11.)).text_color(theme::muted()).child(line.clone()));
            }
        }
        col.into_any_element()
    }

    fn render_review(&self, cx: &mut Context<Self>) -> AnyElement {
        let retryable = self
            .snap
            .review
            .iter()
            .filter(|t| matches!(t.status, TrackStatus::Review | TrackStatus::Failed))
            .count();
        let retry_all = (retryable > 0).then(|| {
            button("retry-all", format!("{} ({retryable})", t("review.retry_all")), true)
                .flex_none()
                .when(self.snap.running, |b| b.opacity(0.6))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if !this.snap.running {
                        // Block a second click until the next engine snapshot.
                        this.snap.running = true;
                        this.engine.send(Command::RetryAll);
                        cx.notify();
                    }
                }))
        });
        let mut col = div().flex().flex_col().gap(px(10.)).child(
            div()
                .flex()
                .justify_between()
                .items_start()
                .child(self.heading(t("tab.review")))
                .children(retry_all),
        );
        if self.snap.review.is_empty() {
            col = col.child(muted(t("review.empty")));
        }
        for (ix, track) in self.snap.review.iter().enumerate() {
            let id = track.spotify_id.clone();
            let (badge, color) = match track.status {
                TrackStatus::Verify => ("check match", theme::warn()),
                TrackStatus::Failed => ("failed", theme::danger()),
                _ => ("not found", theme::danger()),
            };
            let detail = match (track.confidence, &track.error) {
                (Some(c), _) if track.status == TrackStatus::Verify => format!("{:.0}% match", c * 100.0),
                (_, Some(e)) => e.clone(),
                _ => String::new(),
            };
            let input = self.review_inputs.get(&id).cloned();
            let mut actions = div().flex().gap(px(6.)).items_center();
            if let Some(url) = track.source_url.clone() {
                actions = actions.child(
                    button(format!("open-{ix}"), "Open", false).on_click(move |_, _, _| {
                        let _ = open::that(&url);
                    }),
                );
            }
            if track.status == TrackStatus::Verify {
                let id2 = id.clone();
                actions = actions.child(button(format!("ok-{ix}"), t("review.accept"), false).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, _| this.engine.send(Command::Accept(id2.clone())),
                )));
            }
            let id3 = id.clone();
            actions = actions.child(button(format!("retry-{ix}"), t("review.retry"), false).on_click(cx.listener(
                move |this, _: &ClickEvent, _, _| this.engine.send(Command::Retry(id3.clone())),
            )));

            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(8.))
                .bg(theme::surface())
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.))
                        .child(div().text_size(px(13.)).truncate().child(track.display()))
                        .child(div().text_size(px(11.)).text_color(color).child(badge)),
                )
                .child(muted(detail))
                .child(actions);
            if let Some(input) = input {
                let id4 = id.clone();
                let input2 = input.clone();
                card = card.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .items_center()
                        .child(div().flex_1().child(input))
                        .child(button(format!("use-{ix}"), t("review.use"), true).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                let url = input2.read(cx).text();
                                if url.trim().starts_with("http") {
                                    this.engine.send(Command::UseUrl(id4.clone(), url.trim().to_string()));
                                }
                            },
                        ))),
                );
            }
            col = col.child(card);
        }
        col.into_any_element()
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.settings;
        let folder = s
            .music_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "—".into());

        let mut formats = div().flex().gap(px(2.));
        for f in AudioFormat::ALL {
            formats = formats.child(segment(format!("fmt-{}", f.ext()), f.label(), s.format == f).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.settings.format = f;
                    this.save_settings();
                    cx.notify();
                }),
            ));
        }
        let mut bitrates = div().flex().gap(px(2.));
        for b in BITRATES {
            bitrates = bitrates.child(segment(format!("br-{b}"), format!("{b}k"), s.bitrate == b).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.settings.bitrate = b;
                    this.save_settings();
                    cx.notify();
                }),
            ));
        }

        let stepper = |id: &'static str, value: String, dec: fn(&mut Settings), inc: fn(&mut Settings), cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(button(format!("{id}-dec"), "−", false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    dec(&mut this.settings);
                    this.save_settings();
                    cx.notify();
                })))
                .child(div().w(px(44.)).flex().justify_center().text_size(px(13.)).child(value))
                .child(button(format!("{id}-inc"), "+", false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    inc(&mut this.settings);
                    this.save_settings();
                    cx.notify();
                })))
        };

        let toggle = |id: &'static str, on: bool, flip: fn(&mut Settings), cx: &mut Context<Self>| {
            checkbox(id, on).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                flip(&mut this.settings);
                this.save_settings();
                cx.notify();
            }))
        };

        let account = match &self.snap.user {
            Some(u) => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(muted(format!("{} {u}", t("login.connected"))))
                .child(button("logout", t("login.logout"), false).on_click(cx.listener(
                    |this, _: &ClickEvent, _, _| this.engine.send(Command::Logout),
                )))
                .into_any_element(),
            None => muted("—").into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .max_w(px(620.))
            .child(self.heading(t("tab.settings")))
            .child(
                row(t("settings.folder")).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .child(muted(folder).truncate())
                        .child(button("choose", t("settings.choose"), false).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| this.choose_folder(cx),
                        ))),
                ),
            )
            .child(row(t("settings.format")).child(formats))
            .child(row(t("settings.bitrate")).child(bitrates))
            .child(row(t("settings.parallel")).child(stepper(
                "par",
                s.concurrency.to_string(),
                |s| s.concurrency = s.concurrency.saturating_sub(1).max(1),
                |s| s.concurrency = (s.concurrency + 1).min(8),
                cx,
            )))
            .child(row(t("settings.daily")).child(toggle("auto", s.auto_sync, |s| s.auto_sync = !s.auto_sync, cx)))
            .child(row(t("settings.hour")).child(stepper(
                "hour",
                format!("{:02}:00", s.sync_hour),
                |s| s.sync_hour = (s.sync_hour + 23) % 24,
                |s| s.sync_hour = (s.sync_hour + 1) % 24,
                cx,
            )))
            .child(row(t("settings.login")).child(toggle(
                "boot",
                s.launch_at_login,
                |s| s.launch_at_login = !s.launch_at_login,
                cx,
            )))
            .child(row(t("settings.close_to_tray")).child(toggle(
                "tray",
                s.close_to_tray,
                |s| s.close_to_tray = !s.close_to_tray,
                cx,
            )))
            .child(row(t("settings.lyrics")).child(toggle("lyrics", s.fetch_lyrics, |s| s.fetch_lyrics = !s.fetch_lyrics, cx)))
            .child(row(t("settings.autoupdate")).child(toggle(
                "upd",
                s.auto_update,
                |s| s.auto_update = !s.auto_update,
                cx,
            )))
            .child(
                row(t("settings.client_id")).child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .items_center()
                        .child(div().w(px(260.)).child(self.client_id_input.clone()))
                        .child(button("save-cid", t("settings.save"), false).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.settings.client_id = this.client_id_input.read(cx).text().trim().to_string();
                                this.save_settings();
                                cx.notify();
                            },
                        ))),
                ),
            )
            .child(row("Spotify").child(account))
            .child(div().pt(px(16.)).child(muted(format!("Stash v{}", env!("CARGO_PKG_VERSION")))))
            .into_any_element()
    }
}

pub fn run_app(cx: &mut App, engine: Handle, settings: Settings, background: bool) {
    let first_run = settings.client_id.is_empty() || engine.snapshot().user.is_none();
    let stash = cx.new(|cx| Stash::new(engine, settings, cx));
    if !background || first_run {
        stash.update(cx, |s, cx| s.open_window(cx));
    }
    // Keep the model alive for the lifetime of the app, even with no window.
    cx.set_global(StashGlobal(stash));
}

struct StashGlobal(Entity<Stash>);
impl gpui::Global for StashGlobal {}

/// Dock icon clicked / app relaunched while running: show the window.
pub fn reopen(cx: &mut App) {
    if let Some(g) = cx.try_global::<StashGlobal>() {
        let e = g.0.clone();
        e.update(cx, |s, cx| s.open_window(cx));
    }
}
