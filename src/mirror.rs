//! The interface from the right to the left. It is laid out as always and turned over as a whole at the end, and so is
//! the mouse at the beginning. Letters, pictures and whatever runs along the time of a film are not turned.
use egui::epaint::{ClippedShape, Shape};
use egui::{Context, Event, LayerId, Pos2, Rect, Ui};
use std::cell::RefCell;

/// A part of the window that is only moved to the other side, not turned.
#[derive(Clone, Copy)]
struct Part {
    layer: LayerId,
    rect: Rect,
}

#[derive(Default)]
struct State {
    on: bool,
    width: f32,
    /// Parts of the frame before, for the mouse, and those of this one.
    old: Vec<Part>,
    new: Vec<Part>,
    /// Inside of such a part, and the sum of its edges.
    inside: Option<f32>,
    /// Where a button of the mouse went down: it keeps its way of seeing until it is let go.
    held: Option<Option<Part>>,
}

thread_local!(static S: RefCell<State> = RefCell::default());

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    S.with_borrow_mut(f)
}

/// Things are turned over, here and now.
pub fn turned() -> bool {
    with(|s| s.on && s.inside.is_none())
}

pub fn on() -> bool {
    with(|s| s.on)
}

/// For a new frame. `width` in points.
pub fn begin(on: bool, width: f32) {
    with(|s| {
        (s.on, s.width, s.inside) = (on, width, None);
        if !on {
            (s.old, s.held) = (vec![], None);
        }
    });
}

/// The interface is about to be laid out, perhaps for the second time in a frame.
pub fn lay_out() {
    with(|s| s.new.clear());
}

/// From the place on the screen to the place it was laid out at.
fn inward(p: Pos2, part: Option<Part>, width: f32) -> Pos2 {
    match part {
        Some(t) => egui::pos2(p.x - (width - t.rect.max.x - t.rect.min.x), p.y),
        None => egui::pos2(width - p.x, p.y),
    }
}

pub fn events(ctx: &Context, events: &mut [Event]) {
    let (on, width, old) = with(|s| (s.on, s.width, s.old.clone()));
    if !on {
        return;
    }
    let find = |p: Pos2| {
        let turned = egui::pos2(width - p.x, p.y);
        let top = ctx.layer_id_at(turned);
        // Menus and windows lie above such parts.
        old.iter().copied().find(|t| t.rect.contains(inward(p, Some(*t), width)) && top.is_none_or(|l| l == t.layer || l.order <= t.layer.order))
    };
    for e in events {
        match e {
            Event::PointerMoved(p) => {
                let part = with(|s| s.held).unwrap_or_else(|| find(*p));
                *p = inward(*p, part, width);
            }
            Event::PointerButton { pos, pressed, .. } => {
                let part = with(|s| s.held).unwrap_or_else(|| find(*pos));
                with(|s| s.held = pressed.then_some(part));
                *pos = inward(*pos, part, width);
            }
            _ => {}
        }
    }
}

/// Turns over everything that was drawn.
pub fn finish(shapes: &mut [ClippedShape]) {
    let (on, width) = with(|s| {
        s.old = std::mem::take(&mut s.new);
        (s.on, s.width)
    });
    if on {
        shapes.iter_mut().for_each(|s| turn(s, width));
    }
}

/// Where a place in the layout is on the screen, for what is drawn by others.
pub fn rect(r: Rect) -> Rect {
    with(|s| if s.on { flip(r, s.width) } else { r })
}

pub fn pos(p: Pos2) -> Pos2 {
    with(|s| if s.on { egui::pos2(s.width - p.x, p.y) } else { p })
}

/// Where to draw around something that may lie in a part which is not turned.
pub fn around(r: Rect) -> Rect {
    with(|s| s.new.iter().chain(&s.old).find(|t| s.on && t.rect.contains_rect(r)).map_or(r, |t| flip(r, t.rect.min.x + t.rect.max.x)))
}

/// What is drawn between the two calls keeps its left and right.
pub struct Keep(Option<(LayerId, usize)>);

impl Keep {
    /// `rect`: the part of the window, as laid out.
    pub fn begin(ctx: &Context, layer: LayerId, rect: Rect) -> Self {
        if !turned() {
            return Self(None);
        }
        with(|s| s.inside = Some(rect.min.x + rect.max.x));
        Self(Some((layer, ctx.graphics_mut(|g| g.entry(layer).next_idx().0))))
    }

    /// `mouse`: there is something in it to point at.
    pub fn end(self, ctx: &Context, rect: Rect, mouse: bool) {
        let Some((layer, start)) = self.0 else { return };
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            for i in start..list.next_idx().0 {
                list.mutate_shape(egui::layers::ShapeIdx(i), |s| turn(s, rect.min.x + rect.max.x));
            }
        });
        with(|s| {
            s.inside = None;
            if mouse {
                s.new.push(Part { layer, rect });
            }
        });
    }
}

/// Draws a part of `ui` that keeps its left and right.
pub fn keep<R>(ui: &mut Ui, rect: Rect, f: impl FnOnce(&mut Ui) -> R) -> R {
    let (ctx, layer) = (ui.ctx().clone(), ui.layer_id());
    let k = Keep::begin(&ctx, layer, rect);
    let r = f(ui);
    k.end(&ctx, rect, true);
    r
}

/// A hint or card that belongs to something in such a part, drawn on a layer of its own a moment ago.
pub fn follow(ctx: &Context, layer: LayerId) {
    let Some(sum) = with(|s| s.inside.filter(|_| s.on)) else { return };
    ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        for i in 0..list.next_idx().0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |s| turn(s, sum));
        }
    });
}

fn flip(r: Rect, sum: f32) -> Rect {
    Rect::from_min_max(egui::pos2(sum - r.max.x, r.min.y), egui::pos2(sum - r.min.x, r.max.y))
}

fn turn(s: &mut ClippedShape, sum: f32) {
    if s.clip_rect.is_finite() {
        s.clip_rect = flip(s.clip_rect, sum);
    }
    shape(&mut s.shape, sum);
}

fn shape(s: &mut Shape, sum: f32) {
    let x = |p: &mut Pos2| p.x = sum - p.x;
    match s {
        Shape::Noop => {}
        Shape::Vec(v) => v.iter_mut().for_each(|s| shape(s, sum)),
        Shape::Circle(c) => x(&mut c.center),
        Shape::Ellipse(c) => x(&mut c.center),
        Shape::LineSegment { points, .. } => points.iter_mut().for_each(x),
        // A tick looks the same in every language.
        Shape::Path(p) if !p.closed && p.points.len() == 3 => {
            let (a, b) = p.points.iter().fold((f32::MAX, f32::MIN), |(a, b), q| (a.min(q.x), b.max(q.x)));
            p.points.iter_mut().for_each(|q| q.x += sum - a - b);
        }
        Shape::Path(p) => {
            p.points.iter_mut().for_each(x);
            p.points.reverse(); // filled shapes go round in one direction
        }
        Shape::Rect(r) => {
            r.rect = flip(r.rect, sum);
            let c = &mut r.corner_radius;
            (c.nw, c.ne, c.sw, c.se) = (c.ne, c.nw, c.se, c.sw);
            // Its picture is laid from its left to its right again, so that is not turned.
        }
        // The box moves, the letters in it stay.
        Shape::Text(t) => t.pos.x = sum - t.pos.x - t.galley.rect.max.x - t.galley.rect.min.x,
        Shape::Mesh(m) => {
            let m = std::sync::Arc::make_mut(m);
            let turn_picture = m.texture_id != egui::TextureId::default();
            let u = m.vertices.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v.uv.x), b.max(v.uv.x)));
            for v in &mut m.vertices {
                v.pos.x = sum - v.pos.x;
                if turn_picture {
                    v.uv.x = u.0 + u.1 - v.uv.x;
                }
            }
        }
        Shape::QuadraticBezier(b) => b.points.iter_mut().for_each(x),
        Shape::CubicBezier(b) => b.points.iter_mut().for_each(x),
        Shape::Callback(c) => c.rect = flip(c.rect, sum),
    }
}
