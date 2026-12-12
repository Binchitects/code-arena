use anyhow::{anyhow, Result};
use floem_renderer::swash::SwashScaler;
use floem_renderer::text::{CacheKey, SwashContent, TextLayout};
use floem_renderer::tiny_skia::{
    self, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, MaskType, Paint, Path,
    PathBuilder, Pattern, Pixmap, RadialGradient, Shader, SpreadMode, Stroke, Transform,
};
use floem_renderer::Img;
use floem_renderer::Renderer;
use peniko::kurbo::{self, PathEl, Size, Vec2};
use peniko::{
    kurbo::{Affine, Point, Rect, Shape},
    BrushRef, Color, GradientKind,
};
use softbuffer::{Context, Surface};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;
use tiny_skia::{LineCap, LineJoin};

macro_rules! try_ret {
    ($e:expr) => {
        if let Some(e) = $e {
            e
        } else {
            return;
        }
    };
}

struct Glyph {
    pixmap: Pixmap,
    left: f32,
    top: f32,
}

#[derive(PartialEq, Clone, Copy)]
struct CacheColor(bool);

pub struct TinySkiaRenderer<W> {
    #[allow(unused)]
    context: Context<W>,
    surface: Surface<W, W>,
    pixmap: Pixmap,
    mask: Mask,
    scale: f64,
    transform: Affine,
    clip: Option<Rect>,
    /// Code Arena: what the mask holds, when it is a clip's rectangle ([`Masked`]): a clip set again as it is (each
    /// view painted gives the clip back to its parent's, a thread's hundreds of items too) clears and fills the
    /// mask, as large as the window, no more.
    masked: Option<Masked>,

    /// The cache color value set for cache entries accessed this frame.
    cache_color: CacheColor,

    image_cache: HashMap<Vec<u8>, (CacheColor, Rc<Pixmap>)>,
    #[allow(clippy::type_complexity)]
    glyph_cache: HashMap<(CacheKey, Color), (CacheColor, Option<Rc<Glyph>>)>,
    swash_scaler: SwashScaler,
}

impl<W: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle>
    TinySkiaRenderer<W>
{
    pub fn new(window: W, width: u32, height: u32, scale: f64, font_embolden: f32) -> Result<Self>
    where
        W: Clone,
    {
        let context = Context::new(window.clone())
            .map_err(|err| anyhow!("unable to create context: {}", err))?;
        let mut surface = Surface::new(&context, window)
            .map_err(|err| anyhow!("unable to create surface: {}", err))?;
        surface
            .resize(
                NonZeroU32::new(width).unwrap_or(NonZeroU32::new(1).unwrap()),
                NonZeroU32::new(height).unwrap_or(NonZeroU32::new(1).unwrap()),
            )
            .map_err(|_| anyhow!("failed to resize surface"))?;

        let pixmap =
            Pixmap::new(width, height).ok_or_else(|| anyhow!("unable to create pixmap"))?;

        let mask = Mask::new(width, height).ok_or_else(|| anyhow!("unable to create mask"))?;

        Ok(Self {
            context,
            surface,
            pixmap,
            mask,
            scale,
            transform: Affine::IDENTITY,
            clip: None,
            masked: None,
            cache_color: CacheColor(false),
            image_cache: Default::default(),
            glyph_cache: Default::default(),
            swash_scaler: SwashScaler::new(font_embolden),
        })
    }

    pub fn resize(&mut self, width: u32, height: u32, scale: f64) {
        if width != self.pixmap.width() || height != self.pixmap.width() {
            self.surface
                .resize(
                    NonZeroU32::new(width).unwrap_or(NonZeroU32::new(1).unwrap()),
                    NonZeroU32::new(height).unwrap_or(NonZeroU32::new(1).unwrap()),
                )
                .expect("failed to resize surface");
            self.pixmap = Pixmap::new(width, height).expect("unable to create pixmap");
            self.mask = Mask::new(width, height).expect("unable to create mask");
        }
        self.masked = None;
        self.scale = scale;
    }

    pub fn set_scale(&mut self, scale: f64) {
        self.scale = scale;
    }

    pub const fn scale(&self) -> f64 {
        self.scale
    }

    pub fn size(&self) -> Size {
        Size::new(self.pixmap.width() as f64, self.pixmap.height() as f64)
    }
}

/// Code Arena: what of a rectangle to fill under a clip.
#[derive(Debug, PartialEq)]
enum Clipped {
    /// Its piece inside the clip, in its own coordinates (no clip, or a transform that keeps it a rectangle).
    Inside(Rect),
    /// Filled through the clip's mask (a transform that turns it).
    Masked,
    /// Nothing of it is inside the clip.
    Out,
}

/// Code Arena: a rectangle under the clip (the box it covers once transformed, as `clip` keeps it). Cut to the
/// clip's box when the transform only moves and scales, which costs no more than filling it whole (a mask costs
/// a read of it for each pixel filled).
fn clipped(rect: Rect, transform: Affine, clip: Option<Rect>) -> Clipped {
    let Some(clip) = clip else {
        return Clipped::Inside(rect);
    };
    let [a, b, c, d, _, _] = transform.as_coeffs();
    if b != 0.0 || c != 0.0 || a == 0.0 || d == 0.0 {
        return Clipped::Masked;
    }
    let inside = rect.intersect(transform.inverse().transform_rect_bbox(clip));
    if inside.width() <= 0.0 || inside.height() <= 0.0 {
        Clipped::Out
    } else {
        Clipped::Inside(inside)
    }
}

/// Code Arena: the box a soft fill is drawn from (a rectangle or a rounded one), and its corners' radius.
fn soft_box(shape: &impl Shape) -> Option<(Rect, f64)> {
    match (shape.as_rect(), shape.as_rounded_rect()) {
        (Some(rect), _) => Some((rect, 0.0)),
        (None, Some(r)) => Some((r.rect(), r.radii().top_left)),
        _ => None,
    }
}

/// Code Arena: how much of a blurred fill's colour is left `d` outside its box's edge (negative: inside it), when it
/// fades over `reach` on each side of the edge: all of it inside, half at the edge, none beyond.
fn shade(d: f64, reach: f64) -> f64 {
    let t = ((d + reach) / (2.0 * reach)).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Code Arena: a clip's rectangle as the mask holds it: its box on the pixmap, its corners' radii and how much the
/// transform scales them. One under a transform that turns it is not kept (its mask is made again each time).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Masked {
    at: Rect,
    radii: [f64; 4],
    scale: [f64; 2],
}

impl Masked {
    fn of(shape: &impl Shape, transform: Affine, scale: f64) -> Option<Self> {
        let (rect, radii) = match (shape.as_rect(), shape.as_rounded_rect()) {
            (Some(rect), _) => (rect, [0.0; 4]),
            (None, Some(r)) => {
                let k = r.radii();
                (r.rect(), [k.top_left, k.top_right, k.bottom_right, k.bottom_left])
            }
            _ => return None,
        };
        let [a, b, c, d, _, _] = transform.as_coeffs();
        if b != 0.0 || c != 0.0 {
            return None;
        }
        let at = (Affine::scale(scale) * transform).transform_rect_bbox(rect);
        Some(Self { at, radii, scale: [a * scale, d * scale] })
    }

    /// Whether the mask made for `other` is this one: the same box to a millionth of a pixel (a clip given back
    /// through other transforms is summed in another order), the same corners.
    fn same(&self, other: &Self) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let (s, o) = (self.at, other.at);
        near(s.x0, o.x0)
            && near(s.y0, o.y0)
            && near(s.x1, o.x1)
            && near(s.y1, o.y1)
            && self.radii == other.radii
            && near(self.scale[0], other.scale[0])
            && near(self.scale[1], other.scale[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shadow_fades_from_its_middle_to_nothing() {
        assert_eq!(shade(-8.0, 8.0), 1.0);
        assert_eq!(shade(0.0, 8.0), 0.5);
        assert_eq!(shade(8.0, 8.0), 0.0);
        assert_eq!(shade(20.0, 8.0), 0.0);
        assert!((-7..8).all(|d| shade(f64::from(d), 8.0) > shade(f64::from(d + 1), 8.0)));
    }

    #[test]
    fn a_clip_given_back_through_other_transforms_is_the_mask_it_was() {
        // A scroll view's clip at its place, then given back by a view two levels in (the clip moved with it).
        let clip = Rect::new(900.0, 60.0, 1270.0, 700.0);
        let at = Affine::translate((0.1, 0.2));
        let set = Masked::of(&clip.to_rounded_rect(0.0), at, 1.0).expect("a rectangle");
        let (by, again) = (Vec2::new(16.0, -2400.3), Vec2::new(0.0, 812.7));
        let inner = at * Affine::translate(by) * Affine::translate(again);
        let back = (clip - by - again).to_rounded_rect(0.0);
        assert!(set.same(&Masked::of(&back, inner, 1.0).expect("a rectangle")));
        // Moved by a pixel, other corners, another scale, turned: another mask.
        let moved = Masked::of(&(clip + Vec2::new(0.0, 1.0)).to_rounded_rect(0.0), at, 1.0).expect("a rectangle");
        assert!(!set.same(&moved));
        assert!(!set.same(&Masked::of(&clip.to_rounded_rect(4.0), at, 1.0).expect("a rectangle")));
        assert!(!set.same(&Masked::of(&clip, at, 2.0).expect("a rectangle")));
        assert_eq!(Masked::of(&clip, Affine::rotate(0.5), 1.0), None);
        assert_eq!(Masked::of(&kurbo::Circle::new((0.0, 0.0), 4.0), at, 1.0), None);
    }

    #[test]
    fn a_rectangle_is_cut_to_the_clip() {
        let r = Rect::new(0.0, 0.0, 100.0, 20.0);
        assert_eq!(clipped(r, Affine::IDENTITY, None), Clipped::Inside(r), "no clip: whole");
        // A tab 100 px wide scrolled to x -30, in a strip that begins at x 40: only its last 30 px are filled.
        let moved = Affine::translate((-30.0, 10.0));
        let strip = Rect::new(40.0, 10.0, 300.0, 30.0);
        assert_eq!(clipped(r, moved, Some(strip)), Clipped::Inside(Rect::new(70.0, 0.0, 100.0, 20.0)));
        assert_eq!(clipped(r, Affine::translate((-200.0, 10.0)), Some(strip)), Clipped::Out, "wholly out of sight");
        let scaled = Affine::scale(2.0);
        assert_eq!(
            clipped(r, scaled, Some(Rect::new(20.0, 0.0, 60.0, 40.0))),
            Clipped::Inside(Rect::new(10.0, 0.0, 30.0, 20.0))
        );
        assert_eq!(clipped(r, Affine::rotate(0.5), Some(strip)), Clipped::Masked);
    }
}

fn to_color(color: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(color.r, color.g, color.b, color.a)
}

fn to_point(point: Point) -> tiny_skia::Point {
    tiny_skia::Point::from_xy(point.x as f32, point.y as f32)
}

impl<W: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle> TinySkiaRenderer<W> {
    /// Code Arena: a box shadow: the middle filled once, then thin rings out over the fade, each fainter than the
    /// one inside it. The rings cover only the edge, so it costs about what the hard fill did.
    fn fill_soft(&mut self, rect: Rect, radius: f64, color: Color, blur: f64) {
        let reach = (blur / 2.0).min(rect.width().min(rect.height()) / 2.0);
        if reach <= 0.0 {
            return;
        }
        let rounded = |d: f64| rect.inflate(d, d).to_rounded_rect((radius + d).max(0.0));
        self.fill(&rounded(-reach), color, 0.0);
        let rings = (2.0 * reach * self.scale).ceil().clamp(1.0, 24.0);
        let step = 2.0 * reach / rings;
        for i in 0..rings as u32 {
            let d = -reach + (f64::from(i) + 0.5) * step;
            let a = (f64::from(color.a) * shade(d, reach)).round() as u8;
            if a > 0 {
                let ring = Color::rgba8(color.r, color.g, color.b, a);
                self.stroke(&rounded(d), ring, &peniko::kurbo::Stroke::new(step));
            }
        }
    }
}

impl<W> TinySkiaRenderer<W> {
    fn shape_to_path(&self, shape: &impl Shape) -> Option<Path> {
        let mut builder = PathBuilder::new();
        for element in shape.path_elements(0.1) {
            match element {
                PathEl::ClosePath => builder.close(),
                PathEl::MoveTo(p) => builder.move_to(p.x as f32, p.y as f32),
                PathEl::LineTo(p) => builder.line_to(p.x as f32, p.y as f32),
                PathEl::QuadTo(p1, p2) => {
                    builder.quad_to(p1.x as f32, p1.y as f32, p2.x as f32, p2.y as f32)
                }
                PathEl::CurveTo(p1, p2, p3) => builder.cubic_to(
                    p1.x as f32,
                    p1.y as f32,
                    p2.x as f32,
                    p2.y as f32,
                    p3.x as f32,
                    p3.y as f32,
                ),
            }
        }
        builder.finish()
    }

    fn brush_to_paint<'b>(&self, brush: impl Into<BrushRef<'b>>) -> Option<Paint<'static>> {
        let shader = match brush.into() {
            BrushRef::Solid(c) => Shader::SolidColor(to_color(c)),
            BrushRef::Gradient(g) => {
                let stops = g
                    .stops
                    .iter()
                    .map(|s| GradientStop::new(s.offset, to_color(s.color)))
                    .collect();
                match g.kind {
                    GradientKind::Linear { start, end } => LinearGradient::new(
                        to_point(start),
                        to_point(end),
                        stops,
                        SpreadMode::Pad,
                        Transform::identity(),
                    )?,
                    GradientKind::Radial {
                        start_center,
                        start_radius: _,
                        end_center,
                        end_radius,
                    } => {
                        // FIXME: Doesn't use `start_radius`
                        RadialGradient::new(
                            to_point(start_center),
                            to_point(end_center),
                            end_radius,
                            stops,
                            SpreadMode::Pad,
                            Transform::identity(),
                        )?
                    }
                    GradientKind::Sweep { .. } => return None,
                }
            }
            BrushRef::Image(_) => return None,
        };
        Some(Paint {
            shader,
            ..Default::default()
        })
    }

    /// Transform a `Rect`, applying `self.transform`, into a `tiny_skia::Rect` and
    /// residual transform.
    fn rect(&self, rect: Rect) -> Option<tiny_skia::Rect> {
        tiny_skia::Rect::from_ltrb(
            rect.x0 as f32,
            rect.y0 as f32,
            rect.x1 as f32,
            rect.y1 as f32,
        )
    }

    fn clip_rect(&self, rect: tiny_skia::Rect) -> Option<tiny_skia::Rect> {
        let clip = if let Some(clip) = self.clip {
            clip
        } else {
            return Some(rect);
        };
        let clip = self.rect(clip.scale_from_origin(self.scale))?;
        clip.intersect(&rect)
    }

    /// Renders the pixmap at the position and transforms it with the given transform.
    fn render_pixmap_direct(&mut self, pixmap: &Pixmap, x: f32, y: f32, transform: kurbo::Affine) {
        let rect = try_ret!(tiny_skia::Rect::from_xywh(
            x,
            y,
            pixmap.width() as f32,
            pixmap.height() as f32,
        ));
        let paint = Paint {
            shader: Pattern::new(
                pixmap.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Nearest,
                1.0,
                Transform::from_translate(x, y),
            ),
            ..Default::default()
        };

        let transform = transform.as_coeffs();
        let scale = self.scale as f32;
        let transform = Transform::from_row(
            transform[0] as f32,
            transform[1] as f32,
            transform[2] as f32,
            transform[3] as f32,
            transform[4] as f32,
            transform[5] as f32,
        )
        .post_scale(scale, scale);
        if let Some(rect) = self.clip_rect(rect) {
            self.pixmap.fill_rect(rect, &paint, transform, None);
        }
    }

    fn render_pixmap_rect(&mut self, pixmap: &Pixmap, rect: tiny_skia::Rect) {
        let paint = Paint {
            shader: Pattern::new(
                pixmap.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Bilinear,
                1.0,
                Transform::from_scale(
                    rect.width() / pixmap.width() as f32,
                    rect.height() / pixmap.height() as f32,
                ),
            ),
            ..Default::default()
        };

        self.pixmap.fill_rect(
            rect,
            &paint,
            self.current_transform(),
            self.clip.is_some().then_some(&self.mask),
        );
    }

    fn render_pixmap_paint(
        &mut self,
        pixmap: &Pixmap,
        rect: tiny_skia::Rect,
        paint: Option<Paint<'static>>,
    ) {
        let paint = if let Some(paint) = paint {
            paint
        } else {
            return self.render_pixmap_rect(pixmap, rect);
        };

        let mut fill = try_ret!(Pixmap::new(pixmap.width(), pixmap.height()));
        fill.fill_rect(
            try_ret!(tiny_skia::Rect::from_xywh(
                0.0,
                0.0,
                pixmap.width() as f32,
                pixmap.height() as f32
            )),
            &paint,
            Transform::identity(),
            None,
        );

        let mask = Mask::from_pixmap(pixmap.as_ref(), MaskType::Alpha);
        fill.apply_mask(&mask);

        self.render_pixmap_rect(&fill, rect);
    }

    fn current_transform(&self) -> Transform {
        let transform = self.transform.as_coeffs();
        let scale = self.scale as f32;
        Transform::from_row(
            transform[0] as f32,
            transform[1] as f32,
            transform[2] as f32,
            transform[3] as f32,
            transform[4] as f32,
            transform[5] as f32,
        )
        .post_scale(scale, scale)
    }

    fn cache_glyph(&mut self, cache_key: CacheKey, color: Color) -> Option<Rc<Glyph>> {
        if let Some((color, glyph)) = self.glyph_cache.get_mut(&(cache_key, color)) {
            *color = self.cache_color;
            return glyph.clone();
        }

        let image = self.swash_scaler.get_image(cache_key)?;

        let result = if image.placement.width == 0 || image.placement.height == 0 {
            // We can't create an empty `Pixmap`
            None
        } else {
            let mut pixmap = Pixmap::new(image.placement.width, image.placement.height)?;

            if image.content == SwashContent::Mask {
                for (a, &alpha) in pixmap.pixels_mut().iter_mut().zip(image.data.iter()) {
                    *a = tiny_skia::Color::from_rgba8(color.r, color.g, color.b, alpha)
                        .premultiply()
                        .to_color_u8();
                }
            } else if image.content == SwashContent::Color {
                for (a, b) in pixmap.pixels_mut().iter_mut().zip(image.data.chunks(4)) {
                    *a = tiny_skia::Color::from_rgba8(b[0], b[1], b[2], b[3])
                        .premultiply()
                        .to_color_u8();
                }
            } else {
                return None;
            }

            Some(Rc::new(Glyph {
                pixmap,
                left: image.placement.left as f32,
                top: image.placement.top as f32,
            }))
        };

        self.glyph_cache
            .insert((cache_key, color), (self.cache_color, result.clone()));

        result
    }
}

impl<W: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle> Renderer
    for TinySkiaRenderer<W>
{
    fn begin(&mut self, _capture: bool) {
        self.transform = Affine::IDENTITY;
        self.pixmap.fill(tiny_skia::Color::WHITE);
        self.clip = None;
    }

    fn stroke<'b, 's>(
        &mut self,
        shape: &impl Shape,
        brush: impl Into<BrushRef<'b>>,
        stroke: &'s peniko::kurbo::Stroke,
    ) {
        let paint = try_ret!(self.brush_to_paint(brush));
        let path = try_ret!(self.shape_to_path(shape));
        let line_cap = match stroke.end_cap {
            peniko::kurbo::Cap::Butt => LineCap::Butt,
            peniko::kurbo::Cap::Square => LineCap::Square,
            peniko::kurbo::Cap::Round => LineCap::Round,
        };
        let line_join = match stroke.join {
            peniko::kurbo::Join::Bevel => LineJoin::Bevel,
            peniko::kurbo::Join::Miter => LineJoin::Miter,
            peniko::kurbo::Join::Round => LineJoin::Round,
        };
        // TODO: Finish dash
        let stroke = Stroke {
            width: stroke.width as f32,
            miter_limit: stroke.miter_limit as f32,
            line_cap,
            line_join,
            dash: None,
        };
        self.pixmap.stroke_path(
            &path,
            &paint,
            &stroke,
            self.current_transform(),
            self.clip.is_some().then_some(&self.mask),
        );
    }

    fn fill<'b>(&mut self, shape: &impl Shape, brush: impl Into<BrushRef<'b>>, blur_radius: f64) {
        let brush: BrushRef<'b> = brush.into();
        // Code Arena: a blurred fill (a box shadow) is drawn soft. It was filled hard, a slab under a floating part.
        if let (true, &BrushRef::Solid(color), Some((rect, radius))) =
            (blur_radius > 0.0, &brush, soft_box(shape))
        {
            self.fill_soft(rect, radius, color, blur_radius);
            return;
        }

        let paint = try_ret!(self.brush_to_paint(brush));
        if let Some(rect) = shape.as_rect() {
            // Code Arena: a rectangle is clipped as every other shape is. It was filled whole, so the tabs a strip
            // scrolls out of sight to the left were painted over the parts beside it (the side bar's title).
            let (rect, mask) = match clipped(rect, self.transform, self.clip) {
                Clipped::Inside(rect) => (rect, None),
                Clipped::Masked => (rect, Some(&self.mask)),
                Clipped::Out => return,
            };
            let rect = try_ret!(self.rect(rect));
            self.pixmap
                .fill_rect(rect, &paint, self.current_transform(), mask);
        } else {
            let path = try_ret!(self.shape_to_path(shape));
            self.pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                self.current_transform(),
                self.clip.is_some().then_some(&self.mask),
            );
        }
    }

    fn draw_text(&mut self, layout: &TextLayout, pos: impl Into<Point>) {
        let offset = self.transform.translation();
        let pos: Point = pos.into();
        let clip = self.clip;

        let transform = self.transform
            * Affine::translate(Vec2::new(-offset.x, -offset.y))
            * Affine::scale(1.0 / self.scale);

        for line in layout.layout_runs() {
            if let Some(rect) = clip {
                let y = pos.y + offset.y + line.line_y as f64;
                if y + (line.line_height as f64) < rect.y0 {
                    continue;
                }
                if y - (line.line_height as f64) > rect.y1 {
                    break;
                }
            }
            'line_loop: for glyph_run in line.glyphs {
                let x = glyph_run.x + pos.x as f32 + offset.x as f32;
                let y = line.line_y + pos.y as f32 + offset.y as f32;
                if let Some(rect) = clip {
                    if ((x + glyph_run.w) as f64) < rect.x0 {
                        continue;
                    } else if x as f64 > rect.x1 {
                        break 'line_loop;
                    }
                }

                let glyph_x = x * self.scale as f32;
                let glyph_y = (y * self.scale as f32).round();
                let font_size = (glyph_run.font_size * self.scale as f32).round() as u32;

                let (cache_key, new_x, new_y) = CacheKey::new(
                    glyph_run.font_id,
                    glyph_run.glyph_id,
                    font_size as f32,
                    (glyph_x, glyph_y),
                    glyph_run.cache_key_flags,
                );

                let color = glyph_run
                    .color_opt
                    .map_or(Color::BLACK, |c| Color::rgba8(c.r(), c.g(), c.b(), c.a()));

                let pixmap = self.cache_glyph(cache_key, color);
                if let Some(glyph) = pixmap {
                    self.render_pixmap_direct(
                        &glyph.pixmap,
                        new_x as f32 + glyph.left,
                        new_y as f32 - glyph.top,
                        transform,
                    );
                }
            }
        }
    }

    fn draw_img(&mut self, img: Img<'_>, rect: Rect) {
        let rect = try_ret!(self.rect(rect));
        if let Some((color, pixmap)) = self.image_cache.get_mut(img.hash) {
            *color = self.cache_color;
            let pixmap = pixmap.clone();
            self.render_pixmap_rect(&pixmap, rect);
            return;
        }

        let image_data = img.img.data.data();
        let mut pixmap = try_ret!(Pixmap::new(img.img.width, img.img.height));
        for (a, b) in pixmap
            .pixels_mut()
            .iter_mut()
            .zip(image_data.chunks_exact(4))
        {
            *a = tiny_skia::Color::from_rgba8(b[0], b[1], b[2], b[3])
                .premultiply()
                .to_color_u8();
        }

        self.render_pixmap_rect(&pixmap, rect);

        self.image_cache
            .insert(img.hash.to_owned(), (self.cache_color, Rc::new(pixmap)));
    }

    fn draw_svg<'b>(
        &mut self,
        svg: floem_renderer::Svg<'b>,
        rect: Rect,
        brush: Option<impl Into<BrushRef<'b>>>,
    ) {
        let width = (rect.width() * self.scale).round() as u32;
        let height = (rect.height() * self.scale).round() as u32;

        let rect = try_ret!(self.rect(rect));

        let paint = brush.and_then(|brush| self.brush_to_paint(brush));

        if let Some((color, pixmap)) = self.image_cache.get_mut(svg.hash) {
            *color = self.cache_color;
            let pixmap = pixmap.clone();
            self.render_pixmap_paint(&pixmap, rect, paint);
            return;
        }

        let mut pixmap = try_ret!(tiny_skia::Pixmap::new(width, height));
        // let rtree = resvg::Tree::from_usvg(svg.tree);
        let svg_transform = tiny_skia::Transform::from_scale(
            width as f32 / svg.tree.size().width(),
            height as f32 / svg.tree.size().height(),
        );
        resvg::render(svg.tree, svg_transform, &mut pixmap.as_mut());

        self.render_pixmap_paint(&pixmap, rect, paint);

        self.image_cache
            .insert(svg.hash.to_owned(), (self.cache_color, Rc::new(pixmap)));
    }

    fn transform(&mut self, transform: Affine) {
        self.transform = transform;
    }

    fn set_z_index(&mut self, _z_index: i32) {
        // FIXME: Remove this method?
    }

    fn clip(&mut self, shape: &impl Shape) {
        let rect = if let Some(rect) = shape.as_rect() {
            rect
        } else if let Some(rect) = shape.as_rounded_rect() {
            rect.rect()
        } else {
            shape.bounding_box()
        };

        let p0 = self.transform * Point::new(rect.x0, rect.y0);
        let p1 = self.transform * Point::new(rect.x1, rect.y0);
        let p2 = self.transform * Point::new(rect.x0, rect.y1);
        let p3 = self.transform * Point::new(rect.x1, rect.y1);
        // Find the bounding box of transformed points
        let x0 = p0.x.min(p1.x).min(p2.x).min(p3.x);
        let y0 = p0.y.min(p1.y).min(p2.y).min(p3.y);
        let x1 = p0.x.max(p1.x).max(p2.x).max(p3.x);
        let y1 = p0.y.max(p1.y).max(p2.y).max(p3.y);

        self.clip = Some(Rect::new(x0, y0, x1, y1));

        let masked = Masked::of(shape, self.transform, self.scale);
        if masked.is_some_and(|m| self.masked.is_some_and(|was| was.same(&m))) {
            return;
        }
        self.masked = None;
        self.mask.clear();
        let path = try_ret!(self.shape_to_path(shape));
        self.mask
            .fill_path(&path, FillRule::Winding, false, self.current_transform());
        self.masked = masked;
    }

    fn clear_clip(&mut self) {
        self.clip = None;
    }

    fn finish(&mut self) -> Option<peniko::Image> {
        // Remove cache entries which were not accessed.
        self.image_cache.retain(|_, (c, _)| *c == self.cache_color);
        self.glyph_cache.retain(|_, (c, _)| *c == self.cache_color);
        if floem_renderer::memdiag::on() {
            use floem_renderer::memdiag as m;
            use std::sync::atomic::Ordering::Relaxed;
            let bytes = |p: &Pixmap| (p.width() * p.height() * 4) as i64;
            m::GLYPH_ENTRIES.store(self.glyph_cache.len() as i64, Relaxed);
            m::GLYPH_BYTES.store(self.glyph_cache.values().filter_map(|(_, g)| g.as_ref()).map(|g| bytes(&g.pixmap)).sum(), Relaxed);
            m::IMAGE_ENTRIES.store(self.image_cache.len() as i64, Relaxed);
            m::IMAGE_BYTES.store(self.image_cache.values().map(|(_, p)| bytes(p)).sum(), Relaxed);
        }

        // Swap the cache color.
        self.cache_color = CacheColor(!self.cache_color.0);

        let mut buffer = self
            .surface
            .buffer_mut()
            .expect("failed to get the surface buffer");

        // Copy from `tiny_skia::Pixmap` to the format specified by `softbuffer::Buffer`.
        for (out_pixel, pixel) in (buffer.iter_mut()).zip(self.pixmap.pixels().iter()) {
            *out_pixel =
                (pixel.red() as u32) << 16 | (pixel.green() as u32) << 8 | (pixel.blue() as u32);
        }

        buffer
            .present()
            .expect("failed to present the surface buffer");

        None
    }
}
