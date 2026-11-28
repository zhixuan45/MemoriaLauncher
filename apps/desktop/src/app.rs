use crate::motion::{self, Tween};
use crate::motion_renderer::Element;
use crate::{models::InstanceEntry, shell, verification};
use iced::{event, window, Event, Subscription, Task};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    Download,
    Tools,
    Ai,
    Settings,
}

impl Page {
    #[cfg(test)]
    pub const ALL: [Self; 5] = [Self::Home, Self::Download, Self::Tools, Self::Ai, Self::Settings];
    pub fn title(self) -> &'static str {
        match self {
            Self::Home => "主页",
            Self::Download => "游戏下载",
            Self::Tools => "小工具",
            Self::Ai => "AI 对话",
            Self::Settings => "设置",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Animate(Instant),
    Loaded(Result<crate::local::LocalData, String>),
    Accounts(crate::accounts::Message),
    GameSettings(crate::game_settings::Message),
    DownloadSettings(crate::download_settings::Message),
    AiSettings(crate::ai_settings::Message),
    McpSettings(crate::mcp_settings::Message),
    InstanceSettings(crate::instance_settings::Message),
    Appearance(crate::appearance::Message),
    ResourceInstall(crate::resource_install::Message),
    ModDrop(crate::mod_drop::Message),
    OpenLoader,
    LoaderInstall(crate::loader_install::Message),
    OpenDiagnostics,
    Diagnostics(crate::diagnostics::Message),
    OpenPlans,
    ChangePlans(crate::change_plans::Message),
    OpenInstanceWizard,
    InstanceWizard(crate::instance_wizard::Message),
    ImportRemotePack(String, String),
    OpenPackExport,
    PackExport(crate::pack_export::Message),
    LaunchProgress(crate::launch_progress::LaunchUpdate),
    GameStarted(String),
    GameFinished(Result<crate::local::GameExit, String>),
    AnalyzeCrash,
    ShowCrash,
    Navigate(Page),
    SelectInstance(String),
    LaunchInstance(std::path::PathBuf, String),
    Workspace(crate::workspace::Message),
    ProjectMenu(crate::project_menu::Message),
    ChatReply(uuid::Uuid, crate::ai::Message),
    Launch,
    EditInstance,
    Dismiss,
    Refresh,
    Event(Event),
    DragWindow,
    Minimize,
    Maximize,
    Close,
    Quit,
    Profile,
    LoginSettings,
    Settings(crate::settings::Message),
    Download(crate::download::Message),
    Tools(crate::tools::Message),
    Ai(crate::ai::Message),
    Capture,
    Captured(window::Screenshot),
    VerificationNext,
}

pub struct Launcher {
    pub page: Page,
    pub instances: Vec<InstanceEntry>,
    pub active: String,
    pub status: String,
    pub loading: bool,
    pub viewport: iced::Size,
    pub modal: Option<Modal>,
    pub outgoing_page: Option<Page>,
    pub page_motion: Tween,
    pub card_motion: Tween,
    pub modal_motion: Tween,
    pub animation_time: Instant,
    pub accounts: crate::accounts::State,
    pub environment: crate::local::Environment,
    pub game_settings: crate::game_settings::State,
    pub download_settings: crate::download_settings::State,
    pub environment_saving: bool,
    pub launching: bool,
    pub launch_progress: Option<crate::launch_progress::LaunchProgress>,
    pub crash: Option<crate::local::GameExit>,
    pub settings: crate::settings::State,
    pub download: crate::download::State,
    pub tools: crate::tools::State,
    pub ai: crate::ai::State,
    pub workspace: crate::workspace::State,
    pub project_menu: crate::project_menu::State,
    pub selections: crate::selections::State,
    pub ai_settings: crate::ai_settings::State,
    pub mcp_settings: crate::mcp_settings::State,
    pub instance_settings: crate::instance_settings::State,
    pub appearance: crate::appearance::State,
    pub resource_install: crate::resource_install::State,
    pub mod_drop: crate::mod_drop::State,
    pub loader_install: crate::loader_install::State,
    pub diagnostics: crate::diagnostics::State,
    pub change_plans: crate::change_plans::State,
    pub instance_wizard: crate::instance_wizard::State,
    pub pack_export: crate::pack_export::State,
    pub verification: verification::Verification,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modal {
    Instance,
    Profile,
    Crash,
    ResourceInstall,
    LoaderInstall,
    Diagnostics,
    ChangePlans,
    InstanceWizard,
    PackExport,
}

impl Launcher {
    pub fn new() -> (Self, Task<Message>) {
        let (environment, environment_error) = crate::local::Environment::load();
        let download_settings = crate::download_settings::State::load();
        let download = crate::download::State::new(download_settings.saved.clone());
        let ai_settings = crate::ai_settings::State::load();
        let mcp_settings = crate::mcp_settings::State::load(&environment.game_root);
        let mut ai = crate::ai::State::default();
        ai.connection = ai_settings.saved.clone();
        ai.game_root = environment.game_root.clone();
        let mut workspace = crate::workspace::State::default();
        if let Ok(Some(document)) = crate::chat_store::load_default() {
            workspace.restore_document(&mut ai, document);
        }
        let now = Instant::now();
        let mut page_motion = Tween::new(0.0, now);
        page_motion.to(1.0, motion::PAGE_DURATION, now);
        let mut card_motion = Tween::new(0.0, now);
        card_motion.to(1.0, motion::CARD_DURATION, now);
        let state = Self {
            page: Page::Home,
            instances: vec![],
            active: String::new(),
            status: environment_error.unwrap_or_else(|| "正在读取本地实例…".into()),
            loading: true,
            viewport: verification::window_size(),
            modal: None,
            outgoing_page: None,
            page_motion,
            card_motion,
            modal_motion: Tween::new(0.0, now),
            animation_time: now,
            accounts: crate::accounts::State::default(),
            game_settings: crate::game_settings::State::new(&environment),
            download_settings,
            environment,
            environment_saving: false,
            launching: false,
            launch_progress: None,
            crash: None,
            settings: crate::settings::State::load(),
            download,
            tools: Default::default(),
            ai,
            workspace,
            project_menu: crate::project_menu::State::load(),
            selections: crate::selections::State::load(),
            ai_settings,
            mcp_settings,
            instance_settings: Default::default(),
            appearance: crate::appearance::State::load(),
            resource_install: Default::default(),
            mod_drop: Default::default(),
            loader_install: Default::default(),
            diagnostics: Default::default(),
            change_plans: Default::default(),
            instance_wizard: Default::default(),
            pack_export: Default::default(),
            verification: verification::Verification::from_args(),
        };
        let task = Task::batch([state.load(), state.accounts.load().map(Message::Accounts)]);
        (state, task)
    }

    pub fn load(&self) -> Task<Message> {
        Task::perform(
            crate::local::scan(self.environment.game_root.clone()),
            Message::Loaded,
        )
    }

    pub fn current(&self) -> Option<&InstanceEntry> {
        self.instances.iter().find(|i| i.instance.id == self.active)
    }
    pub fn page_instance(&self) -> Option<&InstanceEntry> {
        if self.page == Page::Ai {
            self.workspace
                .current
                .project
                .as_ref()
                .filter(|p| crate::local::same_root(&p.root, &self.environment.game_root))
                .and_then(|p| {
                    self.instances
                        .iter()
                        .find(|i| i.instance.id == p.instance_id)
                })
        } else {
            self.current()
        }
    }
    pub fn theme(&self) -> iced::Theme {
        self.appearance.theme()
    }
    pub fn scale_factor(&self) -> f32 {
        self.appearance.saved.scale as f32 / 100.
    }
    pub fn instance_writing(&self) -> bool {
        self.mod_drop.writing()
            || self.instance_settings.busy
            || self.resource_install.busy
            || (self.loader_install.installing
                || self.instance_wizard.installing
                || self.pack_export.busy)
            || self.change_plans.busy
            || self.tools.busy
    }

    fn sync_resource_targets(&mut self) -> Task<Message> {
        let targets = self.instances.iter().filter(|i| i.installed)
            .map(|i| crate::resources::InstanceChoice {
                id: i.instance.id.clone(),
                name: i.instance.name.clone(),
                root: self.environment.game_root.clone(),
                game_version: i.instance.mc_version.clone(),
                loader: i.loader.to_ascii_lowercase(),
            }).collect();
        self.download.resources.set_instances(targets, Some(&self.active))
            .map(crate::download::Message::Resources)
            .map(Message::Download)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.update_action(message);
        let now = Instant::now().max(self.animation_time);
        self.animation_time = now;
        self.project_menu
            .motion
            .sync(self.project_menu.menu.clone(), now);
        task
    }

    fn update_action(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ModDrop(message) => return crate::mod_drop::update(self, message),
            Message::Event(Event::Window(
                event @ (window::Event::FileHovered(_)
                | window::Event::FileDropped(_)
                | window::Event::FilesHoveredLeft),
            )) => return crate::mod_drop::event(self, event),
            Message::OpenInstanceWizard => return crate::instance_wizard::open_app(self),
            Message::InstanceWizard(message) => {
                return crate::instance_wizard::update_app(self, message)
            }
            Message::ImportRemotePack(project, version) => {
                return crate::instance_wizard::remote_app(self, project, version)
            }
            Message::OpenPackExport => return crate::pack_export::open_app(self),
            Message::PackExport(message) => return crate::pack_export::update_app(self, message),
            Message::OpenPlans => return crate::change_plans::open_app(self),
            Message::ChangePlans(message) => return crate::change_plans::update_app(self, message),
            Message::OpenLoader => {
                if self.instance_writing()
                    || self.launching
                    || self.loading
                    || self.environment_saving
                    || self.download.installing.is_some()
                {
                    return Task::none();
                }
                self.loader_install.open(
                    self.environment.game_root.clone(),
                    &self.instances,
                    &self.active,
                    self.environment.java.clone(),
                );
                self.open_modal(Modal::LoaderInstall);
            }
            Message::LoaderInstall(message) => {
                let refresh = matches!(&message, crate::loader_install::Message::Finished(g, Ok(_)) if *g == self.loader_install.generation);
                let blocked = self.launching
                    || self.loading
                    || self.environment_saving
                    || self.download.installing.is_some()
                    || self.instance_settings.busy
                    || self.resource_install.busy
                    || !crate::local::same_root(
                        &self.loader_install.root,
                        &self.environment.game_root,
                    );
                let task = self
                    .loader_install
                    .update(message, self.download.client.clone(), blocked)
                    .map(Message::LoaderInstall);
                self.status = self.loader_install.notice.clone();
                if refresh
                    && crate::local::same_root(
                        &self.loader_install.root,
                        &self.environment.game_root,
                    )
                {
                    return Task::batch([task, self.load()]);
                }
                return task;
            }
            Message::OpenDiagnostics => {
                self.open_modal(Modal::Diagnostics);
                let instance = self
                    .page_instance()
                    .map(|entry| entry.instance.id.clone())
                    .unwrap_or_default();
                return self
                    .diagnostics
                    .open(self.environment.game_root.clone(), instance, None, None)
                    .map(Message::Diagnostics);
            }
            Message::Diagnostics(message) => {
                return self.diagnostics.update(message).map(Message::Diagnostics)
            }
            Message::Appearance(message) => {
                return self.appearance.update(message).map(Message::Appearance)
            }
            Message::InstanceSettings(message) => {
                let refresh = matches!(&message,crate::instance_settings::Message::Completed(g,Ok(_),notice) if *g==self.instance_settings.generation && notice!="实例已读取");
                let blocked = self.launching
                    || self.loading
                    || self.environment_saving
                    || self.download.installing.is_some()
                    || self.resource_install.busy
                    || (self.loader_install.installing
                        || self.instance_wizard.installing
                        || self.pack_export.busy);
                let task = if let Some(task) = self.instance_settings.picker(&message) {
                    task
                } else {
                    self.instance_settings.update(message, blocked)
                }
                .map(Message::InstanceSettings);
                if refresh
                    && crate::local::same_root(
                        &self.instance_settings.root,
                        &self.environment.game_root,
                    )
                {
                    return Task::batch([task, self.load()]);
                }
                return task;
            }
            Message::ResourceInstall(message) => {
                let refresh = matches!(&message,crate::resource_install::Message::Finished(g,Ok(_)) if *g==self.resource_install.generation);
                let blocked = self.launching
                    || self.loading
                    || self.environment_saving
                    || self.download.installing.is_some()
                    || self.instance_settings.busy
                    || (self.loader_install.installing
                        || self.instance_wizard.installing
                        || self.pack_export.busy)
                    || !self
                        .environment
                        .game_roots
                        .iter()
                        .chain(std::iter::once(&self.environment.game_root))
                        .any(|root| crate::local::same_root(root, &self.resource_install.root));
                let task = self
                    .resource_install
                    .update(message, self.download.client.clone(), blocked)
                    .map(Message::ResourceInstall);
                self.status = self.resource_install.notice.clone();
                if refresh
                    && crate::local::same_root(
                        &self.resource_install.root,
                        &self.environment.game_root,
                    )
                {
                    return Task::batch([task, self.load()]);
                }
                return task;
            }
            Message::Animate(now) => {
                let now = now.max(self.animation_time);
                self.animation_time = now;
                if !self.page_motion.active(now) {
                    self.outgoing_page = None;
                }
                if self.modal_motion.target() == 0.0 && !self.modal_motion.active(now) {
                    self.modal = None;
                }
            }
            Message::Loaded(result) => {
                self.loading = false;
                match result {
                    Ok(data) => {
                        let instances = data.instances;
                        self.instances = instances;
                        self.status = data.notice;
                        crate::selections::restore(self);
                    }
                    Err(e) => self.status = format!("读取失败：{e}"),
                }
                let tools_task = self.tools.sync_projects(&self.instances).map(Message::Tools);
                if self.verification.enabled() {
                    return verification::after_load(self);
                }
                return Task::batch([
                    self.sync_resource_targets(),
                    self.settings.startup(),
                    tools_task,
                ]);
            }
            Message::Navigate(page) => {
                if self.page != page {
                    let now = Instant::now().max(self.animation_time);
                    self.animation_time = now;
                    self.outgoing_page = Some(self.page);
                    self.page_motion = Tween::new(0.0, now);
                    self.page_motion.to(1.0, motion::PAGE_DURATION, now);
                    self.card_motion = Tween::new(0.0, now);
                    self.card_motion.to(1.0, motion::CARD_DURATION, now);
                }
                self.page = page;
                self.dismiss_modal();
                if page == Page::Download {
                    return Task::batch([
                        self.sync_resource_targets(),
                        self.download.ensure_loaded().map(Message::Download),
                    ]);
                }
                if page == Page::Tools {
                    return self.tools.sync_projects(&self.instances).map(Message::Tools);
                }
                if page == Page::Settings && self.settings.game_settings_visible() {
                    return self
                        .game_settings
                        .ensure_java_loaded()
                        .map(Message::GameSettings);
                }
            }
            Message::SelectInstance(id) => {
                if self.instances.iter().any(|i| i.instance.id == id) {
                    self.active = id;
                    crate::selections::remember(self);
                }
            }
            Message::Workspace(message) => return crate::workspace::update(self, message),
            Message::ProjectMenu(message) => return crate::project_menu::update(self, message),
            Message::ChatReply(id, message) => {
                return crate::workspace::update_ai(self, id, message)
            }
            Message::LaunchInstance(root, id) => {
                if self.instance_writing() {
                    return Task::none();
                }
                if !crate::local::same_root(&root, &self.environment.game_root) {
                    self.status = "实例集已变化，请从当前项目重新启动。".into();
                    return Task::none();
                }
                if self.launching
                    || self.loading
                    || self.environment_saving
                    || self.download.installing.is_some()
                {
                    return Task::none();
                }
                if !self.instances.iter().any(|i| i.instance.id == id) {
                    return Task::none();
                }
                self.active = id;
                crate::selections::remember(self);
                return self.update(Message::Launch);
            }
            Message::Launch => {
                if self.instance_writing() {
                    return Task::none();
                }
                if self.launching
                    || self.loading
                    || self.environment_saving
                    || self.download.installing.is_some()
                {
                    return Task::none();
                }
                let (key, instance_name, mc_version) = match self.current() {
                    Some(i) if !i.installed => {
                        self.status = "客户端 JAR 缺失，请先安装完整游戏。".into();
                        return Task::none();
                    }
                    Some(i) => (
                        i.instance.id.clone(),
                        i.instance.name.clone(),
                        i.instance.mc_version.clone(),
                    ),
                    None => {
                        self.status =
                            "暂无可启动的实例，请在设置 → 游戏设置中检查实例集文件夹。".into();
                        return Task::none();
                    }
                };
                if let Err(error) = self.selections.launched(&self.environment.game_root, &key) {
                    self.selections.notice = Some(format!("启动选择保存失败：{error}"));
                }
                if self.accounts.busy {
                    self.status = "请等待账户操作完成。".into();
                    return Task::none();
                }
                let Some(account) = self.accounts.index.current() else {
                    self.status = "请先登录 Microsoft 账户。".into();
                    self.open_modal(Modal::Profile);
                    return Task::none();
                };
                let provider = match &self.accounts.provider {
                    Ok(provider) => provider.clone(),
                    Err(e) => {
                        if account.is_offline() {
                            crate::accounts::Provider::new(
                                mc_core::MicrosoftAuthConfig::offline_dummy(),
                                std::sync::Arc::new(crate::credentials::SystemCredentialStore),
                            )
                        } else {
                            self.status = e.clone();
                            self.open_modal(Modal::Profile);
                            return Task::none();
                        }
                    }
                };
                self.launching = true;
                let progress = crate::launch_progress::LaunchProgress::started(
                    key.clone(),
                    instance_name,
                    account.is_offline(),
                );
                self.status = progress.status_line();
                self.launch_progress = Some(progress);
                return crate::local::launch(
                    self.environment.clone(),
                    self.download_settings.saved.clone(),
                    key,
                    account.clone(),
                    mc_version,
                    provider,
                );
            }
            Message::LaunchProgress(update) => {
                if self.launching {
                    if let Some(progress) = &mut self.launch_progress {
                        progress.apply_update(update);
                        self.status = progress.status_line();
                    }
                }
            }
            Message::GameStarted(status) => {
                if let Some(progress) = &mut self.launch_progress {
                    progress.mark_running();
                }
                self.status = status;
                if self.settings.saved.minimize_on_launch {
                    return window::latest().and_then(|id| window::minimize(id, true));
                }
            }
            Message::GameFinished(result) => {
                self.launching = false;
                self.launch_progress = None;
                match result {
                    Ok(finished) => {
                        self.status = finished.description();
                        let path = finished
                            .exit
                            .log_path
                            .file_name()
                            .map(|name| format!(".launcher/logs/{}", name.to_string_lossy()));
                        let diagnostics = self
                            .diagnostics
                            .open(
                                finished.game_root.clone(),
                                finished.instance_id.clone(),
                                path,
                                finished.exit.code,
                            )
                            .map(Message::Diagnostics);
                        if !finished.exit.success {
                            self.crash = Some(finished);
                            self.open_modal(Modal::Crash);
                        }
                        return diagnostics;
                    }
                    Err(error) => self.status = format!("游戏启动或退出监测失败：{error}"),
                }
            }
            Message::AnalyzeCrash => {
                if !self.ai.busy && !self.ai.loading_log {
                    if let Some(crash) = self.crash.clone() {
                        let context = crate::workspace::project(self, &crash.instance_id)
                            .filter(|p| crate::local::same_root(&p.root, &crash.game_root));
                        self.workspace.new_chat(&mut self.ai, context);
                        crate::selections::remember(self);
                        let navigation = self.update(Message::Navigate(Page::Ai));
                        let analysis = crate::workspace::update_ai(
                            self,
                            self.workspace.current.id,
                            crate::ai::Message::AnalyzeCrash(crash),
                        );
                        return Task::batch([navigation, analysis]);
                    }
                }
            }
            Message::ShowCrash => {
                if self.crash.is_some() {
                    self.open_modal(Modal::Crash);
                }
            }
            Message::Accounts(message) => {
                if self.launching
                    && !matches!(
                        message,
                        crate::accounts::Message::SkinLoaded(..)
                            | crate::accounts::Message::SkinPreview(..)
                            | crate::accounts::Message::SkinChosen(..)
                    )
                {
                    return Task::none();
                }
                return self.accounts.update(message).map(Message::Accounts);
            }
            Message::GameSettings(message) => {
                let writing = self.instance_writing();
                let saved = match &message {
                    crate::game_settings::Message::Saved(Ok(config)) => Some(config.clone()),
                    _ => None,
                };
                let task = self
                    .game_settings
                    .update(
                        message,
                        self.loading
                            || self.launching
                            || self.download.installing.is_some()
                            || writing,
                    )
                    .map(Message::GameSettings);
                self.environment_saving = self.game_settings.busy;
                if let Some(config) = saved {
                    if !crate::local::same_root(&self.environment.game_root, &config.game_root) {
                        crate::selections::remember(self);
                        // Version IDs are only unique within one collection.
                        self.active.clear();
                        self.instances.clear();
                        self.selections.restore_pending = true;
                    }
                    self.environment = config;
                    self.ai.game_root = self.environment.game_root.clone();
                    for conv in &mut self.workspace.others {
                        conv.state.game_root = self.environment.game_root.clone();
                    }
                    self.loading = true;
                    return Task::batch([task, self.load()]);
                }
                return task;
            }
            Message::DownloadSettings(message) => {
                let saved = match &message {
                    crate::download_settings::Message::Saved(Ok(config)) => Some(config.clone()),
                    _ => None,
                };
                let task = self
                    .download_settings
                    .update(message)
                    .map(Message::DownloadSettings);
                if let Some(config) = saved {
                    self.download.configure(config);
                    if self.page == Page::Download {
                        return Task::batch([
                            task,
                            self.download.ensure_loaded().map(Message::Download),
                        ]);
                    }
                }
                return task;
            }
            Message::EditInstance => {
                if self.instance_writing() {
                    return Task::none();
                }
                if let Some(instance) = self.page_instance() {
                    let key = instance.instance.id.clone();
                    let task = self
                        .instance_settings
                        .open(self.environment.game_root.clone(), key)
                        .map(Message::InstanceSettings);
                    self.open_modal(Modal::Instance);
                    return task;
                }
            }
            Message::Dismiss => self.dismiss_modal(),
            Message::Refresh => {
                if !self.loading && !self.environment_saving && !self.launching {
                    self.loading = true;
                    return self.load();
                }
            }
            Message::Event(Event::Window(window::Event::Unfocused)) => {
                self.project_menu.menu = None;
                self.mod_drop.hovered = false;
            }
            Message::Event(Event::Window(window::Event::Resized(size))) => self.viewport = size,
            Message::Event(Event::Window(window::Event::CloseRequested)) => {
                return self.update(Message::Close)
            }
            Message::Event(Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            })) => {
                if self.project_menu.menu.take().is_some() {
                    return Task::none();
                }
                self.dismiss_modal();
            }
            Message::Event(_) => {}
            Message::DragWindow => return window::latest().and_then(window::drag),
            Message::Minimize => return window::latest().and_then(|id| window::minimize(id, true)),
            Message::Maximize => return window::latest().and_then(window::toggle_maximize),
            Message::Close => {
                crate::selections::remember(self);
                if self.settings.saved.minimize_on_close {
                    return window::latest().and_then(|id| window::minimize(id, true));
                }
                return iced::exit();
            }
            Message::Quit => {
                crate::selections::remember(self);
                crate::workspace::persist(self);
                return iced::exit();
            }
            Message::Profile => {
                self.open_modal(Modal::Profile);
                return self.accounts.retry_skins().map(Message::Accounts);
            }
            Message::LoginSettings => {
                let _ = self.settings.update(
                    crate::settings::Message::Tab(crate::settings::LOGIN_TAB),
                    self.animation_time,
                );
                return self.update(Message::Navigate(Page::Settings));
            }
            Message::Settings(message) => {
                self.animation_time = Instant::now().max(self.animation_time);
                // Cache maintenance waits until all application writes are idle.
                if matches!(message, crate::settings::Message::ConfirmCache)
                    && (self.launching
                        || self.instance_writing()
                        || self.loading
                        || self.environment_saving
                        || self.download.installing.is_some())
                {
                    self.status = "请等待当前扫描、保存、游戏运行或安装完成后再清理缓存。".into();
                    return Task::none();
                }
                let task = self
                    .settings
                    .update(message, self.animation_time)
                    .map(Message::Settings);
                if self.page == Page::Settings && self.settings.game_settings_visible() {
                    return Task::batch([
                        task,
                        self.game_settings
                            .ensure_java_loaded()
                            .map(Message::GameSettings),
                    ]);
                }
                return task;
            }
            Message::Download(message) => {
                let targets_task = self.sync_resource_targets();
                if let crate::download::Message::Resources(crate::resources::Message::InstallTo(request)) = &message
                {
                    if self.instance_writing()
                        || self.launching
                        || self.loading
                        || self.environment_saving
                        || self.download.installing.is_some()
                    {
                        self.status = "请等待当前实例操作完成。".into();
                        return targets_task;
                    }
                    let valid = self.download.resources
                        .install_request(&request.project, Some(&request.version))
                        .is_some_and(|r| r.instance == request.instance && r.root == request.root && r.kind == request.kind);
                    if !valid {
                        return targets_task;
                    }
                    self.resource_install.open(
                        request.root.clone(), &self.instances, &request.instance,
                        request.kind, request.project.clone(), request.version.clone(), request.project.clone(),
                    );
                    self.open_modal(Modal::ResourceInstall);
                    let task = self.resource_install.update(
                        crate::resource_install::Message::Prepare,
                        self.download.client.clone(), false,
                    ).map(Message::ResourceInstall);
                    return Task::batch([targets_task, task]);
                }
                if matches!(&message, crate::download::Message::NewInstance) {
                    return self.update(Message::OpenInstanceWizard);
                }
                if let crate::download::Message::Resources(crate::resources::Message::Install(id)) =
                    &message
                {
                    if self.instance_writing()
                        || self.launching
                        || self.loading
                        || self.environment_saving
                        || self.download.installing.is_some()
                    {
                        self.status = "请等待当前实例操作完成。".into();
                        return Task::none();
                    }
                    if let Some((kind, project, version, selection)) =
                        self.download.resources.install_selection(id)
                    {
                        self.resource_install.open(
                            self.environment.game_root.clone(),
                            &self.instances,
                            &self.active,
                            kind,
                            project,
                            version,
                            selection,
                        );
                        let preferred = self
                            .selections
                            .last_launched()
                            .filter(|p| {
                                self.environment
                                    .game_roots
                                    .iter()
                                    .chain(std::iter::once(&self.environment.game_root))
                                    .any(|root| crate::local::same_root(root, &p.root))
                            })
                            .cloned();
                        let task = if kind == mc_core::ResourceKind::Mod {
                            self.resource_install.restore_default(preferred)
                        } else {
                            Task::none()
                        };
                        self.open_modal(Modal::ResourceInstall);
                        return task.map(Message::ResourceInstall);
                    }
                    return Task::none();
                }
                if let crate::download::Message::Install(id) = &message {
                    if self.instance_writing() {
                        self.download.notice = "请等待当前实例操作完成。".into();
                        return Task::none();
                    }
                    if self.download.installing.is_some()
                        || self.loading
                        || self.environment_saving
                        || self.launching
                    {
                        self.download.notice =
                            "请等待当前扫描、保存、游戏运行或安装任务完成。".into();
                        return Task::none();
                    }
                    if !self
                        .download
                        .versions
                        .iter()
                        .any(|version| &version.id == id)
                    {
                        self.download.notice = "请先从当前版本清单选择要安装的版本。".into();
                        return Task::none();
                    }
                    let id = id.clone();
                    self.instance_wizard.open(
                        self.environment.game_root.clone(),
                        id,
                        self.environment.java.clone(),
                    );
                    self.open_modal(Modal::InstanceWizard);
                    return Task::none();
                }
                let refresh = matches!(&message, crate::download::Message::Installed(_, root, Ok(()))
                    if crate::local::same_root(root, &self.environment.game_root));
                let task = Task::batch([targets_task, self.download.update(message).map(Message::Download)]);
                if refresh && !self.loading {
                    self.loading = true;
                    return Task::batch([task, self.load()]);
                }
                return task;
            }
            Message::AiSettings(message) => {
                let task = self.ai_settings.update(message).map(Message::AiSettings);
                self.ai.connection = self.ai_settings.saved.clone();
                for conversation in &mut self.workspace.others {
                    conversation.state.connection = self.ai_settings.saved.clone();
                }
                return task;
            }
            Message::McpSettings(message) => {
                return self
                    .mcp_settings
                    .update(message, &self.environment.game_root)
                    .map(Message::McpSettings)
            }
            Message::Ai(crate::ai::Message::OpenSettings) => {
                let _ = self.settings.update(
                    crate::settings::Message::Tab(crate::settings::AI_TAB),
                    self.animation_time,
                );
                return self.update(Message::Navigate(Page::Settings));
            }
            Message::Ai(message) => {
                self.animation_time = Instant::now().max(self.animation_time);
                return crate::workspace::update_ai(self, self.workspace.current.id, message);
            }
            Message::Tools(message) => {
                let task = self.tools.update(message).map(Message::Tools);
                self.status = self.tools.notice.clone();
                return task;
            }
            Message::Capture => {
                return window::latest()
                    .and_then(window::screenshot)
                    .map(Message::Captured)
            }
            Message::Captured(screenshot) => return verification::save(self, screenshot),
            Message::VerificationNext => return verification::next(self),
        }
        Task::none()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let window = event::listen_with(window_event);
        let mut subscriptions = vec![window];
        if self.appearance.saved.accent_mode == crate::appearance::AccentMode::System {
            subscriptions.push(
                iced::time::every(std::time::Duration::from_secs(2))
                    .map(|_| Message::Appearance(crate::appearance::Message::RefreshSystem)),
            );
        }
        if self.page == Page::Settings && self.settings.game_settings_visible() {
            subscriptions.push(
                iced::time::every(std::time::Duration::from_secs(3))
                    .map(|_| Message::GameSettings(crate::game_settings::Message::RefreshMemory)),
            );
        }
        if self.animating() {
            subscriptions.push(
                iced::time::every(std::time::Duration::from_millis(16)).map(Message::Animate),
            );
        }
        Subscription::batch(subscriptions)
    }

    pub fn animating(&self) -> bool {
        self.page_motion.active(self.animation_time)
            || self.card_motion.active(self.animation_time)
            || self.modal_motion.active(self.animation_time)
            || self.project_menu.motion.active(self.animation_time)
            || self.settings.animating(self.animation_time)
    }

    pub(crate) fn open_modal(&mut self, modal: Modal) {
        self.project_menu.menu = None;
        let now = Instant::now().max(self.animation_time);
        self.animation_time = now;
        if self.modal != Some(modal) {
            self.modal_motion = Tween::new(0.0, now);
        }
        self.modal = Some(modal);
        self.modal_motion.to(1.0, motion::OPEN_DURATION, now);
    }

    fn dismiss_modal(&mut self) {
        if self.modal.is_some() {
            let now = Instant::now().max(self.animation_time);
            self.animation_time = now;
            self.modal_motion.to(0.0, motion::CLOSE_DURATION, now);
            if !self.modal_motion.active(now) {
                self.modal = None;
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        motion::surface(shell::view(self))
    }
}

fn window_event(event: Event, _: event::Status, _: window::Id) -> Option<Message> {
    matches!(
        event,
        Event::Window(
            window::Event::Resized(_) | window::Event::Unfocused | window::Event::CloseRequested
                | window::Event::FileHovered(_)
                | window::Event::FileDropped(_)
                | window::Event::FilesHoveredLeft
        ) | Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
            ..
        })
    )
    .then_some(Message::Event(event))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{mouse, Point};

    #[test]
    fn subscriptions_ignore_normal_pointer_traffic_but_keep_file_drops() {
        let id = window::Id::unique();
        let motion = Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(80., 160.),
        });
        assert!(window_event(motion, event::Status::Ignored, id).is_none());
        let redraw = Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
        assert!(window_event(redraw, event::Status::Ignored, id).is_none());
        for native in [
            window::Event::FileHovered("sample.jar".into()),
            window::Event::FileDropped("sample.jar".into()),
            window::Event::FilesHoveredLeft,
        ] {
            assert!(window_event(Event::Window(native), event::Status::Captured, id).is_some());
        }
    }
}
