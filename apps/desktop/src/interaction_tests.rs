//! Real widget hit-testing: dispatching Navigate directly cannot catch blocked clicks.
use crate::app::{Launcher, Message, Page};
use iced::{Settings, Size};
use iced_test::Simulator;
use mc_core::{
    CatalogProvider, InMemoryTaskService, InstanceService, MockCatalogProvider,
    MockInstanceService, TaskService,
};

#[path = "account_skin_ui_tests.rs"]
mod account_skins;
#[path = "mod_drop_tests.rs"]
mod mod_drop;

fn simulator<'a>(
    app: &'a Launcher,
) -> Simulator<'a, Message, iced::Theme, crate::motion_renderer::Renderer> {
    let mut settings = Settings::default();
    if let Ok(path) = std::env::var("MEMORIA_TEST_FONT") {
        settings.fonts.push(std::fs::read(path).unwrap().into());
        settings.default_font = iced::Font::with_name("Noto Sans CJK SC");
    }
    let mut ui = Simulator::with_size(settings, app.viewport, app.view());
    let now = std::time::Instant::now();
    ui.simulate([
        iced::Event::Window(iced::window::Event::RedrawRequested(
            now - crate::motion::LOADING_DURATION,
        )),
        iced::Event::Window(iced::window::Event::RedrawRequested(now)),
    ]);
    ui
}

async fn populated() -> Launcher {
    let (mut app, _) = Launcher::new();
    app.download_settings =
        crate::download_settings::State::new(mc_core::DownloadSettings::default());
    app.download = crate::download::State::default();
    app.ai_settings = crate::ai_settings::State::new(Default::default());
    app.ai = crate::ai::State::default();
    app.game_settings.memory = crate::runtime_memory::MemorySnapshot {
        total_mb: 32768,
        available_mb: 24576,
    };
    app.loading = false;
    app.status = "界面预览 · 实例与任务使用示例数据".into();
    app.instances = MockInstanceService::new()
        .with_sample_data()
        .await
        .list_instances()
        .await
        .unwrap()
        .into_iter()
        .map(Into::into)
        .collect();
    // MockInstanceService uses a HashMap; keep fixture hit-testing and captures deterministic.
    app.instances
        .sort_by(|a, b| a.instance.id.cmp(&b.instance.id));
    app.tasks = InMemoryTaskService::new()
        .with_sample_data()
        .await
        .list_tasks()
        .await
        .unwrap()
        .into_iter()
        .map(Into::into)
        .collect();
    app.active = "inst-fabric-121".into();
    let versions = MockCatalogProvider::new()
        .list_game_versions()
        .await
        .unwrap();
    let _ = app
        .download
        .update(crate::download::Message::Loaded(Ok(versions)));
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::LOADING_DURATION,
    ));
    app
}

fn click(app: &mut Launcher, target: &str) -> Vec<Message> {
    let mut ui = simulator(app);
    if target == "发送" {
        ui.click(iced_test::selector::id("ai-send")).unwrap();
    } else {
        ui.click(target)
            .unwrap_or_else(|e| panic!("Cannot click {target}: {e}"));
    }
    ui.into_messages().collect()
}

fn finished_game(success: bool) -> crate::local::GameExit {
    crate::local::GameExit {
        instance_id: "versions/crashed-instance".into(),
        game_root: "unused-fixture".into(),
        exit: mc_core::ProcessExit {
            success,
            code: Some(if success { 0 } else { 1 }),
            log_path: "unused-fixture/versions/crashed-instance/.launcher/logs/run.log".into(),
            log_error: None,
        },
    }
}

#[tokio::test]
async fn abnormal_exit_offers_opt_in_analysis_of_the_exited_instance() {
    for size in [Size::new(1440., 900.), Size::new(1024., 700.)] {
        let mut app = populated().await;
        app.viewport = size;
        app.launching = true;
        let _ = app.update(Message::GameFinished(Ok(finished_game(false))));
        assert!(!app.launching);
        assert_eq!(app.modal, Some(crate::app::Modal::Crash));
        assert!(app.ai.crash_log.is_none());
        assert!(!app.ai.busy);
        let _ = app.update(Message::Animate(
            app.animation_time + crate::motion::OPEN_DURATION,
        ));
        let messages = click(&mut app, "启用 AI 分析");
        assert!(messages
            .iter()
            .any(|message| matches!(message, Message::AnalyzeCrash)));
        for message in messages {
            let _ = app.update(message);
        }
        assert_eq!(app.page, Page::Ai);
        assert!(app.ai.loading_log);
        assert!(
            !app.ai.busy,
            "Reading a local log must not send an API request"
        );
        assert_ne!(app.crash.as_ref().unwrap().instance_id, app.active);
    }
}

#[tokio::test]
async fn normal_exit_and_launch_failure_do_not_offer_crash_analysis() {
    let mut app = populated().await;
    let _ = app.update(Message::GameFinished(Ok(finished_game(true))));
    assert!(app.crash.is_none());
    assert!(app.modal.is_none());
    let _ = app.update(Message::GameFinished(Err("Java missing".into())));
    assert!(app.crash.is_none());
    assert!(app.modal.is_none());
    assert!(app.status.contains("Java missing"));
}

#[tokio::test]
async fn declining_crash_analysis_keeps_logs_unread() {
    let mut app = populated().await;
    let _ = app.update(Message::GameFinished(Ok(finished_game(false))));
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::OPEN_DURATION,
    ));
    for message in click(&mut app, "暂不分析") {
        let _ = app.update(message);
    }
    assert!(!app.ai.loading_log);
    assert!(app.ai.crash_log.is_none());
    assert!(!app.ai.busy);
}

#[tokio::test]
async fn account_controls_display_loaded_accounts_and_dispatch_real_actions() {
    use crate::accounts::{AccountIndex, Message as AccountMessage};
    use mc_core::AuthAccount;
    let mut app = populated().await;
    let _ = app.update(Message::Accounts(AccountMessage::Loaded(Ok(
        AccountIndex {
            accounts: vec![
                AuthAccount {
                    id: "one".into(),
                    username: "ActualPlayer".into(),
                    uuid: "one-uuid".into(),
                },
                AuthAccount {
                    id: "two".into(),
                    username: "SecondPlayer".into(),
                    uuid: "two-uuid".into(),
                },
            ],
            active: Some("one".into()),
        },
    ))));
    assert_eq!(app.accounts.name(), "ActualPlayer");
    assert!(click(&mut app, "ActualPlayer")
        .iter()
        .any(|m| matches!(m, Message::Profile)));
    let _ = app.update(Message::Profile);
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::OPEN_DURATION,
    ));
    assert!(click(&mut app, "使用此账户").iter().any(|m| matches!(m,
        Message::Accounts(AccountMessage::Select(id)) if id == "two")));
    assert!(click(&mut app, "退出登录").iter().any(|m| matches!(m,
        Message::Accounts(AccountMessage::Remove(id)) if id == "one")));
}

#[tokio::test]
async fn launch_without_an_account_opens_account_management() {
    let mut app = populated().await;
    app.accounts.busy = false;
    app.instances.iter_mut().for_each(|i| i.installed = true);
    let _ = app.update(Message::Launch);
    assert_eq!(app.modal, Some(crate::app::Modal::Profile));
    assert!(!app.launching);
    assert!(app.status.contains("登录"));
}

#[tokio::test]
async fn microsoft_settings_are_reachable_from_account_dialog_and_clickable_at_both_sizes() {
    use crate::accounts::{AccountIndex, Message as AccountMessage};
    let mut app = populated().await;
    let _ = app.update(Message::Accounts(AccountMessage::Loaded(Ok(
        AccountIndex::default(),
    ))));
    let _ = app.update(Message::Profile);
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::OPEN_DURATION,
    ));
    for message in click(&mut app, "配置 Microsoft 登录") {
        let _ = app.update(message);
    }
    assert_eq!(app.page, Page::Settings);
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::PAGE_DURATION,
    ));
    let _ = app.update(Message::Accounts(AccountMessage::ClientId(
        "12345678-1234-1234-1234-123456789abc".into(),
    )));
    for size in [Size::new(1024., 680.), Size::new(1536., 921.)] {
        app.viewport = size;
        assert!(click(&mut app, "账户登录")
            .iter()
            .any(|m| matches!(m, Message::Settings(_))));
        assert!(click(&mut app, "保存登录配置")
            .iter()
            .any(|m| matches!(m, Message::Accounts(AccountMessage::SaveLoginSettings))));
        assert!(click(&mut app, "管理账户")
            .iter()
            .any(|m| matches!(m, Message::Profile)));
    }
}

#[tokio::test]
async fn sidebar_clicks_route_from_every_page_at_both_sizes() {
    let mut app = populated().await;
    for size in [Size::new(1024., 680.), Size::new(1536., 921.)] {
        app.viewport = size;
        for from in Page::ALL {
            for to in Page::ALL {
                app.page = from;
                let messages = click(
                    &mut app,
                    if to == Page::Ai {
                        "新对话"
                    } else {
                        to.title()
                    },
                );
                assert!(
                    messages
                        .iter()
                        .any(|m| matches!(m, Message::Navigate(p) if *p == to)
                            || (to == Page::Ai
                                && matches!(
                                    m,
                                    Message::Workspace(crate::workspace::Message::NewChat)
                                ))),
                    "Sidebar click did not reach {to:?} from {from:?} at {size:?}: {messages:?}"
                );
                for message in messages {
                    let _ = app.update(message);
                }
                assert_eq!(app.page, to);
            }
        }
    }
}

#[tokio::test]
async fn download_and_settings_tabs_are_clickable_and_state_survives_navigation() {
    let mut app = populated().await;
    app.page = Page::Download;
    for title in [
        "版本文件",
        "配置要求",
        "相关资源",
        "版本介绍",
        "光影包",
        "游戏版本",
    ] {
        let messages = click(&mut app, title);
        assert!(
            messages.iter().any(|m| matches!(m, Message::Download(_))),
            "{title}"
        );
        for message in messages {
            let _ = app.update(message);
        }
    }
    let _ = app.update(Message::Ai(crate::ai::Message::Prompt(
        "汉化这个整合包".into(),
    )));
    let _ = app.update(Message::Navigate(Page::Settings));
    for title in ["环境配置", "常规"] {
        let messages = click(&mut app, title);
        assert!(messages.iter().any(|m| matches!(m, Message::Settings(_))));
        for message in messages {
            let _ = app.update(message);
        }
    }
    let _ = app.update(Message::Navigate(Page::Ai));
    assert_eq!(app.ai.prompt, "汉化这个整合包");
}

#[tokio::test]
async fn ai_request_reaches_the_runtime_and_retains_local_page_animation() {
    let mut app = populated().await;
    let _ = app.update(Message::Navigate(Page::Ai));
    app.ai.connection.config.model = "test-model".into();
    let _ = app.update(Message::Ai(crate::ai::Message::Prompt("配置建议".into())));
    let request = app.update(Message::Ai(crate::ai::Message::Submit));
    assert!(request.units() >= 1);
    assert!(app.ai.busy);
    assert_eq!(
        app.update(Message::Ai(crate::ai::Message::Submit)).units(),
        0
    );
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::PAGE_DURATION,
    ));
    let _ = app.update(Message::Ai(crate::ai::Message::ApiReply(Ok(
        "模型建议".into()
    ))));
    assert_eq!(app.page, Page::Ai);
    assert!(app.outgoing_page.is_none());
    assert_eq!(app.ai.messages.last().unwrap().content, "模型建议");
    assert!(!app.ai.busy);
}

#[tokio::test]
async fn ai_settings_navigation_save_controls_and_application() {
    use crate::ai_settings::{Connection, Message as SettingMessage};
    let mut app = populated().await;
    let _ = app.update(Message::Navigate(Page::Ai));
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::PAGE_DURATION,
    ));
    for message in click(&mut app, "AI 设置") {
        let _ = app.update(message);
    }
    assert_eq!(app.page, Page::Settings);
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::PAGE_DURATION,
    ));
    for size in [Size::new(1024., 680.), Size::new(1280., 768.)] {
        app.viewport = size;
        assert!(click(&mut app, "保存并应用")
            .iter()
            .any(|m| matches!(m, Message::AiSettings(SettingMessage::Save))));
        assert!(click(&mut app, "测试连接")
            .iter()
            .any(|m| matches!(m, Message::AiSettings(SettingMessage::Check))));
    }
    let _ = app.update(Message::AiSettings(SettingMessage::Model(
        "unsaved-model".into(),
    )));
    assert!(app.ai.connection.config.model.is_empty());
    let mut connection = Connection::default();
    connection.config.model = "saved-model".into();
    let _ = app.update(Message::AiSettings(SettingMessage::Saved(Ok(connection))));
    assert_eq!(app.ai.connection.config.model, "saved-model");
    let _ = app.update(Message::AiSettings(SettingMessage::Saved(Err(
        "disk full".into()
    ))));
    assert_eq!(app.ai.connection.config.model, "saved-model");
}

#[tokio::test]
async fn modal_blocks_sidebar_until_dismissed() {
    let mut app = populated().await;
    let _ = app.update(Message::EditInstance);
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::OPEN_DURATION,
    ));
    let messages = click(&mut app, "游戏下载");
    assert!(!messages.iter().any(|m| matches!(m, Message::Navigate(_))));
    let _ = app.update(Message::Dismiss);
    assert!(
        app.modal.is_some(),
        "Retain the dialog during the exit fade"
    );
    assert!(!click(&mut app, "游戏下载")
        .iter()
        .any(|m| matches!(m, Message::Navigate(_))));
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::CLOSE_DURATION,
    ));
    assert!(app.modal.is_none());
    assert!(click(&mut app, "游戏下载")
        .iter()
        .any(|m| matches!(m, Message::Navigate(Page::Download))));
}

#[tokio::test]
async fn rapid_navigation_and_modal_reopen_settle_without_losing_page_state() {
    let mut app = populated().await;
    let _ = app.update(Message::Ai(crate::ai::Message::Prompt(
        "保留这段输入".into(),
    )));
    for page in [Page::Download, Page::Settings, Page::Ai] {
        let _ = app.update(Message::Navigate(page));
    }
    assert_eq!(app.page, Page::Ai);
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::PAGE_DURATION,
    ));
    assert!(!app.animating());
    assert!(app.outgoing_page.is_none());
    assert_eq!(app.ai.prompt, "保留这段输入");
    let _ = app.update(Message::Profile);
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::OPEN_DURATION,
    ));
    let _ = app.update(Message::Dismiss);
    let _ = app.update(Message::Profile);
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::OPEN_DURATION,
    ));
    assert_eq!(app.modal, Some(crate::app::Modal::Profile));
    assert_eq!(app.modal_motion.value(app.animation_time), 1.0);
    assert!(!app.animating());
}

#[test]
fn pop_hit_testing_follows_the_visible_button_and_blocks_exit_input() {
    for interactive in [true, false] {
        let button = iced::widget::button("action")
            .width(200)
            .height(100)
            .on_press(());
        let mut ui = Simulator::with_size(
            Settings::default(),
            Size::new(300., 200.),
            crate::motion::pop(button, 0.5, interactive),
        );
        // At half progress the button occupies x=3..197, y=7.5..104.5.
        ui.point_at((1., 50.));
        ui.simulate(iced_test::simulator::click());
        ui.point_at((100., 103.));
        ui.simulate(iced_test::simulator::click());
        assert_eq!(ui.into_messages().count(), usize::from(interactive));
    }
}

#[test]
fn fading_switch_accepts_one_click_and_reverses_before_the_fade_finishes() {
    use crate::motion::{Toggle, SWITCH_DURATION};
    use std::time::{Duration, Instant};
    let mut toggle = Toggle::new(false);
    let start = Instant::now();
    for (millis, expected) in [(0, true), (20, false), (40, true)] {
        let now = start + Duration::from_millis(millis);
        let mut ui = Simulator::with_size(
            Settings::default(),
            Size::new(150., 40.),
            toggle.view(now, 26., |value| value),
        );
        ui.point_at((20., 13.));
        ui.simulate(iced_test::simulator::click());
        let messages: Vec<_> = ui.into_messages().collect();
        assert_eq!(messages, [expected]);
        toggle.set(messages[0], now);
        assert!(toggle.active(now));
    }
    let now = start + SWITCH_DURATION + Duration::from_millis(40);
    assert!(!toggle.active(now));
    let mut ui = Simulator::with_size(
        Settings::default(),
        Size::new(150., 40.),
        toggle.labeled_view(now, 24., "联网搜索", |value| value),
    );
    ui.click("联网搜索").unwrap();
    assert_eq!(ui.into_messages().collect::<Vec<_>>(), [false]);
}

#[tokio::test]
async fn page_cards_settle_in_half_a_second_and_settings_reset_animates_switches() {
    use crate::motion::{CARD_DURATION, PAGE_DURATION, SWITCH_DURATION};
    let mut app = populated().await;
    let _ = app.update(Message::Navigate(Page::Settings));
    let start = app.animation_time;
    let _ = app.update(Message::Animate(start + CARD_DURATION));
    assert_eq!(app.card_motion.value(app.animation_time), 1.0);
    assert!(!app.card_motion.active(app.animation_time));
    let _ = app.update(Message::Animate(start + PAGE_DURATION));
    let _ = app.update(Message::Settings(crate::settings::Message::Toggle(0, true)));
    assert!(app.animating());
    let _ = app.update(Message::Animate(app.animation_time + SWITCH_DURATION));
    assert!(!app.animating());
    let _ = app.update(Message::Settings(crate::settings::Message::Reset));
    assert!(app.animating());
    let _ = app.update(Message::Animate(app.animation_time + SWITCH_DURATION));
    assert!(!app.animating());
}

#[tokio::test]
async fn game_settings_controls_work_at_minimum_window_size_and_drafts_survive_navigation() {
    use crate::game_settings::Message as GameMessage;
    let mut app = populated().await;
    app.viewport = Size::new(1024., 680.);
    let _ = app.update(Message::Navigate(Page::Settings));
    for message in click(&mut app, "游戏设置") {
        let _ = app.update(message);
    }
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::PAGE_DURATION,
    ));
    let second = app
        .environment
        .game_root
        .with_file_name(".minecraft-modpacks");
    let _ = app.update(Message::GameSettings(GameMessage::Prepared(Ok((
        second.clone(),
        false,
    )))));
    for message in click(&mut app, "设为当前") {
        assert!(matches!(
            message,
            Message::GameSettings(GameMessage::Select(1))
        ));
        let _ = app.update(message);
    }
    assert_eq!(app.game_settings.draft.game_root, second);
    assert_ne!(
        app.environment.game_root, second,
        "draft must not affect launching before save"
    );
    let _ = app.update(Message::GameSettings(GameMessage::MemoryPercent(25)));
    let _ = app.update(Message::Navigate(Page::Home));
    let _ = app.update(Message::Navigate(Page::Settings));
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::PAGE_DURATION,
    ));
    assert_eq!(app.game_settings.max_memory, "8192");
    let messages = click(&mut app, "保存并应用");
    assert!(messages
        .iter()
        .any(|message| matches!(message, Message::GameSettings(GameMessage::Save))));

    let mut ui = simulator(&app);
    ui.point_at((800., 500.));
    ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
        delta: iced::mouse::ScrollDelta::Pixels { x: 0., y: -350. },
    })]);
    ui.click("检测 Java")
        .expect("Java controls must be accessible after scrolling");
    assert!(ui
        .into_messages()
        .any(|message| matches!(message, Message::GameSettings(GameMessage::CheckJava))));

    let previous = app.environment.game_root.clone();
    let _ = app.update(Message::GameSettings(GameMessage::Saved(Err(
        "read-only".into()
    ))));
    assert_eq!(app.environment.game_root, previous);
    let mut saved = app.game_settings.draft.clone();
    saved.max_memory_mb = 8192;
    let task = app.update(Message::GameSettings(GameMessage::Saved(Ok(saved))));
    assert_eq!(task.units(), 1, "applying a collection must rescan it");
    assert!(app.loading);
    assert!(app.active.is_empty());
    assert!(
        app.instances.is_empty(),
        "version IDs from a previous collection must not survive"
    );
    assert_eq!(app.environment.game_root, second);
    assert_eq!(app.environment.launch_options().max_memory_mb, 8192);
}

#[tokio::test]
async fn memory_radio_buttons_and_ratio_slider_control_the_saved_launch_policy() {
    use crate::game_settings::Message as GameMessage;
    use crate::runtime_memory::MemoryMode;
    let mut app = populated().await;
    let _ = app.update(Message::Navigate(Page::Settings));
    let _ = app.update(Message::Settings(crate::settings::Message::Tab(1)));
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::PAGE_DURATION,
    ));
    let _ = app.update(Message::GameSettings(GameMessage::MemoryMode(
        MemoryMode::Automatic,
    )));
    for size in [Size::new(1024., 680.), Size::new(1280., 768.)] {
        app.viewport = size;
        let _ = app.update(Message::GameSettings(GameMessage::MemoryPercent(25)));
        let _ = app.update(Message::GameSettings(GameMessage::MemoryMode(
            MemoryMode::Automatic,
        )));
        let mut ui = simulator(&app);
        ui.point_at((800., 500.));
        ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
            delta: iced::mouse::ScrollDelta::Pixels { x: 0., y: -2000. },
        })]);
        ui.click(iced_test::selector::id("memory-custom")).unwrap();
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(messages.iter().any(|message| matches!(
            message,
            Message::GameSettings(GameMessage::MemoryMode(MemoryMode::Custom))
        )));
        for message in messages {
            let _ = app.update(message);
        }
        let mut ui = simulator(&app);
        ui.point_at((800., 500.));
        ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
            delta: iced::mouse::ScrollDelta::Pixels { x: 0., y: -2000. },
        })]);
        let slider = ui
            .find(iced_test::selector::id("memory-ratio-slider"))
            .unwrap()
            .visible_bounds()
            .unwrap();
        ui.point_at((slider.x + slider.width * 0.6, slider.center_y()));
        ui.simulate(iced_test::simulator::click());
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(messages.iter().any(|message| matches!(message, Message::GameSettings(GameMessage::MemoryPercent(value)) if (50..=58).contains(value))), "{size:?}: slider={slider:?}, messages={messages:?}");
        for message in messages {
            let _ = app.update(message);
        }
        assert_eq!(app.game_settings.draft.memory_mode, MemoryMode::Custom);
        assert!(app.game_settings.draft.memory_percent >= 50);
        assert_ne!(
            app.environment.memory_percent,
            app.game_settings.draft.memory_percent
        );
    }
}

#[tokio::test]
async fn download_preferences_apply_to_the_client_and_controls_remain_accessible() {
    use crate::download_settings::Message as SettingMessage;
    use mc_core::{DownloadSettings, DownloadSource};
    let mut app = populated().await;
    let _ = app.update(Message::Navigate(Page::Settings));
    for message in click(&mut app, "下载安装") {
        let _ = app.update(message);
    }
    let _ = app.update(Message::Animate(
        app.animation_time + crate::motion::PAGE_DURATION,
    ));
    for size in [Size::new(1024., 680.), Size::new(1280., 768.)] {
        app.viewport = size;
        let mut ui = simulator(&app);
        if ui.click("16").is_err() {
            ui.point_at((700., 400.));
            ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
                delta: iced::mouse::ScrollDelta::Pixels { x: 0., y: -900. },
            })]);
            ui.click("16").unwrap();
        }
        for message in ui.into_messages() {
            assert!(matches!(
                message,
                Message::DownloadSettings(SettingMessage::Parallel(_))
            ));
            let _ = app.update(message);
        }
        assert_eq!(app.download_settings.parallel, "16");
        assert_eq!(
            app.download
                .client
                .as_ref()
                .unwrap()
                .settings()
                .parallel_downloads,
            8
        );
        assert!(click(&mut app, "保存并应用")
            .iter()
            .any(|message| matches!(message, Message::DownloadSettings(SettingMessage::Save))));
    }
    let _ = app.update(Message::Navigate(Page::Home));
    let _ = app.update(Message::Navigate(Page::Settings));
    assert_eq!(app.download_settings.parallel, "16");
    let config = DownloadSettings {
        source: DownloadSource::Bmclapi,
        parallel_downloads: 16,
        ..Default::default()
    };
    let _ = app.update(Message::DownloadSettings(SettingMessage::Saved(Ok(
        config.clone()
    ))));
    assert_eq!(app.download.client.as_ref().unwrap().settings(), &config);
    assert_eq!(app.download_settings.saved, config);
    let _ = app.update(Message::DownloadSettings(SettingMessage::Saved(Err(
        "disk full".into(),
    ))));
    assert_eq!(
        app.download
            .client
            .as_ref()
            .unwrap()
            .settings()
            .parallel_downloads,
        16
    );
    assert_eq!(
        app.update(Message::Navigate(Page::Download)).units(),
        1,
        "saving a source must cause the catalogue to load through the new client"
    );
}

#[tokio::test]
async fn vanilla_install_uses_current_collection_and_rescans_only_after_success() {
    use crate::{
        download::Message as DownloadMessage,
        instance_wizard::{Choice, Message as WizardMessage},
    };
    let mut app = populated().await;
    let version = app.download.versions[0].id.clone();
    let root = app.environment.game_root.clone();
    assert_eq!(
        app.update(Message::Download(DownloadMessage::Install(version.clone())))
            .units(),
        0
    );
    assert_eq!(app.modal, Some(crate::app::Modal::InstanceWizard));
    assert_eq!(app.instance_wizard.choice, Choice::Vanilla);
    assert_eq!(app.instance_wizard.minecraft, version);
    assert_eq!(app.instance_wizard.root, root);
    assert!(app.download.installing.is_none());
    assert!(!app.instance_wizard.installing);
    assert!(!app.loading, "opening the wizard must not start a scan");
    assert_eq!(
        app.update(Message::InstanceWizard(WizardMessage::Confirm))
            .units(),
        0
    );
    assert!(
        !app.instance_wizard.installing,
        "confirmation requires a preview"
    );
    assert_eq!(
        app.update(Message::InstanceWizard(WizardMessage::Preview))
            .units(),
        1
    );
    assert!(app.instance_wizard.busy);
    let generation = app.instance_wizard.generation;
    let _ = app.update(Message::InstanceWizard(WizardMessage::Prepared(
        generation,
        Err("preview failed".into()),
    )));
    assert!(!app.instance_wizard.busy);
    assert!(!app.loading);
    assert!(app.instance_wizard.notice.contains("preview failed"));
    assert_eq!(
        app.update(Message::InstanceWizard(WizardMessage::Preview))
            .units(),
        1
    );
    // Backend plan/Confirm is covered separately; inject the confirmed install stage here.
    app.instance_wizard.installing = true;
    let generation = app.instance_wizard.generation;
    let target = app.instance_wizard.target.clone();
    let before = app.game_settings.java.clone();
    let _ = app.update(Message::GameSettings(crate::game_settings::Message::Java(
        "different-java".into(),
    )));
    let _ = app.update(Message::GameSettings(
        crate::game_settings::Message::Folder("other".into()),
    ));
    assert_eq!(
        app.game_settings.java, before,
        "collection settings are locked during installation"
    );
    assert_eq!(app.environment.game_root, root);
    assert_eq!(app.update(Message::Launch).units(), 0);
    assert!(!app.launching);
    assert_eq!(
        app.update(Message::Download(DownloadMessage::Install(version)))
            .units(),
        0
    );
    let _ = app.update(Message::InstanceWizard(WizardMessage::Target(
        "different-target".into(),
    )));
    assert_eq!(app.instance_wizard.target, target);
    assert_eq!(app.instance_wizard.root, root);
    assert_eq!(app.instance_wizard.generation, generation);
    assert_eq!(
        app.update(Message::InstanceWizard(WizardMessage::Finished(
            generation + 1,
            Ok("versions/stale".into())
        )))
        .units(),
        0
    );
    assert!(app.instance_wizard.installing);
    assert!(!app.loading);
    let _ = app.update(Message::InstanceWizard(WizardMessage::Progress(
        generation,
        mc_core::DownloadProgress {
            completed: 2,
            total: 4,
            reused: 1,
        },
    )));
    assert_eq!(app.instance_wizard.progress.as_ref().unwrap().completed, 2);
    let _ = app.update(Message::InstanceWizard(WizardMessage::Finished(
        generation,
        Err("hash mismatch".into()),
    )));
    assert!(!app.instance_wizard.installing);
    assert!(!app.loading);
    assert!(app.instance_wizard.notice.contains("hash mismatch"));
    assert_eq!(
        app.update(Message::InstanceWizard(WizardMessage::Preview))
            .units(),
        1
    );
    app.instance_wizard.installing = true;
    let generation = app.instance_wizard.generation;
    let key = format!("versions/{target}");
    let task = app.update(Message::InstanceWizard(WizardMessage::Finished(
        generation,
        Ok(key.clone()),
    )));
    assert_eq!(task.units(), 1);
    assert!(app.loading);
    assert!(!app.instance_wizard.installing);
    assert_eq!(app.active, key);
    assert_eq!(app.instance_wizard.root, root);
}

#[tokio::test]
async fn chat_composer_and_clear_work_at_both_sizes_without_dashboard_cards() {
    let mut app = populated().await;
    app.page = Page::Ai;
    app.ai.connection.config.model = "fixture".into();
    for size in [Size::new(1024., 680.), Size::new(1536., 921.)] {
        app.viewport = size;
        let _ = app.update(Message::Ai(crate::ai::Message::Prompt("测试问题".into())));
        assert!(simulator(&app).find("你可以这样问").is_err());
        assert!(simulator(&app).find("实用示例").is_err());
        assert!(simulator(&app).find("任务列表").is_err());
        let messages = click(&mut app, "发送");
        assert!(messages
            .iter()
            .any(|m| matches!(m, Message::Ai(crate::ai::Message::Submit))));
        for message in messages {
            let _ = app.update(message);
        }
        assert!(app.ai.busy);
        let _ = app.update(Message::Ai(crate::ai::Message::ApiReply(Ok(
            "测试回复".into()
        ))));
        assert!(simulator(&app).find("测试回复").is_ok());
        for message in click(&mut app, "清空会话") {
            let _ = app.update(message);
        }
        assert!(app.ai.messages.is_empty());
    }
}

#[tokio::test]
async fn resource_search_and_result_controls_are_clickable_at_both_sizes() {
    let mut app = populated().await;
    app.page = Page::Download;
    for instance in &mut app.instances {
        instance.installed = true;
    }
    for size in [Size::new(1024., 680.), Size::new(1536., 921.)] {
        app.viewport = size;
        for message in click(&mut app, "Mod") {
            let _ = app.update(message);
        }
        // The HTTP adapter has separate wire tests; inject its decoded response here.
        let generation = app.download.resources.test_generation();
        let page = mc_core::ResourcePage {
            hits: vec![mc_core::ResourceProject {
                project_id: "sodium".into(),
                slug: "sodium".into(),
                title: "Sodium".into(),
                description: "Renderer".into(),
                author: "author".into(),
                downloads: 42,
                categories: vec!["fabric".into()],
                versions: vec!["1.21.1".into()],
            }],
            total_hits: 45,
            offset: 0,
            limit: 20,
        };
        let _ = app.update(Message::Download(crate::download::Message::Resources(
            crate::resources::Message::Loaded(generation, Ok(page)),
        )));
        assert!(simulator(&app).find("安装到实例").is_ok());
        assert!(simulator(&app).find("MC 版本筛选").is_err());
        assert_eq!(
            app.download.resources.selected_instance().unwrap().id,
            app.active
        );
        assert!(click(&mut app, "搜索").iter().any(|m| matches!(
            m,
            Message::Download(crate::download::Message::Resources(
                crate::resources::Message::Search
            ))
        )));
        for message in click(&mut app, "Sodium") {
            let _ = app.update(message);
        }
        assert_eq!(app.download.resources.selected.as_deref(), Some("sodium"));
        let _ = app.update(Message::Animate(
            app.animation_time + crate::motion::LOADING_DURATION,
        ));
        assert!(click(&mut app, "复制项目链接").iter().any(|m| matches!(
            m,
            Message::Download(crate::download::Message::Resources(
                crate::resources::Message::CopyUrl
            ))
        )));
        assert!(click(&mut app, "下一页").iter().any(|m| matches!(
            m,
            Message::Download(crate::download::Message::Resources(
                crate::resources::Message::Page(true)
            ))
        )));
    }
}

#[path = "ui_capture_tests.rs"]
mod captures;

#[tokio::test]
async fn download_and_wizard_tree_diff_never_panics_on_state_transitions() {
    use crate::download::Message as DownloadMessage;
    use crate::instance_wizard::Message as WizardMessage;
    use iced::advanced::widget::Tree;

    let mut app = populated().await;
    let _ = app.update(Message::Navigate(Page::Download));
    let mut tree = Tree::new(app.view().as_widget());
    let mut sync = |app: &Launcher| {
        let element = app.view();
        tree.diff(element.as_widget());
    };

    sync(&app);
    let version = app.download.versions[0].id.clone();
    let _ = app.update(Message::Download(DownloadMessage::Select(version.clone())));
    sync(&app);
    let _ = app.update(Message::Download(DownloadMessage::Install(version.clone())));
    sync(&app);
    let _ = app.update(Message::Download(DownloadMessage::InstallProgress(
        mc_core::DownloadProgress {
            completed: 1,
            total: 4,
            reused: 0,
        },
    )));
    sync(&app);
    let _ = app.update(Message::Download(DownloadMessage::Installed(
        version,
        app.environment.game_root.clone(),
        Ok(()),
    )));
    sync(&app);

    let _ = app.update(Message::OpenInstanceWizard);
    sync(&app);
    let _ = app.update(Message::InstanceWizard(WizardMessage::Kind(
        crate::instance_wizard::Choice::Vanilla,
    )));
    sync(&app);
    let _ = app.update(Message::InstanceWizard(WizardMessage::Preview));
    sync(&app);
    let _ = app.update(Message::InstanceWizard(WizardMessage::Progress(
        app.instance_wizard.generation,
        mc_core::DownloadProgress {
            completed: 1,
            total: 4,
            reused: 0,
        },
    )));
    sync(&app);
    let _ = app.update(Message::InstanceWizard(WizardMessage::Finished(
        app.instance_wizard.generation,
        Ok("versions/test".into()),
    )));
    sync(&app);
}

#[tokio::test]
async fn download_empty_to_loaded_and_modal_transitions_tree_diff() {
    use crate::download::Message as DownloadMessage;
    use crate::resources::Message as ResourceMessage;
    use iced::advanced::widget::Tree;

    let mut app = populated().await;
    let versions = app.download.versions.clone();
    app.download.versions.clear();
    app.download.selected = None;

    let _ = app.update(Message::Navigate(Page::Download));
    let mut tree = Tree::new(app.view().as_widget());
    let mut sync = |app: &Launcher| {
        let element = app.view();
        tree.diff(element.as_widget());
    };

    sync(&app);
    let gen = app.download.catalog_generation;
    let _ = app.update(Message::Download(DownloadMessage::CatalogLoaded(
        gen,
        Ok(versions),
    )));
    sync(&app);
    let _ = app.update(Message::Download(DownloadMessage::Search(
        "__no_such_version__".into(),
    )));
    sync(&app);
    let _ = app.update(Message::Download(DownloadMessage::Search(String::new())));
    sync(&app);

    let _ = app.update(Message::Download(DownloadMessage::Category(1)));
    sync(&app);
    let res_gen = app.download.resources.test_generation();
    let _ = app.update(Message::Download(DownloadMessage::Resources(
        ResourceMessage::Loaded(
            res_gen,
            Ok(mc_core::ResourcePage {
                hits: vec![],
                total_hits: 0,
                offset: 0,
                limit: 20,
            }),
        ),
    )));
    sync(&app);
    let _ = app.update(Message::Download(DownloadMessage::Resources(
        ResourceMessage::Loaded(
            res_gen,
            Ok(mc_core::ResourcePage {
                hits: vec![mc_core::ResourceProject {
                    project_id: "sodium".into(),
                    slug: "sodium".into(),
                    title: "Sodium".into(),
                    description: "FPS".into(),
                    author: "jellysquid3".into(),
                    downloads: 1,
                    categories: vec!["fabric".into()],
                    versions: vec!["1.21.1".into()],
                }],
                total_hits: 1,
                offset: 0,
                limit: 20,
            }),
        ),
    )));
    sync(&app);
}

#[path = "workspace_ui_tests.rs"]
mod workspace_ui;

#[tokio::test]
async fn returning_to_download_rebinds_resource_targets_after_collection_changes() {
    let mut app = populated().await;
    for instance in &mut app.instances {
        instance.installed = true;
    }
    let _ = app.update(Message::Navigate(Page::Download));
    assert_eq!(app.download.resources.selected_instance().unwrap().root, app.environment.game_root);
    let _ = app.update(Message::Navigate(Page::Home));
    app.environment.game_root = app.environment.game_root.join("other-collection");
    let _ = app.update(Message::Navigate(Page::Download));
    assert_eq!(app.download.resources.selected_instance().unwrap().root, app.environment.game_root);
}

#[path = "project_menu_tests.rs"]
mod project_menu_controls;

#[path = "instance_features_tests.rs"]
mod instance_features;

#[path = "general_ui_tests.rs"]
mod general_settings;

#[path = "loader_diagnostics_ui_tests.rs"]
mod loader_diagnostics;

#[path = "dependency_rules_ui_tests.rs"]
mod dependency_rules;

#[path = "change_plans_ui_tests.rs"]
mod change_plans_review;

#[path = "pack_ui_tests.rs"]
mod packs_ui;
