use crate::{interop::*, warp::*};
use anyhow::Result;
use windows::{
    UI::Composition::*,
    Win32::{
        Foundation::*,
        Graphics::{DirectComposition::*, Dwm::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{Interface, w},
};
use windows_numerics::{Matrix4x4, Vector2};

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}
pub struct Host(pub HWND);
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}
impl Host {
    pub fn new() -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = w!("Glass.Genie");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            });
            let host = Self(CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_NOREDIRECTIONBITMAP,
                class,
                class,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?);
            SetLayeredWindowAttributes(host.0, Default::default(), 255, LWA_ALPHA)?;
            DwmSetWindowAttribute(
                host.0,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&1i32 as *const i32).cast(),
                4,
            )?;
            Ok(host)
        }
    }
    pub fn place(&self, r: RECT) -> Result<()> {
        unsafe {
            SetWindowPos(
                self.0,
                Some(HWND_TOPMOST),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
        Ok(())
    }
}

pub struct Overlay {
    thumb: Option<Thumbnail>,
    _target: CompositionTarget,
    surface: CompositionVisualSurface,
    sprites: Vec<(SpriteVisual, CompositionSurfaceBrush)>,
    size: Vector2,
    pub host: Host,
    fade: SpriteVisual,
    effect: Effect,
    point: f64,
}
impl Overlay {
    pub fn new(dev: &IDCompositionDesktopDevice) -> Result<Self> {
        anyhow::ensure!(!crate::game_running(), "game running");
        let host = Host::new()?;
        let c = dev.cast::<Compositor>()?;
        let target =
            unsafe { dev.CreateTargetForHwnd(host.0, true)? }.cast::<CompositionTarget>()?;
        let root = c.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let surface = c.CreateVisualSurface()?;
        let mut sprites = Vec::with_capacity(BANDS);
        let children = root.Children()?;
        for _ in 0..BANDS {
            let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
            brush.SetStretch(CompositionStretch::None)?;
            brush.SetHorizontalAlignmentRatio(0.)?;
            brush.SetVerticalAlignmentRatio(0.)?;
            let sprite = c.CreateSpriteVisual()?;
            sprite.SetBrush(&brush)?;
            sprite.SetBorderMode(CompositionBorderMode::Hard)?;
            children.InsertAtTop(&sprite)?;
            sprites.push((sprite, brush));
        }
        let fade = c.CreateSpriteVisual()?;
        fade.SetBrush(&c.CreateColorBrushWithColor(windows::UI::Color {
            A: 110,
            R: 120,
            G: 130,
            B: 145,
        })?)?;
        children.InsertAtTop(&fade)?;
        Ok(Self {
            _target: target,
            thumb: None,
            sprites,
            size: Vector2::default(),
            host,
            surface,
            fade,
            effect: Effect::Genie,
            point: 1.,
        })
    }
    pub fn bind(
        &mut self,
        dev: &IDCompositionDesktopDevice,
        source: HWND,
        size: Vector2,
        edge: Edge,
        effect: Effect,
    ) -> Result<()> {
        self.effect = effect;
        self.point =
            unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(source) }.max(96) as f64 / 96.;
        let Ok((thumb, visual)) = thumbnail(dev, self.host.0, source, size) else {
            self.fade.SetSize(size)?;
            self.fade.SetIsVisible(true)?;
            return Ok(());
        };
        self.thumb = Some(thumb);
        self.fade.SetIsVisible(false)?;
        self.surface.SetSourceVisual(&visual)?;
        self.surface.SetSourceSize(size)?;
        let count = if effect == Effect::Scale { 1 } else { BANDS };
        let part = if edge == Edge::Bottom {
            Vector2 {
                X: size.X,
                Y: size.Y / count as f32,
            }
        } else {
            Vector2 {
                X: size.X / count as f32,
                Y: size.Y,
            }
        };
        self.size = part;
        for (i, (sprite, brush)) in self.sprites.iter().enumerate() {
            sprite.SetIsVisible(i < count)?;
            if i >= count {
                continue;
            }
            let offset = match edge {
                Edge::Bottom => Vector2 {
                    X: 0.,
                    Y: -(i as f32) * part.Y,
                },
                Edge::Right => Vector2 {
                    X: -(i as f32) * part.X,
                    Y: 0.,
                },
                Edge::Left => Vector2 {
                    X: -((count - 1 - i) as f32) * part.X,
                    Y: 0.,
                },
            };
            brush.SetOffset(offset)?;
            sprite.SetSize(part)?;
        }
        Ok(())
    }
    pub fn freeze(&self) {
        if let Some(t) = &self.thumb {
            t.freeze();
        }
    }
    pub fn clear(&mut self) {
        unsafe {
            let _ = ShowWindow(self.host.0, SW_HIDE);
        }
        let _ = self.surface.SetSourceVisual(None);
        self.thumb = None;
    }
    pub fn draw(&self, t: f64, w: Rect, d: Rect, edge: Edge) -> Result<()> {
        if self.thumb.is_none() {
            self.fade.SetOffset(windows_numerics::Vector3 {
                X: w.left as f32,
                Y: w.top as f32,
                Z: 0.,
            })?;
            self.fade.SetOpacity((1. - t) as f32)?;
            return Ok(());
        }
        let w = w.towards(edge);
        let d = d.towards(edge);
        if self.effect == Effect::Scale {
            self.sprites[0]
                .0
                .SetTransformMatrix(matrix(scale(t, w, d), self.size, edge))?;
        } else {
            for ((sprite, _), band) in self.sprites.iter().zip(warp_at_scale(t, w, d, self.point)) {
                sprite.SetTransformMatrix(matrix(band, self.size, edge))?;
            }
        }
        Ok(())
    }
}
// The homogeneous divisor must change in proportion to the reciprocal width.
// Otherwise adjacent bands meet at the centre but split towards their ends.
fn matrix(b: Band, size: Vector2, edge: Edge) -> Matrix4x4 {
    let (a, z) = if edge == Edge::Left {
        (b.end, b.start)
    } else {
        (b.start, b.end)
    };
    let (u, v) = if edge == Edge::Bottom {
        (size.X, size.Y)
    } else {
        (size.Y, size.X)
    };
    let k = (a.right - a.left) / (z.right - z.left);
    let scale = (a.right - a.left) as f32 / u;
    let skew = (z.left * k - a.left) as f32 / v;
    let sign = if edge == Edge::Left { -1. } else { 1. };
    let along = sign * (z.y * k - a.y) as f32 / v;
    let origin = sign * a.y as f32;
    let perspective = (k - 1.) as f32 / v;
    let mut m = Matrix4x4 {
        M33: 1.,
        M44: 1.,
        ..Default::default()
    };
    if edge == Edge::Bottom {
        m.M11 = scale;
        m.M21 = skew;
        m.M22 = along;
        m.M24 = perspective;
        m.M41 = a.left as f32;
        m.M42 = origin;
    } else {
        m.M22 = scale;
        m.M12 = skew;
        m.M11 = along;
        m.M14 = perspective;
        m.M42 = a.left as f32;
        m.M41 = origin;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projective_strip_corners_follow_the_funnel_on_each_edge() {
        let size = Vector2 { X: 317.5, Y: 7.25 };
        for edge in [Edge::Bottom, Edge::Left, Edge::Right] {
            let a = Row {
                y: 123.,
                left: 67.,
                right: 355.,
                v: 0.,
            };
            let b = Row {
                y: 148.,
                left: 101.,
                right: 350.,
                v: 1.,
            };
            let m = matrix(Band { start: a, end: b }, size, edge);
            for (row, v) in [(a, 0.), (b, 1.)] {
                for (u, x) in [(0., row.left), (1., row.right)] {
                    let (u, v, expected) = match edge {
                        Edge::Bottom => (u, v, [x, row.y]),
                        Edge::Right => (v, u, [row.y, x]),
                        Edge::Left => (1. - v, u, [-row.y, x]),
                    };
                    let (u, v) = (u * size.X, v * size.Y);
                    let d = u * m.M14 + v * m.M24 + m.M44;
                    let actual = [
                        (u * m.M11 + v * m.M21 + m.M41) / d,
                        (u * m.M12 + v * m.M22 + m.M42) / d,
                    ];
                    for (a, e) in actual.into_iter().zip(expected) {
                        assert!((f64::from(a) - e).abs() < 0.0001);
                    }
                }
            }
        }
    }
}
