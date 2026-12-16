use super::*;

// 图标坐标以按钮中心为原点，按屏幕缩放绘制，不依赖系统图标字体。
pub(super) fn draw(p: &egui::Painter, a: Action, center: Pos2, ink: Color32, s: f32) {
    let at = |x: f32, y: f32| center + vec2(x, y) * s;
    let stroke = Stroke::new(if a == Action::Confirm { 1.9 } else { 1.5 } * s, ink);
    let path = |points: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            stroke,
        ));
    };
    let square = Rect::from_center_size(center, vec2(16., 16.) * s);
    match a {
        Action::Host(HostAction::Translate) => {
            for (x, y) in [(-4., 3.), (4., -3.)] {
                p.rect_stroke(
                    Rect::from_center_size(at(x, y), vec2(11., 11.) * s),
                    s,
                    Stroke::new(1.25 * s, ink),
                    StrokeKind::Middle,
                );
            }
            path(&[(1.5, 0.), (4., -6.), (6.5, 0.)]);
            path(&[(2., -2.), (6., -2.)]);
            path(&[(-7., 2.), (-1., 2.)]);
            path(&[(-6., 2.), (-2., 6.)]);
            path(&[(-2., 2.), (-6., 6.)]);
        }
        Action::Host(HostAction::Ocr) => {
            for x in [-1., 1.] {
                for y in [-1., 1.] {
                    path(&[(x * 4., y * 8.), (x * 8., y * 8.), (x * 8., y * 4.)]);
                }
            }
            path(&[(-4., -4.), (4., -4.)]);
            path(&[(0., -4.), (0., 4.)]);
            path(&[(-2., 4.), (2., 4.)]);
        }
        Action::Host(HostAction::Share) => path(&[
            (-8., 7.),
            (-7., 1.),
            (-4., -2.),
            (1., -4.),
            (1., -8.),
            (9., -1.),
            (1., 6.),
            (1., 2.),
            (-3., 2.),
            (-8., 7.),
        ]),
        Action::Pin => {
            path(&[
                (-4., -8.),
                (4., -8.),
                (3., -3.),
                (6., 2.),
                (-6., 2.),
                (-3., -3.),
                (-4., -8.),
            ]);
            path(&[(0., 2.), (0., 9.)]);
        }
        Action::SaveAs => {
            path(&[
                (-4., -4.),
                (-7., -4.),
                (-7., 8.),
                (7., 8.),
                (7., -4.),
                (4., -4.),
            ]);
            path(&[(0., -9.), (0., 3.)]);
            path(&[(-3.5, -0.5), (0., 3.), (3.5, -0.5)]);
        }
        Action::Scroll => {
            for d in [-1., 1.] {
                path(&[(-7., d * 4.), (-7., d * 9.), (7., d * 9.), (7., d * 4.)]);
                path(&[(-3., d * 2.), (0., d * 5.), (3., d * 2.)]);
            }
            path(&[(0., -5.), (0., 5.)]);
        }
        Action::Tool(Tool::Select) => {
            path(&[(-7., -8.), (8., -2.), (1., 1.), (-2., 8.), (-7., -8.)]);
            path(&[(1., 1.), (7., 7.)]);
        }
        Action::Tool(Tool::Rectangle) => {
            p.rect_stroke(square, 1.5 * s, stroke, StrokeKind::Middle);
        }
        Action::Tool(Tool::Ellipse) => {
            p.circle_stroke(center, 8.5 * s, stroke);
        }
        Action::Tool(Tool::Arrow) => art::arrow(p, at(-7.5, 7.5), at(7.5, -7.5), 2. * s, ink),
        Action::Tool(Tool::Pen) => {
            path(&[
                (-8., 8.),
                (-7., 3.5),
                (4.5, -8.),
                (8., -4.5),
                (-3.5, 7.),
                (-8., 8.),
            ]);
            path(&[(2., -5.5), (5.5, -2.)]);
        }
        Action::Tool(Tool::Text) => {
            path(&[(-7., -4.), (-7., -7.), (7., -7.), (7., -4.)]);
            path(&[(0., -7.), (0., 7.)]);
            path(&[(-4., 7.), (4., 7.)]);
        }
        Action::Tool(Tool::Mosaic) => {
            p.rect_stroke(square, 1.5 * s, stroke, StrokeKind::Middle);
            for row in 0..4 {
                for col in 0..4 {
                    if (row + col) % 2 == 0 {
                        let start = at(-6. + col as f32 * 3., -6. + row as f32 * 3.);
                        p.rect_filled(Rect::from_min_size(start, vec2(3., 3.) * s), 0., ink);
                    }
                }
            }
        }
        Action::Tool(Tool::Erase) => {
            path(&[
                (-0.5, 7.),
                (8., -1.5),
                (2., -7.5),
                (-8., 2.5),
                (-3.5, 7.),
                (8., 7.),
            ]);
            path(&[(-4., -1.5), (2., 4.5)]);
        }
        Action::Undo | Action::Redo => {
            let dir = if a == Action::Undo { 1. } else { -1. };
            path(&[(-3. * dir, -8.), (-7. * dir, -4.), (-3. * dir, 0.)]);
            path(&[(-7. * dir, -4.), (dir, -4.)]);
            let curve = [
                at(dir, -4.),
                at(9. * dir, -4.),
                at(9. * dir, 6.),
                at(dir, 6.),
            ];
            p.add(egui::epaint::CubicBezierShape::from_points_stroke(
                curve,
                false,
                Color32::TRANSPARENT,
                stroke,
            ));
            path(&[(dir, 6.), (-7. * dir, 6.)]);
        }
        Action::Cancel => {
            path(&[(-6.5, -6.5), (6.5, 6.5)]);
            path(&[(-6.5, 6.5), (6.5, -6.5)]);
        }
        Action::Confirm => path(&[(-8., 0.), (-2., 6.), (8., -6.)]),
        _ => unreachable!(),
    }
}
