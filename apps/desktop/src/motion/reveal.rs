use super::DEFAULT_DURATION;
use crate::motion_renderer::{Element, Renderer};
use iced::advanced::{
    layout, mouse, overlay, renderer, widget::tree, widget::Tree, Clipboard, Layout, Shell, Widget,
};
use iced::{Event, Length, Rectangle, Size, Theme, Vector};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

/// A stable key preserves the child state; a new key starts a fresh entrance.
pub fn reveal<'a, Message: 'a>(
    key: impl Hash,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    reveal_with(key, DEFAULT_DURATION, content)
}

pub fn reveal_with<'a, Message: 'a>(
    key: impl Hash,
    duration: Duration,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Reveal {
        key: identity(key),
        duration,
        entrance: true,
        content: content.into(),
    })
}

/// Owned, Copy identity for iced's keyed collections.
pub fn identity(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Install once at the window root to animate native dropdowns and tooltips.
pub fn surface<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Reveal {
        key: 0,
        duration: DEFAULT_DURATION,
        entrance: false,
        content: content.into(),
    })
}

struct Reveal<'a, Message> {
    key: u64,
    duration: Duration,
    entrance: bool,
    content: Element<'a, Message>,
}

struct State {
    key: u64,
    frame: Clock,
    overlay: Clock,
}

#[derive(Default)]
struct Clock {
    started: Option<Instant>,
    now: Option<Instant>,
}

impl State {
    fn new(key: u64) -> Self {
        Self {
            key,
            frame: Clock::default(),
            overlay: Clock::default(),
        }
    }
}

impl Clock {
    fn progress(&self, duration: Duration) -> f32 {
        let (Some(started), Some(now)) = (self.started, self.now) else {
            return 0.0;
        };
        if duration.is_zero() {
            return 1.0;
        }
        let t = (now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32())
            .clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }

    fn update<Message>(
        &mut self,
        event: &Event,
        duration: Duration,
        shell: &mut Shell<'_, Message>,
    ) {
        if let Event::Window(iced::window::Event::RedrawRequested(now)) = event {
            self.started.get_or_insert(*now);
            self.now = Some(self.now.map_or(*now, |previous| previous.max(*now)));
        }
        if self.progress(duration) < 1.0 {
            shell.request_redraw();
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Reveal<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State::new(self.key))
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        if state.key != self.key {
            *state = State::new(self.key);
        }
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        // Use the renderer's frame clock so rebuilding a view never restarts a fade.
        if self.entrance {
            state.frame.update(event, self.duration, shell);
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if !self.entrance && shell.is_layout_invalid() {
            // Native controls can create an overlay after this frame's overlay
            // update pass. Schedule its first animated frame explicitly.
            tree.state.downcast_mut::<State>().overlay = Clock::default();
            shell.request_redraw();
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let progress = if self.entrance && renderer.entrances_enabled {
            tree.state
                .downcast_ref::<State>()
                .frame
                .progress(self.duration)
        } else {
            1.0
        };
        if progress <= 0.0 {
            return;
        }
        let previous = renderer.opacity;
        renderer.opacity *= progress;
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        renderer.opacity = previous;
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let overlay = self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        );
        if self.entrance {
            return overlay;
        }
        let clock = &mut tree.state.downcast_mut::<State>().overlay;
        match overlay {
            Some(content) => Some(overlay::Element::new(Box::new(OverlayFade {
                content,
                clock,
            }))),
            None => {
                *clock = Clock::default();
                None
            }
        }
    }
}

struct OverlayFade<'a, Message> {
    content: overlay::Element<'a, Message, Theme, Renderer>,
    clock: &'a mut Clock,
}

impl<Message> overlay::Overlay<Message, Theme, Renderer> for OverlayFade<'_, Message> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        self.content.as_overlay_mut().layout(renderer, bounds)
    }
    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let previous = renderer.opacity;
        renderer.opacity *= self.clock.progress(DEFAULT_DURATION);
        self.content
            .as_overlay()
            .draw(renderer, theme, style, layout, cursor);
        renderer.opacity = previous;
    }
    fn operate(
        &mut self,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content
            .as_overlay_mut()
            .operate(layout, renderer, operation);
    }
    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        self.clock.update(event, DEFAULT_DURATION, shell);
        self.content
            .as_overlay_mut()
            .update(event, layout, cursor, renderer, clipboard, shell);
    }
    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_overlay()
            .mouse_interaction(layout, cursor, renderer)
    }
    fn overlay<'a>(
        &'a mut self,
        layout: Layout<'a>,
        renderer: &Renderer,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        self.content.as_overlay_mut().overlay(layout, renderer)
    }
    fn index(&self) -> f32 {
        self.content.as_overlay().index()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_clock_controls_fade_and_loading_takes_longer() {
        let start = Instant::now();
        let mut state = Clock::default();
        assert_eq!(state.progress(DEFAULT_DURATION), 0.0);
        state.started = Some(start);
        state.now = Some(start + Duration::from_millis(250));
        assert!((state.progress(DEFAULT_DURATION) - 0.875).abs() < 0.0001);
        state.now = Some(start + DEFAULT_DURATION);
        assert_eq!(state.progress(DEFAULT_DURATION), 1.0);
        assert!(state.progress(super::super::LOADING_DURATION) < 1.0);
        state.now = Some(start + super::super::LOADING_DURATION);
        assert_eq!(state.progress(super::super::LOADING_DURATION), 1.0);
    }

    #[test]
    fn rebuild_preserves_clock_and_focus_while_new_identity_restarts_entrance() {
        type InputState = iced::widget::text_input::State<
            <Renderer as iced::advanced::text::Renderer>::Paragraph,
        >;
        let input = |key| -> Element<'static, ()> {
            reveal(key, iced::widget::text_input("value", "").on_input(|_| ()))
        };
        let original = input("one");
        let mut tree = Tree::new(&original);
        let start = Instant::now();
        let state = tree.state.downcast_mut::<State>();
        state.frame.started = Some(start);
        state.frame.now = Some(start + Duration::from_millis(250));
        tree.children[0].state.downcast_mut::<InputState>().focus();

        let rebuilt = input("one");
        rebuilt.as_widget().diff(&mut tree);
        assert_eq!(
            tree.state.downcast_ref::<State>().frame.started,
            Some(start)
        );
        assert!(tree.children[0]
            .state
            .downcast_ref::<InputState>()
            .is_focused());

        let changed = input("two");
        changed.as_widget().diff(&mut tree);
        assert!(tree.state.downcast_ref::<State>().frame.started.is_none());
    }

    #[test]
    fn prepending_keyed_row_keeps_existing_entrance_progress() {
        use iced::widget::{keyed, Space};
        let original: Element<'_, ()> =
            keyed::Column::new().push(1, reveal(1, Space::new())).into();
        let mut tree = Tree::new(&original);
        let start = Instant::now();
        tree.children[0].state.downcast_mut::<State>().frame.started = Some(start);
        let prepended: Element<'_, ()> = keyed::Column::new()
            .push(0, reveal(0, Space::new()))
            .push(1, reveal(1, Space::new()))
            .into();
        prepended.as_widget().diff(&mut tree);
        assert!(tree.children[0]
            .state
            .downcast_ref::<State>()
            .frame
            .started
            .is_none());
        assert_eq!(
            tree.children[1].state.downcast_ref::<State>().frame.started,
            Some(start)
        );
    }
}
