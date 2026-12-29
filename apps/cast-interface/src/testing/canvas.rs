//! Draws the interface into a picture, without a display or a graphics card.
//!
//! It does with the triangles of `egui` what a card would, slowly.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use eframe::egui::epaint::{ClippedPrimitive, Primitive, Vertex};
use eframe::egui::{Color32, ImageData, Mesh, Pos2, Rect, TextureId, TexturesDelta};
use egui_kittest::{Harness, TestRenderer};

/// The images that the triangles are painted with, as the harness hands them
/// over. Every clone is the same one.
#[derive(Clone, Default)]
pub(crate) struct Textures(Rc<RefCell<HashMap<TextureId, Texture>>>);

struct Texture {
    size: [usize; 2],
    pixels: Vec<Color32>,
}

impl TestRenderer for Textures {
    fn handle_delta(&mut self, delta: &mut TexturesDelta) {
        let mut textures = self.0.borrow_mut();
        let mut delta = std::mem::take(delta);
        for (id, changes) in delta.set.drain() {
            for change in changes {
                let ImageData::Color(image) = change.image;
                let size = image.resolution();
                let Some([left, top]) = change.pos else {
                    let pixels = image.pixels().to_vec();
                    textures.insert(id, Texture { size, pixels });
                    continue;
                };
                let texture = textures.get_mut(&id).unwrap();
                for (row, from) in image.pixels().chunks_exact(size[0]).enumerate() {
                    let at = (top + row) * texture.size[0] + left;
                    texture.pixels[at..][..size[0]].copy_from_slice(from);
                }
            }
        }
        for id in delta.free.drain() {
            textures.remove(&id);
        }
    }
}

/// What `harness` shows, painted with `textures`, on `back`.
pub(crate) fn picture<State>(
    harness: &Harness<'_, State>,
    textures: &Textures,
    back: Color32,
) -> image::RgbaImage {
    let scale = harness.ctx.pixels_per_point();
    let size = harness.ctx.content_rect().size() * scale;
    let mut canvas = Canvas {
        size: [size.x.round() as usize, size.y.round() as usize],
        pixels: vec![back; size.x.round() as usize * size.y.round() as usize],
        scale,
    };
    let shapes = harness.output().shapes.clone();
    let textures = textures.0.borrow();
    for ClippedPrimitive {
        clip_rect,
        primitive,
    } in harness.ctx.tessellate(shapes, scale)
    {
        if let Primitive::Mesh(mesh) = primitive {
            canvas.paint(&mesh, clip_rect, &textures[&mesh.texture_id]);
        }
    }
    let bytes = canvas.pixels.iter().flat_map(Color32::to_array).collect();
    let [width, height] = canvas.size.map(|side| u32::try_from(side).unwrap());
    image::RgbaImage::from_raw(width, height, bytes).unwrap()
}

struct Canvas {
    size: [usize; 2],
    pixels: Vec<Color32>,
    /// Pixels in a point.
    scale: f32,
}

impl Canvas {
    fn paint(&mut self, mesh: &Mesh, clip: Rect, texture: &Texture) {
        for corners in mesh.indices.as_chunks::<3>().0 {
            let corners = corners.map(|corner| mesh.vertices[corner as usize]);
            self.triangle(corners, clip, texture);
        }
    }

    fn triangle(&mut self, mut corners: [Vertex; 3], clip: Rect, texture: &Texture) {
        for corner in &mut corners {
            corner.pos = (corner.pos.to_vec2() * self.scale).to_pos2();
        }
        let area = across(corners[0].pos, corners[1].pos, corners[2].pos);
        if area == 0.0 {
            return;
        }
        if area < 0.0 {
            corners.swap(1, 2);
        }
        let area = area.abs();
        let [a, b, c] = corners;
        // Each side across from the corner whose share it tells.
        let sides = [(b.pos, c.pos), (c.pos, a.pos), (a.pos, b.pos)];
        let canvas = Rect::from_min_size(Pos2::ZERO, self.size.map(|side| side as f32).into());
        let touched = Rect::from_points(&[a.pos, b.pos, c.pos])
            .intersect(clip * self.scale)
            .intersect(canvas);
        if !touched.is_positive() {
            return;
        }
        let paint_at = |at: Pos2| {
            let [of_a, of_b, of_c] = sides.map(|(from, to)| across(from, to, at) / area);
            let mix = |of: fn(&Vertex) -> f32| of(&a) * of_a + of(&b) * of_b + of(&c) * of_c;
            let texel = texel(texture, mix(|v| v.uv.x), mix(|v| v.uv.y));
            let vertex = [
                mix(|v| v.color.r().into()),
                mix(|v| v.color.g().into()),
                mix(|v| v.color.b().into()),
                mix(|v| v.color.a().into()),
            ];
            std::array::from_fn(|at| vertex[at] * texel[at] / 255.0)
        };
        // Most of a window is of one colour, which is worked out once.
        let is_plain = [b, c].iter().all(|v| v.uv == a.uv && v.color == a.color);
        let plain = is_plain.then(|| paint_at(a.pos));

        for y in pixels(touched.top(), touched.bottom()) {
            let middle = y as f32 + 0.5;
            let mut row = pixels(touched.left(), touched.right());
            for (from, to) in sides {
                row = within(row, from, to, middle);
            }
            let start = row.start;
            let row = &mut self.pixels[y * self.size[0]..][row];
            match plain {
                Some(above) if above[3] >= 255.0 => row.fill(over(Color32::BLACK, above)),
                Some(above) => row
                    .iter_mut()
                    .for_each(|pixel| *pixel = over(*pixel, above)),
                None => {
                    for (x, pixel) in row.iter_mut().enumerate() {
                        let at = Pos2::new(start as f32 + x as f32 + 0.5, middle);
                        *pixel = over(*pixel, paint_at(at));
                    }
                }
            }
        }
    }
}

/// Those whose middle lies between the two.
fn pixels(from: f32, to: f32) -> Range<usize> {
    let first = (from - 0.5).ceil().max(0.0) as usize;
    let after = (to - 0.5).ceil().max(0.0) as usize;
    first..after.max(first)
}

/// Those of `row`, whose middle is at the height `y`, that lie inside of the
/// side of a triangle that leads from `from` to `to`.
fn within(row: Range<usize>, from: Pos2, to: Pos2, y: f32) -> Range<usize> {
    let is_inside = |x: usize| {
        let share = across(from, to, Pos2::new(x as f32 + 0.5, y));
        // A pixel on the side that two triangles have in common is one's.
        share > 0.0 || share == 0.0 && is_top_left(from, to)
    };
    // From left to right a row crosses a side once, inwards or outwards.
    let goes_inwards = to.y < from.y;
    let (mut before, mut after) = (row.start, row.end);
    while before < after {
        let between = usize::midpoint(before, after);
        if is_inside(between) == goes_inwards {
            after = between;
        } else {
            before = between + 1;
        }
    }
    if goes_inwards {
        before..row.end
    } else {
        row.start..before
    }
}

/// Twice the area of the triangle, with its sign by which way it turns.
fn across(a: Pos2, b: Pos2, c: Pos2) -> f32 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn is_top_left(from: Pos2, to: Pos2) -> bool {
    to.y < from.y || (to.y == from.y && to.x > from.x)
}

/// The colour of `texture` at a place given in shares of its size, between
/// the four pixels around it.
fn texel(texture: &Texture, u: f32, v: f32) -> [f32; 4] {
    let [width, height] = texture.size;
    let place = |share: f32, side: usize| {
        let at = (share * side as f32 - 0.5).clamp(0.0, side as f32 - 1.0);
        let first = at.floor() as usize;
        (first, (first + 1).min(side - 1), at.fract())
    };
    let (left, right, across) = place(u, width);
    let (top, bottom, down) = place(v, height);
    let pixel = |x: usize, y: usize| texture.pixels[y * width + x].to_array().map(f32::from);
    let mix = |one: [f32; 4], other: [f32; 4], share: f32| {
        std::array::from_fn(|at| one[at] * (1.0 - share) + other[at] * share)
    };
    let upper = mix(pixel(left, top), pixel(right, top), across);
    let lower = mix(pixel(left, bottom), pixel(right, bottom), across);
    mix(upper, lower, down)
}

/// `above`, whose colours are multiplied by how opaque it is, over `below`.
fn over(below: Color32, above: [f32; 4]) -> Color32 {
    let through = 1.0 - above[3] / 255.0;
    let below = below.to_array().map(f32::from);
    let [r, g, b, a] =
        std::array::from_fn(|at| (above[at] + below[at] * through).round().min(255.0) as u8);
    Color32::from_rgba_premultiplied(r, g, b, a)
}
