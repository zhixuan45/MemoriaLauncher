use crate::{
    app::{Launcher, Message},
    assets::{icon, Icon},
    models::InstanceEntry,
    motion_renderer::Element,
    theme::{self, bold, label, GREEN, MUTED, WHITE},
};
use iced::{
    widget::{button, column, container, progress_bar, row, tooltip, Space},
    Alignment, Color, Fill,
};
use mc_core::{AuthStage, LaunchStage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LaunchStep {
    JavaCheck,
    AccountAuth,
    VerifyFiles,
    PrepareRuntime,
    StartGame,
    Running,
}

pub const STEPS: [LaunchStep; 5] = [
    LaunchStep::JavaCheck,
    LaunchStep::AccountAuth,
    LaunchStep::VerifyFiles,
    LaunchStep::PrepareRuntime,
    LaunchStep::StartGame,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchUpdate {
    ReadingConfig,
    CheckingJava { required_major: Option<u32> },
    ResolvingMemory { java_major: u32 },
    RepairingLogging,
    Core(LaunchStage),
}

#[derive(Debug, Clone, PartialEq)]
pub struct LaunchProgress {
    pub instance_id: String,
    pub instance_name: String,
    pub offline_account: bool,
    pub step: LaunchStep,
    pub stage_title: String,
    pub detail: String,
    pub progress: f32,
    pub running: bool,
}

impl LaunchProgress {
    pub fn started(instance_id: String, instance_name: String, offline_account: bool) -> Self {
        Self {
            instance_id,
            instance_name,
            offline_account,
            step: LaunchStep::JavaCheck,
            stage_title: "准备启动".into(),
            detail: "正在读取实例配置与版本需求…".into(),
            progress: 0.03,
            running: false,
        }
    }

    pub fn apply_update(&mut self, update: LaunchUpdate) {
        let (step, title, detail, raw) = match update {
            LaunchUpdate::ReadingConfig => (
                LaunchStep::JavaCheck,
                "检查环境".to_string(),
                "正在读取实例配置与版本需求…".to_string(),
                0.05,
            ),
            LaunchUpdate::CheckingJava { required_major } => (
                LaunchStep::JavaCheck,
                "检查 Java".to_string(),
                match required_major {
                    Some(major) => format!("正在检查并匹配 Java {major}…"),
                    None => "正在检查可用 Java 运行时…".to_string(),
                },
                0.10,
            ),
            LaunchUpdate::ResolvingMemory { java_major } => (
                LaunchStep::JavaCheck,
                "检查 Java".to_string(),
                format!("已匹配 Java {java_major}，正在分配内存与启动选项…"),
                0.20,
            ),
            LaunchUpdate::RepairingLogging => (
                LaunchStep::JavaCheck,
                "检查日志".to_string(),
                "正在检查并补全日志配置…".to_string(),
                0.25,
            ),
            LaunchUpdate::Core(stage) => match stage {
                LaunchStage::Authenticating(auth_stage) => {
                    let (title, detail, raw) = match auth_stage {
                        AuthStage::OfflineSession => (
                            "离线会话".to_string(),
                            "正在准备离线账户会话…".to_string(),
                            0.56,
                        ),
                        AuthStage::LoadingCredential => (
                            "联网验证正版".to_string(),
                            "正在读取已保存的正版登录凭据…".to_string(),
                            0.30,
                        ),
                        AuthStage::RefreshingMicrosoftToken => (
                            "联网验证正版".to_string(),
                            "正在联网刷新 Microsoft 令牌…".to_string(),
                            0.35,
                        ),
                        AuthStage::AuthenticatingXboxLive => (
                            "联网验证正版".to_string(),
                            "正在联网进行 Xbox Live 认证…".to_string(),
                            0.40,
                        ),
                        AuthStage::AuthenticatingXsts => (
                            "联网验证正版".to_string(),
                            "正在联网验证 XSTS 安全令牌…".to_string(),
                            0.45,
                        ),
                        AuthStage::AuthenticatingMinecraft => (
                            "联网验证正版".to_string(),
                            "正在联网换取 Minecraft 正版会话…".to_string(),
                            0.50,
                        ),
                        AuthStage::CheckingEntitlements => (
                            "联网验证正版".to_string(),
                            "正在联网核验正版游戏拥有权…".to_string(),
                            0.53,
                        ),
                        AuthStage::FetchingProfile => (
                            "联网验证正版".to_string(),
                            "正在联网读取 Minecraft 角色信息…".to_string(),
                            0.56,
                        ),
                    };
                    (LaunchStep::AccountAuth, title, detail, raw)
                }
                LaunchStage::InspectingJava => (
                    LaunchStep::VerifyFiles,
                    "核验 Java".to_string(),
                    "正在复核所选 Java 运行时信息…".to_string(),
                    0.58,
                ),
                LaunchStage::VerifyingLibraries { checked, total } => {
                    let ratio = if total == 0 {
                        1.0
                    } else {
                        (checked as f32 / total as f32).clamp(0.0, 1.0)
                    };
                    (
                        LaunchStep::VerifyFiles,
                        "校验依赖".to_string(),
                        format!("正在校验支持库与核心文件 ({checked}/{total})…"),
                        0.58 + 0.10 * ratio,
                    )
                }
                LaunchStage::VerifyingAssets { checked, total } => {
                    let ratio = if total == 0 {
                        1.0
                    } else {
                        (checked as f32 / total as f32).clamp(0.0, 1.0)
                    };
                    (
                        LaunchStep::VerifyFiles,
                        "校验资源".to_string(),
                        format!("正在校验游戏资源 ({checked}/{total})…"),
                        0.68 + 0.18 * ratio,
                    )
                }
                LaunchStage::BuildingArguments => (
                    LaunchStep::PrepareRuntime,
                    "准备参数".to_string(),
                    "正在生成 JVM 与游戏启动参数…".to_string(),
                    0.88,
                ),
                LaunchStage::PreparingEnvironment => (
                    LaunchStep::PrepareRuntime,
                    "准备环境".to_string(),
                    "正在锁定实例并准备运行环境…".to_string(),
                    0.91,
                ),
                LaunchStage::ExtractingNatives { total } => (
                    LaunchStep::PrepareRuntime,
                    "解压本地库".to_string(),
                    if total == 0 {
                        "正在检查 Natives 本地库目录…".to_string()
                    } else {
                        format!("正在解压 {total} 个 Natives 本地库…")
                    },
                    0.94,
                ),
                LaunchStage::SpawningProcess => (
                    LaunchStep::StartGame,
                    "启动游戏".to_string(),
                    "正在启动 Minecraft Java 进程…".to_string(),
                    0.98,
                ),
            },
        };
        if step >= self.step {
            self.step = step;
        }
        self.stage_title = title;
        self.detail = detail;
        self.progress = self.progress.max(raw.clamp(0.0, 1.0));
    }

    pub fn mark_running(&mut self) {
        self.step = LaunchStep::Running;
        self.stage_title = "游戏运行中".into();
        self.detail = "游戏进程已启动，正在运行".into();
        self.progress = 1.0;
        self.running = true;
    }

    pub fn percent(&self) -> u8 {
        (self.progress * 100.0).round().clamp(0.0, 100.0) as u8
    }

    pub fn percent_f32(&self) -> f32 {
        (self.progress * 100.0).clamp(0.0, 100.0)
    }

    pub fn status_line(&self) -> String {
        format!(
            "[{} · {}%] {}",
            self.stage_title,
            self.percent(),
            self.detail
        )
    }

    pub fn step_label(&self, step: LaunchStep) -> &'static str {
        match step {
            LaunchStep::JavaCheck => "检查 Java",
            LaunchStep::AccountAuth => {
                if self.offline_account {
                    "离线会话"
                } else {
                    "联网验证正版"
                }
            }
            LaunchStep::VerifyFiles => "校验依赖",
            LaunchStep::PrepareRuntime => "准备环境",
            LaunchStep::StartGame | LaunchStep::Running => "启动游戏",
        }
    }
}

pub fn toolbar_button<'a>(app: &'a Launcher, instance: &'a InstanceEntry) -> Element<'a, Message> {
    if let Some(progress) = &app.launch_progress {
        let pct = progress.percent();
        let width = if app.viewport.width < 1200. {
            172.
        } else {
            212.
        };
        let button_body = container(
            button(
                column![
                    row![
                        label(&progress.stage_title, 10.).color(WHITE),
                        Space::new().width(Fill),
                        label(format!("{pct}%"), 10.).style(theme::accent_text),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    progress_bar(0.0..=100., progress.percent_f32())
                        .girth(4)
                        .style(theme::launch_progress_bar),
                ]
                .spacing(4)
                .width(Fill),
            )
            .width(width)
            .padding([5, 10])
            .style(theme::launch_progress_button),
        )
        .id("toolbar-launch-progress");
        return tooltip(
            button_body,
            label(
                format!("{} · {}（{pct}%）", progress.instance_name, progress.detail),
                11.,
            ),
            tooltip::Position::Bottom,
        )
        .into();
    }
    button(
        row![
            icon(
                Icon::Play,
                if crate::sidebar::can_launch(app, instance) {
                    GREEN
                } else {
                    MUTED
                },
                13.
            ),
            label(
                if app.launching {
                    "游戏运行中…"
                } else {
                    "启动实例"
                },
                11.
            )
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .padding(8)
    .style(theme::quiet)
    .on_press_maybe(crate::sidebar::can_launch(app, instance).then_some(
        Message::LaunchInstance(
            app.environment.game_root.clone(),
            instance.instance.id.clone(),
        ),
    ))
    .into()
}

pub fn hero_button<'a>(app: &'a Launcher, instance: &'a InstanceEntry) -> Element<'a, Message> {
    if let Some(progress) = &app.launch_progress {
        let pct = progress.percent();
        return container(
            button(
                column![
                    row![
                        icon(Icon::Play, GREEN, 14.),
                        bold(&progress.stage_title, 12.).color(WHITE),
                        Space::new().width(Fill),
                        bold(format!("{pct}%"), 12.).style(theme::accent_text),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                    progress_bar(0.0..=100., progress.percent_f32())
                        .girth(4)
                        .style(theme::launch_progress_bar),
                ]
                .spacing(6)
                .width(Fill),
            )
            .width(220)
            .padding([9, 16])
            .style(theme::launch_progress_button),
        )
        .id("hero-launch-button")
        .into();
    }
    button(
        row![
            icon(Icon::Play, Color::BLACK, 15.),
            bold(
                if app.launching {
                    "游戏运行中…"
                } else {
                    "开始游戏"
                },
                13.
            )
        ]
        .spacing(8),
    )
    .padding([12, 22])
    .style(theme::action)
    .on_press_maybe(crate::sidebar::can_launch(app, instance).then_some(Message::Launch))
    .into()
}

pub fn detail_panel<'a>(progress: &'a LaunchProgress) -> Element<'a, Message> {
    let pct = progress.percent();
    let mut steps = row![].spacing(10).align_y(Alignment::Center);
    for step in STEPS {
        let (prefix, color) = if progress.running || progress.step > step {
            ("✓ ", GREEN)
        } else if progress.step == step {
            ("● ", WHITE)
        } else {
            ("", MUTED)
        };
        steps = steps.push(label(format!("{prefix}{}", progress.step_label(step)), 10.).color(color));
    }
    container(
        column![
            row![
                bold(
                    format!("{} · {}", progress.instance_name, progress.stage_title),
                    12.
                ),
                Space::new().width(Fill),
                bold(format!("{pct}%"), 12.).style(theme::accent_text),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            progress_bar(0.0..=100., progress.percent_f32())
                .girth(6)
                .style(theme::launch_progress_bar),
            label(&progress.detail, 11.).color(MUTED),
            steps,
        ]
        .spacing(8),
    )
    .id("launch-progress-panel")
    .padding(14)
    .width(Fill)
    .style(theme::surface)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{AuthStage, LaunchStage};

    #[test]
    fn official_launch_stages_progress_monotonically_to_running() {
        let mut state = LaunchProgress::started("versions/1.21.1".into(), "1.21.1".into(), false);
        assert_eq!(state.percent(), 3);
        assert_eq!(state.step_label(LaunchStep::AccountAuth), "联网验证正版");

        let stages = [
            LaunchUpdate::ReadingConfig,
            LaunchUpdate::CheckingJava {
                required_major: Some(21),
            },
            LaunchUpdate::ResolvingMemory { java_major: 21 },
            LaunchUpdate::RepairingLogging,
            LaunchUpdate::Core(LaunchStage::Authenticating(AuthStage::LoadingCredential)),
            LaunchUpdate::Core(LaunchStage::Authenticating(
                AuthStage::RefreshingMicrosoftToken,
            )),
            LaunchUpdate::Core(LaunchStage::Authenticating(
                AuthStage::AuthenticatingXboxLive,
            )),
            LaunchUpdate::Core(LaunchStage::Authenticating(AuthStage::AuthenticatingXsts)),
            LaunchUpdate::Core(LaunchStage::Authenticating(
                AuthStage::AuthenticatingMinecraft,
            )),
            LaunchUpdate::Core(LaunchStage::Authenticating(
                AuthStage::CheckingEntitlements,
            )),
            LaunchUpdate::Core(LaunchStage::Authenticating(AuthStage::FetchingProfile)),
            LaunchUpdate::Core(LaunchStage::InspectingJava),
            LaunchUpdate::Core(LaunchStage::VerifyingLibraries {
                checked: 0,
                total: 10,
            }),
            LaunchUpdate::Core(LaunchStage::VerifyingLibraries {
                checked: 10,
                total: 10,
            }),
            LaunchUpdate::Core(LaunchStage::VerifyingAssets {
                checked: 0,
                total: 20,
            }),
            LaunchUpdate::Core(LaunchStage::VerifyingAssets {
                checked: 20,
                total: 20,
            }),
            LaunchUpdate::Core(LaunchStage::BuildingArguments),
            LaunchUpdate::Core(LaunchStage::PreparingEnvironment),
            LaunchUpdate::Core(LaunchStage::ExtractingNatives { total: 4 }),
            LaunchUpdate::Core(LaunchStage::SpawningProcess),
        ];

        let mut previous = state.progress;
        for update in stages {
            state.apply_update(update);
            assert!(
                state.progress >= previous,
                "progress regressed from {previous} to {}",
                state.progress
            );
            previous = state.progress;
        }
        assert_eq!(state.percent(), 98);
        assert_eq!(state.step, LaunchStep::StartGame);
        assert!(!state.running);

        state.mark_running();
        assert_eq!(state.percent(), 100);
        assert_eq!(state.step, LaunchStep::Running);
        assert!(state.running);
    }

    #[test]
    fn offline_launch_uses_offline_label_and_reaches_full_progress() {
        let mut state = LaunchProgress::started("versions/1.20.1".into(), "1.20.1".into(), true);
        assert_eq!(state.step_label(LaunchStep::AccountAuth), "离线会话");
        state.apply_update(LaunchUpdate::Core(LaunchStage::Authenticating(
            AuthStage::OfflineSession,
        )));
        assert_eq!(state.stage_title, "离线会话");
        assert!(state.percent() >= 50);
        state.mark_running();
        assert_eq!(state.percent(), 100);
    }
}
