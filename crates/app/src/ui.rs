use crate::{
    components::{badge, button, heading, icon, label, panel, text},
    input::{self, TextField},
    platform::{self, Tray, TrayEvent},
    theme::Palette,
};
use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, ExternalPaths, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, Stateful, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, WeakEntity, Window, div, prelude::*, px, relative, rgba, uniform_list,
};
use rdm_engine::{
    Checksum, DownloadRecord, DownloadSpec, Engine, Settings, Status, Theme, format_bytes,
    format_eta, format_speed,
};
use rdm_runner::{
    CommandRecord, CommandRunner, CommandStatus, OutputStream, RunOptions, generic_urls,
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    All,
    Downloading,
    Completed,
    Queued,
    Failed,
    Commands,
    Settings,
}
impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::All => "All downloads",
            Self::Downloading => "Downloading",
            Self::Completed => "Completed",
            Self::Queued => "Queued",
            Self::Failed => "Failed",
            Self::Commands => "Commands",
            Self::Settings => "Settings",
        }
    }
    fn subtitle(self) -> &'static str {
        match self {
            Self::All => "Everything you download, in one place.",
            Self::Downloading => "Your active transfers, in real time.",
            Self::Completed => "Ready when you are.",
            Self::Queued => "Waiting for an available slot.",
            Self::Failed => "Review errors and retry safely.",
            Self::Commands => "A native terminal for your everyday tools.",
            Self::Settings => "Make RDM work the way you do.",
        }
    }
    fn symbol(self) -> &'static str {
        match self {
            Self::All => "▦",
            Self::Downloading => "↓",
            Self::Completed => "✓",
            Self::Queued => "◷",
            Self::Failed => "!",
            Self::Commands => ">_",
            Self::Settings => "⚙",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Downloading => "downloading",
            Self::Completed => "completed",
            Self::Queued => "queued",
            Self::Failed => "failed",
            Self::Commands => "commands",
            Self::Settings => "settings",
        }
    }
}

pub struct Rdm {
    engine: Engine,
    runner: CommandRunner,
    tray: Option<Tray>,
    tray_rx: Option<Receiver<TrayEvent>>,
    show: Arc<AtomicBool>,
    online: Arc<AtomicBool>,
    bridge_online: bool,
    quit: Arc<AtomicBool>,
    page: Page,
    records: Vec<DownloadRecord>,
    commands: Vec<CommandRecord>,
    selected: Option<String>,
    selected_command: Option<String>,
    settings: Settings,
    url: Entity<TextField>,
    search: Entity<TextField>,
    filename: Entity<TextField>,
    headers: Entity<TextField>,
    checksum: Entity<TextField>,
    file_connections: Entity<TextField>,
    file_limit: Entity<TextField>,
    command: Entity<TextField>,
    folder: Entity<TextField>,
    connections: Entity<TextField>,
    global_connections: Entity<TextField>,
    concurrent: Entity<TextField>,
    global_limit: Entity<TextField>,
    proxy: Entity<TextField>,
    port: Entity<TextField>,
    retries: Entity<TextField>,
    advanced: bool,
    admin: bool,
    accelerator: bool,
    generic: bool,
    settings_dirty: bool,
    clipboard: Option<String>,
    toast: Option<(String, bool, Instant)>,
    scroll: UniformListScrollHandle,
    terminal_scroll: UniformListScrollHandle,
    theme: Theme,
    minimize: bool,
    startup: bool,
    clipboard_detection: bool,
    winget: bool,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Rdm {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        engine: Engine,
        runner: CommandRunner,
        tray: Option<Tray>,
        tray_rx: Option<Receiver<TrayEvent>>,
        show: Arc<AtomicBool>,
        online: Arc<AtomicBool>,
    ) -> Self {
        let settings = engine.settings();
        let p = Palette::for_theme(settings.theme);
        let field = |placeholder: &'static str,
                     value: &str,
                     cx: &mut Context<Self>,
                     window: &mut Window| {
            let f = cx.new(|cx| TextField::new(placeholder, cx));
            f.update(cx, |f, cx| {
                f.colors(p.text, p.faint);
                f.set(value.to_owned(), window, cx);
            });
            f
        };
        let url = field("Paste a URL to download…", "", cx, window);
        let search = field("Search downloads…", "", cx, window);
        let filename = field("Optional filename", "", cx, window);
        let headers = field("Name: value; another: value", "", cx, window);
        let checksum = field("sha256:hex or md5:hex", "", cx, window);
        let file_connections = field("Default", "", cx, window);
        let file_limit = field("Unlimited", "", cx, window);
        let command = field("winget install Microsoft.PowerToys", "", cx, window);
        let folder = field(
            "Download folder",
            &settings.download_folder.to_string_lossy(),
            cx,
            window,
        );
        let connections = field("16", &settings.connections.to_string(), cx, window);
        let global_connections = field("16", &settings.global_connections.to_string(), cx, window);
        let concurrent = field("3", &settings.max_concurrent.to_string(), cx, window);
        let global_limit = field(
            "Unlimited",
            &settings
                .global_speed_limit
                .map(|n| n.to_string())
                .unwrap_or_default(),
            cx,
            window,
        );
        let proxy = field(
            "http://127.0.0.1:8080",
            settings.proxy.as_deref().unwrap_or(""),
            cx,
            window,
        );
        let port = field("17891", &settings.bridge_port.to_string(), cx, window);
        let retries = field("3", &settings.retries.to_string(), cx, window);
        let quit = platform::quit_flag();
        let close_engine = engine.clone();
        let close_quit = quit.clone();
        window.on_window_should_close(cx, move |window, _| {
            if close_quit.load(Ordering::Relaxed) || !close_engine.settings().minimize_to_tray {
                true
            } else {
                platform::hide(window);
                false
            }
        });
        platform::set_frame(settings.theme == Theme::Dark);
        let records = engine.snapshot();
        let commands = runner.snapshot();
        let selected_command = commands.last().map(|r| r.id.clone());
        let winget = settings.winget_accelerator;
        let subscriptions = vec![
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.observe(&command, |_, _, cx| cx.notify()),
        ];
        let mut view = Self {
            engine,
            runner,
            tray,
            tray_rx,
            show,
            bridge_online: online.load(Ordering::Relaxed),
            online,
            quit,
            page: Page::All,
            records,
            commands,
            selected: None,
            selected_command,
            settings: settings.clone(),
            url,
            search,
            filename,
            headers,
            checksum,
            file_connections,
            file_limit,
            command,
            folder,
            connections,
            global_connections,
            concurrent,
            global_limit,
            proxy,
            port,
            retries,
            advanced: false,
            admin: false,
            accelerator: winget,
            generic: false,
            settings_dirty: false,
            clipboard: None,
            toast: None,
            scroll: UniformListScrollHandle::new(),
            terminal_scroll: UniformListScrollHandle::new(),
            theme: settings.theme,
            minimize: settings.minimize_to_tray,
            startup: settings.start_with_windows,
            clipboard_detection: settings.clipboard_detection,
            winget,
            _subscriptions: subscriptions,
        };
        view.start_poll(window, cx);
        view
    }

    fn start_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                executor.timer(Duration::from_millis(300)).await;
                if weak
                    .update_in(cx, |view, window, cx| view.poll(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        let online = self.online.load(Ordering::Relaxed);
        if self.bridge_online != online {
            self.bridge_online = online;
            changed = true;
        }
        let records = self.engine.snapshot();
        if records.len() != self.records.len()
            || records.iter().zip(&self.records).any(|(a, b)| {
                a.status != b.status
                    || a.filename != b.filename
                    || a.path != b.path
                    || a.downloaded != b.downloaded
                    || a.total != b.total
                    || a.error != b.error
                    || (a.speed - b.speed).abs() > 0.1
            })
        {
            self.records = records;
            changed = true;
        }
        let commands = self.runner.snapshot();
        if commands.len() != self.commands.len()
            || commands.iter().zip(&self.commands).any(|(a, b)| {
                a.status != b.status
                    || a.output.len() != b.output.len()
                    || a.output.last() != b.output.last()
            })
        {
            if self.selected_command.as_ref().is_some_and(|id| {
                commands
                    .iter()
                    .find(|r| &r.id == id)
                    .is_some_and(|r| r.status == CommandStatus::Running)
            }) {
                self.terminal_scroll.scroll_to_bottom();
            }
            self.commands = commands;
            changed = true;
        }
        if let Some((_, _, time)) = &self.toast
            && time.elapsed() > Duration::from_secs(6)
        {
            self.toast = None;
            changed = true;
        }
        if self.show.swap(false, Ordering::Relaxed) {
            platform::show(window);
        }
        let tray_events = self
            .tray_rx
            .as_ref()
            .map(|rx| rx.try_iter().collect::<Vec<_>>())
            .unwrap_or_default();
        for event in tray_events {
            match event {
                TrayEvent::Open => platform::show(window),
                TrayEvent::Pause => {
                    self.engine.pause_all();
                    self.message("All downloads paused", false);
                }
                TrayEvent::Resume => {
                    self.engine.resume_all();
                    self.message("Downloads resumed", false);
                }
                TrayEvent::Quit => {
                    platform::request_quit(&self.quit);
                    cx.quit();
                }
            }
            changed = true;
        }
        if self.settings.clipboard_detection
            && window.is_window_active()
            && let Some(value) = cx.read_from_clipboard().and_then(|v| v.text())
        {
            let value = value.trim().to_owned();
            if self.clipboard.as_deref() != Some(value.as_str()) {
                self.clipboard = Some(value.clone());
                if is_url(&value) && input::value(&self.url, cx).is_empty() {
                    input::set(&self.url, value, window, cx);
                    self.message(
                        "URL detected in clipboard. Press Add download to start.",
                        false,
                    );
                    changed = true;
                }
            }
        }
        if changed {
            cx.notify();
        }
    }
    fn message(&mut self, message: impl Into<String>, error: bool) {
        self.toast = Some((message.into(), error, Instant::now()));
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.records = self.engine.snapshot();
        self.commands = self.runner.snapshot();
        cx.notify();
    }
    fn switch(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = input::value(&self.url, cx).trim().to_owned();
        if url.is_empty() {
            self.message("Enter an HTTP or HTTPS URL first.", true);
            cx.notify();
            return;
        }
        match self.spec(&url, cx) {
            Ok(spec) => match self.engine.add(spec) {
                Ok(id) => {
                    self.engine.start();
                    self.selected = Some(id);
                    self.page = Page::All;
                    input::set(&self.url, "", window, cx);
                    self.message("Download added to the queue.", false);
                    self.refresh(cx);
                }
                Err(e) => self.message(format!("{e:#}"), true),
            },
            Err(e) => self.message(format!("{e:#}"), true),
        }
        cx.notify();
    }
    fn spec(&self, url: &str, cx: &App) -> Result<DownloadSpec> {
        let mut spec = DownloadSpec::new(url);
        spec.validate()?;
        let filename = input::value(&self.filename, cx);
        if !filename.trim().is_empty() {
            spec.filename = Some(filename.trim().to_owned());
        }
        let checksum = input::value(&self.checksum, cx);
        if !checksum.trim().is_empty() {
            spec.checksum = Some(Checksum::parse(checksum.trim())?);
        }
        let connections = input::value(&self.file_connections, cx);
        if !connections.trim().is_empty() {
            spec.connections = Some(
                connections
                    .trim()
                    .parse()
                    .context("connections must be a number between 1 and 64")?,
            );
        }
        let limit = input::value(&self.file_limit, cx);
        if !limit.trim().is_empty() {
            spec.speed_limit = Some(
                limit
                    .trim()
                    .parse()
                    .context("speed limit must be bytes per second")?,
            );
        }
        let headers = input::value(&self.headers, cx);
        for entry in headers.split(';') {
            if entry.trim().is_empty() {
                continue;
            }
            let (key, value) = entry
                .split_once(':')
                .context("headers must use Name: value separated by semicolons")?;
            if key.trim().is_empty() {
                anyhow::bail!("header name cannot be empty");
            }
            spec.headers
                .insert(key.trim().to_owned(), value.trim().to_owned());
        }
        spec.validate()?;
        Ok(spec)
    }
    fn drop(&mut self, paths: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        for path in paths.paths() {
            let value = path.to_string_lossy().into_owned();
            if is_url(&value) {
                match self.engine.add(DownloadSpec::new(value)) {
                    Ok(id) => {
                        self.selected = Some(id);
                        self.engine.start();
                        self.message("Dropped URL added to the queue.", false);
                    }
                    Err(e) => self.message(format!("{e:#}"), true),
                }
            }
        }
        self.refresh(cx);
    }
    fn run(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let command = input::value(&self.command, cx);
        if command.trim().is_empty() {
            self.message("Enter a command to run.", true);
            cx.notify();
            return;
        }
        let options = RunOptions {
            admin: self.admin,
            winget_accelerator: self.accelerator,
            accelerate_urls: self.generic,
        };
        let id = self.runner.start(command, options);
        self.selected_command = Some(id);
        self.terminal_scroll.scroll_to_bottom();
        self.message("Command started.", false);
        self.refresh(cx);
    }
    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let mut settings = self.settings.clone();
        let folder = input::value(&self.folder, cx);
        if folder.trim().is_empty() {
            self.message("Download folder cannot be empty.", true);
            cx.notify();
            return;
        }
        settings.download_folder = PathBuf::from(folder.trim());
        let result = (|| -> Result<Settings> {
            settings.connections = input::value(&self.connections, cx)
                .trim()
                .parse()
                .context("connections must be a number")?;
            settings.global_connections = input::value(&self.global_connections, cx)
                .trim()
                .parse()
                .context("global connections must be a number")?;
            settings.max_concurrent = input::value(&self.concurrent, cx)
                .trim()
                .parse()
                .context("concurrent downloads must be a number")?;
            settings.retries = input::value(&self.retries, cx)
                .trim()
                .parse()
                .context("retries must be a number")?;
            settings.bridge_port = input::value(&self.port, cx)
                .trim()
                .parse()
                .context("bridge port must be a number")?;
            let limit = input::value(&self.global_limit, cx);
            settings.global_speed_limit = if limit.trim().is_empty() {
                None
            } else {
                Some(
                    limit
                        .trim()
                        .parse()
                        .context("global speed must be bytes per second")?,
                )
            };
            let proxy = input::value(&self.proxy, cx);
            settings.proxy = if proxy.trim().is_empty() {
                None
            } else {
                Some(proxy.trim().to_owned())
            };
            settings.theme = self.theme;
            settings.minimize_to_tray = self.minimize;
            settings.start_with_windows = self.startup;
            settings.clipboard_detection = self.clipboard_detection;
            settings.winget_accelerator = self.winget;
            settings = settings.normalized();
            if settings.start_with_windows != self.settings.start_with_windows {
                platform::startup(settings.start_with_windows)?;
            }
            self.engine.update_settings(settings.clone())?;
            Ok(settings)
        })();
        match result {
            Ok(settings) => {
                self.settings = settings;
                self.settings_dirty = false;
                self.accelerator = self.settings.winget_accelerator;
                platform::set_frame(self.settings.theme == Theme::Dark);
                self.apply_colors(cx);
                self.message(
                    "Settings saved. Restart RDM if you changed the bridge port.",
                    false,
                );
            }
            Err(e) => self.message(format!("{e:#}"), true),
        }
        cx.notify();
    }
    fn apply_colors(&self, cx: &mut Context<Self>) {
        let p = Palette::for_theme(self.settings.theme);
        for field in [
            &self.url,
            &self.search,
            &self.filename,
            &self.headers,
            &self.checksum,
            &self.file_connections,
            &self.file_limit,
            &self.command,
            &self.folder,
            &self.connections,
            &self.global_connections,
            &self.concurrent,
            &self.global_limit,
            &self.proxy,
            &self.port,
            &self.retries,
        ] {
            field.update(cx, |field, cx| {
                field.colors(p.text, p.faint);
                cx.notify();
            });
        }
    }
    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.minimize_to_tray {
            platform::hide(window);
        } else {
            platform::request_quit(&self.quit);
            cx.quit();
        }
    }

    fn titlebar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let weak = cx.weak_entity();
        let close = weak.clone();
        let minimize = weak.clone();
        div()
            .h(px(42.))
            .flex()
            .items_center()
            .justify_between()
            .pl_4()
            .pr_2()
            .border_b_1()
            .border_color(p.border)
            .bg(p.sidebar)
            .child(
                div()
                    .id("title-drag")
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .h_full()
                    .text_sm()
                    .text_color(p.muted)
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
                    .child(icon("⬇", p.accent))
                    .child("RDM")
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.faint)
                            .child("Rusty Download Manager"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(control("minimize", "—", p).on_click(move |_, w, cx| {
                        let _ = minimize.update(cx, |view, _| {
                            if view.settings.minimize_to_tray {
                                platform::hide(w);
                            } else {
                                w.minimize_window();
                            }
                        });
                    }))
                    .child(control("maximize", "□", p).on_click(|_, w, _| w.zoom_window()))
                    .child(control("close", "×", p).on_click(move |_, w, cx| {
                        let _ = close.update(cx, |view, cx| view.close(w, cx));
                    })),
            )
    }
    fn sidebar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let weak = cx.weak_entity();
        let mut nav = div()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .pt_4()
            .child(label("WORKSPACE", p));
        for page in [
            Page::All,
            Page::Downloading,
            Page::Completed,
            Page::Queued,
            Page::Failed,
            Page::Commands,
        ] {
            let count = match page {
                Page::All => self.records.len(),
                Page::Downloading => self
                    .records
                    .iter()
                    .filter(|r| matches!(r.status, Status::Downloading | Status::Verifying))
                    .count(),
                Page::Completed => self
                    .records
                    .iter()
                    .filter(|r| r.status == Status::Completed)
                    .count(),
                Page::Queued => self
                    .records
                    .iter()
                    .filter(|r| matches!(r.status, Status::Queued | Status::Paused))
                    .count(),
                Page::Failed => self
                    .records
                    .iter()
                    .filter(|r| r.status == Status::Failed)
                    .count(),
                Page::Commands => self
                    .commands
                    .iter()
                    .filter(|r| r.status == CommandStatus::Running)
                    .count(),
                Page::Settings => 0,
            };
            let target = weak.clone();
            nav = nav.child(nav_item(page, self.page == page, count, p).on_click(
                move |_, _, cx| {
                    let _ = target.update(cx, |view, cx| view.switch(page, cx));
                },
            ));
        }
        let target = weak.clone();
        let settings = nav_item(Page::Settings, self.page == Page::Settings, 0, p).on_click(
            move |_, _, cx| {
                let _ = target.update(cx, |view, cx| view.switch(Page::Settings, cx));
            },
        );
        div()
            .w(px(212.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .justify_between()
            .border_r_1()
            .border_color(p.border)
            .bg(p.sidebar)
            .child(nav)
            .child(
                div().flex().flex_col().gap_2().p_3().child(settings).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_2()
                        .text_xs()
                        .text_color(p.faint)
                        .child(
                            div()
                                .w(px(6.))
                                .h(px(6.))
                                .rounded(px(3.))
                                .bg(if self.bridge_online { p.green } else { p.faint }),
                        )
                        .child(if self.bridge_online {
                            format!("Local bridge · {}", self.settings.bridge_port)
                        } else {
                            "Local bridge offline".to_owned()
                        }),
                ),
            )
    }

    fn downloads(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        let query = input::value(&self.search, cx).to_lowercase();
        let records: Vec<_> = self
            .records
            .iter()
            .filter(|r| match self.page {
                Page::Downloading => matches!(r.status, Status::Downloading | Status::Verifying),
                Page::Completed => r.status == Status::Completed,
                Page::Queued => matches!(r.status, Status::Queued | Status::Paused),
                Page::Failed => r.status == Status::Failed,
                _ => true,
            })
            .filter(|r| {
                query.is_empty()
                    || r.filename.to_lowercase().contains(&query)
                    || r.spec.url.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();
        let count = records.len();
        let mut content = div()
            .flex()
            .flex_col()
            .gap_4()
            .flex_1()
            .min_h_0()
            .child(self.url_bar(p, cx));
        if self.advanced {
            content = content.child(self.advanced(p));
        }
        content =
            content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(label("TRANSFERS", p))
                            .child(badge(format!("{count}"), p.muted, p)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(field("search", self.search.clone(), p).w(px(215.)))
                            .child(button("pause-all", "Pause all", false, p).on_click(
                                cx.listener(|view, _, _, cx| {
                                    view.engine.pause_all();
                                    view.refresh(cx);
                                }),
                            ))
                            .child(button("resume-all", "Resume all", false, p).on_click(
                                cx.listener(|view, _, _, cx| {
                                    view.engine.resume_all();
                                    view.refresh(cx);
                                }),
                            )),
                    ),
            );
        if count == 0 {
            content = content.child(self.empty(p));
        } else {
            let engine = self.engine.clone();
            let selected = self.selected.clone();
            content = content.child(
                div().flex_1().min_h_0().overflow_hidden().child(
                    uniform_list("downloads", count, move |range, _, _| {
                        range
                            .map(|i| {
                                let record = records[i].clone();
                                download_row(
                                    record,
                                    p,
                                    engine.clone(),
                                    weak.clone(),
                                    selected.clone(),
                                )
                            })
                            .collect()
                    })
                    .track_scroll(&self.scroll)
                    .w_full()
                    .h_full(),
                ),
            );
        }
        content.into_any_element()
    }
    fn url_bar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let weak = cx.weak_entity();
        panel(p)
            .p_3()
            .flex()
            .items_center()
            .gap_2()
            .child(icon("↗", p.accent))
            .child(field("url", self.url.clone(), p).flex_1().on_action(
                move |_: &input::Submit, w, cx| {
                    let _ = weak.update(cx, |view, cx| view.add(w, cx));
                },
            ))
            .child(
                button(
                    "advanced",
                    if self.advanced { "Less" } else { "Options" },
                    false,
                    p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.advanced = !view.advanced;
                    cx.notify();
                })),
            )
            .child(
                button("add", "Add download", true, p)
                    .on_click(cx.listener(|view, _, w, cx| view.add(w, cx))),
            )
    }
    fn advanced(&self, p: Palette) -> Div {
        panel(p).p_3().flex().flex_col().gap_3().child(div().flex().gap_3().child(setting_field("Filename",field("filename",self.filename.clone(),p),p)).child(setting_field("Checksum",field("checksum",self.checksum.clone(),p),p))).child(div().flex().gap_3().child(setting_field("Connections (1–64)",field("file-connections",self.file_connections.clone(),p),p)).child(setting_field("Speed limit (bytes/s)",field("file-limit",self.file_limit.clone(),p),p))).child(setting_field("Custom headers (semicolon separated)",field("headers",self.headers.clone(),p),p)).child(text("Cookies can be sent as a Cookie header. Leave optional fields empty to use defaults.",p))
    }
    fn empty(&self, p: Palette) -> Div {
        let (title, detail) = match self.page {
            Page::All | Page::Downloading | Page::Queued => (
                "Nothing downloading yet",
                "Add a link above or drag a URL from your browser.",
            ),
            Page::Completed => (
                "No completed downloads",
                "Finished downloads will appear here.",
            ),
            Page::Failed => ("No failed downloads", "Everything is looking good."),
            _ => ("No downloads found", "Try a different search or filter."),
        };
        panel(p)
            .flex_1()
            .min_h(px(240.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .w(px(68.))
                    .h(px(68.))
                    .rounded(px(20.))
                    .bg(p.accent_soft)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("↓", p.accent)),
            )
            .child(heading(title, p))
            .child(text(detail, p))
    }

    fn commands(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        let command = weak.clone();
        let selected = self.selected_command.clone();
        let record = selected
            .as_ref()
            .and_then(|id| self.commands.iter().find(|r| &r.id == id))
            .or_else(|| self.commands.last())
            .cloned();
        let mut history = div().flex().flex_col().gap_1();
        for record in self.commands.iter().rev().take(12) {
            let id = record.id.clone();
            let target = weak.clone();
            let id2 = id.clone();
            history = history.child(
                div()
                    .id(format!("history-{id}"))
                    .cursor_pointer()
                    .rounded(px(7.))
                    .px_2()
                    .py_2()
                    .bg(if self.selected_command.as_deref() == Some(&id) {
                        p.accent_soft
                    } else {
                        p.panel_alt
                    })
                    .hover(|s| s.bg(p.hover))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .on_click(move |_, _, cx| {
                        let _ = target.update(cx, |view, cx| {
                            view.selected_command = Some(id2.clone());
                            cx.notify();
                        });
                    })
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.text)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(record.command.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(status_command(record.status, p))
                            .child(format!("{:?}", record.status)),
                    ),
            );
        }
        let terminal = if let Some(record) = record {
            let lines = record.output.clone();
            let running = record.status == CommandStatus::Running;
            let id = record.id.clone();
            let runner = self.runner.clone();
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(badge(
                                    format!("{:?}", record.status),
                                    status_command(record.status, p),
                                    p,
                                ))
                                .child(text(record.command.clone(), p)),
                        )
                        .when(running, |s| {
                            s.child(
                                button("cancel-command", "Cancel", false, p)
                                    .on_click(move |_, _, _| runner.cancel(&id)),
                            )
                        }),
                )
                .child(panel(p).flex_1().min_h_0().p_3().overflow_hidden().child(
                    if lines.is_empty() {
                        div()
                            .text_sm()
                            .text_color(p.faint)
                            .child("Waiting for command output…")
                            .into_any_element()
                    } else {
                        uniform_list("terminal", lines.len(), move |range, _, _| {
                            range
                                .map(|i| {
                                    let line = &lines[i];
                                    div()
                                        .h(px(21.))
                                        .text_sm()
                                        .font_family("Consolas")
                                        .text_color(if line.stream == OutputStream::Stderr {
                                            p.red
                                        } else {
                                            p.text
                                        })
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(line.text.clone())
                                })
                                .collect()
                        })
                        .track_scroll(&self.terminal_scroll)
                        .w_full()
                        .h_full()
                        .into_any_element()
                    },
                ))
        } else {
            panel(p)
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .child(text("Run a command to see live stdout and stderr here.", p))
        };
        let suggestions = div().flex().gap_2().children(
            [
                ("winget install Microsoft.PowerToys", "Winget"),
                ("npm install -g pnpm", "npm"),
                ("cargo install ripgrep", "Cargo"),
                ("pip install uv", "pip"),
            ]
            .into_iter()
            .map(|(command, label_text)| {
                let target = weak.clone();
                button(format!("suggest-{label_text}"), label_text, false, p).on_click(
                    move |_, w, cx| {
                        let _ = target.update(cx, |view, cx| {
                            input::set(&view.command, command, w, cx);
                            cx.notify();
                        });
                    },
                )
            }),
        );
        div().flex().flex_col().gap_4().flex_1().min_h_0().child(div().flex().items_center().justify_between().child(label("TERMINAL",p)).child(button("clear-history","Clear history",false,p).on_click(cx.listener(|view,_,_,cx|{view.runner.clear_history();view.refresh(cx);})))).child(suggestions).child(panel(p).p_3().flex().flex_col().gap_2().child(div().flex().items_center().gap_2().child(icon(">_",p.accent)).child(field("command",self.command.clone(),p).flex_1().on_action(move |_:&input::Submit,w,cx|{let _=command.update(cx,|view,cx|view.run(w,cx));})).child(button("run-command","Run",true,p).on_click(cx.listener(|view,_,w,cx|view.run(w,cx))))).child(div().flex().gap_3().child(toggle("admin","Run as administrator",self.admin,p).on_click(cx.listener(|view,_,_,cx|{view.admin=!view.admin;cx.notify();}))).child(toggle("accelerate-winget","Accelerate Winget",self.accelerator,p).on_click(cx.listener(|view,_,_,cx|{view.accelerator=!view.accelerator;cx.notify();}))).child(toggle("accelerate-urls","Accelerate generic URLs",self.generic,p).on_click(cx.listener(|view,_,_,cx|{view.generic=!view.generic;cx.notify();})))).when(!input::value(&self.command,cx).is_empty() && !generic_urls(&input::value(&self.command,cx)).is_empty(),|s|s.child(text("A URL was detected. Enable Accelerate generic URLs to download it through RDM.",p)))).child(div().flex().flex_1().min_h_0().gap_3().child(panel(p).w(px(215.)).flex_shrink_0().p_2().id("command-history-scroll").overflow_y_scroll().child(history)).child(terminal)).into_any_element()
    }

    fn settings(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let weak = cx.weak_entity();
        div().flex().flex_col().gap_4().flex_1().min_h_0().id("settings-scroll").overflow_y_scroll().child(div().flex().items_center().justify_between().child(label("PREFERENCES",p)).child(button("save-settings","Save settings",true,p).on_click(cx.listener(|view,_,w,cx|view.save(w,cx))))).child(panel(p).p_4().flex().flex_col().gap_4().child(heading("Downloads",p)).child(setting_field("Download folder",field("folder",self.folder.clone(),p),p)).child(div().flex().gap_3().child(setting_field("Connections (1–64)",field("connections",self.connections.clone(),p),p)).child(setting_field("Global connections (1–64)",field("global-connections",self.global_connections.clone(),p),p)).child(setting_field("Concurrent downloads",field("concurrent",self.concurrent.clone(),p),p)).child(setting_field("Retries (0–10)",field("retries",self.retries.clone(),p),p))).child(setting_field("Global speed limit (bytes/s; blank = unlimited)",field("global-limit",self.global_limit.clone(),p),p)).child(setting_field("Proxy (HTTP, HTTPS or SOCKS5)",field("proxy",self.proxy.clone(),p),p))).child(panel(p).p_4().flex().flex_col().gap_3().child(heading("Application",p)).child(div().flex().gap_2().child(button("dark","Dark",theme==Theme::Dark,p).on_click(cx.listener(|view,_,_,cx|{view.theme=Theme::Dark;view.settings_dirty=true;cx.notify();}))).child(button("light","Light",theme==Theme::Light,p).on_click(cx.listener(|view,_,_,cx|{view.theme=Theme::Light;view.settings_dirty=true;cx.notify();})))).child(toggle("minimize-tray","Minimize to tray",self.minimize,p).on_click(cx.listener(|view,_,_,cx|{view.minimize=!view.minimize;view.settings_dirty=true;cx.notify();}))).child(toggle("startup","Start with Windows",self.startup,p).on_click(cx.listener(|view,_,_,cx|{view.startup=!view.startup;view.settings_dirty=true;cx.notify();}))).child(toggle("clipboard","Detect clipboard URLs",self.clipboard_detection,p).on_click(cx.listener(|view,_,_,cx|{view.clipboard_detection=!view.clipboard_detection;view.settings_dirty=true;cx.notify();}))).child(toggle("winget","Enable Winget acceleration by default",self.winget,p).on_click(cx.listener(|view,_,_,cx|{view.winget=!view.winget;view.settings_dirty=true;cx.notify();}))).child(setting_field("Local bridge port (restart after change)",field("port",self.port.clone(),p),p)).child(div().flex().gap_2().child(button("copy-token","Copy bridge token",false,p).on_click(cx.listener(|view,_,_,cx|{match view.engine.token(){Ok(token)=>{cx.write_to_clipboard(ClipboardItem::new_string(token));view.message("Bridge token copied. Paste it into the extension options.",false);},Err(e)=>view.message(format!("{e:#}"),true)}cx.notify();}))).child(button("open-data","Open data folder",false,p).on_click(move |_,_,cx|{let _=weak.update(cx,|view,cx|cx.open_with_system(view.engine.data_dir()));})))).when(self.settings_dirty,|s|s.child(text("You have unsaved changes.",p))).into_any_element()
    }

    fn footer(&self, p: Palette) -> Div {
        let active = self
            .records
            .iter()
            .filter(|r| matches!(r.status, Status::Downloading | Status::Verifying))
            .count();
        let speed = self
            .records
            .iter()
            .filter(|r| r.status == Status::Downloading)
            .map(|r| r.speed)
            .sum();
        div()
            .h(px(38.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .border_t_1()
            .border_color(p.border)
            .bg(p.sidebar)
            .text_xs()
            .text_color(p.muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("↓", p.accent))
                    .child(format!("{} total", format_speed(speed)))
                    .child(
                        div()
                            .text_color(p.faint)
                            .child(format!("· {active} active")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(6.)).h(px(6.)).rounded(px(3.)).bg(p.green))
                    .child("Native Rust • GPUI"),
            )
    }
}

impl Render for Rdm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_theme(self.settings.theme);
        let page = self.page;
        let content = match page {
            Page::Commands => self.commands(p, cx),
            Page::Settings => self.settings(p, cx),
            _ => self.downloads(p, cx),
        };
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.root)
            .text_color(p.text)
            .font_family("Segoe UI")
            .child(self.titlebar(p, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(p, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .p_5()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(heading(page.title(), p))
                                    .child(text(page.subtitle(), p)),
                            )
                            .child(content),
                    ),
            )
            .child(self.footer(p));
        if let Some((message, error, _)) = &self.toast {
            let color = if *error { p.red } else { p.green };
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(52.))
                    .right(px(24.))
                    .max_w(px(480.))
                    .bg(p.panel_alt)
                    .border_1()
                    .border_color(color)
                    .rounded(px(10.))
                    .shadow_sm()
                    .px_4()
                    .py_3()
                    .text_sm()
                    .text_color(color)
                    .child(message.clone()),
            );
        }
        root.id("rdm-root")
            .on_drop(cx.listener(Self::drop))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.border_color(rgba(0xff865bff)))
    }
}

fn field(id: &'static str, entity: Entity<TextField>, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(36.))
        .min_w_0()
        .px_3()
        .rounded(px(8.))
        .bg(p.panel_alt)
        .border_1()
        .border_color(p.border)
        .child(entity)
}
fn setting_field(title: &'static str, field: Stateful<Div>, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .flex_1()
        .min_w_0()
        .child(label(title, p))
        .child(field)
}
fn control(id: &'static str, symbol: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(36.))
        .h(px(30.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(p.muted)
        .hover(|s| s.bg(p.hover))
        .active(|s| s.bg(p.accent_soft))
        .child(symbol)
}
fn nav_item(page: Page, active: bool, count: usize, p: Palette) -> Stateful<Div> {
    div()
        .id(page.id())
        .h(px(42.))
        .px_3()
        .rounded(px(9.))
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .bg(if active {
            p.accent_soft
        } else {
            rgba(0x00000000).into()
        })
        .text_color(if active { p.accent } else { p.muted })
        .hover(|s| s.bg(p.hover))
        .child(icon(page.symbol(), if active { p.accent } else { p.muted }))
        .child(
            div()
                .flex_1()
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(page.title()),
        )
        .when(count > 0, |s| {
            s.child(badge(
                count.to_string(),
                if active { p.accent } else { p.faint },
                p,
            ))
        })
}
fn toggle(id: &'static str, label_text: &'static str, enabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .text_sm()
        .text_color(p.muted)
        .child(
            div()
                .w(px(16.))
                .h(px(16.))
                .rounded(px(4.))
                .border_1()
                .border_color(if enabled { p.accent } else { p.border })
                .bg(if enabled { p.accent } else { p.panel_alt })
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(rgba(0x111827ff))
                .when(enabled, |s| s.child("✓")),
        )
        .child(label_text)
}
fn status_color(status: Status, p: Palette) -> Hsla {
    match status {
        Status::Downloading | Status::Verifying => p.accent,
        Status::Completed => p.green,
        Status::Failed => p.red,
        Status::Paused => p.blue,
        Status::Queued => p.muted,
    }
}
fn status_command(status: CommandStatus, p: Palette) -> Hsla {
    match status {
        CommandStatus::Running => p.accent,
        CommandStatus::Completed => p.green,
        CommandStatus::Failed => p.red,
        CommandStatus::Cancelled => p.muted,
    }
}
fn is_url(value: &str) -> bool {
    value.to_ascii_lowercase().starts_with("https://")
        || value.to_ascii_lowercase().starts_with("http://")
}

fn download_row(
    record: DownloadRecord,
    p: Palette,
    engine: Engine,
    weak: WeakEntity<Rdm>,
    selected: Option<String>,
) -> Stateful<Div> {
    let id = record.id.clone();
    let action_id = id.clone();
    let action_engine = engine.clone();
    let action = match record.status {
        Status::Downloading | Status::Queued | Status::Verifying => Some(("Pause", false)),
        Status::Paused | Status::Failed => Some(("Resume", true)),
        _ => None,
    };
    let open = record.path.clone();
    let remove_id = id.clone();
    let remove_engine = engine.clone();
    let status = record.status;
    let selected = selected.as_deref() == Some(&id);
    let progress = record.progress();
    let mut row = div()
        .id(format!("row-{id}"))
        .h(px(92.))
        .px_3()
        .py_2()
        .mb_2()
        .rounded(px(11.))
        .border_1()
        .border_color(if selected { p.accent } else { p.border })
        .bg(if selected { p.accent_soft } else { p.panel })
        .hover(|s| s.bg(p.hover))
        .flex()
        .flex_col()
        .gap_2()
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            let _ = weak.update(cx, |view, cx| {
                view.selected = Some(id.clone());
                cx.notify();
            });
        });
    row = row.child(
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(icon(
                if status == Status::Completed {
                    "✓"
                } else {
                    "↓"
                },
                status_color(status, p),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(p.text)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(record.filename.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.faint)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(
                                record
                                    .error
                                    .clone()
                                    .unwrap_or_else(|| record.spec.url.clone()),
                            ),
                    ),
            )
            .child(badge(status.label(), status_color(status, p), p))
            .child(
                div()
                    .w(px(86.))
                    .text_sm()
                    .text_color(p.muted)
                    .child(format_speed(record.speed)),
            )
            .child(
                div()
                    .w(px(70.))
                    .text_xs()
                    .text_color(p.muted)
                    .child(format!("ETA {}", format_eta(record.eta))),
            )
            .child(
                div()
                    .w(px(110.))
                    .text_xs()
                    .text_color(p.muted)
                    .child(format!(
                        "{} / {}",
                        format_bytes(record.downloaded),
                        record.total.map(format_bytes).unwrap_or_else(|| "—".into())
                    )),
            ),
    );
    let mut actions = div().flex().items_center().gap_2().child(
        div()
            .flex_1()
            .h(px(4.))
            .rounded(px(2.))
            .bg(p.panel_alt)
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(relative(progress))
                    .bg(status_color(status, p)),
            ),
    );
    if let Some((label_text, resume)) = action {
        actions = actions.child(
            button(format!("action-{action_id}"), label_text, false, p)
                .h(px(25.))
                .text_xs()
                .on_click(move |_, _, _| {
                    if resume {
                        action_engine.resume(&action_id);
                    } else {
                        action_engine.pause(&action_id);
                    }
                }),
        );
    }
    if status == Status::Completed {
        actions = actions.child(
            button(format!("open-{}", record.id), "Open folder", false, p)
                .h(px(25.))
                .text_xs()
                .on_click(move |_, _, cx| cx.reveal_path(&open)),
        );
    }
    actions = actions.child(
        button(format!("remove-{remove_id}"), "Remove", false, p)
            .h(px(25.))
            .text_xs()
            .on_click(move |_, _, _| remove_engine.remove(&remove_id, false)),
    );
    row.child(actions)
}
