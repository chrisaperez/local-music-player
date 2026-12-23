//! Vector icons. The transport icons and the heart are SVG paths;
//! the rest are drawn by hand.

use egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Prev,
    Next,
    Shuffle,
    Repeat,
    RepeatOne,
    /// The outline heart.
    Heart,
    HeartFilled,
    Volume,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    Sun,
    /// The half-filled circle of "match system".
    Half,
    Moon,
    Clock,
    Queue,
    Search,
    Close,
}

/// Paints `icon` in the square `rect` (the SVG's 24 x 24 box).
pub fn paint(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    let s = rect.width() / 24.0;
    let pen = Pen {
        painter,
        origin: rect.min,
        s,
        color,
    };
    match icon {
        Icon::Play => pen.fill("M8 5v14l11-7z"),
        Icon::Pause => {
            pen.fill("M6 5h4v14H6z");
            pen.fill("M14 5h4v14h-4z");
        }
        Icon::Prev => {
            pen.fill("M8 6h2v12H8z");
            pen.fill("M19 6v12l-9-6z");
        }
        Icon::Next => {
            pen.fill("M14 6h2v12h-2z");
            pen.fill("M5 6v12l9-6z");
        }
        Icon::Shuffle => {
            for d in [
                "M16 3h5v5",
                "M4 20L21 3",
                "M21 16v5h-5",
                "M15 15l6 6",
                "M4 4l5 5",
            ] {
                pen.stroke(d, 2.0);
            }
        }
        Icon::Repeat | Icon::RepeatOne => {
            for d in [
                "M17 1l4 4-4 4",
                "M3 11V9a4 4 0 0 1 4-4h14",
                "M7 23l-4-4 4-4",
                "M21 13v2a4 4 0 0 1-4 4H3",
            ] {
                pen.stroke(d, 2.0);
            }
            if icon == Icon::RepeatOne {
                pen.stroke("M10.5 10.5l2-1.5v6", 1.3);
            }
        }
        Icon::Heart | Icon::HeartFilled => {
            let d = "M12 20.5s-7.2-4.6-9.6-8.4C.7 9.4 2 5.6 5.4 4.6c2.3-.7 4.7.4 6.6 2.6 \
                     1.9-2.2 4.3-3.3 6.6-2.6 3.4 1 4.7 4.8 3 7.5-2.4 3.8-9.6 8.4-9.6 8.4z";
            if icon == Icon::HeartFilled {
                pen.fill(d);
            }
            pen.stroke(d, 1.8);
        }
        Icon::Volume => {
            pen.fill("M4 9v6h4l5 4V5L8 9H4z");
            pen.stroke("M16.5 8.8a4.5 4.5 0 0 1 0 6.4", 1.8);
            pen.stroke("M19 6.5a8 8 0 0 1 0 11", 1.8);
        }
        Icon::ChevronLeft => pen.stroke("M15 18l-6-6 6-6", 2.2),
        Icon::ChevronRight => pen.stroke("M9 18l6-6-6-6", 2.2),
        Icon::ChevronDown => pen.stroke("M6 9l6 6 6-6", 2.2),
        Icon::Sun => {
            painter.circle_filled(rect.center(), 4.6 * s, color);
            for i in 0..8 {
                let angle = i as f32 * std::f32::consts::TAU / 8.0;
                let dir = Vec2::angled(angle);
                painter.line_segment(
                    [
                        rect.center() + dir * 7.6 * s,
                        rect.center() + dir * 11.0 * s,
                    ],
                    Stroke::new(1.8 * s, color),
                );
            }
        }
        Icon::Half => {
            painter.circle_stroke(rect.center(), 9.0 * s, Stroke::new(1.8 * s, color));
            pen.fill("M12 3a9 9 0 0 0 0 18z");
        }
        // The thin outline of the "☾" glyph.
        Icon::Moon => pen.stroke("M17 4.5A8 8 0 1 0 17 19.5A9 9 0 0 1 17 4.5Z", 1.4),
        Icon::Clock => {
            painter.circle_stroke(rect.center(), 8.0 * s, Stroke::new(2.4 * s, color));
            pen.stroke("M12 7.5v4.5h4.5", 2.4);
        }
        Icon::Queue => {
            for d in ["M4 6h16", "M4 12h16", "M4 18h16"] {
                pen.stroke(d, 2.0);
            }
        }
        Icon::Search => {
            painter.circle_stroke(
                pen.at(vec2(14.0, 10.0)),
                6.0 * s,
                Stroke::new(2.0 * s, color),
            );
            pen.stroke("M9.6 14.4L4 20", 2.0);
        }
        Icon::Close => {
            pen.stroke("M6 6l12 12", 2.0);
            pen.stroke("M18 6L6 18", 2.0);
        }
    }
}

struct Pen<'a> {
    painter: &'a Painter,
    origin: Pos2,
    s: f32,
    color: Color32,
}

impl Pen<'_> {
    fn at(&self, p: Vec2) -> Pos2 {
        self.origin + p * self.s
    }

    /// Fills a shape that is star-shaped around its centroid, with a thin
    /// outline to smooth the edge.
    fn fill(&self, d: &str) {
        for (mut points, _) in flatten(d) {
            points.dedup_by(|a, b| (*a - *b).length_sq() < 0.01);
            if points.len() < 3 {
                continue;
            }
            let points: Vec<Pos2> = points.iter().map(|p| self.at(p.to_vec2())).collect();
            let n = points.len();
            let sum = points.iter().fold(Vec2::ZERO, |a, p| a + p.to_vec2());
            let mut mesh = Mesh::default();
            mesh.colored_vertex((sum / n as f32).to_pos2(), self.color);
            for p in &points {
                mesh.colored_vertex(*p, self.color);
            }
            for i in 0..n as u32 {
                mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n as u32);
            }
            self.painter.add(Shape::mesh(mesh));
            self.painter
                .add(Shape::closed_line(points, Stroke::new(0.6, self.color)));
        }
    }

    /// A round-capped stroke of `width` in the 24 px box.
    fn stroke(&self, d: &str, width: f32) {
        let width = width * self.s;
        for (points, closed) in flatten(d) {
            let points: Vec<Pos2> = points.iter().map(|p| self.at(p.to_vec2())).collect();
            let stroke = Stroke::new(width, self.color);
            for end in [points.first(), points.last()].into_iter().flatten() {
                self.painter.circle_filled(*end, width / 2.0, self.color);
            }
            if closed {
                self.painter.add(Shape::closed_line(points, stroke));
            } else {
                for p in points.iter().skip(1).take(points.len().saturating_sub(2)) {
                    self.painter.circle_filled(*p, width / 2.0, self.color);
                }
                self.painter.add(Shape::line(points, stroke));
            }
        }
    }
}

/// Turns SVG path data (M L H V C S A Z, both cases; circular arcs only) into
/// polylines, each with whether it was closed.
fn flatten(d: &str) -> Vec<(Vec<Pos2>, bool)> {
    let mut chars = d.chars().peekable();
    let mut out: Vec<(Vec<Pos2>, bool)> = Vec::new();
    let mut cur: Vec<Pos2> = Vec::new();
    let mut pos = pos2(0.0, 0.0);
    let mut last_ctrl: Option<Pos2> = None;
    let mut cmd = 'M';
    loop {
        while chars.peek().is_some_and(|c| *c == ' ' || *c == ',') {
            chars.next();
        }
        let Some(&c) = chars.peek() else { break };
        if c.is_ascii_alphabetic() {
            cmd = c;
            chars.next();
            if cmd == 'z' || cmd == 'Z' {
                if let Some(first) = cur.first().copied() {
                    pos = first;
                    out.push((std::mem::take(&mut cur), true));
                }
                continue;
            }
        }
        let mut num = || {
            while chars.peek().is_some_and(|c| *c == ' ' || *c == ',') {
                chars.next();
            }
            let mut text = String::new();
            if chars.peek() == Some(&'-') {
                text.extend(chars.next());
            }
            while let Some(&c) = chars.peek() {
                if c.is_ascii_digit() || (c == '.' && !text.contains('.')) {
                    text.push(c);
                    chars.next();
                } else {
                    break;
                }
            }
            text.parse::<f32>().unwrap_or(0.0)
        };
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { pos.to_vec2() } else { Vec2::ZERO };
        let mut ctrl = None;
        match cmd.to_ascii_uppercase() {
            'M' => {
                if cur.len() > 1 {
                    out.push((std::mem::take(&mut cur), false));
                }
                pos = pos2(num(), num()) + base;
                cur = vec![pos];
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                pos = pos2(num(), num()) + base;
                cur.push(pos);
            }
            'H' => {
                pos.x = num() + base.x;
                cur.push(pos);
            }
            'V' => {
                pos.y = num() + base.y;
                cur.push(pos);
            }
            'C' | 'S' => {
                let c1 = if cmd.eq_ignore_ascii_case(&'c') {
                    pos2(num(), num()) + base
                } else {
                    last_ctrl.map_or(pos, |p| pos + (pos - p))
                };
                let c2 = pos2(num(), num()) + base;
                let end = pos2(num(), num()) + base;
                for i in 1..=12 {
                    let t = i as f32 / 12.0;
                    let u = 1.0 - t;
                    let p = pos.to_vec2() * (u * u * u)
                        + c1.to_vec2() * (3.0 * u * u * t)
                        + c2.to_vec2() * (3.0 * u * t * t)
                        + end.to_vec2() * (t * t * t);
                    cur.push(p.to_pos2());
                }
                ctrl = Some(c2);
                pos = end;
            }
            'A' => {
                let r = num();
                let _ry = num();
                let _rotation = num();
                let large = num() != 0.0;
                let sweep = num() != 0.0;
                let end = pos2(num(), num()) + base;
                arc(&mut cur, pos, end, r, large, sweep);
                pos = end;
            }
            _ => break,
        }
        last_ctrl = ctrl;
    }
    if cur.len() > 1 {
        out.push((cur, false));
    }
    out
}

fn arc(out: &mut Vec<Pos2>, from: Pos2, to: Pos2, r: f32, large: bool, sweep: bool) {
    let half = (to - from) / 2.0;
    let h = half.length();
    if h <= f32::EPSILON {
        return;
    }
    let r = r.max(h);
    let side = if large == sweep { -1.0 } else { 1.0 };
    let normal = vec2(-half.y, half.x) / h;
    let center = from + half + normal * side * (r * r - h * h).sqrt();
    let a0 = (from - center).angle();
    let mut delta = (to - center).angle() - a0;
    let tau = std::f32::consts::TAU;
    if sweep && delta < 0.0 {
        delta += tau;
    } else if !sweep && delta > 0.0 {
        delta -= tau;
    }
    for i in 1..=12 {
        let a = a0 + delta * i as f32 / 12.0;
        out.push(center + Vec2::angled(a) * r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flattens_lines_arcs_and_closes() {
        let paths = flatten("M8 5v14l11-7z");
        assert_eq!(paths.len(), 1);
        assert!(paths[0].1);
        assert_eq!(
            paths[0].0,
            vec![pos2(8.0, 5.0), pos2(8.0, 19.0), pos2(19.0, 12.0)]
        );
        let paths = flatten("M3 11V9a4 4 0 0 1 4-4h14");
        let end = paths[0].0.last().copied();
        assert_eq!(end, Some(pos2(21.0, 5.0)));
        // The quarter arc bulges up and left of its chord.
        assert!(paths[0].0.iter().any(|p| p.x < 4.5 && p.y < 7.0));
    }
}
