use gpui::*;

use super::motion;
use std::time::Instant;

pub struct AnimatedClippedElement {
    id: ElementId,
    open: bool,
    element: Option<Box<dyn FnOnce(f32) -> AnyElement>>,
}

impl AnimatedClippedElement {
    pub fn new(id: ElementId, open: bool, element: impl FnOnce(f32) -> AnyElement + 'static) -> Self {
        Self {
            id,
            open,
            element: Some(Box::new(element)),
        }
    }
}

impl IntoElement for AnimatedClippedElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

#[derive(Default, Clone)]
struct AnimatedClippedState {
    open: bool,
    transition: Option<(Instant, f32)>,
    resize: motion::DragClock,
    last_amount: f32,
    height: Pixels,
}

impl Element for AnimatedClippedElement {
    type RequestLayoutState = f32;
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<gpui::ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let previous = window.with_element_state(global_id.unwrap(), |previous, _| {
            (previous.clone(), previous.unwrap_or(AnimatedClippedState {
                open: self.open,
                transition: None,
                resize: Default::default(),
                last_amount: if self.open { 1.0 } else { 0.0 },
                height: Pixels::ZERO,
            }))
        });

        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        let last_amount = if let Some(previous) = previous {
            style.size.height = previous.height.into();
            previous.last_amount
        } else {
            if self.open { 1.0 } else { 0.0 }
        };
        (window.request_layout(style, None, cx), last_amount)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        last_amount: &mut Self::RequestLayoutState,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> Self::PrepaintState {
        if !self.open && *last_amount == 0. {
            return None;
        }
        let available_space = Size::new(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::MinContent
        );
        let mut element = (self.element.take().unwrap())(*last_amount);
        let size = element.layout_as_root(available_space, window, cx);

        let should_render = window.with_element_state(global_id.unwrap(), |previous: Option<AnimatedClippedState>, window| {
            let mut previous = previous.unwrap();
            if self.open != previous.open {
                previous.open = self.open;
                previous.transition = Some((Instant::now(), previous.last_amount));
            }
            let target = if self.open { 1. } else { 0. };
            let amount = if let Some((start, from)) = previous.transition {
                let t = motion::progress(start, motion::PANEL, cx.reduce_motion());
                if t >= 1. {
                    previous.transition = None;
                    target
                } else {
                    from + (target - from) * motion::ease_out(t)
                }
            } else {
                target
            };
            let mut new_height = size.height * amount;
            // Content that grows or shrinks while open eases to its new height instead of jumping.
            if previous.transition.is_none() && self.open && previous.height > Pixels::ZERO
                && (new_height - previous.height).abs() > px(1.)
            {
                let step = previous.resize.step(cx.reduce_motion());
                new_height = previous.height + (new_height - previous.height) * step;
            } else {
                previous.resize = Default::default();
            }
            if previous.transition.is_some() || previous.height != new_height || amount != previous.last_amount {
                window.request_animation_frame();
            }
            previous.last_amount = amount;
            previous.height = new_height;
            (new_height > Pixels::ZERO, previous)
        });

        if should_render {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                element.prepaint_at(bounds.origin, window, cx);
            });
            Some(element)
        } else {
            None
        }
    }

    fn paint(
        &mut self,
        _global_id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<gpui::Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        element: &mut Self::PrepaintState,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) {
        if let Some(mut element) = element.take() {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                element.paint(window, cx)
            });
        }
    }
}
