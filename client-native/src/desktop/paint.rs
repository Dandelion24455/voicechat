// A DC target keeps this surface independent of the game renderer.
// It only draws when Windows asks for a paint, and is released on hide.
use std::collections::HashMap;
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::HDC,
        },
    },
    core::{Result, w},
};
pub type Box2 = [i32; 4];
use super::theme::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SystemParametersInfoW,
};

// Use the Windows message font for both DirectWrite and the native edit controls.
pub fn message_face() -> [u16; 32] {
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: metrics is writable and cbSize is the exact struct size.
    if unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            (&mut metrics as *mut NONCLIENTMETRICSW).cast(),
            0,
        )
    } != 0
    {
        return metrics.lfMessageFont.lfFaceName;
    }
    let mut fallback = [0; 32];
    for (d, c) in fallback.iter_mut().zip("Segoe UI".encode_utf16()) {
        *d = c
    }
    fallback
}
pub const WIDTH: i32 = 404;
pub const HEIGHT: i32 = 524;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextStyle {
    Regular,
    Centered,
    Icon,
    Heading,
    Brand,
}

pub enum Item {
    Shape(Box2, i32, u32),
    Label(Box2, String, i32, u32, TextStyle),
}
#[derive(Default)]
pub struct Scene {
    pub primary: Option<Box2>,
    pub hover: u32,
    pub items: Vec<Item>,
    pub hits: Vec<(Box2, i32)>,
}
impl Scene {
    pub fn shape(&mut self, b: Box2, r: i32, c: u32) {
        self.items.push(Item::Shape(b, r, c))
    }
    pub fn label(&mut self, b: Box2, s: impl Into<String>, size: i32, c: u32) {
        self.items
            .push(Item::Label(b, s.into(), size, c, TextStyle::Regular))
    }
    pub fn center(&mut self, b: Box2, s: impl Into<String>, size: i32, c: u32) {
        self.items
            .push(Item::Label(b, s.into(), size, c, TextStyle::Centered))
    }
    pub fn heading(&mut self, b: Box2, text: impl Into<String>, size: i32) {
        self.items
            .push(Item::Label(b, text.into(), size, INK, TextStyle::Heading))
    }
    pub fn brand(&mut self, b: Box2) {
        self.items
            .push(Item::Label(b, "Puff".into(), 26, ACCENT, TextStyle::Brand))
    }
    pub fn glyph(&mut self, b: Box2, symbol: &str, size: i32, c: u32) {
        self.items
            .push(Item::Label(b, symbol.into(), size, c, TextStyle::Icon))
    }
    pub fn button(&mut self, b: Box2, id: i32, text: &str, color: u32) {
        if color == ACCENT {
            self.primary = Some(b);
        }
        if color == FIELD {
            self.field(b)
        } else if color != BG {
            self.shape(b, 8, color)
        }
        self.center(b, text, 14, if color == ACCENT { BG } else { INK });
        self.hits.push((b, id))
    }
    pub fn hit(&self, x: i32, y: i32) -> Option<i32> {
        self.hits
            .iter()
            .rev()
            .find(|([a, b, w, h], _)| x >= *a && y >= *b && x < a + w && y < b + h)
            .map(|(_, id)| *id)
    }
    pub fn field(&mut self, [x, y, w, h]: Box2) {
        self.shape([x, y, w, h], 9, EDGE);
        self.shape([x + 1, y + 1, w - 2, h - 2], 8, FIELD);
    }
    pub fn link(&mut self, b: Box2, id: i32, text: &str, c: u32) {
        self.center(b, text, 13, c);
        self.hits.push((b, id))
    }
    pub fn icon(&mut self, b: Box2, id: i32, symbol: &str) {
        self.glyph(b, symbol, 16, SECONDARY);
        self.hits.push((b, id))
    }
}

fn rgba(c: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((c >> 16) & 255) as f32 / 255.,
        g: ((c >> 8) & 255) as f32 / 255.,
        b: (c & 255) as f32 / 255.,
        a: 1.,
    }
}
fn rect([x, y, w, h]: Box2) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x as _,
        top: y as _,
        right: (x + w) as _,
        bottom: (y + h) as _,
    }
}
pub struct Canvas {
    dc: ID2D1DCRenderTarget,
    ink: ID2D1SolidColorBrush,
    fonts: IDWriteFactory,
    face: [u16; 32],
    formats: HashMap<(i32, TextStyle), IDWriteTextFormat>,
}
impl Canvas {
    pub fn new() -> Result<Self> {
        // All COM drawing objects are owned and released by the main window thread.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dc = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                ..Default::default()
            })?;
            let ink = dc.CreateSolidColorBrush(&rgba(INK), None)?;
            Ok(Self {
                dc,
                ink,
                fonts: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                face: message_face(),
                formats: HashMap::new(),
            })
        }
    }
    pub fn render(&mut self, hdc: isize, w: i32, h: i32, dpi: f32, scene: &Scene) -> Result<()> {
        unsafe {
            self.dc.BindDC(
                HDC(hdc),
                &RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
            )?;
            self.dc.SetDpi(dpi, dpi);
            self.dc.BeginDraw();
            self.dc.Clear(Some(&rgba(BG)));
            for item in &scene.items {
                match item {
                    Item::Shape(b, r, c) => {
                        let color = if scene.primary == Some(*b) {
                            action_color(scene.hover)
                        } else {
                            *c
                        };
                        self.ink.SetColor(&rgba(color));
                        self.dc.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: rect(*b),
                                radiusX: *r as _,
                                radiusY: *r as _,
                            },
                            &self.ink,
                        );
                    }
                    Item::Label(b, s, sz, c, style) => {
                        if let std::collections::hash_map::Entry::Vacant(entry) =
                            self.formats.entry((*sz, *style))
                        {
                            let fmt = self.fonts.CreateTextFormat(
                                match style {
                                    TextStyle::Icon => w!("Segoe MDL2 Assets"),
                                    TextStyle::Brand => w!("Segoe UI"),
                                    _ => windows::core::PCWSTR(self.face.as_ptr()),
                                },
                                None,
                                if matches!(style, TextStyle::Brand | TextStyle::Heading) {
                                    DWRITE_FONT_WEIGHT_BOLD
                                } else {
                                    DWRITE_FONT_WEIGHT_NORMAL
                                },
                                if *style == TextStyle::Brand {
                                    DWRITE_FONT_STYLE_ITALIC
                                } else {
                                    DWRITE_FONT_STYLE_NORMAL
                                },
                                DWRITE_FONT_STRETCH_NORMAL,
                                *sz as f32,
                                w!("zh-CN"),
                            )?;
                            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                            fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                            if matches!(style, TextStyle::Centered | TextStyle::Icon) {
                                fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                            }
                            entry.insert(fmt);
                        }
                        self.ink.SetColor(&rgba(*c));
                        self.dc.DrawText(
                            &s.encode_utf16().collect::<Vec<_>>(),
                            &self.formats[&(*sz, *style)],
                            &rect(*b),
                            &self.ink,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }
            self.dc.EndDraw(None, None)
        }
    }
}
