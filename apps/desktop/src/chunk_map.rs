//! Interactive 2D top-down chunk map widget with terrain tile rendering and drag-to-translate preview.

use crate::motion_renderer::{Element, Renderer};
use crate::theme::{FONT, GREEN, WHITE};
use iced::advanced::image::{self as adv_image, Renderer as _};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::text::{self, Renderer as _};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::keyboard;
use iced::mouse;
use iced::{
    alignment, border, Background, Border, Color, Event, Length, Point, Rectangle, Shadow, Size,
    Theme,
};
use mc_core::world::anvil::chunk_to_region;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Merge,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    SelectBox,
    Brush,
    Region,
    MoveSelection,
    Pan,
}

#[derive(Debug, Clone)]
pub enum MapEvent {
    Pan {
        center_cx: f32,
        center_cz: f32,
    },
    Zoom {
        center_cx: f32,
        center_cz: f32,
        chunk_px: f32,
    },
    Hover(Option<(i32, i32)>),
    ToggleChunk((i32, i32)),
    ApplyBox {
        min_cx: i32,
        min_cz: i32,
        max_cx: i32,
        max_cz: i32,
        remove: bool,
    },
    BrushStroke {
        chunks: Vec<(i32, i32)>,
        remove: bool,
    },
    ToggleRegion(i32, i32),
    SetOffset(i32, i32),
    VisibleRegions(Vec<(i32, i32)>),
}

pub struct ChunkMap<'a, Message> {
    pub mode: Mode,
    pub tool: Tool,
    pub center_cx: f32,
    pub center_cz: f32,
    pub chunk_px: f32,
    pub source_chunks: &'a HashSet<(i32, i32)>,
    pub source_tiles: &'a HashMap<(i32, i32), iced::widget::image::Handle>,
    pub source_spawn: Option<(i32, i32)>,
    pub source_player: Option<(f64, f64)>,
    pub target_chunks: &'a HashSet<(i32, i32)>,
    pub target_tiles: &'a HashMap<(i32, i32), iced::widget::image::Handle>,
    pub target_spawn: Option<(i32, i32)>,
    pub target_player: Option<(f64, f64)>,
    pub selected: &'a HashSet<(i32, i32)>,
    pub offset: (i32, i32),
    pub show_terrain: bool,
    pub show_target_overlay: bool,
    pub show_grid: bool,
    pub on_event: Box<dyn Fn(MapEvent) -> Message + 'a>,
}

impl<'a, Message: 'a> ChunkMap<'a, Message> {
    pub fn into_element(self) -> Element<'a, Message> {
        Element::new(self)
    }
}

#[derive(Default)]
struct MapState {
    dragging: Option<DragAction>,
    hovered: Option<(i32, i32)>,
    modifiers: keyboard::Modifiers,
    space_down: bool,
    last_region_bounds: Option<(i32, i32, i32, i32)>,
}

enum DragAction {
    Pan {
        start_cursor: Point,
        start_cx: f32,
        start_cz: f32,
        cur_cx: f32,
        cur_cz: f32,
    },
    Box {
        start: (i32, i32),
        end: (i32, i32),
        remove: bool,
        moved: bool,
    },
    Brush {
        remove: bool,
        visited: HashSet<(i32, i32)>,
    },
    MoveOffset {
        start: (i32, i32),
        base_offset: (i32, i32),
        cur_offset: (i32, i32),
    },
}

impl<'a, Message> ChunkMap<'a, Message> {
    fn effective_center(&self, state: &MapState) -> (f32, f32) {
        match &state.dragging {
            Some(DragAction::Pan { cur_cx, cur_cz, .. }) => (*cur_cx, *cur_cz),
            _ => (self.center_cx, self.center_cz),
        }
    }

    fn effective_offset(&self, state: &MapState) -> (i32, i32) {
        match &state.dragging {
            Some(DragAction::MoveOffset { cur_offset, .. }) => *cur_offset,
            _ => self.offset,
        }
    }

    fn screen_to_chunk(&self, bounds: Rectangle, pos: Point, center: (f32, f32)) -> (i32, i32) {
        let cx = center.0 + (pos.x - bounds.center_x()) / self.chunk_px;
        let cz = center.1 + (pos.y - bounds.center_y()) / self.chunk_px;
        (cx.floor() as i32, cz.floor() as i32)
    }

    fn chunk_rect(&self, bounds: Rectangle, cx: i32, cz: i32, center: (f32, f32)) -> Rectangle {
        let x = bounds.center_x() + (cx as f32 - center.0) * self.chunk_px;
        let y = bounds.center_y() + (cz as f32 - center.1) * self.chunk_px;
        Rectangle {
            x,
            y,
            width: self.chunk_px,
            height: self.chunk_px,
        }
    }

    fn visible_chunk_bounds(&self, bounds: Rectangle, center: (f32, f32)) -> (i32, i32, i32, i32) {
        let half_w = bounds.width * 0.5 / self.chunk_px;
        let half_h = bounds.height * 0.5 / self.chunk_px;
        let min_cx = (center.0 - half_w).floor() as i32 - 1;
        let max_cx = (center.0 + half_w).ceil() as i32 + 1;
        let min_cz = (center.1 - half_h).floor() as i32 - 1;
        let max_cz = (center.1 + half_h).ceil() as i32 + 1;
        (min_cx, min_cz, max_cx, max_cz)
    }

    fn emit_visible_regions_if_changed(
        &self,
        bounds: Rectangle,
        state: &mut MapState,
        shell: &mut iced::advanced::Shell<'_, Message>,
    ) {
        let (min_cx, min_cz, max_cx, max_cz) =
            self.visible_chunk_bounds(bounds, (self.center_cx, self.center_cz));
        let (min_rx, min_rz) = chunk_to_region(min_cx, min_cz);
        let (max_rx, max_rz) = chunk_to_region(max_cx, max_cz);
        let reg_bounds = (min_rx, min_rz, max_rx, max_rz);
        if state.last_region_bounds == Some(reg_bounds) {
            return;
        }
        state.last_region_bounds = Some(reg_bounds);
        if (max_rx - min_rx) <= 24 && (max_rz - min_rz) <= 24 {
            let mut regions = Vec::new();
            for rz in min_rz..=max_rz {
                for rx in min_rx..=max_rx {
                    regions.push((rx, rz));
                }
            }
            shell.publish((self.on_event)(MapEvent::VisibleRegions(regions)));
        }
    }
}

impl<'a, Message: 'a> Widget<Message, Theme, Renderer> for ChunkMap<'a, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<MapState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(MapState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<MapState>();
        self.emit_visible_regions_if_changed(bounds, state, shell);

        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(mods)) => {
                state.modifiers = *mods;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Space),
                ..
            }) => {
                state.space_down = true;
            }
            Event::Keyboard(keyboard::Event::KeyReleased {
                key: keyboard::Key::Named(keyboard::key::Named::Space),
                ..
            }) => {
                state.space_down = false;
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(pos) = cursor.position_in(bounds) else {
                    return;
                };
                let abs_pos = Point::new(bounds.x + pos.x, bounds.y + pos.y);
                let scroll_y = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / 40.0,
                };
                if scroll_y.abs() < f32::EPSILON {
                    return;
                }
                let factor = if scroll_y > 0.0 { 1.18 } else { 1.0 / 1.18 };
                let new_px = (self.chunk_px * factor).clamp(2.0, 48.0);
                let center = self.effective_center(state);
                let anchor_cx = center.0 + (abs_pos.x - bounds.center_x()) / self.chunk_px;
                let anchor_cz = center.1 + (abs_pos.y - bounds.center_y()) / self.chunk_px;
                let new_center_cx = anchor_cx - (abs_pos.x - bounds.center_x()) / new_px;
                let new_center_cz = anchor_cz - (abs_pos.y - bounds.center_y()) / new_px;
                shell.publish((self.on_event)(MapEvent::Zoom {
                    center_cx: new_center_cx,
                    center_cz: new_center_cz,
                    chunk_px: new_px,
                }));
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(btn)) => {
                let Some(pos) = cursor.position_in(bounds) else {
                    return;
                };
                let abs_pos = Point::new(bounds.x + pos.x, bounds.y + pos.y);
                let center = self.effective_center(state);
                let chunk = self.screen_to_chunk(bounds, abs_pos, center);

                let pan_button = matches!(btn, mouse::Button::Right | mouse::Button::Middle)
                    || (matches!(btn, mouse::Button::Left)
                        && (self.tool == Tool::Pan || state.space_down));

                if pan_button {
                    state.dragging = Some(DragAction::Pan {
                        start_cursor: abs_pos,
                        start_cx: center.0,
                        start_cz: center.1,
                        cur_cx: center.0,
                        cur_cz: center.1,
                    });
                    shell.capture_event();
                    return;
                }

                if *btn != mouse::Button::Left {
                    return;
                }

                let remove = state.modifiers.alt();
                let move_drag = self.mode == Mode::Merge
                    && (self.tool == Tool::MoveSelection || state.modifiers.shift())
                    && !self.selected.is_empty();

                if move_drag {
                    state.dragging = Some(DragAction::MoveOffset {
                        start: chunk,
                        base_offset: self.offset,
                        cur_offset: self.offset,
                    });
                    shell.capture_event();
                    return;
                }

                match self.tool {
                    Tool::SelectBox | Tool::MoveSelection => {
                        state.dragging = Some(DragAction::Box {
                            start: chunk,
                            end: chunk,
                            remove,
                            moved: false,
                        });
                    }
                    Tool::Brush => {
                        let mut visited = HashSet::new();
                        visited.insert(chunk);
                        state.dragging = Some(DragAction::Brush { remove, visited });
                        shell.publish((self.on_event)(MapEvent::BrushStroke {
                            chunks: vec![chunk],
                            remove,
                        }));
                    }
                    Tool::Region => {
                        let (rx, rz) = chunk_to_region(chunk.0, chunk.1);
                        shell.publish((self.on_event)(MapEvent::ToggleRegion(rx, rz)));
                    }
                    Tool::Pan => {}
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let abs_pos = cursor.position();
                let center = self.effective_center(state);
                if let Some(pos) = abs_pos.filter(|p| bounds.contains(*p)) {
                    let chunk = self.screen_to_chunk(bounds, pos, center);
                    if state.hovered != Some(chunk) {
                        state.hovered = Some(chunk);
                        shell.publish((self.on_event)(MapEvent::Hover(Some(chunk))));
                    }
                } else if state.hovered.is_some() {
                    state.hovered = None;
                    shell.publish((self.on_event)(MapEvent::Hover(None)));
                }

                let Some(pos) = abs_pos else {
                    return;
                };
                match &mut state.dragging {
                    Some(DragAction::Pan {
                        start_cursor,
                        start_cx,
                        start_cz,
                        cur_cx,
                        cur_cz,
                    }) => {
                        *cur_cx = *start_cx - (pos.x - start_cursor.x) / self.chunk_px;
                        *cur_cz = *start_cz - (pos.y - start_cursor.y) / self.chunk_px;
                        shell.request_redraw();
                        shell.capture_event();
                    }
                    Some(DragAction::Box {
                        start, end, moved, ..
                    }) => {
                        let chunk = self.screen_to_chunk(bounds, pos, center);
                        if chunk != *end {
                            *end = chunk;
                            *moved = *end != *start;
                            shell.request_redraw();
                        }
                        shell.capture_event();
                    }
                    Some(DragAction::Brush {
                        remove, visited, ..
                    }) => {
                        let chunk = self.screen_to_chunk(bounds, pos, center);
                        if visited.insert(chunk) {
                            shell.publish((self.on_event)(MapEvent::BrushStroke {
                                chunks: vec![chunk],
                                remove: *remove,
                            }));
                        }
                        shell.capture_event();
                    }
                    Some(DragAction::MoveOffset {
                        start,
                        base_offset,
                        cur_offset,
                    }) => {
                        let chunk = self.screen_to_chunk(bounds, pos, center);
                        let next = (
                            base_offset.0 + (chunk.0 - start.0),
                            base_offset.1 + (chunk.1 - start.1),
                        );
                        if next != *cur_offset {
                            *cur_offset = next;
                            shell.request_redraw();
                        }
                        shell.capture_event();
                    }
                    None => {}
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(_)) => {
                let Some(action) = state.dragging.take() else {
                    return;
                };
                match action {
                    DragAction::Pan { cur_cx, cur_cz, .. } => {
                        state.last_region_bounds = None;
                        shell.publish((self.on_event)(MapEvent::Pan {
                            center_cx: cur_cx,
                            center_cz: cur_cz,
                        }));
                    }
                    DragAction::Box {
                        start,
                        end,
                        remove,
                        moved,
                    } => {
                        if !moved && !remove {
                            shell.publish((self.on_event)(MapEvent::ToggleChunk(start)));
                        } else {
                            shell.publish((self.on_event)(MapEvent::ApplyBox {
                                min_cx: start.0.min(end.0),
                                min_cz: start.1.min(end.1),
                                max_cx: start.0.max(end.0),
                                max_cz: start.1.max(end.1),
                                remove,
                            }));
                        }
                    }
                    DragAction::Brush { .. } => {}
                    DragAction::MoveOffset { cur_offset, .. } => {
                        shell.publish((self.on_event)(MapEvent::SetOffset(
                            cur_offset.0,
                            cur_offset.1,
                        )));
                    }
                }
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        let state = tree.state.downcast_ref::<MapState>();
        match &state.dragging {
            Some(DragAction::Pan { .. }) => return mouse::Interaction::Grabbing,
            Some(DragAction::MoveOffset { .. }) => return mouse::Interaction::Grabbing,
            Some(_) => return mouse::Interaction::Crosshair,
            None => {}
        }
        if state.space_down || self.tool == Tool::Pan {
            mouse::Interaction::Grab
        } else if self.mode == Mode::Merge
            && (self.tool == Tool::MoveSelection || state.modifiers.shift())
            && !self.selected.is_empty()
        {
            mouse::Interaction::Move
        } else {
            mouse::Interaction::Crosshair
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<MapState>();
        let center = self.effective_center(state);
        let offset = self.effective_offset(state);
        let (min_cx, min_cz, max_cx, max_cz) = self.visible_chunk_bounds(bounds, center);
        let (min_rx, min_rz) = chunk_to_region(min_cx, min_cz);
        let (max_rx, max_rz) = chunk_to_region(max_cx, max_cz);

        // 1. Bottom-most layer: backdrop + target map terrain
        renderer.with_layer(clip, |renderer| {
            fill_rect(renderer, bounds, Color::from_rgb(0.045, 0.056, 0.050), 0.0, None);

            if self.mode == Mode::Merge {
                if self.show_target_overlay {
                    draw_layer(
                        renderer,
                        self,
                        bounds,
                        clip,
                        center,
                        (min_rx, min_rz, max_rx, max_rz),
                        (min_cx, min_cz, max_cx, max_cz),
                        self.target_chunks,
                        self.target_tiles,
                        Color::from_rgba(0.32, 0.56, 0.88, 0.24),
                        if self.show_terrain { 0.48 } else { 0.0 },
                    );
                }
            } else {
                draw_layer(
                    renderer,
                    self,
                    bounds,
                    clip,
                    center,
                    (min_rx, min_rz, max_rx, max_rz),
                    (min_cx, min_cz, max_cx, max_cz),
                    self.target_chunks,
                    self.target_tiles,
                    Color::from_rgba(0.24, 0.48, 0.36, 0.48),
                    if self.show_terrain { 0.96 } else { 0.0 },
                );
            }
        });

        // 2. Source terrain layer (Merge mode, rendered above target reference terrain)
        if self.mode == Mode::Merge {
            renderer.with_layer(clip, |renderer| {
                draw_layer(
                    renderer,
                    self,
                    bounds,
                    clip,
                    center,
                    (min_rx, min_rz, max_rx, max_rz),
                    (min_cx, min_cz, max_cx, max_cz),
                    self.source_chunks,
                    self.source_tiles,
                    Color::from_rgba(0.24, 0.48, 0.36, 0.48),
                    if self.show_terrain { 0.96 } else { 0.0 },
                );
            });
        }

        // 3. Grid lines (Region 32x32 + chunk grid when zoomed in) above terrain
        if self.show_grid {
            renderer.with_layer(clip, |renderer| {
                if self.chunk_px >= 10.0 && (max_cx - min_cx) <= 180 && (max_cz - min_cz) <= 140 {
                    let line_color = Color::from_rgba(1.0, 1.0, 1.0, 0.08);
                    for cx in min_cx..=max_cx {
                        let x = bounds.center_x() + (cx as f32 - center.0) * self.chunk_px;
                        fill_rect(
                            renderer,
                            Rectangle::new(Point::new(x, bounds.y), Size::new(1.0, bounds.height)),
                            line_color,
                            0.0,
                            None,
                        );
                    }
                    for cz in min_cz..=max_cz {
                        let y = bounds.center_y() + (cz as f32 - center.1) * self.chunk_px;
                        fill_rect(
                            renderer,
                            Rectangle::new(Point::new(bounds.x, y), Size::new(bounds.width, 1.0)),
                            line_color,
                            0.0,
                            None,
                        );
                    }
                }
                let reg_line = Color::from_rgba(0.70, 0.82, 0.76, 0.36);
                for rx in min_rx..=max_rx + 1 {
                    let x = bounds.center_x() + ((rx * 32) as f32 - center.0) * self.chunk_px;
                    fill_rect(
                        renderer,
                        Rectangle::new(Point::new(x, bounds.y), Size::new(1.5, bounds.height)),
                        reg_line,
                        0.0,
                        None,
                    );
                }
                for rz in min_rz..=max_rz + 1 {
                    let y = bounds.center_y() + ((rz * 32) as f32 - center.1) * self.chunk_px;
                    fill_rect(
                        renderer,
                        Rectangle::new(Point::new(bounds.x, y), Size::new(bounds.width, 1.5)),
                        reg_line,
                        0.0,
                        None,
                    );
                }
                if self.chunk_px * 32.0 >= 48.0 && (max_rx - min_rx) <= 12 && (max_rz - min_rz) <= 12
                {
                    for rz in min_rz..=max_rz {
                        for rx in min_rx..=max_rx {
                            let x = bounds.center_x()
                                + ((rx * 32) as f32 - center.0) * self.chunk_px
                                + 4.0;
                            let y = bounds.center_y()
                                + ((rz * 32) as f32 - center.1) * self.chunk_px
                                + 4.0;
                            if bounds.contains(Point::new(x, y)) {
                                let text = format!("r.{rx}.{rz}");
                                let pill_w = (text.len() as f32 * 6.5 + 10.0).max(38.0);
                                fill_rect(
                                    renderer,
                                    Rectangle::new(Point::new(x - 2.0, y - 1.0), Size::new(pill_w, 16.0)),
                                    Color::from_rgba(0.04, 0.06, 0.05, 0.72),
                                    3.0,
                                    None,
                                );
                                draw_label(
                                    renderer,
                                    text,
                                    Point::new(x + 3.0, y + 1.0),
                                    10.0,
                                    Color::from_rgba(0.88, 0.94, 0.90, 0.90),
                                    clip,
                                );
                            }
                        }
                    }
                }
            });
        }

        // 4. Floating translated source terrain preview (strictly above base terrain, below selection highlights)
        let translated = self.mode == Mode::Merge && offset != (0, 0) && !self.selected.is_empty();
        if translated && self.show_terrain {
            renderer.with_layer(clip, |renderer| {
                draw_translated_source_tiles(
                    renderer,
                    self,
                    bounds,
                    clip,
                    center,
                    offset,
                    (min_cx, min_cz, max_cx, max_cz),
                );
            });
        }

        // 5. Selection highlights, box marquee & hover outline (strictly above all terrain tiles)
        renderer.with_layer(clip, |renderer| {
            if self.mode == Mode::Merge {
                let mut sum_src_x = 0i64;
                let mut sum_src_z = 0i64;
                let mut count = 0i64;

                for &(cx, cz) in self.selected {
                    sum_src_x += cx as i64;
                    sum_src_z += cz as i64;
                    count += 1;

                    if cx >= min_cx && cx <= max_cx && cz >= min_cz && cz <= max_cz {
                        let rect = self.chunk_rect(bounds, cx, cz, center);
                        if translated {
                            fill_rect(
                                renderer,
                                rect,
                                Color::from_rgba(0.16, 0.92, 0.56, 0.18),
                                0.0,
                                Some((1.4, Color::from_rgba(0.28, 0.96, 0.66, 0.70))),
                            );
                        } else {
                            let conflict = self.target_chunks.contains(&(cx, cz));
                            let border_c = if conflict {
                                Color::from_rgb(1.0, 0.78, 0.22)
                            } else {
                                Color::from_rgb(0.25, 0.98, 0.65)
                            };
                            fill_rect(
                                renderer,
                                rect,
                                Color::from_rgba(0.16, 0.92, 0.56, 0.42),
                                0.0,
                                Some((2.0, border_c)),
                            );
                        }
                    }
                }

                if translated {
                    for &(cx, cz) in self.selected {
                        let tx = cx + offset.0;
                        let tz = cz + offset.1;
                        if tx >= min_cx && tx <= max_cx && tz >= min_cz && tz <= max_cz {
                            let rect = self.chunk_rect(bounds, tx, tz, center);
                            let conflict = self.target_chunks.contains(&(tx, tz));
                            let border_c = if conflict {
                                Color::from_rgb(1.0, 0.78, 0.22)
                            } else {
                                Color::from_rgb(0.32, 1.0, 0.70)
                            };
                            fill_rect(
                                renderer,
                                rect,
                                Color::from_rgba(0.16, 0.92, 0.56, 0.42),
                                0.0,
                                Some((2.2, border_c)),
                            );
                        }
                    }
                    if count > 0 {
                        let scx = sum_src_x as f32 / count as f32 + 0.5;
                        let scz = sum_src_z as f32 / count as f32 + 0.5;
                        let dcx = scx + offset.0 as f32;
                        let dcz = scz + offset.1 as f32;
                        let dst_pt = Point::new(
                            bounds.center_x() + (dcx - center.0) * self.chunk_px,
                            bounds.center_y() + (dcz - center.1) * self.chunk_px,
                        );
                        if bounds.contains(dst_pt) {
                            let tag = format!("Δ({}, {})", offset.0, offset.1);
                            fill_rect(
                                renderer,
                                Rectangle::new(
                                    Point::new(dst_pt.x + 8.0, dst_pt.y - 12.0),
                                    Size::new(92.0, 22.0),
                                ),
                                Color::from_rgba(0.04, 0.07, 0.05, 0.94),
                                5.0,
                                Some((1.5, GREEN)),
                            );
                            draw_label(
                                renderer,
                                tag,
                                Point::new(dst_pt.x + 15.0, dst_pt.y - 8.0),
                                11.0,
                                WHITE,
                                clip,
                            );
                        }
                    }
                }
            } else {
                // Delete mode: vivid crimson highlight above terrain
                for &(cx, cz) in self.selected {
                    if cx >= min_cx && cx <= max_cx && cz >= min_cz && cz <= max_cz {
                        let rect = self.chunk_rect(bounds, cx, cz, center);
                        fill_rect(
                            renderer,
                            rect,
                            Color::from_rgba(1.0, 0.22, 0.32, 0.50),
                            0.0,
                            Some((2.0, Color::from_rgb(1.0, 0.42, 0.48))),
                        );
                    }
                }
            }

            if let Some(DragAction::Box {
                start,
                end,
                remove,
                moved,
            }) = &state.dragging
            {
                if *moved {
                    let b_min_x = start.0.min(end.0);
                    let b_max_x = start.0.max(end.0);
                    let b_min_z = start.1.min(end.1);
                    let b_max_z = start.1.max(end.1);
                    let tl = self.chunk_rect(bounds, b_min_x, b_min_z, center);
                    let br = self.chunk_rect(bounds, b_max_x, b_max_z, center);
                    let rect = Rectangle::new(
                        Point::new(tl.x, tl.y),
                        Size::new(br.x + br.width - tl.x, br.y + br.height - tl.y),
                    );
                    let col = if *remove {
                        Color::from_rgb(1.0, 0.35, 0.38)
                    } else {
                        Color::from_rgb(0.28, 0.96, 0.65)
                    };
                    fill_rect(
                        renderer,
                        rect,
                        Color { a: 0.28, ..col },
                        2.0,
                        Some((2.0, col)),
                    );
                }
            }

            if let Some((hx, hz)) = state.hovered {
                let rect = self.chunk_rect(bounds, hx, hz, center);
                fill_rect(
                    renderer,
                    rect,
                    Color::from_rgba(1.0, 1.0, 1.0, 0.14),
                    0.0,
                    Some((2.0, Color::from_rgba(1.0, 1.0, 1.0, 0.95))),
                );
            }
        });

        // 6. Top-most layer: high-contrast spawn & player markers with staggered pill labels
        renderer.with_layer(clip, |renderer| {
            let mut placed_labels: Vec<Point> = Vec::new();
            let mut markers: Vec<(i32, i32, Color, &str)> = Vec::new();

            if self.mode == Mode::Merge {
                if let Some((sx, sz)) = self.source_spawn {
                    markers.push((
                        sx.div_euclid(16),
                        sz.div_euclid(16),
                        Color::from_rgb(1.0, 0.82, 0.18),
                        "源出生点",
                    ));
                }
            }
            if let Some((tx, tz)) = self.target_spawn {
                markers.push((
                    tx.div_euclid(16),
                    tz.div_euclid(16),
                    Color::from_rgb(0.28, 0.76, 1.0),
                    "目标出生点",
                ));
            }
            let player = if self.mode == Mode::Merge {
                self.source_player.or(self.target_player)
            } else {
                self.target_player
            };
            if let Some((px, pz)) = player {
                markers.push((
                    (px / 16.0).floor() as i32,
                    (pz / 16.0).floor() as i32,
                    Color::from_rgb(0.88, 0.48, 1.0),
                    "玩家位置",
                ));
            }

            for (cx, cz, color, text) in markers {
                let rect = self.chunk_rect(bounds, cx, cz, center);
                let mut label_y = rect.center_y() - 10.0;
                let anchor_x = rect.center_x();
                for prev in &placed_labels {
                    if (prev.x - anchor_x).abs() < 90.0 && (prev.y - label_y).abs() < 22.0 {
                        label_y = prev.y + 22.0;
                    }
                }
                placed_labels.push(Point::new(anchor_x, label_y));
                draw_marker(
                    renderer,
                    self,
                    bounds,
                    center,
                    cx,
                    cz,
                    color,
                    text,
                    label_y - (rect.center_y() - 10.0),
                    clip,
                );
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_layer<Message>(
    renderer: &mut Renderer,
    map: &ChunkMap<'_, Message>,
    bounds: Rectangle,
    clip: Rectangle,
    center: (f32, f32),
    reg_bounds: (i32, i32, i32, i32),
    chunk_bounds: (i32, i32, i32, i32),
    chunks: &HashSet<(i32, i32)>,
    tiles: &HashMap<(i32, i32), iced::widget::image::Handle>,
    fallback_color: Color,
    tile_opacity: f32,
) {
    let (min_rx, min_rz, max_rx, max_rz) = reg_bounds;
    let (min_cx, min_cz, max_cx, max_cz) = chunk_bounds;

    // Fallback colored squares for generated chunks without a loaded terrain tile yet (or when terrain off)
    let draw_squares = tile_opacity <= 0.0 || !tiles.is_empty() || !chunks.is_empty();
    if draw_squares {
        for &(cx, cz) in chunks {
            if cx < min_cx || cx > max_cx || cz < min_cz || cz > max_cz {
                continue;
            }
            if tile_opacity > 0.0 && tiles.contains_key(&chunk_to_region(cx, cz)) {
                continue;
            }
            let rect = map.chunk_rect(bounds, cx, cz, center);
            fill_rect(renderer, rect, fallback_color, 0.0, None);
        }
    }

    if tile_opacity > 0.0 {
        let reg_px = map.chunk_px * 32.0;
        for rz in min_rz..=max_rz {
            for rx in min_rx..=max_rx {
                let Some(handle) = tiles.get(&(rx, rz)) else {
                    continue;
                };
                let x = bounds.center_x() + ((rx * 32) as f32 - center.0) * map.chunk_px;
                let y = bounds.center_y() + ((rz * 32) as f32 - center.1) * map.chunk_px;
                let tile_rect = Rectangle::new(Point::new(x, y), Size::new(reg_px, reg_px));
                if tile_rect.intersects(&clip) {
                    let img = adv_image::Image::new(handle.clone())
                        .filter_method(adv_image::FilterMethod::Nearest)
                        .opacity(tile_opacity);
                    renderer.draw_image(img, tile_rect, clip);
                }
            }
        }
    }
}

fn draw_translated_source_tiles<Message>(
    renderer: &mut Renderer,
    map: &ChunkMap<'_, Message>,
    bounds: Rectangle,
    clip: Rectangle,
    center: (f32, f32),
    offset: (i32, i32),
    chunk_bounds: (i32, i32, i32, i32),
) {
    let (min_cx, min_cz, max_cx, max_cz) = chunk_bounds;
    let mut by_region: BTreeMap<(i32, i32), Vec<(i32, i32)>> = BTreeMap::new();
    for &(cx, cz) in map.selected {
        let tx = cx + offset.0;
        let tz = cz + offset.1;
        if tx < min_cx || tx > max_cx || tz < min_cz || tz > max_cz {
            continue;
        }
        if !map.source_chunks.contains(&(cx, cz)) {
            continue;
        }
        by_region.entry(chunk_to_region(cx, cz)).or_default().push((cx, cz));
    }

    let reg_px = map.chunk_px * 32.0;
    for ((rx, rz), coords) in by_region {
        let Some(handle) = map.source_tiles.get(&(rx, rz)) else {
            continue;
        };
        let shift_rx = rx * 32 + offset.0;
        let shift_rz = rz * 32 + offset.1;
        let x = bounds.center_x() + (shift_rx as f32 - center.0) * map.chunk_px;
        let y = bounds.center_y() + (shift_rz as f32 - center.1) * map.chunk_px;
        let shifted_tile_rect = Rectangle::new(Point::new(x, y), Size::new(reg_px, reg_px));

        for (cx, cz) in coords {
            let tx = cx + offset.0;
            let tz = cz + offset.1;
            let chunk_rect = map.chunk_rect(bounds, tx, tz, center);
            if let Some(chunk_clip) = chunk_rect.intersection(&clip) {
                let img = adv_image::Image::new(handle.clone())
                    .filter_method(adv_image::FilterMethod::Nearest)
                    .opacity(0.92_f32);
                renderer.draw_image(img, shifted_tile_rect, chunk_clip);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_marker<Message>(
    renderer: &mut Renderer,
    map: &ChunkMap<'_, Message>,
    bounds: Rectangle,
    center: (f32, f32),
    cx: i32,
    cz: i32,
    color: Color,
    label: &str,
    label_offset_y: f32,
    clip: Rectangle,
) {
    let rect = map.chunk_rect(bounds, cx, cz, center);
    if !rect.intersects(&clip) {
        return;
    }
    let mx = rect.center_x();
    let my = rect.center_y();

    // Outer dark halo + white border + vivid colored ring + bright center core
    fill_rect(
        renderer,
        Rectangle::new(Point::new(mx - 8.0, my - 8.0), Size::new(16.0, 16.0)),
        Color::from_rgba(0.03, 0.04, 0.04, 0.90),
        8.0,
        Some((1.5, WHITE)),
    );
    fill_rect(
        renderer,
        Rectangle::new(Point::new(mx - 5.0, my - 5.0), Size::new(10.0, 10.0)),
        color,
        5.0,
        None,
    );
    fill_rect(
        renderer,
        Rectangle::new(Point::new(mx - 2.0, my - 2.0), Size::new(4.0, 4.0)),
        WHITE,
        2.0,
        None,
    );

    // Always show high-contrast pill label (staggered vertically if markers overlap)
    let pill_w = (label.chars().count() as f32) * 12.0 + 14.0;
    let pill_x = mx + 12.0;
    let pill_y = my - 10.0 + label_offset_y;
    fill_rect(
        renderer,
        Rectangle::new(Point::new(pill_x, pill_y), Size::new(pill_w, 20.0)),
        Color::from_rgba(0.04, 0.06, 0.05, 0.92),
        5.0,
        Some((1.4, color)),
    );
    draw_label(
        renderer,
        label.to_owned(),
        Point::new(pill_x + 7.0, pill_y + 3.0),
        11.0,
        WHITE,
        clip,
    );
}

fn fill_rect(
    renderer: &mut Renderer,
    bounds: Rectangle,
    color: Color,
    radius: f32,
    stroke: Option<(f32, Color)>,
) {
    let (width, b_color) = stroke.unwrap_or((0.0, Color::TRANSPARENT));
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border {
                color: b_color,
                width,
                radius: border::rounded(radius).radius,
            },
            shadow: Shadow::default(),
            snap: true,
        },
        Background::Color(color),
    );
}

fn draw_label(
    renderer: &mut Renderer,
    content: String,
    position: Point,
    size: f32,
    color: Color,
    clip: Rectangle,
) {
    renderer.fill_text(
        text::Text {
            content,
            bounds: Size::new(240.0, 24.0),
            size: iced::Pixels(size),
            line_height: text::LineHeight::default(),
            font: FONT,
            align_x: text::Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        },
        position,
        color,
        clip,
    );
}
