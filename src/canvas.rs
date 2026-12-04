//! GDI+ drawing into a premultiplied 32-bit layer for the launch intro.
//! Ported from Desktop Radio's canvas (same author, GPLv3).

use std::{
    collections::HashMap,
    mem::{size_of, zeroed},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, SIZE},
    Graphics::{Gdi::*, GdiPlus::*},
    UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow},
};

/// 0xAARRGGBB with straight alpha; GDI+ premultiplies it while drawing.
pub type Color = u32;

const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn around((x, y): (f32, f32), radius: f32) -> Self {
        Self::new(x - radius, y - radius, radius * 2., radius * 2.)
    }
    pub fn inset(self, x: f32, y: f32) -> Self {
        Self::new(self.x + x, self.y + y, self.w - 2. * x, self.h - 2. * y)
    }
    pub fn right(self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
    pub fn center(self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
}

pub const fn rgb(rgb: u32) -> Color {
    rgb | 0xff00_0000
}

pub fn alpha(color: Color, opacity: f32) -> Color {
    let opacity = ((color >> 24) as f32 * opacity.clamp(0., 1.)).round() as u32;
    (color & 0x00ff_ffff) | (opacity << 24)
}

/// Mixes every channel, alpha included.
pub fn mix(from: Color, to: Color, fraction: f32) -> Color {
    [0, 8, 16, 24]
        .into_iter()
        .map(|shift| {
            let a = ((from >> shift) & 255) as f32;
            let b = ((to >> shift) & 255) as f32;
            (((a + (b - a) * fraction).round() as u32) & 255) << shift
        })
        .fold(0, |a, b| a | b)
}

/// The colour seen through a filter of `tint` (multiply), keeping the colour's alpha.
pub fn multiply(color: Color, tint: Color) -> Color {
    (color & 0xff00_0000)
        | [0, 8, 16]
            .into_iter()
            .map(|shift| (((color >> shift) & 255) * ((tint >> shift) & 255) / 255) << shift)
            .fold(0, |a, b| a | b)
}

pub struct GdiPlus(usize);

impl GdiPlus {
    pub fn start() -> Option<Self> {
        let mut token = 0;
        let options = GdiplusStartupInput {
            GdiplusVersion: 1,
            SuppressExternalCodecs: 1,
            ..Default::default()
        };
        // SAFETY: the input is a valid startup structure and no output hooks are requested.
        (unsafe { GdiplusStartup(&mut token, &options, null_mut()) } == 0).then_some(Self(token))
    }
}

impl Drop for GdiPlus {
    fn drop(&mut self) {
        // SAFETY: every canvas and brush created after startup is dropped before this token.
        unsafe { GdiplusShutdown(self.0) };
    }
}

/// A top-down premultiplied BGRA bitmap selected into a memory DC, presented with
/// `UpdateLayeredWindow` so transparent pixels show the desktop behind the window.
pub struct Layer {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub width: i32,
    pub height: i32,
}

impl Layer {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
            return None;
        }
        // SAFETY: the DIB and DC are owned by the returned value and released in Drop.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            Some(Self {
                dc,
                bitmap,
                old,
                bits: bits.cast(),
                width,
                height,
            })
        }
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: the DIB section holds width * height pixels for the layer's lifetime.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize) }
    }

    pub fn present(&self, hwnd: HWND, origin: POINT, opacity: f32) -> bool {
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let source = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (opacity.clamp(0., 1.) * 255.).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: the layer's DC holds a premultiplied 32-bit DIB of `size`.
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &origin,
                &size,
                self.dc,
                &source,
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        // SAFETY: the objects were created in `new` and are no longer used.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub struct Gradient(*mut GpBrush);

impl Gradient {
    pub fn linear<const N: usize>(
        from: (f32, f32),
        to: (f32, f32),
        stops: [(f32, Color); N],
    ) -> Option<Self> {
        let mut brush = null_mut();
        // SAFETY: the brush is owned by the returned gradient; arrays outlive the calls.
        unsafe {
            if GdipCreateLineBrush(
                &point(from),
                &point(to),
                stops[0].1,
                stops[N - 1].1,
                WrapModeTileFlipXY,
                &mut brush,
            ) != 0
            {
                return None;
            }
            let gradient = Self(brush.cast());
            if N > 2 {
                let colors = stops.map(|(_, color)| color);
                let positions = stops.map(|(position, _)| position);
                if GdipSetLinePresetBlend(brush, colors.as_ptr(), positions.as_ptr(), N as i32) != 0
                {
                    return None;
                }
            }
            Some(gradient)
        }
    }
}

impl Drop for Gradient {
    fn drop(&mut self) {
        // SAFETY: the brush was created by GDI+ and is deleted once.
        unsafe { GdipDeleteBrush(self.0) };
    }
}

fn point((x, y): (f32, f32)) -> PointF {
    PointF { X: x, Y: y }
}

pub struct Canvas {
    bitmap: *mut GpBitmap,
    graphics: *mut GpGraphics,
    family: *mut GpFontFamily,
    fonts: HashMap<(u8, bool), *mut GpFont>,
    format: *mut GpStringFormat,
    brush: *mut GpSolidFill,
    pen: *mut GpPen,
    path: *mut GpPath,
}

impl Canvas {
    /// Draws into the layer's pixels, which must outlive the canvas.
    pub fn over(layer: &mut Layer) -> Option<Self> {
        let mut canvas = Self {
            bitmap: null_mut(),
            graphics: null_mut(),
            family: null_mut(),
            fonts: HashMap::new(),
            format: null_mut(),
            brush: null_mut(),
            pen: null_mut(),
            path: null_mut(),
        };
        // SAFETY: GDI+ wraps the layer's DIB memory without copying; every object created
        // here is owned by the canvas and released in Drop (also on early return).
        unsafe {
            let (width, height) = (layer.width, layer.height);
            if GdipCreateBitmapFromScan0(
                width,
                height,
                width * 4,
                PIXEL_FORMAT_32BPP_PARGB,
                layer.pixels().as_mut_ptr().cast(),
                &mut canvas.bitmap,
            ) != 0
                || GdipGetImageGraphicsContext(canvas.bitmap.cast(), &mut canvas.graphics) != 0
            {
                return None;
            }
            let family = crate::time::wide("Segoe UI");
            if GdipCreateFontFamilyFromName(family.as_ptr(), null_mut(), &mut canvas.family) != 0
                || GdipCreateSolidFill(rgb(0xffffff), &mut canvas.brush) != 0
                || GdipCreatePen1(rgb(0xffffff), 1., UnitWorld, &mut canvas.pen) != 0
                || GdipCreatePath(FillModeWinding, &mut canvas.path) != 0
                || GdipCreateStringFormat(
                    StringFormatFlagsNoWrap | StringFormatFlagsLineLimit,
                    0,
                    &mut canvas.format,
                ) != 0
            {
                return None;
            }
            GdipSetStringFormatTrimming(canvas.format, StringTrimmingEllipsisCharacter);
            GdipSetStringFormatLineAlign(canvas.format, StringAlignmentCenter);
            GdipSetStringFormatAlign(canvas.format, StringAlignmentCenter);
            GdipSetTextRenderingHint(canvas.graphics, TextRenderingHintAntiAliasGridFit);
            GdipSetSmoothingMode(canvas.graphics, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(canvas.graphics, PixelOffsetModeHalf);
        }
        Some(canvas)
    }

    /// Completes pending drawing so the pixels can be read or presented.
    pub fn flush(&self) {
        // SAFETY: the graphics object belongs to this canvas.
        unsafe { GdipFlush(self.graphics, FlushIntentionSync) };
    }

    pub fn transformed(
        &mut self,
        (x, y): (f32, f32),
        (sx, sy): (f32, f32),
        (px, py): (f32, f32),
        draw: impl FnOnce(&mut Self),
    ) {
        let mut saved = 0;
        // SAFETY: the saved state is restored below on the same graphics object.
        unsafe {
            if GdipSaveGraphics(self.graphics, &mut saved) != 0 {
                return;
            }
            GdipTranslateWorldTransform(self.graphics, x, y, MatrixOrderPrepend);
            GdipScaleWorldTransform(self.graphics, sx, sy, MatrixOrderPrepend);
            GdipTranslateWorldTransform(self.graphics, -px, -py, MatrixOrderPrepend);
        }
        draw(self);
        // SAFETY: restores the state saved above.
        unsafe { GdipRestoreGraphics(self.graphics, saved) };
    }

    /// Limits drawing to a rounded rectangle.
    pub fn clipped(&mut self, area: Area, radius: f32, draw: impl FnOnce(&mut Self)) {
        let mut saved = 0;
        // SAFETY: the clip path is built in the canvas's own path and restored below.
        unsafe {
            if GdipSaveGraphics(self.graphics, &mut saved) != 0 {
                return;
            }
            self.rounded(area, radius);
            GdipSetClipPath(self.graphics, self.path, CombineModeIntersect);
        }
        draw(self);
        // SAFETY: restores the state saved above.
        unsafe { GdipRestoreGraphics(self.graphics, saved) };
    }

    pub fn radial_gradient<const N: usize>(
        &self,
        area: Area,
        center: (f32, f32),
        stops: [(f32, Color); N],
    ) -> Option<Gradient> {
        let mut brush = null_mut();
        // SAFETY: the brush is owned by the returned gradient; arrays outlive the calls.
        unsafe {
            GdipResetPath(self.path);
            GdipAddPathEllipse(self.path, area.x, area.y, area.w, area.h);
            if GdipCreatePathGradientFromPath(self.path, &mut brush) != 0 {
                return None;
            }
            let gradient = Gradient(brush.cast());
            // GDI+ orders radial stops from the boundary towards the center.
            let colors: [Color; N] = std::array::from_fn(|i| stops[N - 1 - i].1);
            let positions: [f32; N] = std::array::from_fn(|i| 1. - stops[N - 1 - i].0);
            if GdipSetPathGradientCenterPoint(brush, &point(center)) != 0
                || GdipSetPathGradientPresetBlend(
                    brush,
                    colors.as_ptr(),
                    positions.as_ptr(),
                    N as i32,
                ) != 0
            {
                return None;
            }
            Some(gradient)
        }
    }

    /// A soft radial light: `stops` run from the center (0) to the edge (1).
    pub fn glow<const N: usize>(&self, area: Area, stops: [(f32, Color); N]) {
        if area.w > 0.
            && area.h > 0.
            && let Some(gradient) = self.radial_gradient(area, area.center(), stops)
        {
            self.gradient_ellipse(area, &gradient);
        }
    }

    pub fn gradient_ellipse(&self, area: Area, gradient: &Gradient) {
        // SAFETY: the brush and graphics are live GDI+ objects.
        unsafe { GdipFillEllipse(self.graphics, gradient.0, area.x, area.y, area.w, area.h) };
    }

    pub fn ellipse(&self, area: Area, color: Color) {
        // SAFETY: the canvas brush is a live solid fill.
        unsafe {
            GdipSetSolidFillColor(self.brush, color);
            GdipFillEllipse(
                self.graphics,
                self.brush.cast(),
                area.x,
                area.y,
                area.w,
                area.h,
            );
        }
    }

    pub fn gradient_polygon(&self, points: &[(f32, f32)], gradient: &Gradient) {
        self.fill_polygon(points, gradient.0);
    }

    pub fn polygon(&self, points: &[(f32, f32)], color: Color) {
        // SAFETY: the canvas brush is a live solid fill.
        unsafe { GdipSetSolidFillColor(self.brush, color) };
        self.fill_polygon(points, self.brush.cast());
    }

    fn fill_polygon(&self, points: &[(f32, f32)], brush: *mut GpBrush) {
        let points: Vec<_> = points.iter().copied().map(point).collect();
        // SAFETY: the brush is live and the point array outlives the call.
        unsafe {
            GdipFillPolygon(
                self.graphics,
                brush,
                points.as_ptr(),
                points.len() as i32,
                FillModeWinding,
            );
        }
    }

    pub fn outline(&self, points: &[(f32, f32)], color: Color, width: f32) {
        let points: Vec<_> = points.iter().copied().map(point).collect();
        self.pen(color, width);
        // SAFETY: the point array outlives the call.
        unsafe {
            GdipSetPenLineJoin(self.pen, LineJoinRound);
            GdipDrawPolygon(
                self.graphics,
                self.pen,
                points.as_ptr(),
                points.len() as i32,
            );
        }
    }

    pub fn gradient_panel(&self, area: Area, radius: f32, gradient: &Gradient) {
        self.rounded(area, radius);
        // SAFETY: the path was just rebuilt for this area.
        unsafe { GdipFillPath(self.graphics, gradient.0, self.path) };
    }

    pub fn panel(&self, area: Area, radius: f32, color: Color, line: Option<Color>) {
        self.rounded(area, radius);
        // SAFETY: the path was just rebuilt for this area.
        unsafe {
            GdipSetSolidFillColor(self.brush, color);
            GdipFillPath(self.graphics, self.brush.cast(), self.path);
            if let Some(line) = line {
                self.pen(line, 1.);
                GdipDrawPath(self.graphics, self.pen, self.path);
            }
        }
    }

    pub fn arcs(&self, area: Area, starts: &[f32], sweep: f32, width: f32, color: Color) {
        self.pen(color, width);
        self.stroke_arcs(self.pen, area, starts, sweep);
    }

    pub fn gradient_arcs(
        &self,
        area: Area,
        starts: &[f32],
        sweep: f32,
        width: f32,
        gradient: &Gradient,
    ) {
        self.with_gradient_pen(gradient, width, |pen| {
            self.stroke_arcs(pen, area, starts, sweep)
        });
    }

    pub fn line(&self, (x1, y1): (f32, f32), (x2, y2): (f32, f32), color: Color, width: f32) {
        self.pen(color, width);
        // SAFETY: the canvas pen is live.
        unsafe { GdipDrawLine(self.graphics, self.pen, x1, y1, x2, y2) };
    }

    pub fn text(&mut self, area: Area, text: &str, size: u8, bold: bool, color: Color) {
        if text.is_empty() || area.w <= 0. || area.h <= 0. {
            return;
        }
        let font = *self.fonts.entry((size, bold)).or_insert_with(|| {
            let mut font = null_mut();
            // SAFETY: the family is live; the font is released in Drop.
            unsafe {
                GdipCreateFont(
                    self.family,
                    size as f32,
                    if bold {
                        FontStyleBold
                    } else {
                        FontStyleRegular
                    },
                    UnitPixel,
                    &mut font,
                );
            }
            font
        });
        if font.is_null() {
            return;
        }
        let text: Vec<u16> = text.encode_utf16().collect();
        let bounds = RectF {
            X: area.x,
            Y: area.y,
            Width: area.w,
            Height: area.h,
        };
        // SAFETY: the text, bounds, font, format, and brush are live for the call.
        unsafe {
            GdipSetSolidFillColor(self.brush, color);
            GdipDrawString(
                self.graphics,
                text.as_ptr(),
                text.len() as i32,
                font,
                &bounds,
                self.format,
                self.brush.cast(),
            );
        }
    }

    fn with_gradient_pen(&self, gradient: &Gradient, width: f32, draw: impl FnOnce(*mut GpPen)) {
        let mut pen = null_mut();
        // SAFETY: the pen is created from a live brush and deleted after drawing.
        unsafe {
            if GdipCreatePen2(gradient.0, width, UnitWorld, &mut pen) != 0 {
                return;
            }
            GdipSetPenStartCap(pen, LineCapRound);
            GdipSetPenEndCap(pen, LineCapRound);
        }
        draw(pen);
        // SAFETY: deletes the pen created above.
        unsafe { GdipDeletePen(pen) };
    }

    fn stroke_arcs(&self, pen: *mut GpPen, area: Area, starts: &[f32], sweep: f32) {
        for &start in starts {
            // SAFETY: the pen and graphics are live.
            unsafe {
                if sweep >= 360. {
                    GdipDrawEllipse(self.graphics, pen, area.x, area.y, area.w, area.h);
                } else {
                    GdipDrawArc(
                        self.graphics,
                        pen,
                        area.x,
                        area.y,
                        area.w,
                        area.h,
                        start,
                        sweep,
                    );
                }
            }
        }
    }

    fn rounded(&self, area: Area, radius: f32) {
        let d = (radius * 2.).min(area.h).min(area.w);
        // SAFETY: rebuilds the canvas's own path.
        unsafe {
            GdipResetPath(self.path);
            if d <= 0. {
                GdipAddPathRectangle(self.path, area.x, area.y, area.w, area.h);
                return;
            }
            for (x, y, angle) in [
                (area.x, area.y, 180.),
                (area.right() - d, area.y, 270.),
                (area.right() - d, area.bottom() - d, 0.),
                (area.x, area.bottom() - d, 90.),
            ] {
                GdipAddPathArc(self.path, x, y, d, d, angle, 90.);
            }
            GdipClosePathFigure(self.path);
        }
    }

    fn pen(&self, color: Color, width: f32) {
        // SAFETY: the canvas pen is live.
        unsafe {
            GdipSetPenColor(self.pen, color);
            GdipSetPenWidth(self.pen, width);
            GdipSetPenStartCap(self.pen, LineCapRound);
            GdipSetPenEndCap(self.pen, LineCapRound);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: each object is owned by this canvas and deleted once, the graphics
        // before the bitmap it draws into.
        unsafe {
            for (_, font) in self.fonts.drain() {
                if !font.is_null() {
                    GdipDeleteFont(font);
                }
            }
            if !self.family.is_null() {
                GdipDeleteFontFamily(self.family);
            }
            if !self.format.is_null() {
                GdipDeleteStringFormat(self.format);
            }
            if !self.path.is_null() {
                GdipDeletePath(self.path);
            }
            if !self.pen.is_null() {
                GdipDeletePen(self.pen);
            }
            if !self.brush.is_null() {
                GdipDeleteBrush(self.brush.cast());
            }
            if !self.graphics.is_null() {
                GdipDeleteGraphics(self.graphics);
            }
            if !self.bitmap.is_null() {
                GdipDisposeImage(self.bitmap.cast());
            }
        }
    }
}
