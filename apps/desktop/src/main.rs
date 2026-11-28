// Windows release 构建下隐藏控制台窗口
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod accounts_flow;
mod account_skin;
mod default_skins;
mod offline_skin_pack;
mod ai;
mod ai_settings;
mod ai_tools;
mod api_client;
mod app;
mod appearance;
mod instance_settings;
mod resource_install;
mod assets;
mod attachments;
mod attachments_view;
#[cfg(test)]
mod chat_tests;
mod chat_store;
mod chat_view;
mod chunk_map;
mod credentials;
mod dashboard;
mod download;
mod download_settings;
mod game_settings;
mod general;
#[cfg(test)]
mod interaction_tests;
mod java_environment;
mod launch_progress;
mod local;
mod loader_install;
mod diagnostics;
mod dependency_view;
mod mcp_settings;
mod models;
mod mod_drop;
mod motion;
mod motion_renderer;
mod resources;
mod runtime_memory;
mod settings;
mod selections;
mod change_plans;
mod instance_wizard;
mod pack_export;
mod shell;
mod sidebar;
mod tools;
#[cfg(test)]
mod tools_tests;
mod project_menu;
mod project_preferences;
mod theme;
mod updates;
mod verification;
mod workspace;

use app::Launcher;

fn main() -> iced::Result {
    install_panic_hook();
    mc_core::initialize_runtime();
    let size = verification::window_size();
    let application = iced::application(Launcher::new, Launcher::update, Launcher::view)
        .title("MC 启动器")
        .theme(Launcher::theme)
        .scale_factor(Launcher::scale_factor)
        .default_font(theme::FONT)
        .subscription(Launcher::subscription)
        .window(iced::window::Settings {
            size,
            min_size: Some(iced::Size::new(1024., 680.)),
            position: iced::window::Position::Centered,
            decorations: false,
            exit_on_close_request: false,
            ..Default::default()
        });
    // Read the platform font at runtime instead of bundling a Windows font.
    #[cfg(target_os = "windows")]
    let application = {
        let mut application = application;
        for path in ["C:/Windows/Fonts/msyh.ttc", "C:/Windows/Fonts/msyhbd.ttc"] {
            if let Ok(bytes) = std::fs::read(path) {
                application = application.font(bytes);
            }
        }
        application
    };
    application.run()
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let crashes_dir = accounts::data_dir().join("crashes");
        let _ = write_crash_report(&crashes_dir, info);
        previous(info);
    }));
}

fn panic_payload(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(message) = info.payload().downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = info.payload().downcast_ref::<String>() {
        message.clone()
    } else {
        "<non-string panic payload>".to_owned()
    }
}

fn format_crash_report(info: &std::panic::PanicHookInfo<'_>, epoch_ms: u128) -> String {
    let thread = std::thread::current()
        .name()
        .unwrap_or("<unnamed>")
        .to_owned();
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "<unknown location>".to_owned());
    let payload = panic_payload(info);
    let backtrace = std::backtrace::Backtrace::force_capture();
    format!(
        "timestamp_ms: {epoch_ms}\nthread: {thread}\nlocation: {location}\nmessage: {payload}\n\nbacktrace:\n{backtrace}\n"
    )
}

fn write_crash_report(
    dir: &std::path::Path,
    info: &std::panic::PanicHookInfo<'_>,
) -> std::io::Result<std::path::PathBuf> {
    std::fs::create_dir_all(dir)?;
    let epoch_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("crash-{epoch_ms}-{}.log", std::process::id()));
    let report = format_crash_report(info, epoch_ms);
    std::fs::write(&path, report)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_report_persists_payload_and_backtrace() {
        let temp = std::env::temp_dir().join(format!(
            "memoria-crash-log-test-{}",
            uuid::Uuid::new_v4()
        ));
        let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
        let captured_in_hook = std::sync::Arc::clone(&captured);
        let dir_in_hook = temp.clone();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let written = write_crash_report(&dir_in_hook, info).ok();
            *captured_in_hook.lock().unwrap() = written;
        }));
        let outcome = std::panic::catch_unwind(|| panic!("simulated crash"));
        std::panic::set_hook(previous);
        assert!(outcome.is_err());

        let path = captured.lock().unwrap().clone().expect("crash log path");
        let content = std::fs::read_to_string(&path).expect("read crash log");
        assert!(content.contains("simulated crash"));
        assert!(content.contains("backtrace:"));
        let _ = std::fs::remove_dir_all(temp);
    }
}
