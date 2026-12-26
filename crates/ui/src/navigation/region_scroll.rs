//! Bringing an element of a scrolled region to its top.
//!
//! gpui's own ways don't fit an element deep in the region: `ScrollHandle::scroll_to_top_of_item`
//! takes the region's direct children only, and `ScrollAnchor::scroll_to` reads where the element
//! was in the last frame, once: asked before the element is first laid out it scrolls to the top
//! of the region, and what loads above the element afterwards pushes it away.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, Pixels, Point,
    ScrollHandle, Window, point,
};

use crate::tokens::Space;

/// The scroll of a region that scrolls on its own (a [`Document`](crate::Document)'s margin),
/// kept by its owner to bring an element in it to its top: the element is marked with
/// [`RegionScroll::target`] where it is drawn, and asked for by its id with
/// [`RegionScroll::reveal`].
///
/// The element's first line comes to the region's top, however tall the element is, or as near to
/// it as the region's end lets it. It may be asked for before it is there: it comes as it is first
/// laid out. It then stays at the top while what is around it still changes size (an image loads,
/// a comment comes), until the user scrolls, presses a key or a mouse button in the region: from
/// then on, nothing moves by itself.
///
/// One for each content the region shows: another item has its own, with its own place.
#[derive(Clone, Default)]
pub struct RegionScroll {
    handle: ScrollHandle,
    state: Rc<RefCell<State>>,
}

#[derive(Default)]
struct State {
    /// The element asked for, until the user takes over.
    wanted: Option<ElementId>,
    /// Where that element is laid out in the frame being drawn.
    laid_out: Option<LayoutId>,
    /// Where the last frame, or the last request, left the region: anywhere else, it was
    /// scrolled since.
    left: Point<Pixels>,
}

impl RegionScroll {
    /// A region at its top.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Brings the element marked `target` to the region's top as the region next draws, or as the
    /// element comes: its owner redraws, as after any change of its state.
    pub fn reveal(&self, target: impl Into<ElementId>) {
        let mut state = self.state.borrow_mut();
        state.wanted = Some(target.into());
        state.left = self.handle.offset();
    }

    /// Marks `element` as what [`RegionScroll::reveal`] brings into view for `id`, unique in the
    /// region. It is laid out and drawn as without the mark. It must be laid out with the region:
    /// not one row of a virtual list, nor inside a cached view.
    pub fn target(&self, id: impl Into<ElementId>, element: impl IntoElement) -> AnyElement {
        Marked {
            scroll: self.clone(),
            part: Part::Target(id.into()),
            element: element.into_any_element(),
        }
        .into_any_element()
    }

    /// Makes `region`, which scrolls down, follow this scroll; what it brings into view stops
    /// `inset` under its top edge: its own padding there.
    pub(super) fn region(&self, region: impl StatefulInteractiveElement + IntoElement, inset: Space) -> AnyElement {
        let (pressed, typed) = (self.clone(), self.clone());
        let region = region
            .track_scroll(&self.handle)
            .capture_any_mouse_down(move |_, _, _| pressed.release())
            .capture_key_down(move |_, _, _| typed.release());
        Marked {
            scroll: self.clone(),
            part: Part::Region(inset),
            element: region.into_any_element(),
        }
        .into_any_element()
    }

    /// The user takes over: what was asked for no longer moves the region.
    fn release(&self) {
        self.state.borrow_mut().wanted = None;
    }

    /// Before the region, at `bounds`, places its content: puts the element asked for `inset`
    /// under its top. The region then keeps that within what it can scroll.
    fn place(&self, bounds: Bounds<Pixels>, inset: Space, window: &mut Window) {
        let offset = self.handle.offset();
        let mut state = self.state.borrow_mut();
        if state.left != offset {
            state.wanted = None;
        }
        let laid_out = state.laid_out.take();
        if state.wanted.is_none() {
            return;
        }
        if let Some(target) = laid_out {
            // Snapped as the layout snaps the region's padding, so the first element of the region
            // is at its place already.
            let inset = window.pixel_snap(inset.rems().to_pixels(window.rem_size()));
            let top = window.layout_bounds(target).top();
            self.handle.set_offset(point(offset.x, bounds.top() + inset - top));
        }
    }
}

impl std::fmt::Debug for RegionScroll {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegionScroll")
            .field("wanted", &self.state.borrow().wanted)
            .field("offset", &self.handle.offset())
            .finish_non_exhaustive()
    }
}

/// What an element is to a [`RegionScroll`].
enum Part {
    /// The region itself, and how far under its top it brings a target.
    Region(Space),
    /// An element in it, by the id it is asked for with.
    Target(ElementId),
}

/// An element a [`RegionScroll`] knows the place of, laid out and drawn as it is alone. The region
/// moves between the layout, when its target's place is known, and the placing of its content: in
/// the same frame, with nothing drawn at the old place first.
struct Marked {
    scroll: RegionScroll,
    part: Part,
    element: AnyElement,
}

impl Element for Marked {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        if matches!(self.part, Part::Region(_)) {
            // The layout of another frame means nothing in this one.
            self.scroll.state.borrow_mut().laid_out = None;
        }
        let layout = self.element.request_layout(window, cx);
        if let Part::Target(id) = &self.part {
            let mut state = self.scroll.state.borrow_mut();
            if state.wanted.as_ref() == Some(id) {
                state.laid_out = Some(layout);
            }
        }
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if let Part::Region(inset) = self.part {
            self.scroll.place(bounds, inset, window);
        }
        self.element.prepaint(window, cx);
        if matches!(self.part, Part::Region(_)) {
            self.scroll.state.borrow_mut().left = self.scroll.handle.offset();
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        (): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.element.paint(window, cx);
    }
}
