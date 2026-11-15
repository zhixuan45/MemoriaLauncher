//! Native file drops install locally into the instance captured at drop time.
use crate::{
    app::{Launcher, Message as AppMessage, Page},
    workspace::Project,
};
use iced::{window, Task};
use std::{path::PathBuf, time::Duration};

#[derive(Default)]
pub struct State {
    pub hovered: bool,
    pub busy: bool,
    pending: Vec<PathBuf>,
    target: Option<Project>,
    generation: u64,
}

impl State {
    pub fn writing(&self) -> bool {
        self.busy || !self.pending.is_empty()
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Install(u64),
    Installed(String, Result<usize, String>),
}

fn target(app: &Launcher) -> Option<Project> {
    let entry = app.page_instance()?;
    crate::workspace::project(app, &entry.instance.id)
}

fn available(app: &Launcher) -> bool {
    matches!(app.page, Page::Home | Page::Ai)
        && app.modal.is_none()
        && !app.loading
        && !app.launching
        && !app.environment_saving
        && app.download.installing.is_none()
        && !app.mod_drop.busy
        && !app.instance_settings.busy
        && !app.resource_install.busy
        && !app.loader_install.installing
        && !app.instance_wizard.installing
        && !app.pack_export.busy
        && !app.change_plans.busy
        && app.ai.plan_busy.is_none()
        && app
            .workspace
            .others
            .iter()
            .all(|chat| chat.state.plan_busy.is_none())
}

pub fn event(app: &mut Launcher, event: window::Event) -> Task<AppMessage> {
    match event {
        window::Event::FileHovered(_) => {
            app.mod_drop.hovered = available(app) && target(app).is_some();
        }
        window::Event::FilesHoveredLeft | window::Event::Unfocused => {
            app.mod_drop.hovered = false;
        }
        window::Event::FileDropped(path) => {
            app.mod_drop.hovered = false;
            if !available(app) {
                app.status = "请在主页或实例对话中拖入 Mod，并等待当前实例操作完成。".into();
                return Task::none();
            }
            let Some(project) = target(app) else {
                app.status = "请先选择要安装 Mod 的实例项目。".into();
                return Task::none();
            };
            if app.mod_drop.pending.is_empty() {
                app.mod_drop.target = Some(project);
            }
            app.mod_drop.pending.push(path);
            app.mod_drop.generation += 1;
            let generation = app.mod_drop.generation;
            // The OS delivers a separate event for every file in one drag gesture.
            // Validate the complete batch in the service before writing any file.
            return Task::perform(
                async move {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    generation
                },
                |generation| AppMessage::ModDrop(Message::Install(generation)),
            );
        }
        _ => {}
    }
    Task::none()
}

pub fn update(app: &mut Launcher, message: Message) -> Task<AppMessage> {
    match message {
        Message::Install(generation) if generation == app.mod_drop.generation => {
            let Some(project) = app.mod_drop.target.take() else {
                return Task::none();
            };
            let paths = std::mem::take(&mut app.mod_drop.pending);
            let count = paths.len();
            app.mod_drop.busy = true;
            app.status = format!("正在将 {count} 个 Mod 安装至 {}…", project.name);
            let name = project.name;
            Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        mc_core::service::desktop_instances::change_mod(
                            &project.root,
                            &project.instance_id,
                            mc_core::service::desktop_instances::ModAction::Import(paths),
                        )
                        .map(|_| count)
                    })
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result)
                },
                move |result| AppMessage::ModDrop(Message::Installed(name.clone(), result)),
            )
        }
        Message::Install(_) => Task::none(),
        Message::Installed(name, result) => {
            app.mod_drop.busy = false;
            app.status = match result {
                Ok(count) => format!("已将 {count} 个 Mod 安装至 {name}。"),
                Err(error) => format!("安装 Mod 至 {name} 失败：{error}"),
            };
            Task::none()
        }
    }
}
