//! Instance projects and isolated conversations. In-flight replies carry their conversation ID.
use crate::{
    ai,
    app::{Launcher, Message as AppMessage, Page},
};
use iced::Task;
use std::{collections::HashSet, path::PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Project {
    pub root: PathBuf,
    pub instance_id: String,
    pub name: String,
    pub version: String,
    pub loader: String,
}
impl Project {
    pub fn matches(&self, root: &std::path::Path, id: &str) -> bool {
        crate::local::same_root(&self.root, root) && self.instance_id == id
    }
}
impl std::fmt::Display for Project {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

pub fn projects(app: &Launcher) -> Vec<Project> {
    app.instances
        .iter()
        .filter_map(|entry| project(app, &entry.instance.id))
        .collect()
}
#[derive(Clone)]
pub struct ConversationInfo {
    pub id: Uuid,
    pub title: String,
    pub project: Option<Project>,
}
impl ConversationInfo {
    fn new(project: Option<Project>) -> Self {
        Self {
            id: Uuid::new_v4(),
            title: "新对话".into(),
            project,
        }
    }
}
pub struct Conversation {
    pub info: ConversationInfo,
    pub state: ai::State,
}
pub struct State {
    pub current: ConversationInfo,
    pub others: Vec<Conversation>,
    pub search_open: bool,
    pub query: String,
    collapsed: HashSet<(PathBuf, String)>,
    archived: HashSet<Uuid>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            current: ConversationInfo::new(None),
            others: vec![],
            search_open: false,
            query: String::new(),
            collapsed: HashSet::new(),
            archived: HashSet::new(),
        }
    }
}
#[derive(Debug, Clone)]
pub enum Message {
    NewChat,
    OpenProject(String),
    OpenChat(Uuid),
    DeleteChat(Uuid),
    ToggleProject(String),
    Search,
    Query(String),
    ManageProjects,
}
impl State {
    pub fn expanded(&self, root: &std::path::Path, id: &str) -> bool {
        !self
            .collapsed
            .contains(&(root.to_path_buf(), id.to_owned()))
    }
    pub fn conversations(&self) -> impl Iterator<Item = &ConversationInfo> {
        std::iter::once(&self.current).chain(self.others.iter().rev().map(|c| &c.info))
    }
    pub fn visible<'a>(&'a self, info: &'a ConversationInfo) -> bool {
        if self.archived.contains(&info.id) { return false }
        let query = self.query.trim().to_lowercase();
        query.is_empty()
            || info.title.to_lowercase().contains(&query)
            || info
                .project
                .as_ref()
                .is_some_and(|p| p.name.to_lowercase().contains(&query))
    }
    fn stash(&mut self, state: &mut ai::State) {
        let connection = state.connection.clone();
        let game_root = state.game_root.clone();
        let tool_mode = state.tool_mode;
        if state.has_content() {
            let saved = std::mem::take(state);
            self.others.push(Conversation {
                info: self.current.clone(),
                state: saved,
            });
            state.connection = connection;
            state.game_root = game_root;
            state.tool_mode = tool_mode;
        } else {
            *state = ai::State::default();
            state.connection = connection;
            state.game_root = game_root;
            state.tool_mode = tool_mode;
        }
    }
    pub fn is_archived(&self,id:Uuid) -> bool { self.archived.contains(&id) }
    pub fn restore_chat(&mut self,id:Uuid) { self.archived.remove(&id); }
    pub fn archive_project(&mut self,state:&mut ai::State,project:&Project) -> Result<usize,String> {
        let matches = |info:&ConversationInfo| info.project.as_ref().is_some_and(|p|p.matches(&project.root,&project.instance_id));
        let busy = |state:&ai::State| state.busy || state.loading_log || state.attachments.loading();
        if (matches(&self.current) && busy(state)) || self.others.iter().any(|c|matches(&c.info) && busy(&c.state)) {
            return Err("请等待此项目的请求或附件读取完成后再归档。".into());
        }
        if matches(&self.current) { self.new_chat(state,None); }
        let mut count=0;
        for conversation in &self.others {
            if matches(&conversation.info) && self.archived.insert(conversation.info.id) { count+=1; }
        }
        Ok(count)
    }
    pub fn new_chat(&mut self, state: &mut ai::State, project: Option<Project>) {
        self.stash(state);
        self.current = ConversationInfo::new(project);
        self.set_context(state);
    }
    pub fn open(&mut self, state: &mut ai::State, id: Uuid) {
        if self.current.id == id {
            return;
        }
        if let Some(index) = self.others.iter().position(|c| c.info.id == id) {
            let selected = self.others.remove(index);
            let connection = state.connection.clone();
            let game_root = state.game_root.clone();
            self.stash(state);
            self.current = selected.info;
            *state = selected.state;
            state.connection = connection;
            state.game_root = game_root;
        }
    }
    pub fn delete_chat(&mut self, state: &mut ai::State, id: Uuid) -> bool {
        if self.current.id == id {
            if state.busy || state.loading_log || state.attachments.loading() {
                return false;
            }
            self.archived.remove(&id);
            if let Some(next) = self.others.pop() {
                let connection = state.connection.clone();
                let game_root = state.game_root.clone();
                self.current = next.info;
                *state = next.state;
                state.connection = connection;
                state.game_root = game_root;
            } else {
                let connection = state.connection.clone();
                let game_root = state.game_root.clone();
                let tool_mode = state.tool_mode;
                let project = self.current.project.clone();
                self.current = ConversationInfo::new(project);
                *state = ai::State::default();
                state.connection = connection;
                state.game_root = game_root;
                state.tool_mode = tool_mode;
                self.set_context(state);
            }
            return true;
        }
        if let Some(pos) = self.others.iter().position(|c| c.info.id == id) {
            let target = &self.others[pos];
            if target.state.busy || target.state.loading_log || target.state.attachments.loading() {
                return false;
            }
            self.others.remove(pos);
            self.archived.remove(&id);
            return true;
        }
        false
    }
    pub fn to_document(&self, active_ai: &ai::State) -> crate::chat_store::Document {
        let mut conversations = Vec::new();
        for conv in &self.others {
            if let Some(stored) = pack_conversation(&conv.info, &conv.state) {
                conversations.push(stored);
            }
        }
        if let Some(stored) = pack_conversation(&self.current, active_ai) {
            conversations.push(stored);
        }
        crate::chat_store::Document {
            version: 1,
            current_id: Some(self.current.id),
            archived: self.archived.iter().copied().collect(),
            conversations,
        }
    }
    pub fn restore_document(
        &mut self,
        active_ai: &mut ai::State,
        document: crate::chat_store::Document,
    ) {
        self.others.clear();
        self.archived = document.archived.into_iter().collect();
        let connection = active_ai.connection.clone();
        let game_root = active_ai.game_root.clone();
        let mut restored = Vec::new();
        for stored in document.conversations {
            let info = ConversationInfo {
                id: stored.id,
                title: if stored.title.trim().is_empty() {
                    "新对话".into()
                } else {
                    stored.title
                },
                project: stored.project.map(|p| Project {
                    root: p.root,
                    instance_id: p.instance_id,
                    name: p.name,
                    version: p.version,
                    loader: p.loader,
                }),
            };
            let mut state = ai::State::default();
            state.connection = connection.clone();
            state.game_root = game_root.clone();
            state.messages = stored.messages;
            state.prompt = stored.prompt;
            state.tool_mode = stored.tool_mode;
            state.pending_plans = stored.pending_plans;
            self.set_context_for(&info, &mut state);
            restored.push(Conversation { info, state });
        }
        if restored.is_empty() {
            return;
        }
        let active_index = document
            .current_id
            .and_then(|cid| restored.iter().position(|c| c.info.id == cid))
            .unwrap_or(restored.len() - 1);
        let current = restored.remove(active_index);
        self.current = current.info;
        *active_ai = current.state;
        self.others = restored;
    }
    fn set_context_for(&self, info: &ConversationInfo, state: &mut ai::State) {
        state.attachments.target = info.project.as_ref().map(|p| crate::attachments::LogTarget {
            root: p.root.clone(),
            instance_id: p.instance_id.clone(),
        });
        state.project_context = info.project.as_ref().map(|p| {
            format!(
                "项目：{}\nMinecraft 版本：{}\n加载器：{}",
                p.name, p.version, p.loader
            )
        });
    }
    fn set_context(&self, state: &mut ai::State) {
        self.set_context_for(&self.current, state);
    }
    pub fn refresh_current_context(&self, state: &mut ai::State) {
        self.set_context_for(&self.current, state);
    }
}

fn pack_conversation(
    info: &ConversationInfo,
    state: &ai::State,
) -> Option<crate::chat_store::StoredConversation> {
    if state.messages.is_empty()
        && state.prompt.trim().is_empty()
        && state.pending_plans.is_empty()
    {
        return None;
    }
    Some(crate::chat_store::StoredConversation {
        id: info.id,
        title: info.title.clone(),
        project: info.project.as_ref().map(|p| crate::chat_store::StoredProject {
            root: p.root.clone(),
            instance_id: p.instance_id.clone(),
            name: p.name.clone(),
            version: p.version.clone(),
            loader: p.loader.clone(),
        }),
        messages: state.messages.clone(),
        prompt: state.prompt.clone(),
        tool_mode: state.tool_mode,
        pending_plans: state.pending_plans.clone(),
    })
}

pub fn persist(app: &Launcher) {
    let doc = app.workspace.to_document(&app.ai);
    let _ = crate::chat_store::save_default(&doc);
}

pub fn project(app: &Launcher, id: &str) -> Option<Project> {
    let instance = app.instances.iter().find(|i| i.instance.id == id)?;
    Some(Project {
        root: app.environment.game_root.clone(),
        instance_id: id.into(),
        name: instance.instance.name.clone(),
        version: instance.instance.mc_version.clone(),
        loader: instance.loader.clone(),
    })
}

pub fn update(app: &mut Launcher, message: Message) -> Task<AppMessage> {
    match message {
        Message::NewChat => {
            let context = app
                .workspace
                .current
                .project
                .as_ref()
                .filter(|p| crate::local::same_root(&p.root, &app.environment.game_root))
                .and_then(|p| project(app, &p.instance_id))
                .or_else(|| project(app, &app.active));
            app.workspace.new_chat(&mut app.ai, context);
        }
        Message::OpenProject(id) => {
            let Some(context) = project(app, &id) else {
                return Task::none();
            };
            let existing = app
                .workspace
                .conversations()
                .find(|c| {
                    !app.workspace.is_archived(c.id) && c.project
                        .as_ref()
                        .is_some_and(|p| p.matches(&context.root, &context.instance_id))
                })
                .map(|c| c.id);
            if let Some(id) = existing {
                app.workspace.open(&mut app.ai, id);
            } else {
                app.workspace.new_chat(&mut app.ai, Some(context));
            }
        }
        Message::OpenChat(id) => {
            app.workspace.open(&mut app.ai, id);
        }
        Message::DeleteChat(id) => {
            let removed = app.workspace.delete_chat(&mut app.ai, id);
            if removed {
                persist(app);
                crate::selections::remember(app);
            }
            return Task::none();
        }
        Message::ToggleProject(id) => {
            let key = (app.environment.game_root.clone(), id);
            if !app.workspace.collapsed.remove(&key) {
                app.workspace.collapsed.insert(key);
            }
            return Task::none();
        }
        Message::Search => {
            app.workspace.search_open = !app.workspace.search_open;
            if !app.workspace.search_open {
                app.workspace.query.clear();
            }
            return if app.workspace.search_open {
                iced::widget::operation::focus("conversation-search")
            } else {
                Task::none()
            };
        }
        Message::Query(query) => {
            app.workspace.query = query;
            return Task::none();
        }
        Message::ManageProjects => {
            let _ = app
                .settings
                .update(crate::settings::Message::Tab(1), app.animation_time);
            return app.update(AppMessage::Navigate(Page::Settings));
        }
    }
    crate::selections::remember(app);
    persist(app);
    Task::batch([
        app.update(AppMessage::Navigate(Page::Ai)),
        iced::widget::operation::focus("ai-prompt"),
        iced::widget::operation::snap_to(
            "ai-transcript",
            iced::widget::scrollable::RelativeOffset::END,
        ),
    ])
}

pub fn update_ai(app: &mut Launcher, id: Uuid, message: ai::Message) -> Task<AppMessage> {
    if let ai::Message::OpenProject(instance) = message {
        return update(app, Message::OpenProject(instance));
    }
    let blocked = app.instance_writing();
    if blocked && matches!(message, ai::Message::ApprovePlan(_)) {
        if id == app.workspace.current.id {
            app.ai.notice = "实例正在运行或执行任务，请稍后再批准变更计划。".into();
        }
        return Task::none();
    }
    let should_persist = matches!(
        message,
        ai::Message::ApiReply(_)
            | ai::Message::StreamFinished(_, _)
            | ai::Message::Clear
            | ai::Message::PlanDone(_, _, _)
            | ai::Message::CycleToolMode
    );
    let reload_after = matches!(message, ai::Message::PlanDone(_, true, Ok(_)));
    let current = id == app.workspace.current.id;
    let (info, state) = if current {
        (&mut app.workspace.current, &mut app.ai)
    } else if let Some(conversation) = app.workspace.others.iter_mut().find(|c| c.info.id == id) {
        (&mut conversation.info, &mut conversation.state)
    } else {
        return Task::none();
    };
    if matches!(message, ai::Message::Submit)
        && info.title == "新对话"
        && !state.prompt.trim().is_empty()
    {
        info.title = state.prompt.trim().chars().take(28).collect();
    }
    let clear = matches!(message, ai::Message::Clear)
        && !state.busy
        && !state.loading_log
        && !state.attachments.loading();
    let task = state.update(message, app.animation_time);
    if clear {
        info.title = "新对话".into();
    }
    if should_persist {
        persist(app);
    }
    // An inactive reply must not scroll the currently open conversation.
    let mapped = if current {
        task.map(move |message| AppMessage::ChatReply(id, message))
    } else {
        Task::none()
    };
    if reload_after {
        Task::batch([mapped, app.load()])
    } else {
        mapped
    }
}

#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;
