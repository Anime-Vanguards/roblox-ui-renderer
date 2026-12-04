//! The storybook's icons, drawn with egui's painter in the app's own look (theme.rs): flat shapes on a 16-point grid with
//! rounded corners, a full tone for what matters and a faint one behind it, and no outlines. A few carry a detail of their
//! own: the output icon's lines are in Studio's output colours, the profiler's tallest bar is a frame over budget in the
//! warning orange. Shapes sit on whole and half points, so they stay sharp at 1x and at any higher density.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};

use super::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Icon {
    Stories,
    Controls,
    Inspect,
    Output,
    Profiler,
    MicroProfiler,
    Reload,
    Pause,
    Play,
    Edit,
    More,
    Search,
    Folder,
    Chevron,
    Check,
    Fit,
    Image,
    Download,
    Close,
    Phone,
    PhoneLandscape,
    Tablet,
    Desktop,
    Console,
    Custom,
}

impl Icon {
    /// Every icon, in the order the icon sheet shows them (a test capture's `icons` step)
    pub const ALL: [Icon; 25] = [
        Icon::Stories,
        Icon::Controls,
        Icon::Inspect,
        Icon::Output,
        Icon::Profiler,
        Icon::MicroProfiler,
        Icon::Reload,
        Icon::Pause,
        Icon::Play,
        Icon::Edit,
        Icon::More,
        Icon::Search,
        Icon::Folder,
        Icon::Chevron,
        Icon::Check,
        Icon::Fit,
        Icon::Image,
        Icon::Download,
        Icon::Close,
        Icon::Phone,
        Icon::PhoneLandscape,
        Icon::Tablet,
        Icon::Desktop,
        Icon::Console,
        Icon::Custom,
    ];
}

/// Draws `icon` in `rect` (any square; the grid is 16 points across) in `color`, over a surface of `bg` (the cut-outs that
/// shape some icons are painted in it)
pub(crate) fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32, bg: Color32) {
    // (on the pixel grid: the shapes' whole and half points land on pixel edges and centres)
    let ppp = painter.pixels_per_point();
    let snap = |v: f32| (v * ppp).round() / ppp;
    let origin = pos2(snap(rect.left()), snap(rect.top()));
    let unit = rect.width() / 16.0;
    let g = Grid { painter, origin, unit, color, dim: color.gamma_multiply(0.42), bg };
    match icon {
        Icon::Stories => {
            // A stack of story cards, the front one with its preview and caption cut out
            g.rect(4.5, 1.5, 14.5, 10.5, 1.5, g.dim);
            g.rect(1.5, 4.5, 11.5, 14.5, 1.5, g.color);
            g.rect(3.5, 6.5, 9.5, 10.5, 0.75, g.bg);
            g.rect(3.5, 12.0, 7.0, 13.0, 0.5, g.bg);
        }
        Icon::Controls => {
            // Three sliders, each knob ringed in the surface so it stands off its track
            for (y, knob) in [(4.0, 10.5), (8.0, 5.0), (12.0, 11.5)] {
                g.rect(1.5, y - 0.75, 14.5, y + 0.75, 0.75, g.dim);
                g.rect(1.5, y - 0.75, knob, y + 0.75, 0.75, g.color);
                g.circle(knob, y, 2.75, g.bg);
                g.circle(knob, y, 2.0, g.color);
            }
        }
        Icon::Inspect => {
            // A selection's corners and the pointer in its open corner
            for (x0, y0, x1, y1) in [(1.5, 1.5, 5.5, 3.0), (1.5, 1.5, 3.0, 5.5), (10.5, 1.5, 14.5, 3.0), (13.0, 1.5, 14.5, 5.5), (1.5, 13.0, 5.5, 14.5), (1.5, 10.5, 3.0, 14.5)] {
                g.rect(x0, y0, x1, y1, 0.5, g.dim);
            }
            g.polygon(&[(6.5, 6.0), (14.0, 9.6), (10.6, 10.6), (9.6, 14.0)], g.color);
        }
        Icon::Output => {
            // A console whose lines are a print, an info line and a warning, in Studio's colours
            g.rect(1.5, 2.0, 14.5, 14.0, 2.0, g.dim);
            let tone = |c: Color32| if color.a() < 255 { c.gamma_multiply(color.a() as f32 / 255.0) } else { c };
            g.rect(3.5, 4.75, 9.5, 6.25, 0.75, g.color);
            g.rect(3.5, 7.25, 12.5, 8.75, 0.75, tone(theme::INFO));
            g.rect(3.5, 9.75, 7.5, 11.25, 0.75, tone(theme::WARNING));
        }
        Icon::Profiler => {
            // Frame times as bars against the frame budget, one frame over it
            for (x, top) in [(1.5, 8.5), (5.0, 6.5), (8.5, 9.5)] {
                g.rect(x, top, x + 2.5, 14.5, 0.75, g.color);
            }
            g.rect(12.0, 1.5, 14.5, 14.5, 0.75, if color.a() < 255 { theme::WARNING.gamma_multiply(color.a() as f32 / 255.0) } else { theme::WARNING });
            for x in [1.5, 4.5, 7.5, 10.5] {
                g.rect(x, 4.25, x + 1.75, 5.0, 0.0, g.dim);
            }
        }
        Icon::MicroProfiler => {
            // A flame chart: a frame's scopes and the scopes inside them
            g.rect(1.5, 11.5, 14.5, 14.5, 0.75, g.color);
            g.rect(1.5, 7.5, 9.0, 10.5, 0.75, g.color);
            g.rect(10.0, 7.5, 14.5, 10.5, 0.75, g.dim);
            g.rect(1.5, 3.5, 5.5, 6.5, 0.75, g.dim);
            g.rect(6.5, 3.5, 8.0, 6.5, 0.5, g.dim);
        }
        Icon::Reload => {
            // Round the circle and back to the start
            let center = g.at(8.0, 8.5);
            let radius = 5.0 * unit;
            let points: Vec<Pos2> = (0..=28)
                .map(|i| {
                    let angle = (-58.0_f32 + i as f32 * (292.0 / 28.0)).to_radians();
                    center + vec2(angle.cos(), angle.sin()) * radius
                })
                .collect();
            painter.add(Shape::line(points, Stroke::new(1.75 * unit, color)));
            g.polygon(&[(11.0, 1.5), (15.0, 4.75), (10.5, 6.75)], g.color);
        }
        Icon::Pause => {
            g.rect(3.5, 2.5, 6.5, 13.5, 1.0, g.color);
            g.rect(9.5, 2.5, 12.5, 13.5, 1.0, g.color);
        }
        Icon::Play => {
            g.polygon_soft(&[(4.0, 2.25), (13.5, 8.0), (4.0, 13.75)], g.color);
        }
        Icon::Edit => {
            // A pencil, its point to the lower left
            // (`t` points up the pencil from its point, `side` across it)
            let along = |t: f32, side: f32| -> (f32, f32) {
                let k = std::f32::consts::FRAC_1_SQRT_2;
                (2.25 + k * (t + side), 13.75 + k * (side - t))
            };
            g.polygon(&[along(0.0, 0.0), along(3.6, -1.65), along(3.6, 1.65)], g.color);
            g.polygon(&[along(4.3, -1.65), along(10.4, -1.65), along(10.4, 1.65), along(4.3, 1.65)], g.color);
            g.polygon(&[along(11.1, -1.65), along(13.4, -1.65), along(13.4, 1.65), along(11.1, 1.65)], g.dim);
        }
        Icon::More => {
            for x in [3.0, 8.0, 13.0] {
                g.circle(x, 8.0, 1.5, g.color);
            }
        }
        Icon::Search => {
            painter.circle_stroke(g.at(7.0, 7.0), 4.5 * unit, Stroke::new(1.75 * unit, color));
            g.line(&[(10.4, 10.4), (13.6, 13.6)], 2.0, g.color);
            g.circle(13.6, 13.6, 1.0, g.color);
        }
        Icon::Folder => {
            g.rect(1.5, 2.5, 7.5, 6.0, 1.0, g.dim);
            g.rect(1.5, 4.5, 14.5, 13.5, 1.5, g.color);
        }
        Icon::Chevron => g.line(&[(4.5, 6.25), (8.0, 9.75), (11.5, 6.25)], 1.75, g.color),
        Icon::Check => g.line(&[(3.0, 8.5), (6.5, 12.0), (13.0, 4.5)], 1.75, g.color),
        Icon::Fit => {
            // The preview's frame with its corners drawn out to the window's
            g.rect(4.5, 4.5, 11.5, 11.5, 1.0, g.dim);
            for (x0, y0, x1, y1) in [
                (1.5, 1.5, 5.0, 2.75),
                (1.5, 1.5, 2.75, 5.0),
                (11.0, 1.5, 14.5, 2.75),
                (13.25, 1.5, 14.5, 5.0),
                (1.5, 13.25, 5.0, 14.5),
                (1.5, 11.0, 2.75, 14.5),
                (11.0, 13.25, 14.5, 14.5),
                (13.25, 11.0, 14.5, 14.5),
            ] {
                g.rect(x0, y0, x1, y1, 0.5, g.color);
            }
        }
        Icon::Image => {
            g.rect(1.5, 2.5, 14.5, 13.5, 2.0, g.dim);
            g.polygon(&[(3.0, 12.0), (7.0, 6.5), (10.25, 12.0)], g.color);
            g.polygon(&[(7.75, 12.0), (10.75, 8.5), (13.0, 12.0)], g.color);
            g.circle(11.0, 5.5, 1.5, g.color);
        }
        Icon::Download => {
            g.rect(7.0, 1.5, 9.0, 8.5, 0.75, g.color);
            g.polygon(&[(4.0, 7.0), (12.0, 7.0), (8.0, 11.5)], g.color);
            g.rect(1.5, 12.5, 14.5, 14.5, 1.0, g.dim);
        }
        Icon::Close => {
            g.line(&[(4.0, 4.0), (12.0, 12.0)], 1.75, g.color);
            g.line(&[(12.0, 4.0), (4.0, 12.0)], 1.75, g.color);
        }
        Icon::Phone => {
            g.rect(4.0, 1.0, 12.0, 15.0, 2.25, g.color);
            g.rect(5.5, 3.25, 10.5, 12.75, 0.75, g.bg);
            g.rect(7.0, 13.5, 9.0, 14.25, 0.375, g.bg);
        }
        Icon::PhoneLandscape => {
            g.rect(1.0, 4.0, 15.0, 12.0, 2.25, g.color);
            g.rect(3.25, 5.5, 12.75, 10.5, 0.75, g.bg);
            g.rect(13.5, 7.0, 14.25, 9.0, 0.375, g.bg);
        }
        Icon::Tablet => {
            g.rect(1.5, 2.0, 14.5, 14.0, 2.0, g.color);
            g.rect(3.0, 3.5, 13.0, 12.5, 0.75, g.bg);
        }
        Icon::Desktop => {
            g.rect(1.0, 2.0, 15.0, 11.5, 1.5, g.color);
            g.rect(2.5, 3.5, 13.5, 10.0, 0.5, g.bg);
            g.rect(7.0, 11.5, 9.0, 13.5, 0.0, g.dim);
            g.rect(4.5, 13.0, 11.5, 14.5, 0.75, g.color);
        }
        Icon::Console => {
            // A gamepad: its D-pad and two buttons cut out
            g.rect(0.75, 4.0, 15.25, 12.5, 4.25, g.color);
            g.rect(3.0, 7.5, 7.0, 9.0, 0.375, g.bg);
            g.rect(4.25, 6.25, 5.75, 10.25, 0.375, g.bg);
            g.circle(11.0, 6.9, 1.1, g.bg);
            g.circle(12.6, 9.4, 1.1, g.bg);
        }
        Icon::Custom => {
            // A size of one's own: a dashed frame and the handle that drags it
            for (x0, y0, x1, y1) in [
                (1.5, 1.5, 4.5, 3.0),
                (6.5, 1.5, 9.5, 3.0),
                (11.5, 1.5, 14.5, 3.0),
                (1.5, 1.5, 3.0, 4.5),
                (1.5, 6.5, 3.0, 9.5),
                (1.5, 11.5, 3.0, 14.5),
                (1.5, 13.0, 4.5, 14.5),
                (6.5, 13.0, 8.5, 14.5),
                (13.0, 1.5, 14.5, 4.5),
                (13.0, 6.5, 14.5, 8.5),
            ] {
                g.rect(x0, y0, x1, y1, 0.375, g.dim);
            }
            g.polygon(&[(14.5, 10.5), (14.5, 14.5), (10.5, 14.5)], g.color);
        }
    }
}

/// The 16-point grid an icon is drawn on
struct Grid<'a> {
    painter: &'a Painter,
    origin: Pos2,
    unit: f32,
    color: Color32,
    dim: Color32,
    bg: Color32,
}

impl Grid<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.origin + Vec2::new(x, y) * self.unit
    }

    fn rect(&self, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32, color: Color32) {
        self.painter.rect_filled(Rect::from_min_max(self.at(x0, y0), self.at(x1, y1)), radius * self.unit, color);
    }

    fn circle(&self, x: f32, y: f32, radius: f32, color: Color32) {
        self.painter.circle_filled(self.at(x, y), radius * self.unit, color);
    }

    fn polygon(&self, points: &[(f32, f32)], color: Color32) {
        let points = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        self.painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    }

    /// A polygon whose corners are softened by a thin edge of its own colour
    fn polygon_soft(&self, points: &[(f32, f32)], color: Color32) {
        let points = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        self.painter.add(Shape::convex_polygon(points, color, Stroke::new(1.25 * self.unit, color)));
    }

    fn line(&self, points: &[(f32, f32)], width: f32, color: Color32) {
        let points: Vec<Pos2> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        // (round ends: a dot at each, the stroke's own ends being square)
        for point in [points[0], points[points.len() - 1]] {
            self.painter.circle_filled(point, width * self.unit / 2.0, color);
        }
        self.painter.add(Shape::line(points, Stroke::new(width * self.unit, color)));
    }
}
