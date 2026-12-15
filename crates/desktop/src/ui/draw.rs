use std::f32::consts::{PI, TAU};

use gpui::{Hsla, PathBuilder, Pixels, Point, Window, point, px};

#[derive(Clone, Copy)]
pub struct Brush<'a> {
    pub origin: Point<Pixels>,
    pub width: f32,
    pub color: Hsla,
    pub dashes: &'a [f32],
}

impl Brush<'_> {
    pub fn solid(origin: Point<Pixels>, width: f32, color: Hsla) -> Self {
        Self {
            origin,
            width,
            color,
            dashes: &[],
        }
    }

    fn at(self, x: f32, y: f32) -> Point<Pixels> {
        point(self.origin.x + px(x), self.origin.y + px(y))
    }

    fn stroke(self) -> PathBuilder {
        let builder = PathBuilder::stroke(px(self.width));
        if self.dashes.is_empty() {
            return builder;
        }
        let dashes: Vec<_> = self.dashes.iter().map(|dash| px(*dash)).collect();
        builder.dash_array(&dashes)
    }

    fn finish(self, builder: PathBuilder, window: &mut Window) {
        if let Ok(path) = builder.build() {
            window.paint_path(path, self.color);
        }
    }

    pub fn arc(
        self,
        center: (f32, f32),
        radius: (f32, f32),
        from: f32,
        to: f32,
        window: &mut Window,
    ) {
        let steps = 96_u16;
        let mut builder = self.stroke();
        for step in 0..=steps {
            let angle = from + (to - from) * f32::from(step) / f32::from(steps);
            let next = self.at(
                center.0 + radius.0 * angle.cos(),
                center.1 + radius.1 * angle.sin(),
            );
            if step == 0 {
                builder.move_to(next);
            } else {
                builder.line_to(next);
            }
        }
        self.finish(builder, window);
    }

    pub fn circle(self, center: (f32, f32), radius: f32, window: &mut Window) {
        self.arc(center, (radius, radius), 0.0, TAU, window);
    }

    pub fn disc(self, center: (f32, f32), radius: f32, window: &mut Window) {
        let mut builder = PathBuilder::fill();
        let start = self.at(center.0 + radius, center.1);
        builder.move_to(start);
        for step in 1..=48_u16 {
            let angle = TAU * f32::from(step) / 48.0;
            builder.line_to(self.at(
                center.0 + radius * angle.cos(),
                center.1 + radius * angle.sin(),
            ));
        }
        self.finish(builder, window);
    }

    pub fn polyline(self, points: &[(f32, f32)], closed: bool, window: &mut Window) {
        let mut builder = self.stroke();
        let mut points = points.iter();
        let Some(first) = points.next() else {
            return;
        };
        builder.move_to(self.at(first.0, first.1));
        for next in points {
            builder.line_to(self.at(next.0, next.1));
        }
        if closed {
            builder.close();
        }
        self.finish(builder, window);
    }

    pub fn curve(
        self,
        from: (f32, f32),
        control_a: (f32, f32),
        control_b: (f32, f32),
        to: (f32, f32),
        window: &mut Window,
    ) {
        let mut builder = self.stroke();
        builder.move_to(self.at(from.0, from.1));
        builder.cubic_bezier_to(
            self.at(to.0, to.1),
            self.at(control_a.0, control_a.1),
            self.at(control_b.0, control_b.1),
        );
        self.finish(builder, window);
    }
}

pub fn rotate(center: (f32, f32), point: (f32, f32), degrees: f32) -> (f32, f32) {
    let angle = degrees * PI / 180.0;
    let (x, y) = (point.0 - center.0, point.1 - center.1);
    (
        center.0 + x * angle.cos() - y * angle.sin(),
        center.1 + x * angle.sin() + y * angle.cos(),
    )
}

pub fn tesseract(origin: Point<Pixels>, size: f32, elapsed: f32, window: &mut Window) {
    let scale = size / 200.0;
    let center = (100.0, 100.0);
    let placed = |points: &[(f32, f32)], degrees: f32| -> Vec<(f32, f32)> {
        points
            .iter()
            .map(|next| {
                let turned = rotate(center, *next, degrees);
                (turned.0 * scale, turned.1 * scale)
            })
            .collect()
    };
    let accent = crate::theme::accent();
    let stroke = |width: f32, alpha: f32| {
        Brush::solid(origin, width * scale.max(0.9), accent.opacity(alpha))
    };
    let outer = elapsed / 90.0 * 360.0;
    let inner = -elapsed / 54.0 * 360.0;
    let square = [(38.0, 38.0), (162.0, 38.0), (162.0, 162.0), (38.0, 162.0)];
    let diamond = [(100.0, 10.0), (190.0, 100.0), (100.0, 190.0), (10.0, 100.0)];
    let octagon = [
        square[0], diamond[0], square[1], diamond[1], square[2], diamond[2], square[3], diamond[3],
    ];
    stroke(1.1, 0.55).polyline(&placed(&square, outer), true, window);
    stroke(1.1, 0.55).polyline(&placed(&diamond, outer), true, window);
    stroke(0.8, 0.3).polyline(&placed(&octagon, outer), true, window);
    for (x, y) in placed(&octagon, outer) {
        stroke(1.0, 1.0).disc((x, y), 2.2 * scale, window);
    }
    let small = [(70.0, 70.0), (130.0, 70.0), (130.0, 130.0), (70.0, 130.0)];
    let small_diamond = [(100.0, 54.0), (146.0, 100.0), (100.0, 146.0), (54.0, 100.0)];
    stroke(1.3, 0.85).polyline(&placed(&small, inner), true, window);
    stroke(1.3, 0.85).polyline(&placed(&small_diamond, inner), true, window);
    for (from, to) in small.iter().zip(square) {
        let mut line = placed(&[*from], inner);
        line.extend(placed(&[to], outer));
        stroke(0.8, 0.35).polyline(&line, false, window);
    }
    let core = Brush::solid(origin, 1.0, crate::theme::core());
    for (x, y) in placed(&small, inner) {
        core.disc((x, y), 2.0 * scale, window);
    }
    let middle = (100.0 * scale, 100.0 * scale);
    stroke(1.0, 0.5).circle(middle, 11.0 * scale, window);
    core.disc(middle, 4.5 * scale, window);
}

pub fn orbit(origin: Point<Pixels>, size: f32, window: &mut Window) {
    let scale = size / 120.0;
    let accent = crate::theme::accent();
    let stroke = |width: f32, alpha: f32| {
        Brush::solid(origin, width * scale.max(0.9), accent.opacity(alpha))
    };
    let heart = (60.0, 60.0);
    let placed = |x: f32, y: f32| {
        let turned = rotate(heart, (x, y), -20.0);
        (turned.0 * scale, turned.1 * scale)
    };
    let center = (heart.0 * scale, heart.1 * scale);
    stroke(1.6, 0.55).circle(center, 15.0 * scale, window);
    stroke(1.0, 1.0).disc(center, 8.5 * scale, window);
    let ring: Vec<(f32, f32)> = (0..=96_u8)
        .map(|step| {
            let angle = TAU * f32::from(step) / 96.0;
            placed(60.0 + 50.0 * angle.cos(), 60.0 + 20.0 * angle.sin())
        })
        .collect();
    stroke(2.0, 0.5).polyline(&ring, true, window);
    let moon = placed(110.0, 60.0);
    Brush::solid(origin, 1.0, crate::theme::void()).disc(moon, 5.0 * scale, window);
    stroke(2.0, 1.0).circle(moon, 5.0 * scale, window);
}
