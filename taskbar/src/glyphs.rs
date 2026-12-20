//! Dock commands use a 24-unit outline, independent of installed icon fonts.
use crate::{
    commands::Command,
    draw::{color, edge},
};
use tiny_skia::{PathBuilder, PixmapMut, Transform};
pub fn draw(p: &mut PixmapMut, cmd: Command, ink: u32, x: i32, y: i32, cell: i32) {
    let scale = cell as f32 / 48.;
    let tr = Transform::from_row(
        scale,
        0.,
        0.,
        scale,
        x as f32 - 12. * scale,
        y as f32 - 12. * scale,
    );
    let mut b = PathBuilder::new();
    let mut lines = |pts: &[(i32, i32)]| {
        b.move_to(pts[0].0 as _, pts[0].1 as _);
        for &(x, y) in &pts[1..] {
            b.line_to(x as _, y as _);
        }
    };
    match cmd {
        Command::TaskManager => {
            lines(&[(5, 12), (8, 12), (10, 8), (13, 16), (15, 12), (19, 12)]);
            b.push_rect(tiny_skia::Rect::from_xywh(2., 4., 20., 16.).unwrap());
        }
        Command::Management => {
            lines(&[(8, 7), (8, 4), (16, 4), (16, 7)]);
            lines(&[(2, 12), (22, 12)]);
            lines(&[(7, 11), (7, 14)]);
            lines(&[(17, 11), (17, 14)]);
            b.push_rect(tiny_skia::Rect::from_xywh(2., 7., 20., 13.).unwrap());
        }
        Command::Settings => {
            for i in 0..32 {
                let a = (i as f32 - 0.5) * std::f32::consts::PI / 16.;
                let r = if i % 4 < 2 { 10. } else { 7.8 };
                let (x, y) = (12. + a.cos() * r, 12. + a.sin() * r);
                if i == 0 {
                    b.move_to(x, y)
                } else {
                    b.line_to(x, y)
                }
            }
            b.close();
            b.push_circle(12., 12., 3.3);
        }
        Command::SignOut => {
            lines(&[(11, 3), (3, 3), (3, 21), (11, 21)]);
            lines(&[(9, 12), (22, 12)]);
            lines(&[(17, 7), (22, 12), (17, 17)]);
        }
        Command::Power | Command::Shutdown => {
            lines(&[(12, 2), (12, 12)]);
            b.move_to(7., 5.);
            b.cubic_to(-0.5, 10., 3., 22., 12., 22.);
            b.cubic_to(21., 22., 24.5, 10., 17., 5.);
        }
        Command::Sleep => {
            b.move_to(13., 2.);
            b.cubic_to(25., 4., 24., 21., 12., 22.);
            b.cubic_to(8., 22., 5., 20., 3., 17.);
            b.cubic_to(12., 19., 18., 9., 13., 2.);
            b.close();
        }
        Command::Restart => {
            lines(&[(2, 4), (2, 10), (8, 10)]);
            b.move_to(2., 10.);
            b.cubic_to(6., -2., 22., 1., 22., 12.);
            b.cubic_to(22., 23., 7., 25., 3., 16.);
        }
    }
    edge(
        p,
        &b.finish().unwrap().transform(tr).unwrap(),
        color(ink, 255),
        1.65 * scale,
    );
}
