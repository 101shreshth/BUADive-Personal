//! Build-time artwork shared by the companion, pill and Windows icon resources.
use image::{imageops, RgbaImage};
use tiny_skia::{Color, FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap,
                Point, SpreadMode, Stroke, Transform};

pub fn scaled(rgba: &RgbaImage, size: u32) -> RgbaImage {
    imageops::resize(rgba, size, size, imageops::FilterType::Lanczos3)
}

fn colour(rgb: u32, a: u8) -> Color {
    Color::from_rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, a)
}

fn gradient(start: (f32, f32), end: (f32, f32), stops: &[(f32, u32, u8)]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.shader = LinearGradient::new(Point::from_xy(start.0, start.1), Point::from_xy(end.0, end.1),
        stops.iter().map(|&(t, rgb, a)| GradientStop::new(t, colour(rgb, a))).collect(),
        SpreadMode::Pad, Transform::identity()).unwrap();
    paint
}

pub fn emblem(tile: bool) -> RgbaImage {
    let mut canvas = Pixmap::new(768, 768).unwrap();
    let scale = Transform::from_scale(3., 3.);
    if tile {
        let mut p = PathBuilder::new();
        p.move_to(128., 3.);
        p.cubic_to(235., 3., 253., 21., 253., 128.);
        p.cubic_to(253., 235., 235., 253., 128., 253.);
        p.cubic_to(21., 253., 3., 235., 3., 128.);
        p.cubic_to(3., 21., 21., 3., 128., 3.);
        let path = p.finish().unwrap();
        let face = gradient((92., 0.), (145., 256.), &[(0.,0x45252c,255), (0.44,0x21151c,255),
            (0.76,0x100e15,255), (1.,0x27131a,255)]);
        canvas.fill_path(&path, &face, FillRule::Winding, scale, None);
        let rim = gradient((128., 0.), (128., 250.), &[(0.,0xff9975,184), (0.6,0xff887c,50), (1.,0xf76b46,90)]);
        canvas.stroke_path(&path, &rim, &Stroke { width: 3., ..Stroke::default() }, scale, None);
    }
    // Two swept wings form the descending point. Keep the apertures open at 16 px.
    let shape = if tile { scale } else { Transform::from_row(3.88, 0., 0., 3.88, -113., -114.) };
    let wings = gradient((128., 43.), (128., 223.), &[(0.,0xffcb6a,255), (0.34,0xff833c,255),
        (0.66,0xff4930,255), (1.,0xff2457,255)]);
    let fold = gradient((128., 100.), (128., 207.), &[(0.,0xffb247,255), (1.,0xff3946,255)]);
    for flip in [false, true] {
        let x = |v: f32| if flip { 256. - v } else { v };
        let mut p = PathBuilder::new();
        p.move_to(x(31.), 48.);
        p.cubic_to(x(44.), 62., x(70.), 77., x(94.), 89.);
        p.line_to(x(128.), 150.);
        p.line_to(x(128.), 225.);
        p.line_to(x(66.), 132.);
        p.line_to(x(93.), 144.);
        p.line_to(x(53.), 109.);
        p.cubic_to(x(45.), 98., x(36.), 70., x(31.), 48.);
        p.close();
        canvas.fill_path(&p.finish().unwrap(), &wings, FillRule::Winding, shape, None);
        let mut p = PathBuilder::new();
        p.move_to(x(53.),109.); p.line_to(x(128.),150.); p.line_to(x(128.),177.); p.close();
        canvas.fill_path(&p.finish().unwrap(), &fold, FillRule::Winding, shape, None);
    }
    let mut core = PathBuilder::new();
    core.move_to(128., 35.); core.line_to(149., 81.); core.line_to(128., 119.);
    core.line_to(107., 81.); core.close();
    let spark = gradient((128., 35.), (128., 119.), &[(0.,0xfff4ce,255),(1.,0xff953c,255)]);
    canvas.fill_path(&core.finish().unwrap(), &spark, FillRule::Winding, shape, None);
    RgbaImage::from_raw(768, 768, canvas.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect()).unwrap()
}

/// Two banks of contour lines frame the mark. Everything is rasterised once at build time.
pub fn horizon(mark: &RgbaImage) -> Pixmap {
    let mut canvas = Pixmap::new(1440, 324).unwrap();
    let mut pen = Paint::default();
    for i in (1..=96).rev() {
        let t = i as f32 / 96.;
        pen.set_color_rgba8(255, 76, 32, if i < 29 { 2 } else { 1 });
        canvas.fill_path(&PathBuilder::from_circle(720., 161., 145.*t).unwrap(), &pen,
            FillRule::Winding, Transform::from_row(1.85,0.,0.,1.,-612.,0.), None);
    }
    for sign in [-1., 1.] {
        let x = |d: f32| 720. + sign*d;
        for i in 0..23 {
            let u = i as f32 / 22.;
            let a = (38. + 136. * (u * std::f32::consts::PI).sin().powi(3)) as u8;
            let pen = gradient((x(67.), 0.), (x(709.), 0.), &[(0.,0xff6934,0),(0.22,0xff7b39,a),
                (0.62,0xd4463a,a/2),(1.,0xff5352,0)]);
            let mut p = PathBuilder::new();
            p.move_to(x(69.), 230. - 92.*u);
            p.cubic_to(x(212.), 212. - 185.*u, x(313.), 10. + 267.*u, x(465.), 109. + 67.*u);
            p.cubic_to(x(538.), 156. + 14.*u, x(606.), 234. - 200.*u, x(720.), 101. + 100.*u);
            canvas.stroke_path(&p.finish().unwrap(), &pen, &Stroke {width: 1.45, ..Stroke::default()},
                Transform::identity(), None);
        }
    }
    let mark = scaled(mark, 164);
    let mut glyph = Pixmap::new(164, 164).unwrap();
    for (src, dst) in mark.pixels().zip(glyph.pixels_mut()) {
        let [r,g,b,a] = src.0;
        *dst = tiny_skia::ColorU8::from_rgba(r,g,b,a).premultiply();
    }
    canvas.draw_pixmap(638, 80, glyph.as_ref(), &Default::default(), Transform::identity(), None);
    canvas
}
