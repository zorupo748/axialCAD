//! The solids an object draws: itself, or those inside a block reference (nested and arrayed),
//! each with where it goes. Instances share the block's mesh; only its points are moved.

use std::collections::HashMap;

use cadcraft_color::{Color, Rgb};
use cadcraft_geom::{Mat3, Vec2, Vec3};

use crate::{Block, Bounds3, Drawing, Entity, EntityKind, Insert, MAX_BLOCK_DEPTH, Solid3d, Transparency};

/// Most block contents one walk visits (nested references grow exponentially in hostile files).
const BUDGET: usize = 2_000_000;

/// Where a mesh goes: a transform in plan, then a scale and offset in height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub plan: Mat3,
    pub z_scale: f64,
    pub z: f64,
}

impl Placement {
    pub const IDENTITY: Self = Self { plan: Mat3::IDENTITY, z_scale: 1.0, z: 0.0 };

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    pub fn point(&self, p: Vec3) -> Vec3 {
        if self.is_identity() {
            return p;
        }
        let q = self.plan.apply(p.xy());
        Vec3::new(q.x, q.y, self.z + self.z_scale * p.z)
    }

    /// A face's corners, wound so that its normal still points outwards when the placement
    /// mirrors. Triangles repeat their third corner, and stay so.
    pub fn face(&self, c: [Vec3; 4]) -> [Vec3; 4] {
        if self.is_identity() {
            return c;
        }
        let [a, b, c2, d] = c.map(|p| self.point(p));
        if self.plan.det() * self.z_scale >= 0.0 {
            [a, b, c2, d]
        } else if c[2] == c[3] {
            [a, c2, b, b]
        } else {
            [a, d, c2, b]
        }
    }

    /// The world view direction seen from the mesh's own axes (for silhouette edges).
    pub fn local_view(&self, view: Vec3) -> Vec3 {
        if self.is_identity() {
            return view;
        }
        let Some(inv) = self.plan.inverse() else { return view };
        let q = inv.apply_vec(view.xy());
        let z = if self.z_scale.abs() > 1e-12 { view.z / self.z_scale } else { view.z };
        let v = Vec3::new(q.x, q.y, z);
        if v.len() > 1e-12 && v.is_finite() { v.normalized() } else { view }
    }

    /// The box around `solid` where this placement puts it.
    pub fn bounds(&self, solid: &Solid3d) -> Bounds3 {
        if self.is_identity() {
            return solid.bbox;
        }
        let mut out = Bounds3::EMPTY;
        if solid.bbox.is_empty() {
            return out;
        }
        // A turned box is looser than its turned mesh: measure the mesh unless the plan
        // transform keeps the axes.
        let (x, y) = (self.plan.apply_vec(Vec2::X), self.plan.apply_vec(Vec2::Y));
        let upright = (x.y.abs() < 1e-9 && y.x.abs() < 1e-9) || (x.x.abs() < 1e-9 && y.y.abs() < 1e-9);
        if upright || solid.faces.is_empty() {
            for c in solid.bbox.corners() {
                out.add_point(self.point(c));
            }
        } else {
            for f in &solid.faces {
                for c in f.corners {
                    out.add_point(self.point(c));
                }
            }
        }
        out
    }

    /// The placement of what is inside a reference placed here. `base` is the block's base point.
    fn then(&self, ins: &Insert, base: Vec3, offset: Vec2) -> Self {
        let own = Mat3::translate(offset).then_before(ins.transform(base.xy()));
        Self {
            plan: self.plan.then_before(own),
            z_scale: self.z_scale * ins.scale.z,
            z: self.z + self.z_scale * (ins.insert.z - ins.scale.z * base.z),
        }
    }
}

/// One solid as drawn.
#[derive(Clone, Copy, Debug)]
pub struct SolidInstance<'a> {
    pub solid: &'a Solid3d,
    pub place: Placement,
    /// The colour it draws with, ByLayer and ByBlock resolved.
    pub rgb: Rgb,
    /// Percent, ByLayer and ByBlock resolved.
    pub transparency: u8,
}

/// What a reference passes on to the objects inside its block.
#[derive(Clone, Copy)]
struct Inherited<'a> {
    layer: &'a str,
    rgb: Rgb,
    transparency: u8,
}

/// Walks the solids of a drawing's objects. Keep one for a whole pass: it remembers which blocks
/// hold solids, so drawings full of flat block references cost little.
pub struct Solids<'a> {
    d: &'a Drawing,
    holds: HashMap<&'a str, bool>,
    budget: usize,
}

impl<'a> Solids<'a> {
    pub fn new(d: &'a Drawing) -> Self {
        Self { d, holds: HashMap::new(), budget: BUDGET }
    }

    /// Whether `e` is a solid or a block reference with solids inside.
    pub fn any_in(&mut self, e: &'a Entity) -> bool {
        match &e.kind {
            EntityKind::Solid3d(_) => true,
            EntityKind::Insert(i) => self.d.block(&i.block).is_some_and(|b| self.block_holds(b, 0)),
            _ => false,
        }
    }

    fn block_holds(&mut self, b: &'a Block, depth: usize) -> bool {
        if let Some(known) = self.holds.get(b.name.as_str()) {
            return *known;
        }
        if depth >= MAX_BLOCK_DEPTH {
            return false;
        }
        // Cycles end here: a block being looked into holds nothing of its own yet.
        self.holds.insert(b.name.as_str(), false);
        let mut found = false;
        for e in b.entities.iter() {
            found = match &e.kind {
                EntityKind::Solid3d(_) => true,
                EntityKind::Insert(i) => self.d.block(&i.block).is_some_and(|inner| self.block_holds(inner, depth + 1)),
                _ => false,
            };
            if found {
                break;
            }
        }
        self.holds.insert(b.name.as_str(), found);
        found
    }

    /// Call `f` with every solid the top-level object `e` draws.
    pub fn visit(&mut self, e: &'a Entity, f: &mut dyn FnMut(SolidInstance<'a>)) {
        let top = Inherited { layer: "0", rgb: Color::WHITE.resolve(Color::WHITE, Color::WHITE), transparency: 0 };
        if self.any_in(e) {
            self.walk(e, Placement::IDENTITY, top, 0, f);
        }
    }

    fn inherit(&self, e: &'a Entity, outer: Inherited<'a>, depth: usize) -> Inherited<'a> {
        // Inside a block, layer 0 is the reference's layer; a top-level object's layer is its own.
        let layer = if depth > 0 && e.common.layer == "0" { outer.layer } else { e.common.layer.as_str() };
        let of_layer = self.d.layer(layer);
        let layer_color = of_layer.map_or(Color::WHITE, |l| l.color);
        let rgb = match e.common.color {
            Color::ByBlock if depth > 0 => outer.rgb,
            c => c.resolve(layer_color, Color::WHITE),
        };
        let transparency = match e.common.transparency {
            Transparency::Percent(p) => p.min(90),
            Transparency::ByLayer => of_layer.map_or(0, |l| l.transparency.min(90)),
            Transparency::ByBlock => outer.transparency,
        };
        Inherited { layer, rgb, transparency }
    }

    fn walk(&mut self, e: &'a Entity, place: Placement, outer: Inherited<'a>, depth: usize, f: &mut dyn FnMut(SolidInstance<'a>)) {
        let own = self.inherit(e, outer, depth);
        match &e.kind {
            EntityKind::Solid3d(solid) => f(SolidInstance { solid, place, rgb: own.rgb, transparency: own.transparency }),
            EntityKind::Insert(ins) if depth < MAX_BLOCK_DEPTH => {
                let Some(b) = self.d.block(&ins.block) else { return };
                if !self.block_holds(b, 0) {
                    return;
                }
                for r in 0..ins.rows.clamp(1, 10_000) {
                    for c in 0..ins.cols.clamp(1, 10_000) {
                        let offset = Vec2::new(ins.col_spacing * f64::from(c), ins.row_spacing * f64::from(r)).rotate(ins.rotation);
                        let inside = place.then(ins, b.base, offset);
                        for child in b.entities.iter() {
                            let Some(left) = self.budget.checked_sub(1) else { return };
                            self.budget = left;
                            if child.common.visible
                                && (child.common.layer == "0" || self.d.layer(&child.common.layer).is_none_or(crate::Layer::visible))
                            {
                                self.walk(child, inside, own, depth + 1, f);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
