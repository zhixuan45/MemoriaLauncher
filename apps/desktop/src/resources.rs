//! Modrinth search and version inspection. Catalogue requests never install files.
use crate::assets::{icon, Icon};
use crate::motion_renderer::Element;
use crate::theme::{self, bold, label, MUTED};
use iced::widget::{button, column, container, pick_list, row, scrollable, text_input, Space};
use iced::{Alignment, Fill, Task};
use mc_core::service::resource_install::Request;
use mc_core::{
    ResourceCatalog, ResourceKind, ResourcePage, ResourceProject, ResourceQuery, ResourceVersion,
};
use std::{collections::HashMap, path::PathBuf};

const LOADERS: [&str; 6] = [
    "全部加载器",
    "Fabric",
    "Forge",
    "NeoForge",
    "Quilt",
    "LiteLoader",
];
/// App supplies targets across roots; loader is the lowercase Modrinth identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceChoice {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    pub game_version: String,
    pub loader: String,
}
impl std::fmt::Display for InstanceChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} · {} · {}", self.name, self.game_version, self.loader)
    }
}
#[derive(Debug, Clone)]
pub enum ProjectIcon {
    Png(iced::widget::image::Handle),
    Svg(iced::widget::svg::Handle),
}
fn decode_icon(bytes: Vec<u8>) -> Option<ProjectIcon> {
    if std::str::from_utf8(&bytes).is_ok_and(|s| s.contains("<svg")) {
        return Some(ProjectIcon::Svg(iced::widget::svg::Handle::from_memory(
            bytes,
        )));
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.to_rgba8();
    Some(ProjectIcon::Png(iced::widget::image::Handle::from_rgba(
        image.width(),
        image.height(),
        image.into_raw(),
    )))
}
#[derive(Debug, Clone)]
pub enum Message {
    Query(String),
    Target(InstanceChoice),
    /// App intercepts this message and routes the complete request to its install/preview flow.
    InstallTo(Request),
    CatalogueLoaded(u64, Result<(ResourcePage, HashMap<String, String>), String>),
    IconLoaded(u64, String, Option<ProjectIcon>),
    Compatibility(u64, String, Result<Vec<ResourceVersion>, String>),
    Version(String),
    Loader(&'static str),
    Search,
    Page(bool),
    Loaded(u64, Result<ResourcePage, String>),
    Select(String),
    Versions(u64, String, Result<Vec<ResourceVersion>, String>),
    CopyUrl,
    Install(String),
    InstallVersion(String),
}
pub struct State {
    instances: Vec<InstanceChoice>,
    target: Option<InstanceChoice>,
    compatibility_generation: u64,
    compatible: HashMap<String, Result<Vec<ResourceVersion>, String>>,
    icons: HashMap<String, ProjectIcon>,
    pub query: String,
    version: String,
    loader: &'static str,
    kind: ResourceKind,
    applied: Option<ResourceQuery>,
    pub page: Option<ResourcePage>,
    pub loading: bool,
    pub notice: String,
    pub selected: Option<String>,
    pub versions: Vec<ResourceVersion>,
    install_version: Option<String>,
    detail_loading: bool,
    detail_notice: String,
    generation: u64,
    detail_generation: u64,
    client: Result<ResourceCatalog, String>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            instances: vec![],
            target: None,
            compatibility_generation: 0,
            compatible: HashMap::new(),
            icons: HashMap::new(),
            query: String::new(),
            version: String::new(),
            loader: LOADERS[0],
            kind: ResourceKind::Mod,
            applied: None,
            page: None,
            loading: false,
            notice: String::new(),
            selected: None,
            versions: vec![],
            install_version: None,
            detail_loading: false,
            detail_notice: String::new(),
            generation: 0,
            detail_generation: 0,
            client: ResourceCatalog::new().map_err(|e| e.to_string()),
        }
    }
}
impl State {
    /// Call on instance/root changes. Map and execute the returned task like update().
    /// Existing selection is preserved by root + id; preferred_id is used for the initial choice.
    pub fn set_instances(
        &mut self,
        instances: Vec<InstanceChoice>,
        preferred_id: Option<&str>,
    ) -> Task<Message> {
        let target = self
            .target
            .as_ref()
            .and_then(|old| {
                instances
                    .iter()
                    .find(|i| i.id == old.id && i.root == old.root)
            })
            .or_else(|| {
                instances
                    .iter()
                    .find(|i| Some(i.id.as_str()) == preferred_id)
            })
            .or(instances.first())
            .cloned();
        let changed = self.target != target;
        self.instances = instances;
        self.target = target;
        if changed {
            self.refresh_compatibility()
        } else {
            Task::none()
        }
    }
    pub fn selected_instance(&self) -> Option<&InstanceChoice> {
        self.target.as_ref()
    }
    /// Validated request for a card or detail version; absent while checking or on mismatch.
    pub fn install_request(&self, project: &str, version: Option<&str>) -> Option<Request> {
        let target = self.target.as_ref()?;
        if self.kind == ResourceKind::Mod
            && (target.game_version.trim().is_empty()
                || target.loader.trim().is_empty()
                || target.loader.eq_ignore_ascii_case("vanilla"))
        {
            return None;
        }
        if self.kind == ResourceKind::Modpack {
            return None;
        }
        let versions = self.compatible.get(project)?.as_ref().ok()?;
        let file = match version {
            Some(id) => versions.iter().find(|v| v.id == id),
            None => versions.first(),
        }?;
        Some(Request {
            root: target.root.clone(),
            instance: target.id.clone(),
            kind: self.kind,
            project: project.into(),
            version: file.id.clone(),
            optional: false,
        })
    }
    fn version_filters(&self) -> (String, String) {
        if matches!(self.kind, ResourceKind::Resourcepack | ResourceKind::Shader) {
            return (String::new(), String::new());
        }
        if self.kind == ResourceKind::Mod {
            if let Some(target) = &self.target {
                return (
                    target.game_version.clone(),
                    target.loader.to_ascii_lowercase(),
                );
            }
        }
        self.applied
            .as_ref()
            .map(|q| (q.game_version.clone(), q.loader.clone()))
            .unwrap_or_default()
    }
    fn refresh_compatibility(&mut self) -> Task<Message> {
        self.compatibility_generation += 1;
        self.detail_generation += 1;
        self.compatible.clear();
        self.versions.clear();
        self.install_version = None;
        self.detail_loading = self.selected.is_some();
        self.detail_notice = "正在检查可安装版本…".into();
        let generation = self.compatibility_generation;
        let (game, loader) = self.version_filters();
        let mut tasks = vec![];
        if let Some(page) = &self.page {
            for project in &page.hits {
                let id = project.project_id.clone();
                let client = self.client.clone();
                let (game, loader) = (game.clone(), loader.clone());
                tasks.push(Task::perform(
                    async move {
                        let versions = client?
                            .versions(&id, &game, &loader)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(versions
                            .into_iter()
                            .filter(|v| {
                                !v.files.is_empty()
                                    && (game.is_empty() || v.game_versions.contains(&game))
                                    && (loader.is_empty() || v.loaders.contains(&loader))
                            })
                            .collect())
                    },
                    {
                        let id = project.project_id.clone();
                        move |result| Message::Compatibility(generation, id.clone(), result)
                    },
                ));
            }
        }
        Task::batch(tasks)
    }
    pub fn install_selection(
        &self,
        version: &str,
    ) -> Option<(ResourceKind, String, String, String)> {
        let project = self.project()?;
        self.versions.iter().find(|v| v.id == version).map(|v| {
            (
                self.kind,
                project.project_id.clone(),
                v.id.clone(),
                format!("{} · {}", project.title, v.name),
            )
        })
    }
    #[cfg(test)]
    pub(crate) fn test_generation(&self) -> u64 {
        self.generation
    }
    fn draft(&self, offset: usize) -> ResourceQuery {
        ResourceQuery {
            kind: self.kind,
            query: self.query.trim().into(),
            game_version: self.version.trim().into(),
            loader: if self.loader == LOADERS[0] {
                String::new()
            } else {
                self.loader.to_lowercase()
            },
            offset,
        }
    }
    pub fn category(&mut self, category: usize) -> Task<Message> {
        let kind = match category {
            2 => ResourceKind::Modpack,
            3 => ResourceKind::Resourcepack,
            4 => ResourceKind::Shader,
            _ => ResourceKind::Mod,
        };
        if kind != self.kind {
            self.kind = kind;
            self.loader = LOADERS[0];
            return self.search(self.draft(0));
        }
        self.ensure_loaded()
    }
    pub fn ensure_loaded(&mut self) -> Task<Message> {
        if self.loading || self.page.is_some() {
            Task::none()
        } else {
            self.search(self.draft(0))
        }
    }
    fn search(&mut self, query: ResourceQuery) -> Task<Message> {
        self.generation += 1;
        self.detail_generation += 1;
        self.compatibility_generation += 1;
        self.compatible.clear();
        self.icons.clear();
        self.install_version = None;
        self.selected = None;
        self.versions.clear();
        self.detail_loading = false;
        self.page = None;
        self.loading = true;
        self.notice = "正在查询 Modrinth…".into();
        self.applied = Some(query.clone());
        let generation = self.generation;
        let client = self.client.clone();
        Task::perform(
            async move {
                client?
                    .search_with_icons(&query)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |result| Message::CatalogueLoaded(generation, result),
        )
    }
    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Target(target) => {
                if self.instances.contains(&target) && self.target.as_ref() != Some(&target) {
                    self.target = Some(target);
                    return self.refresh_compatibility();
                }
            }
            Message::InstallTo(_) => {}
            Message::CatalogueLoaded(generation, result) if generation == self.generation => {
                match result {
                    Ok((page, icons)) => {
                        let task = self.update(Message::Loaded(generation, Ok(page)));
                        let mut tasks = vec![task];
                        for (id, url) in icons {
                            let client = self.client.clone();
                            tasks.push(Task::perform(
                                async move { decode_icon(client.ok()?.icon(&url).await.ok()?) },
                                move |icon| Message::IconLoaded(generation, id.clone(), icon),
                            ));
                        }
                        return Task::batch(tasks);
                    }
                    Err(error) => return self.update(Message::Loaded(generation, Err(error))),
                }
            }
            Message::CatalogueLoaded(..) => {}
            Message::IconLoaded(generation, id, Some(icon)) if generation == self.generation => {
                self.icons.insert(id, icon);
            }
            Message::IconLoaded(..) => {}
            Message::Compatibility(generation, id, result)
                if generation == self.compatibility_generation =>
            {
                if self.selected.as_ref() == Some(&id) {
                    self.detail_loading = false;
                    match &result {
                        Ok(versions) => {
                            self.versions = versions.clone();
                            self.detail_notice = format!("{} 个可安装版本", versions.len());
                        }
                        Err(error) => {
                            self.detail_notice =
                                format!("版本检查失败：{error}。重新选择项目重试。")
                        }
                    }
                }
                self.compatible.insert(id, result);
            }
            Message::Compatibility(..) => {}

            Message::Query(value) => self.query = value,
            Message::Version(value) => self.version = value,
            Message::Loader(value) => self.loader = value,
            Message::Search => return self.search(self.draft(0)),
            Message::Page(next) if !self.loading => {
                if let (Some(page), Some(mut query)) = (&self.page, self.applied.clone()) {
                    if next && page.offset + page.hits.len() < page.total_hits {
                        query.offset = page.offset + ResourceQuery::PAGE_SIZE;
                    } else if !next && page.offset > 0 {
                        query.offset = page.offset.saturating_sub(ResourceQuery::PAGE_SIZE);
                    } else {
                        return Task::none();
                    }
                    return self.search(query);
                }
            }
            Message::Page(_) => {}
            Message::Loaded(generation, result) if generation == self.generation => {
                self.loading = false;
                match result {
                    Ok(page) => {
                        self.notice = format!("Modrinth · 共 {} 个结果", page.total_hits);
                        self.page = Some(page);
                        return self.refresh_compatibility();
                    }
                    Err(error) => self.notice = format!("查询失败：{error}。点击搜索重试。"),
                }
            }
            Message::Loaded(..) => {}
            Message::Select(id) => {
                if !self
                    .page
                    .as_ref()
                    .is_some_and(|p| p.hits.iter().any(|h| h.project_id == id))
                {
                    return Task::none();
                }
                self.install_version = None;
                self.selected = Some(id.clone());
                if let Some(Ok(versions)) = self.compatible.get(&id) {
                    self.versions = versions.clone();
                    self.detail_loading = false;
                    self.detail_notice = format!("{} 个可安装版本", versions.len());
                    return Task::none();
                }
                self.versions.clear();
                self.detail_loading = true;
                self.detail_notice = "正在读取版本文件…".into();
                self.detail_generation += 1;
                let generation = self.detail_generation;
                let (game, loader) = self.version_filters();
                let client = self.client.clone();
                let selected = id.clone();
                return Task::perform(
                    async move {
                        client?
                            .versions(&id, &game, &loader)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    move |result| Message::Versions(generation, selected.clone(), result),
                );
            }
            Message::Versions(generation, id, result) if generation == self.detail_generation => {
                if self.selected.as_deref() != Some(&id) {
                    return Task::none();
                }
                self.detail_loading = false;
                match result {
                    Ok(versions) => {
                        let (game, loader) = self.version_filters();
                        let versions: Vec<_> = versions
                            .into_iter()
                            .filter(|v| {
                                !v.files.is_empty()
                                    && (game.is_empty() || v.game_versions.contains(&game))
                                    && (loader.is_empty() || v.loaders.contains(&loader))
                            })
                            .collect();
                        self.compatible.insert(id, Ok(versions.clone()));
                        self.versions = versions;
                        self.detail_notice = format!("{} 个匹配版本", self.versions.len());
                    }
                    Err(error) => {
                        self.compatible.insert(id, Err(error.clone()));
                        self.detail_notice = format!("版本读取失败：{error}。重新选择项目可重试。")
                    }
                }
            }
            Message::Versions(..) => {}
            Message::CopyUrl => {
                if let Some(project) = self.project() {
                    let mut url = url::Url::parse("https://modrinth.com/").expect("constant URL");
                    url.path_segments_mut()
                        .expect("base URL")
                        .pop_if_empty()
                        .push(self.kind.as_str())
                        .push(&project.slug);
                    return iced::clipboard::write(url.to_string());
                }
            }
            Message::Install(_) => {}
            Message::InstallVersion(id) => self.install_version = Some(id),
        }
        Task::none()
    }
    fn project(&self) -> Option<&ResourceProject> {
        self.page
            .as_ref()?
            .hits
            .iter()
            .find(|p| Some(&p.project_id) == self.selected.as_ref())
    }
}

pub fn view(state: &State) -> Element<'_, Message> {
    let enabled = !state.loading;
    let target_picker = row![
        label("安装到实例", 11.).color(MUTED),
        pick_list(
            state.instances.clone(),
            state.target.clone(),
            Message::Target
        )
        .placeholder("请先添加实例")
        .text_size(12)
        .width(Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let mut filters = column![target_picker].spacing(8);
    if matches!(
        state.kind,
        ResourceKind::Resourcepack | ResourceKind::Shader
    ) {
        filters =
            filters.push(label("展示全部版本，安装不强制匹配 Minecraft 版本。", 11.).color(MUTED));
    } else if state.kind == ResourceKind::Mod && state.target.is_some() {
        filters = filters
            .push(label("按所选实例检查兼容性；无匹配版本的 Mod 保留卡片。", 11.).color(MUTED));
    } else {
        filters = filters.push(
            row![
                label("MC 版本筛选", 11.).color(MUTED),
                text_input("如 1.21.1（可选）", &state.version)
                    .on_input(Message::Version)
                    .on_submit(Message::Search)
                    .padding(10)
                    .size(12)
                    .width(160),
                label("加载器", 11.).color(MUTED),
                pick_list(LOADERS, Some(state.loader), Message::Loader).text_size(12),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    let mut list = iced::widget::keyed::Column::new().spacing(8);
    if let Some(page) = &state.page {
        for project in &page.hits {
            list = list.push(
                Some(crate::motion::identity(&project.project_id)),
                crate::motion::reveal_with(
                    &project.project_id,
                    crate::motion::LOADING_DURATION,
                    row![
                        button(
                            row![
                                project_icon(state, project, 44.),
                                column![
                                    bold(&project.title, 16.),
                                    label(&project.description, 12.).color(MUTED),
                                    label(
                                        format!(
                                            "{} · {} 次下载",
                                            project.author, project.downloads
                                        ),
                                        10.
                                    )
                                    .style(theme::accent_text),
                                ]
                                .spacing(6)
                            ]
                            .spacing(12)
                            .align_y(Alignment::Center),
                        )
                        .padding(12)
                        .width(Fill)
                        .style(if state.selected.as_deref() == Some(&project.project_id) {
                            theme::selected
                        } else {
                            theme::quiet
                        })
                        .on_press(Message::Select(project.project_id.clone())),
                        button(label(install_label(state, &project.project_id), 12.))
                            .padding(12)
                            .style(theme::action)
                            .on_press_maybe(if state.kind == ResourceKind::Modpack {
                                Some(Message::Select(project.project_id.clone()))
                            } else {
                                state
                                    .install_request(&project.project_id, None)
                                    .map(Message::InstallTo)
                            })
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ),
            );
        }
        if page.hits.is_empty() {
            list = list.push(
                None,
                crate::motion::reveal_with(
                    "resources-empty",
                    crate::motion::LOADING_DURATION,
                    label("没有匹配的资源，请调整关键词、版本或加载器。", 13.).color(MUTED),
                ),
            );
        }
    }
    let (previous, next, page_number) = state
        .page
        .as_ref()
        .map(|p| {
            (
                p.offset > 0,
                p.offset + p.hits.len() < p.total_hits,
                format!("第 {} 页", p.offset / ResourceQuery::PAGE_SIZE + 1),
            )
        })
        .unwrap_or((false, false, String::new()));
    let left = container(
        column![
            scrollable(list)
                .direction(theme::scroll_direction())
                .height(Fill),
            row![
                button(label("上一页", 12.))
                    .padding(8)
                    .style(theme::quiet)
                    .on_press_maybe((enabled && previous).then_some(Message::Page(false))),
                Space::new().width(Fill),
                label(page_number, 11.).color(MUTED),
                Space::new().width(Fill),
                button(label("下一页", 12.))
                    .padding(8)
                    .style(theme::quiet)
                    .on_press_maybe((enabled && next).then_some(Message::Page(true))),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(12),
    )
    .padding(12)
    .width(iced::Length::FillPortion(5))
    .height(Fill)
    .style(theme::panel);
    column![
        filters,
        label(&state.notice, 11.).color(MUTED),
        row![
            left,
            crate::motion::reveal_with(
                (&state.selected, state.detail_loading),
                crate::motion::LOADING_DURATION,
                details(state),
            )
        ]
        .spacing(12)
        .height(Fill)
    ]
    .spacing(10)
    .height(Fill)
    .into()
}
fn details(state: &State) -> Element<'_, Message> {
    let mut content = column![].spacing(12);
    if let Some(project) = state.project() {
        content = content
            .push(
                row![project_icon(state, project, 56.), bold(&project.title, 24.)]
                    .spacing(12)
                    .align_y(Alignment::Center),
            )
            .push(label(&project.description, 13.))
            .push(label(format!("分类：{}", project.categories.join(" / ")), 11.).color(MUTED))
            .push(
                label(
                    format!(
                        "支持 {} 个 Minecraft 版本，可按版本筛选文件。",
                        project.versions.len()
                    ),
                    11.,
                )
                .color(MUTED),
            )
            .push(label(&state.detail_notice, 12.).style(theme::accent_text));
        if matches!(
            state.kind,
            ResourceKind::Resourcepack | ResourceKind::Shader
        ) {
            content = content
                .push(label("展示全部版本，安装不强制匹配 Minecraft 版本。", 11.).color(MUTED));
        }
        // Bound widget construction; the full filtered response is still counted above.
        for version in state.versions.iter().take(30) {
            let mut metadata = column![
                bold(&version.name, 15.),
                label(
                    format!(
                        "{} · {} · {}",
                        version.version_number,
                        version.version_type,
                        version.loaders.join(" / ")
                    ),
                    11.
                )
                .style(theme::accent_text),
                label(
                    format!("Minecraft {}", version.game_versions.join(" / ")),
                    11.
                )
                .color(MUTED),
                label(format!("版本 ID：{}", version.id), 10.).color(MUTED),
            ]
            .spacing(6);
            for file in &version.files {
                metadata = metadata.push(label(
                    format!("{} · {} KiB", file.filename, file.size.div_ceil(1024)),
                    11.,
                ));
            }
            for dependency in &version.dependencies {
                metadata = metadata.push(
                    label(
                        format!(
                            "依赖 {} · 项目 {} · 版本 {}",
                            dependency.dependency_type,
                            dependency.project_id.as_deref().unwrap_or("未指定"),
                            dependency.version_id.as_deref().unwrap_or("未指定")
                        ),
                        10.,
                    )
                    .color(MUTED),
                );
            }
            content = content.push(
                container(metadata)
                    .padding(12)
                    .width(Fill)
                    .style(theme::surface),
            );
        }
        if state.versions.len() > 30 {
            content = content.push(
                label("仅显示前 30 个版本，可填写 Minecraft 版本缩小范围。", 11.).color(MUTED),
            );
        }
        content = content.push(
            label(
                "选择资源版本后，可预览兼容性、必需依赖并确认安装到指定实例。",
                11.,
            )
            .color(MUTED),
        );
    } else {
        content = content.push(label("选择资源查看版本、文件及依赖。", 15.).color(MUTED));
    }
    let choices: Vec<_> = state
        .versions
        .iter()
        .map(|v| VersionChoice {
            id: v.id.clone(),
            title: format!("{} · {}", v.name, v.version_number),
        })
        .collect();
    let selected = choices
        .iter()
        .find(|v| Some(&v.id) == state.install_version.as_ref())
        .or(choices.first())
        .cloned();
    let mut panel = column![].spacing(12);
    if state.project().is_some() {
        panel = panel.push(
            button(label("复制项目链接", 12.))
                .padding(8)
                .style(theme::quiet)
                .on_press(Message::CopyUrl),
        );
    }
    panel = panel.push(scrollable(content)
        .direction(theme::scroll_direction())
        .height(Fill));
    if let Some(selected) = selected {
        let id = selected.id.clone();
        panel = panel
            .push(
                pick_list(choices, Some(selected), |v| Message::InstallVersion(v.id))
                    .width(Fill)
                    .text_size(12),
            )
            .push(
                button(label("安装此资源版本", 12.))
                    .padding(10)
                    .width(Fill)
                    .style(theme::action)
                    .on_press_maybe(if state.kind == ResourceKind::Modpack {
                        Some(Message::Install(id))
                    } else {
                        state
                            .install_request(
                                state.selected.as_deref().unwrap_or_default(),
                                Some(&id),
                            )
                            .map(Message::InstallTo)
                    }),
            );
    }
    if state.versions.is_empty() && state.project().is_some() {
        panel = panel.push(
            button(label(
                install_label(state, state.selected.as_deref().unwrap_or_default()),
                12.,
            ))
            .padding(10)
            .width(Fill)
            .style(theme::action),
        );
    }
    container(panel)
        .padding(16)
        .width(iced::Length::FillPortion(6))
        .height(Fill)
        .style(theme::panel)
        .into()
}

fn install_label(state: &State, project: &str) -> &'static str {
    if state.kind == ResourceKind::Modpack {
        return "查看版本";
    }
    if state.target.is_none() {
        return "请选择实例";
    }
    if state.kind == ResourceKind::Mod
        && state.target.as_ref().is_some_and(|t| {
            t.loader.is_empty()
                || t.game_version.is_empty()
                || t.loader.eq_ignore_ascii_case("vanilla")
        })
    {
        return "实例需要 Mod 加载器";
    }
    match state.compatible.get(project) {
        None => "检查版本中…",
        Some(Err(_)) => "检查失败",
        Some(Ok(versions)) if versions.is_empty() => "无匹配版本",
        Some(Ok(_)) => "安装",
    }
}
fn project_icon<'a>(state: &State, project: &ResourceProject, size: f32) -> Element<'a, Message> {
    match state.icons.get(&project.project_id) {
        Some(ProjectIcon::Png(handle)) => crate::assets::picture(handle, size).into(),
        Some(ProjectIcon::Svg(handle)) => iced::widget::svg(handle.clone())
            .width(size)
            .height(size)
            .into(),
        None => icon(
            match state.kind {
                ResourceKind::Mod => Icon::Cube,
                ResourceKind::Resourcepack => Icon::Folder,
                ResourceKind::Shader => Icon::Spark,
                ResourceKind::Modpack => Icon::Gamepad,
            },
            MUTED,
            size,
        )
        .into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VersionChoice {
    id: String,
    title: String,
}
impl std::fmt::Display for VersionChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.title)
    }
}

#[cfg(test)]
#[path = "resources_tests.rs"]
mod tests;
