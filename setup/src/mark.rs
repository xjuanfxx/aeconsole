//! El logo de AeConsole: un keyframe con el `>` de una consola recortado dentro.
//! Al terminar de instalar, el `>` se convierte en una marca de verificación.

use crate::gfx::{col, on, rect, v2, Painter};
use crate::theme::{Rgb, Theme};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Matrix3x2;

// En unidades del icono (512): los tres puntos del `>` y los de la marca, desde el centro.
const CHEVRON: [(f32, f32); 3] = [(-38.0, -84.0), (46.0, 0.0), (-38.0, 84.0)];
const CHECK: [(f32, f32); 3] = [(-80.0, 6.0), (-24.0, 62.0), (82.0, -48.0)];

/// Centrado en (cx, cy); `size` es el ancho del rombo. `done` va de 0 (`>`) a 1 (marca) y `push` empuja el `>`.
pub fn draw(p: &Painter, cx: f32, cy: f32, size: f32, t: &Theme, done: f32, push: f32) {
    let k = size / 368.0;
    let c = t.accent.mix(t.green, done.clamp(0.0, 1.0));
    // con el morado de AeTint (#7A80C2) sale el claro de su icono (#B1AEFF)
    let light = c.mix(Rgb(0.91, 0.863, 1.235), 0.5);
    // recortado: se ve el fondo de la ventana
    let cut = if t.crust.luma() < 0.5 { t.crust } else { on(c) };
    unsafe {
        let mut old = Matrix3x2::default();
        p.rt.GetTransform(&mut old);
        let (s, q) = (k, std::f32::consts::FRAC_1_SQRT_2);
        p.rt.SetTransform(&(Matrix3x2 { M11: s * q, M12: s * q, M21: -s * q, M22: s * q, M31: cx, M32: cy } * old));
        let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: col(light, 1.0) }, D2D1_GRADIENT_STOP { position: 1.0, color: col(c, 1.0) }];
        let side = 137.0;
        let r = D2D1_ROUNDED_RECT { rect: rect(-side, -side, side, side), radiusX: 26.0, radiusY: 26.0 };
        // en el rombo girado, de (-,·) a (+,·) es de la esquina de arriba a la izquierda a la de abajo a la derecha
        let g = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v2(-side, 0.0), endPoint: v2(side, 0.0) };
        let brush = p.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).and_then(|s| p.rt.CreateLinearGradientBrush(&g, None, &s));
        match brush {
            Ok(b) => p.rt.FillRoundedRectangle(&r, &b),
            Err(_) => p.rt.FillRoundedRectangle(&r, p.brush(c, 1.0)),
        }
        p.rt.SetTransform(&(Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: cx, M32: cy } * old));
        let at = |i: usize| {
            let (a, b) = (CHEVRON[i], CHECK[i]);
            v2(a.0 + (b.0 - a.0) * done + push * 26.0 * (1.0 - done), a.1 + (b.1 - a.1) * done)
        };
        let props = D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 1.0, ..Default::default() };
        if let (Ok(path), Ok(style)) = (p.g.d2d.CreatePathGeometry(), p.g.d2d.CreateStrokeStyle(&props, None)) {
            if let Ok(sink) = path.Open() {
                sink.BeginFigure(at(0), D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddLine(at(1));
                sink.AddLine(at(2));
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                if sink.Close().is_ok() {
                    p.rt.DrawGeometry(&path, p.brush(cut, 1.0), 48.0, &style);
                }
            }
        }
        p.rt.SetTransform(&old);
    }
}
