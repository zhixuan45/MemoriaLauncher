//! Tools workspace: Minecraft Java world chunk merger & chunk reset/re-seed tool.

use crate::assets::{icon, Icon};
use crate::chunk_map::{ChunkMap, MapEvent, Mode, Tool};
use crate::models::InstanceEntry;
use crate::motion_renderer::Element;
use crate::theme::{self, bold, label, GREEN, MUTED, WHITE};
use iced::widget::{
    button, checkbox, column, container, pick_list, row, scrollable, text_input, tooltip, Space,
};
use iced::{Alignment, Border, Color, Fill, Task};
use mc_core::world::{
    check_version_compatibility, execute_delete, execute_merge, inspect_world, is_world_locked,
    list_instance_worlds, parse_minecraft_seed, render_region_tile, restore_backup,
    scan_dimension_index, ConflictPolicy, DeleteRequest, DimensionIndex, DimensionInfo,
    MergeRequest, OperationReport, OutputMode, VersionCompatibility, WorldSummary,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

const MAX_CACHED_TILES: usize = 128;
const MAX_CONCURRENT_TILE_LOADS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChoice {
    pub id: String,
    pub name: String,
    pub mc_version: String,
    pub game_dir: PathBuf,
}

impl std::fmt::Display for ProjectChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.name, self.mc_version)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolTab {
    Chunks,
}

#[derive(Debug, Clone)]
pub enum Message {
    SelectTab(ToolTab),
    SetMode(Mode),
    SetMapTool(Tool),

    SelectSourceProject(ProjectChoice),
    SelectSourceWorld(WorldSummary),
    PickExternalSourceWorld,
    ExternalSourceWorldPicked(Option<PathBuf>),
    SourceWorldsLoaded(u64, Vec<WorldSummary>),
    SourceIndexLoaded(u64, Result<(WorldSummary, DimensionIndex), String>),

    SelectTargetProject(ProjectChoice),
    SelectTargetWorld(WorldSummary),
    PickExternalTargetWorld,
    ExternalTargetWorldPicked(Option<PathBuf>),
    TargetWorldsLoaded(u64, Vec<WorldSummary>),
    TargetIndexLoaded(u64, Result<(WorldSummary, DimensionIndex), String>),

    SelectDimension(DimensionInfo),
    Map(MapEvent),

    SourceTileLoaded(u64, (i32, i32), Result<Option<(u32, u32, Vec<u8>)>, String>),
    TargetTileLoaded(u64, (i32, i32), Result<Option<(u32, u32, Vec<u8>)>, String>),

    InvertSelection,
    ClearSelection,
    ToggleTerrain(bool),
    ToggleTargetOverlay(bool),
    ToggleGrid(bool),
    CenterOnSpawn,
    FitAll,
    JumpXInput(String),
    JumpZInput(String),
    JumpToCoords,

    ToggleCoordRange,
    CoordRangeChunkMode(bool),
    RangeX1(String),
    RangeZ1(String),
    RangeX2(String),
    RangeZ2(String),
    ApplyCoordRange,

    OffsetDxInput(String),
    OffsetDzInput(String),
    NudgeOffset(i32, i32),
    ResetOffset,

    ToggleIncludeEntities(bool),
    ToggleIncludePoi(bool),
    ToggleClearEdgeLight(bool),
    SetConflictPolicy(ConflictPolicy),

    ToggleOverrideSeed(bool),
    SeedInput(String),

    SetOutputNewCopy(bool),
    CopyNameInput(String),

    RequestConfirm,
    CancelConfirm,
    ExecuteConfirmed,
    Executed(u64, Result<OperationReport, String>),
    RestoreLastBackup,
    BackupRestored(Result<String, String>),
    OpenOutputDir,
}

pub struct State {
    pub active_tab: ToolTab,
    pub mode: Mode,
    pub map_tool: Tool,

    pub projects: Vec<ProjectChoice>,

    pub source_project: Option<ProjectChoice>,
    pub source_worlds: Vec<WorldSummary>,
    pub source_world: Option<WorldSummary>,
    pub source_index: DimensionIndex,
    pub source_tiles: HashMap<(i32, i32), iced::widget::image::Handle>,
    source_tile_lru: VecDeque<(i32, i32)>,
    pending_source_tiles: HashSet<(i32, i32)>,
    pub source_list_gen: u64,
    pub source_index_gen: u64,

    pub target_project: Option<ProjectChoice>,
    pub target_worlds: Vec<WorldSummary>,
    pub target_world: Option<WorldSummary>,
    pub target_index: DimensionIndex,
    pub target_tiles: HashMap<(i32, i32), iced::widget::image::Handle>,
    target_tile_lru: VecDeque<(i32, i32)>,
    pending_target_tiles: HashSet<(i32, i32)>,
    pub target_list_gen: u64,
    pub target_index_gen: u64,

    pub dimensions: Vec<DimensionInfo>,
    pub dimension: DimensionInfo,

    pub center_cx: f32,
    pub center_cz: f32,
    pub chunk_px: f32,
    pub hovered: Option<(i32, i32)>,
    pub visible_regions: Vec<(i32, i32)>,

    pub selected: HashSet<(i32, i32)>,
    pub offset: (i32, i32),
    pub offset_dx_input: String,
    pub offset_dz_input: String,

    pub show_terrain: bool,
    pub show_target_overlay: bool,
    pub show_grid: bool,

    pub jump_x: String,
    pub jump_z: String,

    pub coord_range_open: bool,
    pub coord_range_chunks: bool,
    pub range_x1: String,
    pub range_z1: String,
    pub range_x2: String,
    pub range_z2: String,

    pub include_entities: bool,
    pub include_poi: bool,
    pub clear_edge_light: bool,
    pub conflict: ConflictPolicy,

    pub override_seed: bool,
    pub seed_input: String,

    pub output_new_copy: bool,
    pub copy_name_input: String,

    pub confirm_open: bool,
    pub busy: bool,
    pub exec_gen: u64,
    pub notice: String,
    keep_notice_once: bool,
    pub last_report: Option<OperationReport>,
}

impl Default for State {
    fn default() -> Self {
        let overworld = DimensionInfo {
            id: "overworld".into(),
            label: "主世界 (Overworld)".into(),
            rel_path: PathBuf::from("."),
        };
        Self {
            active_tab: ToolTab::Chunks,
            mode: Mode::Merge,
            map_tool: Tool::SelectBox,
            projects: Vec::new(),
            source_project: None,
            source_worlds: Vec::new(),
            source_world: None,
            source_index: DimensionIndex::default(),
            source_tiles: HashMap::new(),
            source_tile_lru: VecDeque::new(),
            pending_source_tiles: HashSet::new(),
            source_list_gen: 0,
            source_index_gen: 0,
            target_project: None,
            target_worlds: Vec::new(),
            target_world: None,
            target_index: DimensionIndex::default(),
            target_tiles: HashMap::new(),
            target_tile_lru: VecDeque::new(),
            pending_target_tiles: HashSet::new(),
            target_list_gen: 0,
            target_index_gen: 0,
            dimensions: vec![overworld.clone()],
            dimension: overworld,
            center_cx: 0.0,
            center_cz: 0.0,
            chunk_px: 8.0,
            hovered: None,
            visible_regions: Vec::new(),
            selected: HashSet::new(),
            offset: (0, 0),
            offset_dx_input: "0".into(),
            offset_dz_input: "0".into(),
            show_terrain: true,
            show_target_overlay: true,
            show_grid: true,
            jump_x: "0".into(),
            jump_z: "0".into(),
            coord_range_open: false,
            coord_range_chunks: false,
            range_x1: "-64".into(),
            range_z1: "-64".into(),
            range_x2: "64".into(),
            range_z2: "64".into(),
            include_entities: true,
            include_poi: true,
            clear_edge_light: true,
            conflict: ConflictPolicy::Overwrite,
            override_seed: false,
            seed_input: String::new(),
            output_new_copy: true,
            copy_name_input: String::new(),
            confirm_open: false,
            busy: false,
            exec_gen: 0,
            notice: "请选择源项目/源地图与目标项目/目标地图，或点击文件夹按钮加载本地存档。".into(),
            keep_notice_once: false,
            last_report: None,
        }
    }
}

impl State {
    pub fn sync_projects(&mut self, instances: &[InstanceEntry]) -> Task<Message> {
        let next: Vec<ProjectChoice> = instances
            .iter()
            .map(|entry| ProjectChoice {
                id: entry.instance.id.clone(),
                name: entry.instance.name.clone(),
                mc_version: entry.instance.mc_version.clone(),
                game_dir: entry.instance.game_dir.clone(),
            })
            .collect();

        let changed = self.projects != next;
        self.projects = next;
        let mut tasks = Vec::new();

        if self.source_project.is_none() || (changed && self.source_project.as_ref().is_some_and(|p| !self.projects.contains(p))) {
            if let Some(first) = self.projects.first().cloned() {
                tasks.push(self.select_source_project(first));
            }
        }
        if self.target_project.is_none() || (changed && self.target_project.as_ref().is_some_and(|p| !self.projects.contains(p))) {
            let pick = self
                .projects
                .get(1)
                .or_else(|| self.projects.first())
                .cloned();
            if let Some(proj) = pick {
                tasks.push(self.select_target_project(proj));
            }
        }
        Task::batch(tasks)
    }

    fn select_source_project(&mut self, project: ProjectChoice) -> Task<Message> {
        self.source_project = Some(project.clone());
        self.source_list_gen += 1;
        let gen = self.source_list_gen;
        let game_dir = project.game_dir;
        Task::perform(
            tokio::task::spawn_blocking(move || list_instance_worlds(&game_dir)),
            move |res| Message::SourceWorldsLoaded(gen, res.unwrap_or_default()),
        )
    }

    fn select_target_project(&mut self, project: ProjectChoice) -> Task<Message> {
        self.target_project = Some(project.clone());
        self.target_list_gen += 1;
        let gen = self.target_list_gen;
        let game_dir = project.game_dir;
        Task::perform(
            tokio::task::spawn_blocking(move || list_instance_worlds(&game_dir)),
            move |res| Message::TargetWorldsLoaded(gen, res.unwrap_or_default()),
        )
    }

    fn load_source_world(&mut self, world: WorldSummary) -> Task<Message> {
        self.source_world = Some(world.clone());
        self.source_tiles.clear();
        self.source_tile_lru.clear();
        self.pending_source_tiles.clear();
        self.selected.clear();
        self.confirm_open = false;
        self.reconcile_dimensions();
        self.source_index_gen += 1;
        let gen = self.source_index_gen;
        let path = world.path;
        let dim = self.dimension.rel_path.clone();
        Task::perform(
            tokio::task::spawn_blocking(move || {
                let summary = inspect_world(&path)?;
                let idx = scan_dimension_index(&path, &dim)?;
                Ok((summary, idx))
            }),
            move |res| {
                Message::SourceIndexLoaded(
                    gen,
                    res.unwrap_or_else(|e| Err(format!("扫描源存档任务失败：{e}"))),
                )
            },
        )
    }

    fn load_target_world(&mut self, world: WorldSummary) -> Task<Message> {
        self.target_world = Some(world.clone());
        self.target_tiles.clear();
        self.target_tile_lru.clear();
        self.pending_target_tiles.clear();
        self.confirm_open = false;
        self.update_default_copy_name();
        if self.mode == Mode::Delete {
            self.selected.clear();
        }
        self.reconcile_dimensions();
        self.target_index_gen += 1;
        let gen = self.target_index_gen;
        let path = world.path;
        let dim = self.dimension.rel_path.clone();
        Task::perform(
            tokio::task::spawn_blocking(move || {
                let summary = inspect_world(&path)?;
                let idx = scan_dimension_index(&path, &dim)?;
                Ok((summary, idx))
            }),
            move |res| {
                Message::TargetIndexLoaded(
                    gen,
                    res.unwrap_or_else(|e| Err(format!("扫描目标存档任务失败：{e}"))),
                )
            },
        )
    }

    fn update_default_copy_name(&mut self) {
        if let Some(target) = &self.target_world {
            let suffix = match self.mode {
                Mode::Merge => "_merged",
                Mode::Delete => "_reset",
            };
            self.copy_name_input = format!("{}{}", target.folder_name, suffix);
        }
    }

    fn reconcile_dimensions(&mut self) {
        let mut list: Vec<DimensionInfo> = Vec::new();
        for world in [&self.source_world, &self.target_world].into_iter().flatten() {
            for d in &world.dimensions {
                if !list.iter().any(|existing| existing.rel_path == d.rel_path) {
                    list.push(d.clone());
                }
            }
        }
        if list.is_empty() {
            list.push(DimensionInfo {
                id: "overworld".into(),
                label: "主世界 (Overworld)".into(),
                rel_path: PathBuf::from("."),
            });
        }
        if !list.iter().any(|d| d.rel_path == self.dimension.rel_path) {
            self.dimension = list[0].clone();
        }
        self.dimensions = list;
    }

    fn fit_camera(&mut self) {
        let bounds = if self.mode == Mode::Merge {
            self.source_index.bounds.or(self.target_index.bounds)
        } else {
            self.target_index.bounds
        };
        if let Some((min_x, min_z, max_x, max_z)) = bounds {
            self.center_cx = (min_x as f32 + max_x as f32 + 1.0) * 0.5;
            self.center_cz = (min_z as f32 + max_z as f32 + 1.0) * 0.5;
            let span = ((max_x - min_x + 1).max(max_z - min_z + 1)).max(8) as f32;
            self.chunk_px = (520.0 / span).clamp(3.0, 20.0);
        } else {
            self.center_cx = 0.0;
            self.center_cz = 0.0;
            self.chunk_px = 8.0;
        }
    }

    fn schedule_visible_tiles(&mut self) -> Task<Message> {
        if !self.show_terrain {
            return Task::none();
        }
        let mut tasks = Vec::new();
        let dim = self.dimension.rel_path.clone();

        if self.mode == Mode::Merge {
            if let Some(src) = &self.source_world {
                let gen = self.source_index_gen;
                let world_path = src.path.clone();
                for &(rx, rz) in &self.visible_regions {
                    if self.pending_source_tiles.len() >= MAX_CONCURRENT_TILE_LOADS {
                        break;
                    }
                    if !self.source_index.regions.contains(&(rx, rz))
                        || self.source_tiles.contains_key(&(rx, rz))
                        || !self.pending_source_tiles.insert((rx, rz))
                    {
                        continue;
                    }
                    let wp = world_path.clone();
                    let dm = dim.clone();
                    tasks.push(Task::perform(
                        tokio::task::spawn_blocking(move || {
                            render_region_tile(&wp, &dm, rx, rz).map(|opt| {
                                opt.map(|t| (t.width, t.height, t.rgba))
                            })
                        }),
                        move |res| {
                            Message::SourceTileLoaded(
                                gen,
                                (rx, rz),
                                res.unwrap_or_else(|e| Err(e.to_string())),
                            )
                        },
                    ));
                }
            }
        }

        let need_target_tiles = self.mode == Mode::Delete || self.show_target_overlay;
        if need_target_tiles {
            if let Some(dst) = &self.target_world {
                let gen = self.target_index_gen;
                let world_path = dst.path.clone();
                for &(rx, rz) in &self.visible_regions {
                    if self.pending_target_tiles.len() >= MAX_CONCURRENT_TILE_LOADS {
                        break;
                    }
                    if !self.target_index.regions.contains(&(rx, rz))
                        || self.target_tiles.contains_key(&(rx, rz))
                        || !self.pending_target_tiles.insert((rx, rz))
                    {
                        continue;
                    }
                    let wp = world_path.clone();
                    let dm = dim.clone();
                    tasks.push(Task::perform(
                        tokio::task::spawn_blocking(move || {
                            render_region_tile(&wp, &dm, rx, rz).map(|opt| {
                                opt.map(|t| (t.width, t.height, t.rgba))
                            })
                        }),
                        move |res| {
                            Message::TargetTileLoaded(
                                gen,
                                (rx, rz),
                                res.unwrap_or_else(|e| Err(e.to_string())),
                            )
                        },
                    ));
                }
            }
        }
        Task::batch(tasks)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectTab(tab) => {
                self.active_tab = tab;
            }
            Message::SetMode(mode) => {
                if self.mode != mode {
                    self.mode = mode;
                    self.selected.clear();
                    self.confirm_open = false;
                    if mode == Mode::Delete && self.map_tool == Tool::MoveSelection {
                        self.map_tool = Tool::SelectBox;
                    }
                    self.update_default_copy_name();
                    self.fit_camera();
                    return self.schedule_visible_tiles();
                }
            }
            Message::SetMapTool(tool) => {
                self.map_tool = tool;
            }
            Message::SelectSourceProject(project) => {
                return self.select_source_project(project);
            }
            Message::SelectTargetProject(project) => {
                return self.select_target_project(project);
            }
            Message::SourceWorldsLoaded(gen, worlds) => {
                if gen != self.source_list_gen {
                    return Task::none();
                }
                self.source_worlds = worlds;
                let kept = self
                    .source_world
                    .as_ref()
                    .and_then(|cur| self.source_worlds.iter().find(|w| w.path == cur.path).cloned());
                if let Some(world) = kept.or_else(|| self.source_worlds.first().cloned()) {
                    return self.load_source_world(world);
                } else {
                    self.source_world = None;
                    self.source_index = DimensionIndex::default();
                    self.source_tiles.clear();
                }
            }
            Message::TargetWorldsLoaded(gen, worlds) => {
                if gen != self.target_list_gen {
                    return Task::none();
                }
                self.target_worlds = worlds;
                let kept = self
                    .target_world
                    .as_ref()
                    .and_then(|cur| self.target_worlds.iter().find(|w| w.path == cur.path).cloned());
                let pick = kept.or_else(|| {
                    if self.source_project == self.target_project && self.target_worlds.len() > 1 {
                        self.target_worlds.get(1).cloned()
                    } else {
                        self.target_worlds.first().cloned()
                    }
                });
                if let Some(world) = pick {
                    return self.load_target_world(world);
                } else {
                    self.target_world = None;
                    self.target_index = DimensionIndex::default();
                    self.target_tiles.clear();
                }
            }
            Message::SelectSourceWorld(world) => {
                return self.load_source_world(world);
            }
            Message::SelectTargetWorld(world) => {
                return self.load_target_world(world);
            }
            Message::PickExternalSourceWorld => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("选择源存档目录（包含 level.dat 或 region）")
                            .pick_folder()
                            .await
                            .map(|h| h.path().to_path_buf())
                    },
                    Message::ExternalSourceWorldPicked,
                );
            }
            Message::PickExternalTargetWorld => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("选择目标存档目录（包含 level.dat 或 region）")
                            .pick_folder()
                            .await
                            .map(|h| h.path().to_path_buf())
                    },
                    Message::ExternalTargetWorldPicked,
                );
            }
            Message::ExternalSourceWorldPicked(Some(path)) => match inspect_world(&path) {
                Ok(summary) => {
                    if !self.source_worlds.iter().any(|w| w.path == summary.path) {
                        self.source_worlds.insert(0, summary.clone());
                    }
                    return self.load_source_world(summary);
                }
                Err(e) => self.notice = e,
            },
            Message::ExternalTargetWorldPicked(Some(path)) => match inspect_world(&path) {
                Ok(summary) => {
                    if !self.target_worlds.iter().any(|w| w.path == summary.path) {
                        self.target_worlds.insert(0, summary.clone());
                    }
                    return self.load_target_world(summary);
                }
                Err(e) => self.notice = e,
            },
            Message::ExternalSourceWorldPicked(None) | Message::ExternalTargetWorldPicked(None) => {}
            Message::SourceIndexLoaded(gen, res) => {
                if gen != self.source_index_gen {
                    return Task::none();
                }
                match res {
                    Ok((summary, idx)) => {
                        let count = idx.chunks.len();
                        self.source_world = Some(summary);
                        self.source_index = idx;
                        self.reconcile_dimensions();
                        if self.mode == Mode::Merge {
                            self.fit_camera();
                        }
                        self.notice = format!("源存档已扫描：{count} 个已生成区块。");
                        return self.schedule_visible_tiles();
                    }
                    Err(e) => self.notice = format!("源存档扫描失败：{e}"),
                }
            }
            Message::TargetIndexLoaded(gen, res) => {
                if gen != self.target_index_gen {
                    return Task::none();
                }
                let preserve_notice = std::mem::take(&mut self.keep_notice_once);
                match res {
                    Ok((summary, idx)) => {
                        let count = idx.chunks.len();
                        self.target_world = Some(summary);
                        self.target_index = idx;
                        self.reconcile_dimensions();
                        if self.mode == Mode::Delete || self.source_index.chunks.is_empty() {
                            self.fit_camera();
                        }
                        if !preserve_notice {
                            self.notice = format!("目标存档已扫描：{count} 个已生成区块。");
                        }
                        return self.schedule_visible_tiles();
                    }
                    Err(e) => self.notice = format!("目标存档扫描失败：{e}"),
                }
            }
            Message::SelectDimension(dim) => {
                self.dimension = dim;
                self.selected.clear();
                self.confirm_open = false;
                let mut tasks = Vec::new();
                if let Some(src) = self.source_world.clone() {
                    tasks.push(self.load_source_world(src));
                }
                if let Some(dst) = self.target_world.clone() {
                    tasks.push(self.load_target_world(dst));
                }
                return Task::batch(tasks);
            }
            Message::Map(event) => match event {
                MapEvent::Pan {
                    center_cx,
                    center_cz,
                } => {
                    self.center_cx = center_cx;
                    self.center_cz = center_cz;
                }
                MapEvent::Zoom {
                    center_cx,
                    center_cz,
                    chunk_px,
                } => {
                    self.center_cx = center_cx;
                    self.center_cz = center_cz;
                    self.chunk_px = chunk_px;
                }
                MapEvent::Hover(h) => {
                    self.hovered = h;
                }
                MapEvent::ToggleChunk(coords) => {
                    let valid = self.active_world_chunks().contains(&coords);
                    if valid {
                        if !self.selected.remove(&coords) {
                            self.selected.insert(coords);
                        }
                        self.confirm_open = false;
                    }
                }
                MapEvent::ApplyBox {
                    min_cx,
                    min_cz,
                    max_cx,
                    max_cz,
                    remove,
                } => {
                    let existing: Vec<(i32, i32)> = self
                        .active_world_chunks()
                        .iter()
                        .copied()
                        .filter(|&(cx, cz)| cx >= min_cx && cx <= max_cx && cz >= min_cz && cz <= max_cz)
                        .collect();
                    for c in existing {
                        if remove {
                            self.selected.remove(&c);
                        } else {
                            self.selected.insert(c);
                        }
                    }
                    self.confirm_open = false;
                }
                MapEvent::BrushStroke { chunks, remove } => {
                    for c in chunks {
                        if self.active_world_chunks().contains(&c) {
                            if remove {
                                self.selected.remove(&c);
                            } else {
                                self.selected.insert(c);
                            }
                        }
                    }
                    self.confirm_open = false;
                }
                MapEvent::ToggleRegion(rx, rz) => {
                    let min_cx = rx * 32;
                    let min_cz = rz * 32;
                    let region_chunks: Vec<(i32, i32)> = self
                        .active_world_chunks()
                        .iter()
                        .copied()
                        .filter(|&(cx, cz)| cx >= min_cx && cx < min_cx + 32 && cz >= min_cz && cz < min_cz + 32)
                        .collect();
                    if !region_chunks.is_empty() {
                        let all_selected = region_chunks.iter().all(|c| self.selected.contains(c));
                        for c in region_chunks {
                            if all_selected {
                                self.selected.remove(&c);
                            } else {
                                self.selected.insert(c);
                            }
                        }
                        self.confirm_open = false;
                    }
                }
                MapEvent::SetOffset(dx, dz) => {
                    self.set_offset(dx, dz);
                }
                MapEvent::VisibleRegions(regions) => {
                    self.visible_regions = regions;
                    return self.schedule_visible_tiles();
                }
            },
            Message::SourceTileLoaded(gen, key, res) => {
                self.pending_source_tiles.remove(&key);
                if gen != self.source_index_gen {
                    return self.schedule_visible_tiles();
                }
                if let Ok(Some((w, h, rgba))) = res {
                    let handle = iced::widget::image::Handle::from_rgba(w, h, rgba);
                    insert_tile_lru(
                        &mut self.source_tiles,
                        &mut self.source_tile_lru,
                        key,
                        handle,
                    );
                }
                return self.schedule_visible_tiles();
            }
            Message::TargetTileLoaded(gen, key, res) => {
                self.pending_target_tiles.remove(&key);
                if gen != self.target_index_gen {
                    return self.schedule_visible_tiles();
                }
                if let Ok(Some((w, h, rgba))) = res {
                    let handle = iced::widget::image::Handle::from_rgba(w, h, rgba);
                    insert_tile_lru(
                        &mut self.target_tiles,
                        &mut self.target_tile_lru,
                        key,
                        handle,
                    );
                }
                return self.schedule_visible_tiles();
            }
            Message::InvertSelection => {
                let all: HashSet<(i32, i32)> = self.active_world_chunks().clone();
                self.selected = all.difference(&self.selected).copied().collect();
                self.confirm_open = false;
            }
            Message::ClearSelection => {
                self.selected.clear();
                self.confirm_open = false;
            }
            Message::ToggleTerrain(v) => {
                self.show_terrain = v;
                if v {
                    return self.schedule_visible_tiles();
                }
            }
            Message::ToggleTargetOverlay(v) => {
                self.show_target_overlay = v;
                if v {
                    return self.schedule_visible_tiles();
                }
            }
            Message::ToggleGrid(v) => {
                self.show_grid = v;
            }
            Message::CenterOnSpawn => {
                let spawn = if self.mode == Mode::Merge {
                    self.source_world.as_ref().and_then(|w| w.spawn)
                } else {
                    self.target_world.as_ref().and_then(|w| w.spawn)
                };
                if let Some((bx, bz)) = spawn {
                    self.center_cx = bx.div_euclid(16) as f32 + 0.5;
                    self.center_cz = bz.div_euclid(16) as f32 + 0.5;
                }
            }
            Message::FitAll => {
                self.fit_camera();
            }
            Message::JumpXInput(v) => self.jump_x = v,
            Message::JumpZInput(v) => self.jump_z = v,
            Message::JumpToCoords => {
                if let (Ok(bx), Ok(bz)) = (self.jump_x.trim().parse::<i32>(), self.jump_z.trim().parse::<i32>()) {
                    self.center_cx = bx.div_euclid(16) as f32 + 0.5;
                    self.center_cz = bz.div_euclid(16) as f32 + 0.5;
                    self.chunk_px = self.chunk_px.max(12.0);
                } else {
                    self.notice = "跳转坐标必须是整数（方块 X / Z）。".into();
                }
            }
            Message::ToggleCoordRange => self.coord_range_open = !self.coord_range_open,
            Message::CoordRangeChunkMode(v) => self.coord_range_chunks = v,
            Message::RangeX1(v) => self.range_x1 = v,
            Message::RangeZ1(v) => self.range_z1 = v,
            Message::RangeX2(v) => self.range_x2 = v,
            Message::RangeZ2(v) => self.range_z2 = v,
            Message::ApplyCoordRange => {
                if let (Ok(x1), Ok(z1), Ok(x2), Ok(z2)) = (
                    self.range_x1.trim().parse::<i32>(),
                    self.range_z1.trim().parse::<i32>(),
                    self.range_x2.trim().parse::<i32>(),
                    self.range_z2.trim().parse::<i32>(),
                ) {
                    let (cx1, cz1, cx2, cz2) = if self.coord_range_chunks {
                        (x1.min(x2), z1.min(z2), x1.max(x2), z1.max(z2))
                    } else {
                        (
                            x1.min(x2).div_euclid(16),
                            z1.min(z2).div_euclid(16),
                            x1.max(x2).div_euclid(16),
                            z1.max(z2).div_euclid(16),
                        )
                    };
                    let available = match self.mode {
                        Mode::Merge => &self.source_index.chunks,
                        Mode::Delete => &self.target_index.chunks,
                    };
                    let mut added = 0usize;
                    for &(cx, cz) in available {
                        if cx >= cx1 && cx <= cx2 && cz >= cz1 && cz <= cz2 && self.selected.insert((cx, cz)) {
                            added += 1;
                        }
                    }
                    self.notice = format!("已按范围添加 {added} 个已有区块（当前共 {} 个）。", self.selected.len());
                    self.confirm_open = false;
                } else {
                    self.notice = "请输入有效的整数范围坐标。".into();
                }
            }
            Message::OffsetDxInput(v) => {
                self.offset_dx_input = v.clone();
                if let Ok(dx) = v.trim().parse::<i32>() {
                    self.offset.0 = dx;
                    self.confirm_open = false;
                }
            }
            Message::OffsetDzInput(v) => {
                self.offset_dz_input = v.clone();
                if let Ok(dz) = v.trim().parse::<i32>() {
                    self.offset.1 = dz;
                    self.confirm_open = false;
                }
            }
            Message::NudgeOffset(ddx, ddz) => {
                self.set_offset(self.offset.0 + ddx, self.offset.1 + ddz);
            }
            Message::ResetOffset => {
                self.set_offset(0, 0);
            }
            Message::ToggleIncludeEntities(v) => self.include_entities = v,
            Message::ToggleIncludePoi(v) => self.include_poi = v,
            Message::ToggleClearEdgeLight(v) => self.clear_edge_light = v,
            Message::SetConflictPolicy(c) => self.conflict = c,
            Message::ToggleOverrideSeed(v) => {
                self.override_seed = v;
                self.confirm_open = false;
            }
            Message::SeedInput(v) => {
                self.seed_input = v;
                self.confirm_open = false;
            }
            Message::SetOutputNewCopy(v) => {
                self.output_new_copy = v;
                self.confirm_open = false;
            }
            Message::CopyNameInput(v) => {
                self.copy_name_input = v;
                self.confirm_open = false;
            }
            Message::RequestConfirm => {
                if let Err(err) = self.validate_ready() {
                    self.notice = err;
                } else {
                    self.confirm_open = true;
                }
            }
            Message::CancelConfirm => {
                self.confirm_open = false;
            }
            Message::ExecuteConfirmed => {
                if self.busy {
                    return Task::none();
                }
                if let Err(err) = self.validate_ready() {
                    self.notice = err;
                    self.confirm_open = false;
                    return Task::none();
                }
                self.busy = true;
                self.confirm_open = false;
                self.exec_gen += 1;
                let gen = self.exec_gen;
                let output = if self.output_new_copy {
                    OutputMode::NewWorldCopy {
                        new_folder_name: self.copy_name_input.trim().to_owned(),
                    }
                } else {
                    OutputMode::InPlaceWithBackup
                };
                let chunks: Vec<(i32, i32)> = self.selected.iter().copied().collect();
                let dim = self.dimension.rel_path.clone();

                match self.mode {
                    Mode::Merge => {
                        let req = MergeRequest {
                            source_world: self.source_world.as_ref().unwrap().path.clone(),
                            target_world: self.target_world.as_ref().unwrap().path.clone(),
                            dimension_rel: dim,
                            chunks,
                            offset: self.offset,
                            include_entities: self.include_entities,
                            include_poi: self.include_poi,
                            clear_edge_light: self.clear_edge_light,
                            conflict: self.conflict,
                            output,
                        };
                        self.notice = "正在合并区块并写入区域文件…".into();
                        return Task::perform(
                            tokio::task::spawn_blocking(move || execute_merge(req)),
                            move |res| {
                                Message::Executed(
                                    gen,
                                    res.unwrap_or_else(|e| Err(format!("合并线程异常：{e}"))),
                                )
                            },
                        );
                    }
                    Mode::Delete => {
                        let seed = if self.override_seed && !self.seed_input.trim().is_empty() {
                            Some(parse_minecraft_seed(&self.seed_input))
                        } else {
                            None
                        };
                        let req = DeleteRequest {
                            target_world: self.target_world.as_ref().unwrap().path.clone(),
                            dimension_rel: dim,
                            chunks,
                            include_entities: self.include_entities,
                            include_poi: self.include_poi,
                            override_seed: seed,
                            output,
                        };
                        self.notice = "正在清空所选区块并更新存档…".into();
                        return Task::perform(
                            tokio::task::spawn_blocking(move || execute_delete(req)),
                            move |res| {
                                Message::Executed(
                                    gen,
                                    res.unwrap_or_else(|e| Err(format!("删除线程异常：{e}"))),
                                )
                            },
                        );
                    }
                }
            }
            Message::Executed(gen, res) => {
                if gen != self.exec_gen {
                    return Task::none();
                }
                self.busy = false;
                match res {
                    Ok(report) => {
                        self.notice = report.summary.clone();
                        self.keep_notice_once = true;
                        self.last_report = Some(report);
                        if let Some(proj) = self.target_project.clone() {
                            self.target_list_gen += 1;
                            let list_gen = self.target_list_gen;
                            let gd = proj.game_dir;
                            return Task::perform(
                                tokio::task::spawn_blocking(move || list_instance_worlds(&gd)),
                                move |r| Message::TargetWorldsLoaded(list_gen, r.unwrap_or_default()),
                            );
                        }
                        if let Some(target) = self.target_world.clone() {
                            return self.load_target_world(target);
                        }
                    }
                    Err(e) => {
                        self.notice = format!("操作失败：{e}");
                    }
                }
            }
            Message::RestoreLastBackup => {
                if self.busy {
                    return Task::none();
                }
                let Some(backup_dir) = self.last_report.as_ref().and_then(|r| r.backup_dir.clone()) else {
                    return Task::none();
                };
                self.busy = true;
                self.notice = "正在从增量备份恢复存档…".into();
                return Task::perform(
                    tokio::task::spawn_blocking(move || restore_backup(&backup_dir)),
                    move |res| {
                        Message::BackupRestored(
                            res.unwrap_or_else(|e| Err(format!("恢复线程异常：{e}"))),
                        )
                    },
                );
            }
            Message::BackupRestored(res) => {
                self.busy = false;
                match res {
                    Ok(msg) => {
                        self.notice = msg;
                        self.keep_notice_once = true;
                        if let Some(report) = &mut self.last_report {
                            report.backup_dir = None;
                        }
                        if let Some(target) = self.target_world.clone() {
                            return self.load_target_world(target);
                        }
                    }
                    Err(e) => self.notice = format!("恢复备份失败：{e}"),
                }
            }
            Message::OpenOutputDir => {
                if let Some(report) = &self.last_report {
                    if let Err(e) = crate::general::open_directory(&report.output_world) {
                        self.notice = format!("打开目录失败：{e}");
                    }
                }
            }
        }
        Task::none()
    }

    fn set_offset(&mut self, dx: i32, dz: i32) {
        self.offset = (dx, dz);
        self.offset_dx_input = dx.to_string();
        self.offset_dz_input = dz.to_string();
        self.confirm_open = false;
    }

    fn active_world_chunks(&self) -> &HashSet<(i32, i32)> {
        match self.mode {
            Mode::Merge => &self.source_index.chunks,
            Mode::Delete => &self.target_index.chunks,
        }
    }

    fn validate_ready(&self) -> Result<(), String> {
        if self.selected.is_empty() {
            return Err("请先在地图画布中选择至少一个区块。".into());
        }
        match self.mode {
            Mode::Merge => {
                let src = self.source_world.as_ref().ok_or("请先选择源地图存档。")?;
                let dst = self.target_world.as_ref().ok_or("请先选择目标地图存档。")?;
                if is_world_locked(&src.path) || is_world_locked(&dst.path) {
                    return Err("源存档或目标存档正被游戏占用（session.lock），请先关闭游戏。".into());
                }
                if !self.output_new_copy && src.path == dst.path && self.offset == (0, 0) {
                    return Err("同一存档原位合并且偏移为 (0, 0) 不会产生变化；请拖动区块到新坐标或选择其他目标存档。".into());
                }
            }
            Mode::Delete => {
                let dst = self.target_world.as_ref().ok_or("请先选择目标地图存档。")?;
                if is_world_locked(&dst.path) {
                    return Err("目标存档正被游戏占用（session.lock），请先关闭游戏。".into());
                }
            }
        }
        if self.output_new_copy && self.copy_name_input.trim().is_empty() {
            return Err("请输入新存档副本名称。".into());
        }
        Ok(())
    }

    fn selection_stats(&self) -> (usize, usize, usize, usize) {
        let total = self.selected.len();
        let mut regions = HashSet::new();
        let mut overwrite = 0usize;
        let mut fill_empty = 0usize;
        for &(cx, cz) in &self.selected {
            let (tx, tz) = if self.mode == Mode::Merge {
                (cx + self.offset.0, cz + self.offset.1)
            } else {
                (cx, cz)
            };
            regions.insert(mc_core::world::anvil::chunk_to_region(tx, tz));
            if self.target_index.chunks.contains(&(tx, tz)) {
                overwrite += 1;
            } else {
                fill_empty += 1;
            }
        }
        (total, regions.len(), overwrite, fill_empty)
    }
}

fn insert_tile_lru(
    map: &mut HashMap<(i32, i32), iced::widget::image::Handle>,
    lru: &mut VecDeque<(i32, i32)>,
    key: (i32, i32),
    handle: iced::widget::image::Handle,
) {
    if !map.contains_key(&key) {
        lru.push_back(key);
        while lru.len() > MAX_CACHED_TILES {
            if let Some(old) = lru.pop_front() {
                map.remove(&old);
            }
        }
    }
    map.insert(key, handle);
}

pub fn view<'a>(state: &'a State, viewport_width: f32, _cards: f32) -> Element<'a, Message> {
    let narrow = viewport_width < 1200.0;

    // 1. Header bar: tool tabs + Merge / Delete mode toggle
    let header = container(
        row![
            button(
                row![icon(Icon::Cube, GREEN, 15.), label("区块合并与删除", 13.)]
                    .spacing(8)
                    .align_y(Alignment::Center),
            )
            .padding([8, 14])
            .style(theme::selected)
            .on_press(Message::SelectTab(ToolTab::Chunks)),
            Space::new().width(Fill),
            row![
                mode_button("区块合并", Mode::Merge, state.mode),
                mode_button("区块删除 / 重置", Mode::Delete, state.mode),
            ]
            .spacing(6),
        ]
        .align_y(Alignment::Center),
    )
    .padding([10, 16])
    .style(theme::panel);

    // 2. Source -> Dimension -> Target project/world selectors
    let target_picker = world_selector_block(
        "目标地图",
        &state.projects,
        state.target_project.as_ref(),
        &state.target_worlds,
        state.target_world.as_ref(),
        state.target_index.chunks.len(),
        Message::SelectTargetProject,
        Message::SelectTargetWorld,
        Message::PickExternalTargetWorld,
    );

    let dim_picker = column![
        label("操作维度", 11.).color(MUTED),
        pick_list(
            state.dimensions.as_slice(),
            Some(state.dimension.clone()),
            Message::SelectDimension,
        )
        .width(175)
        .text_size(12)
        .padding([6, 10]),
        version_badge(state),
    ]
    .spacing(5)
    .align_x(Alignment::Center);

    let selectors: Element<'_, Message> = if state.mode == Mode::Merge {
        let source_picker = world_selector_block(
            "源地图",
            &state.projects,
            state.source_project.as_ref(),
            &state.source_worlds,
            state.source_world.as_ref(),
            state.source_index.chunks.len(),
            Message::SelectSourceProject,
            Message::SelectSourceWorld,
            Message::PickExternalSourceWorld,
        );
        if narrow {
            column![
                row![source_picker, dim_picker].spacing(12).align_y(Alignment::Center),
                target_picker,
            ]
            .spacing(10)
            .into()
        } else {
            row![source_picker, dim_picker, target_picker]
                .spacing(16)
                .align_y(Alignment::Center)
                .into()
        }
    } else {
        row![target_picker, dim_picker]
            .spacing(16)
            .align_y(Alignment::Center)
            .into()
    };

    let selector_card = container(selectors).padding([12, 16]).style(theme::panel);

    // 3. Left interactive map canvas + toolbar + status bar
    let mut map_tools = row![
        tool_btn("框选", Tool::SelectBox, state.map_tool),
        tool_btn("涂选", Tool::Brush, state.map_tool),
        tool_btn("整片区域", Tool::Region, state.map_tool),
    ]
    .spacing(4);
    if state.mode == Mode::Merge {
        map_tools = map_tools.push(tool_btn("拖动放置", Tool::MoveSelection, state.map_tool));
    }
    map_tools = map_tools
        .push(tool_btn("抓手", Tool::Pan, state.map_tool))
        .push(Space::new().width(10))
        .push(
            button(label("反选", 11.))
                .padding([5, 10])
                .style(theme::quiet)
                .on_press(Message::InvertSelection),
        )
        .push(
            button(label("清空", 11.))
                .padding([5, 10])
                .style(theme::quiet)
                .on_press(Message::ClearSelection),
        )
        .push(Space::new().width(Fill))
        .push(
            checkbox(state.show_terrain)
                .label("地形图")
                .size(14)
                .text_size(11)
                .on_toggle(Message::ToggleTerrain),
        )
        .push(if state.mode == Mode::Merge {
            Element::from(
                checkbox(state.show_target_overlay)
                    .label("叠加目标")
                    .size(14)
                    .text_size(11)
                    .on_toggle(Message::ToggleTargetOverlay),
            )
        } else {
            Space::new().into()
        })
        .push(
            checkbox(state.show_grid)
                .label("网格")
                .size(14)
                .text_size(11)
                .on_toggle(Message::ToggleGrid),
        )
        .push(
            button(label("出生点", 11.))
                .padding([5, 9])
                .style(theme::quiet)
                .on_press(Message::CenterOnSpawn),
        )
        .push(
            button(label("适应", 11.))
                .padding([5, 9])
                .style(theme::quiet)
                .on_press(Message::FitAll),
        )
        .align_y(Alignment::Center);

    let canvas = ChunkMap {
        mode: state.mode,
        tool: state.map_tool,
        center_cx: state.center_cx,
        center_cz: state.center_cz,
        chunk_px: state.chunk_px,
        source_chunks: &state.source_index.chunks,
        source_tiles: &state.source_tiles,
        source_spawn: state.source_world.as_ref().and_then(|w| w.spawn),
        source_player: state.source_world.as_ref().and_then(|w| w.player_pos),
        target_chunks: &state.target_index.chunks,
        target_tiles: &state.target_tiles,
        target_spawn: state.target_world.as_ref().and_then(|w| w.spawn),
        target_player: state.target_world.as_ref().and_then(|w| w.player_pos),
        selected: &state.selected,
        offset: state.offset,
        show_terrain: state.show_terrain,
        show_target_overlay: state.show_target_overlay,
        show_grid: state.show_grid,
        on_event: Box::new(Message::Map),
    }
    .into_element();

    let hover_text = if let Some((cx, cz)) = state.hovered {
        let (rx, rz) = mc_core::world::anvil::chunk_to_region(cx, cz);
        format!(
            "方块 ({}, {}) · 区块 ({cx}, {cz}) · r.{rx}.{rz}.mca",
            cx * 16,
            cz * 16
        )
    } else {
        "左键操作 · Alt+左键取消 · 右键/空格拖拽平移 · 滚轮缩放 · Shift+左键直接拖动选区".into()
    };

    let map_footer = row![
        label(hover_text, 11.).color(MUTED).width(Fill),
        label("X", 11.).color(MUTED),
        text_input("0", &state.jump_x)
            .on_input(Message::JumpXInput)
            .on_submit(Message::JumpToCoords)
            .padding([4, 6])
            .size(11)
            .width(54)
            .style(theme::input),
        label("Z", 11.).color(MUTED),
        text_input("0", &state.jump_z)
            .on_input(Message::JumpZInput)
            .on_submit(Message::JumpToCoords)
            .padding([4, 6])
            .size(11)
            .width(54)
            .style(theme::input),
        button(label("定位", 11.))
            .padding([4, 8])
            .style(theme::quiet)
            .on_press(Message::JumpToCoords),
        label(format!("{:.0}%", (state.chunk_px / 8.0) * 100.0), 11.).color(MUTED),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let map_panel = container(
        column![
            container(map_tools).padding([8, 10]),
            container(canvas)
                .width(Fill)
                .height(Fill)
                .style(|_| container::Style {
                    border: Border {
                        color: theme::LINE,
                        width: 1.,
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            container(map_footer).padding([7, 10]),
        ]
        .height(Fill),
    )
    .width(Fill)
    .height(Fill)
    .style(theme::panel);

    // 4. Right inspector panel
    let inspector_w = if narrow { 296. } else { 336. };
    let inspector = container(
        scrollable(inspector_content(state))
            .direction(theme::scroll_direction())
            .height(Fill),
    )
    .width(inspector_w)
    .height(Fill)
    .padding(12)
    .style(theme::panel);

    column![
        header,
        selector_card,
        row![map_panel, inspector].spacing(12).height(Fill),
    ]
    .spacing(12)
    .padding(16)
    .width(Fill)
    .height(Fill)
    .into()
}

#[allow(clippy::too_many_arguments)]
fn world_selector_block<'a>(
    title: &'a str,
    projects: &'a [ProjectChoice],
    selected_project: Option<&'a ProjectChoice>,
    worlds: &'a [WorldSummary],
    selected_world: Option<&'a WorldSummary>,
    chunk_count: usize,
    on_project: fn(ProjectChoice) -> Message,
    on_world: fn(WorldSummary) -> Message,
    on_external: Message,
) -> Element<'a, Message> {
    let info = selected_world
        .map(|w| {
            let seed_txt = w
                .seed
                .map(|s| format!("种子 {s}"))
                .unwrap_or_else(|| "未知种子".into());
            format!("{} · {chunk_count} 区块 · {seed_txt}", w.version_name)
        })
        .unwrap_or_else(|| "当前项目下暂无存档，可点击右侧文件夹选择任意本地存档".into());

    column![
        row![
            bold(title, 12.),
            Space::new().width(Fill),
            label(info, 10.).color(MUTED),
        ]
        .align_y(Alignment::Center),
        row![
            pick_list(projects, selected_project.cloned(), on_project)
                .placeholder("选择项目实例")
                .width(Fill)
                .text_size(12)
                .padding([6, 10]),
            pick_list(worlds, selected_world.cloned(), on_world)
                .placeholder("选择地图存档")
                .width(Fill)
                .text_size(12)
                .padding([6, 10]),
            tooltip(
                button(icon(Icon::Folder, WHITE, 15.))
                    .padding([7, 9])
                    .style(theme::quiet)
                    .on_press(on_external),
                "选择外部存档目录",
                tooltip::Position::Bottom,
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ]
    .spacing(6)
    .width(Fill)
    .into()
}

fn version_badge(state: &State) -> Element<'_, Message> {
    if state.mode == Mode::Delete {
        return label("清空区块并可选重设种子", 10.).color(MUTED).into();
    }
    let src_dv = state.source_world.as_ref().and_then(|w| w.data_version);
    let dst_dv = state.target_world.as_ref().and_then(|w| w.data_version);
    let (txt, color) = match check_version_compatibility(src_dv, dst_dv) {
        VersionCompatibility::Compatible => ("● 版本一致", GREEN),
        VersionCompatibility::UpgradeNotice(_) => {
            ("● 源版本较旧（自动升级）", Color::from_rgb(0.98, 0.78, 0.25))
        }
        VersionCompatibility::DowngradeWarning(_) => {
            ("▲ 源版本高于目标（高风险）", Color::from_rgb(0.95, 0.35, 0.38))
        }
        VersionCompatibility::Unknown => ("○ 版本未知", MUTED),
    };
    label(txt, 10.).color(color).into()
}

fn mode_button<'a>(title: &'a str, target: Mode, current: Mode) -> Element<'a, Message> {
    button(label(title, 12.))
        .padding([7, 14])
        .style(if target == current {
            theme::selected
        } else {
            theme::quiet
        })
        .on_press(Message::SetMode(target))
        .into()
}

fn tool_btn<'a>(title: &'a str, target: Tool, current: Tool) -> Element<'a, Message> {
    button(label(title, 11.))
        .padding([5, 10])
        .style(if target == current {
            theme::selected
        } else {
            theme::quiet
        })
        .on_press(Message::SetMapTool(target))
        .into()
}

fn inspector_content<'a>(state: &'a State) -> Element<'a, Message> {
    let (total, regions, overwrite, fill_empty) = state.selection_stats();

    let mut summary_col = column![
        bold("选区摘要", 13.),
        row![
            stat_pill("已选区块", format!("{total}")),
            stat_pill("目标区域", format!("{regions}")),
        ]
        .spacing(8),
    ]
    .spacing(8);

    if state.mode == Mode::Merge {
        summary_col = summary_col.push(
            row![
                stat_pill("覆盖目标", format!("{overwrite}")),
                stat_pill("填充空缺", format!("{fill_empty}")),
            ]
            .spacing(8),
        );
    }

    summary_col = summary_col.push(
        button(label(
            if state.coord_range_open {
                "收起 F3 坐标范围选区 ▴"
            } else {
                "按 F3 坐标范围添加选区 ▾"
            },
            11.,
        ))
        .padding([6, 10])
        .width(Fill)
        .style(theme::quiet)
        .on_press(Message::ToggleCoordRange),
    );

    if state.coord_range_open {
        summary_col = summary_col.push(
            container(
                column![
                    checkbox(state.coord_range_chunks)
                        .label("输入为区块坐标（不勾选则为方块坐标）")
                        .size(14)
                        .text_size(11)
                        .on_toggle(Message::CoordRangeChunkMode),
                    row![
                        text_input("X1", &state.range_x1)
                            .on_input(Message::RangeX1)
                            .padding([5, 7])
                            .size(11)
                            .style(theme::input),
                        text_input("Z1", &state.range_z1)
                            .on_input(Message::RangeZ1)
                            .padding([5, 7])
                            .size(11)
                            .style(theme::input),
                    ]
                    .spacing(6),
                    row![
                        text_input("X2", &state.range_x2)
                            .on_input(Message::RangeX2)
                            .padding([5, 7])
                            .size(11)
                            .style(theme::input),
                        text_input("Z2", &state.range_z2)
                            .on_input(Message::RangeZ2)
                            .padding([5, 7])
                            .size(11)
                            .style(theme::input),
                    ]
                    .spacing(6),
                    button(label("将范围加入选区", 11.))
                        .padding([6, 10])
                        .width(Fill)
                        .style(theme::action)
                        .on_press(Message::ApplyCoordRange),
                ]
                .spacing(6),
            )
            .padding(8)
            .style(theme::surface),
        );
    }

    let mut col = column![container(summary_col).padding(10).style(theme::surface)].spacing(10);

    // Offset / translation card (Merge mode)
    if state.mode == Mode::Merge {
        col = col.push(
            container(
                column![
                    row![
                        bold("目标放置偏移", 13.),
                        Space::new().width(Fill),
                        button(label("重置 (0,0)", 10.))
                            .padding([3, 8])
                            .style(theme::quiet)
                            .on_press(Message::ResetOffset),
                    ]
                    .align_y(Alignment::Center),
                    label(
                        format!(
                            "方块偏移：ΔX {} ，ΔZ {}",
                            state.offset.0 * 16,
                            state.offset.1 * 16
                        ),
                        11.,
                    )
                    .color(MUTED),
                    row![
                        label("Δ区块X", 11.).color(MUTED),
                        text_input("0", &state.offset_dx_input)
                            .on_input(Message::OffsetDxInput)
                            .padding([5, 7])
                            .size(11)
                            .width(56)
                            .style(theme::input),
                        label("Δ区块Z", 11.).color(MUTED),
                        text_input("0", &state.offset_dz_input)
                            .on_input(Message::OffsetDzInput)
                            .padding([5, 7])
                            .size(11)
                            .width(56)
                            .style(theme::input),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    row![
                        nudge_btn("←", -1, 0),
                        nudge_btn("→", 1, 0),
                        nudge_btn("↑", 0, -1),
                        nudge_btn("↓", 0, 1),
                    ]
                    .spacing(6),
                    label("提示：可在地图上切换「拖动放置」或按住 Shift 拖动选区。", 10.).color(MUTED),
                ]
                .spacing(7),
            )
            .padding(10)
            .style(theme::surface),
        );
    }

    // Options card
    let mut opts = column![bold(
        if state.mode == Mode::Merge {
            "合并选项"
        } else {
            "删除与种子重生成"
        },
        13.,
    )]
    .spacing(7);

    opts = opts
        .push(
            checkbox(state.include_entities)
                .label(if state.mode == Mode::Merge {
                    "同步实体 (entities, 1.17+)"
                } else {
                    "同时删除实体数据 (entities)"
                })
                .size(14)
                .text_size(12)
                .on_toggle(Message::ToggleIncludeEntities),
        )
        .push(
            checkbox(state.include_poi)
                .label(if state.mode == Mode::Merge {
                    "同步 POI 兴趣点 (传送门/村民)"
                } else {
                    "同时删除 POI 兴趣点"
                })
                .size(14)
                .text_size(12)
                .on_toggle(Message::ToggleIncludePoi),
        );

    if state.mode == Mode::Merge {
        opts = opts
            .push(
                checkbox(state.clear_edge_light)
                    .label("重算选区边界光照（防黑影）")
                    .size(14)
                    .text_size(12)
                    .on_toggle(Message::ToggleClearEdgeLight),
            )
            .push(
                row![
                    button(label("覆盖已有区块", 11.))
                        .padding([6, 8])
                        .width(Fill)
                        .style(if state.conflict == ConflictPolicy::Overwrite {
                            theme::selected
                        } else {
                            theme::quiet
                        })
                        .on_press(Message::SetConflictPolicy(ConflictPolicy::Overwrite)),
                    button(label("仅填充空缺", 11.))
                        .padding([6, 8])
                        .width(Fill)
                        .style(if state.conflict == ConflictPolicy::FillEmptyOnly {
                            theme::selected
                        } else {
                            theme::quiet
                        })
                        .on_press(Message::SetConflictPolicy(ConflictPolicy::FillEmptyOnly)),
                ]
                .spacing(6),
            );
    } else {
        opts = opts.push(
            checkbox(state.override_seed)
                .label("清空后使用自定义种子覆盖")
                .size(14)
                .text_size(12)
                .on_toggle(Message::ToggleOverrideSeed),
        );
        if state.override_seed {
            let parsed_note = if state.seed_input.trim().is_empty() {
                "留空将保持目标存档原种子不变。".to_owned()
            } else {
                format!(
                    "将写入数字种子：{}",
                    parse_minecraft_seed(&state.seed_input)
                )
            };
            opts = opts
                .push(
                    text_input("输入数字或字符串种子…", &state.seed_input)
                        .on_input(Message::SeedInput)
                        .padding([6, 8])
                        .size(12)
                        .style(theme::input),
                )
                .push(label(parsed_note, 10.).color(GREEN));
        }
    }
    col = col.push(container(opts).padding(10).style(theme::surface));

    // Output strategy card
    let mut output_col = column![
        bold("输出与安全策略", 13.),
        row![
            button(label("生成新存档副本", 11.))
                .padding([6, 8])
                .width(Fill)
                .style(if state.output_new_copy {
                    theme::selected
                } else {
                    theme::quiet
                })
                .on_press(Message::SetOutputNewCopy(true)),
            button(label("直接写入(含备份)", 11.))
                .padding([6, 8])
                .width(Fill)
                .style(if !state.output_new_copy {
                    theme::selected
                } else {
                    theme::quiet
                })
                .on_press(Message::SetOutputNewCopy(false)),
        ]
        .spacing(6),
    ]
    .spacing(7);

    if state.output_new_copy {
        output_col = output_col.push(
            text_input("新存档文件夹名", &state.copy_name_input)
                .on_input(Message::CopyNameInput)
                .padding([6, 8])
                .size(12)
                .style(theme::input),
        );
    } else {
        output_col = output_col.push(
            label("将自动把受影响的 .mca/.mcc/level.dat 增量备份到目标存档 .memoria-chunk-backups/。", 10.)
                .color(MUTED),
        );
    }
    col = col.push(container(output_col).padding(10).style(theme::surface));

    // Confirm / Execute card
    let mut action_col = column![label(&state.notice, 11.).color(MUTED)].spacing(8);

    if state.confirm_open {
        let mode_title = if state.mode == Mode::Merge {
            format!(
                "即将合并 {total} 个区块（偏移 {}, {}）到 {}。",
                state.offset.0,
                state.offset.1,
                state
                    .target_world
                    .as_ref()
                    .map(|w| w.folder_name.as_str())
                    .unwrap_or("-")
            )
        } else {
            format!(
                "即将清空 {total} 个区块（{}）。",
                if state.override_seed && !state.seed_input.trim().is_empty() {
                    "并更新存档种子"
                } else {
                    "保持原种子"
                }
            )
        };
        action_col = action_col.push(
            container(
                column![
                    bold("请确认执行", 12.),
                    label(mode_title, 11.).color(WHITE),
                    row![
                        button(label("确认执行", 12.))
                            .padding([8, 12])
                            .width(Fill)
                            .style(theme::action)
                            .on_press_maybe((!state.busy).then_some(Message::ExecuteConfirmed)),
                        button(label("取消", 12.))
                            .padding([8, 12])
                            .style(theme::quiet)
                            .on_press(Message::CancelConfirm),
                    ]
                    .spacing(6),
                ]
                .spacing(6),
            )
            .padding(10)
            .style(theme::panel),
        );
    } else {
        let btn_title = if state.busy {
            "正在处理中…"
        } else if state.mode == Mode::Merge {
            "预览并执行区块合并"
        } else {
            "预览并执行区块删除"
        };
        action_col = action_col.push(
            button(label(btn_title, 12.))
                .padding([10, 14])
                .width(Fill)
                .style(theme::action)
                .on_press_maybe((!state.busy && total > 0).then_some(Message::RequestConfirm)),
        );
    }

    if let Some(report) = &state.last_report {
        let mut res_row = row![
            button(label("打开输出目录", 11.))
                .padding([6, 10])
                .style(theme::quiet)
                .on_press(Message::OpenOutputDir),
        ]
        .spacing(6);
        if report.backup_dir.is_some() {
            res_row = res_row.push(
                button(label("撤销(恢复备份)", 11.))
                    .padding([6, 10])
                    .style(theme::quiet)
                    .on_press_maybe((!state.busy).then_some(Message::RestoreLastBackup)),
            );
        }
        action_col = action_col.push(res_row);
    }

    col = col.push(container(action_col).padding(10).style(theme::surface));
    col.into()
}

fn stat_pill<'a>(name: &'a str, value: String) -> Element<'a, Message> {
    container(
        row![
            label(name, 11.).color(MUTED),
            Space::new().width(Fill),
            bold(value, 12.),
        ]
        .align_y(Alignment::Center),
    )
    .padding([6, 8])
    .width(Fill)
    .style(theme::panel)
    .into()
}

fn nudge_btn<'a>(text: &'a str, dx: i32, dz: i32) -> Element<'a, Message> {
    button(label(text, 11.))
        .padding([4, 10])
        .width(Fill)
        .style(theme::quiet)
        .on_press(Message::NudgeOffset(dx, dz))
        .into()
}
