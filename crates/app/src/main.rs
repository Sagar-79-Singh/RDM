#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod bridge;
mod cli;
mod components;
mod input;
mod platform;
mod theme;
mod ui;

use anyhow::{Context, Result, bail};
use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, point, px, size,
};
use rdm_engine::{Engine, data_dir};
use rdm_runner::CommandRunner;
use std::{
    env,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().is_some_and(|s| {
        matches!(
            s.as_str(),
            "get" | "run" | "--help" | "-h" | "--version" | "-V"
        )
    }) {
        platform::console();
    }
    if args.is_empty() || args.first().is_some_and(|s| s == "--background") {
        if let Err(error) = gui(args.first().is_some_and(|s| s == "--background")) {
            eprintln!("RDM: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    let result = command(&args);
    match result {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("RDM: {error:#}");
            std::process::exit(2);
        }
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?)
}

fn command(args: &[String]) -> Result<i32> {
    match args.first().map(String::as_str) {
        Some("--help" | "-h") => {
            println!("{}", cli::HELP);
            Ok(0)
        }
        Some("--version" | "-V") => {
            println!("RDM {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Some("get") => {
            let spec = cli::parse_get(&args[1..])?;
            runtime()?.block_on(cli::get_url(spec))
        }
        Some("run") => {
            let (command, options) = cli::parse_run(&args[1..])?;
            runtime()?.block_on(cli::run(command, options))
        }
        _ => bail!("unknown command; use rdm --help"),
    }
}

fn gui(background: bool) -> Result<()> {
    let runtime = runtime()?;
    let _entered = runtime.enter();
    let dir = data_dir();
    let engine = Engine::new(&dir).context("initialize download engine")?;
    let runner = CommandRunner::new(&dir, engine.clone()).context("initialize command runner")?;
    engine.start();
    let show = Arc::new(AtomicBool::new(false));
    let online = Arc::new(AtomicBool::new(false));
    let port = engine.settings().bridge_port;
    let token = engine
        .token()
        .context("initialize localhost bridge token")?;
    let state = bridge::Bridge {
        engine: engine.clone(),
        runner: runner.clone(),
        token,
        show: show.clone(),
        online: online.clone(),
    };
    runtime.spawn(async move {
        if let Err(error) = bridge::serve(state, port).await {
            eprintln!("RDM bridge: {error:#}");
        }
    });
    let (tray, tray_rx) = match platform::Tray::new() {
        Ok((tray, rx)) => (Some(tray), Some(rx)),
        Err(error) => {
            eprintln!("RDM tray: {error:#}");
            (None, None)
        }
    };
    platform::register_drop();
    let shutdown_engine = engine.clone();
    let shutdown_runner = runner.clone();
    let app = gpui_platform::application();
    app.run(move |cx: &mut App| {
        input::bind(cx);
        cx.set_app_identity("RDM", "Rusty Download Manager");
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(80.), px(60.)),
                size(px(1100.), px(720.)),
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("RDM — Rusty Download Manager".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_min_size: Some(size(px(760.), px(520.))),
            window_background: platform::backdrop(),
            window_decorations: Some(WindowDecorations::Client),
            app_owns_titlebar_drag: true,
            app_id: Some("RDM".into()),
            show: !background,
            focus: !background,
            ..Default::default()
        };
        if let Err(error) = cx.open_window_sync(options, move |window, cx| {
            let view =
                cx.new(|cx| ui::Rdm::new(window, cx, engine, runner, tray, tray_rx, show, online));
            if background {
                platform::hide(window);
            }
            view
        }) {
            eprintln!("RDM window: {error:#}");
            cx.quit();
        }
    });
    let _ = shutdown_engine.persist();
    shutdown_runner.persist();
    drop(_entered);
    runtime.shutdown_background();
    Ok(())
}
