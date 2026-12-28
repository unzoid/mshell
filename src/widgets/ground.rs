//! The picture behind the widgets. It is read from the wallpaper that Windows shows, once, and
//! not from the screen all the time.
use crate::{backdrop::CaptureRect, overlay::StaticBackdrop};
use anyhow::{Context as _, Result, ensure};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};
use tiny_skia::{Color, Pixmap, PixmapPaint, Transform};
use windows::{
    Win32::{
        Foundation::{GENERIC_READ, RECT},
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPRGBA, IWICBitmapSource,
            IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
            WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand, WICRect,
        },
        System::Com::{
            CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance,
            CoInitializeEx, CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            DESKTOP_WALLPAPER_POSITION, DWPOS_CENTER, DWPOS_FIT, DWPOS_SPAN, DWPOS_STRETCH,
            DWPOS_TILE, DesktopWallpaper, IDesktopWallpaper,
        },
    },
    core::{HSTRING, PWSTR},
};

/// All that decides what the wallpaper looks like.
#[derive(Clone, Debug, PartialEq)]
struct Wall {
    file: Option<(PathBuf, Option<SystemTime>)>,
    how: DESKTOP_WALLPAPER_POSITION,
    color: u32,
    /// Left, top, width and height of the screen it is on, or of all of them.
    screen: (i32, i32, u32, u32),
}

pub struct Ground {
    source: Arc<StaticBackdrop>,
    /// What is shown, and whether its file could be read.
    seen: Mutex<Option<(Wall, CaptureRect, bool)>>,
    busy: AtomicBool,
    fresh: AtomicBool,
    /// Another picture is there.
    tells: fn(),
}

impl Ground {
    pub fn new(tells: fn()) -> Self {
        Self {
            source: Arc::default(),
            seen: Mutex::default(),
            busy: AtomicBool::new(false),
            fresh: AtomicBool::new(false),
            tells,
        }
    }

    pub fn source(&self) -> Arc<StaticBackdrop> {
        self.source.clone()
    }

    /// Whether there is another picture since the last time.
    pub fn took(&self) -> bool {
        self.fresh.swap(false, Ordering::AcqRel)
    }

    /// Reads what is at `area` of the screen, unless it is known.
    pub fn look(self: &Arc<Self>, area: CaptureRect) {
        if self.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let own = self.clone();
        let work = move || {
            let changed = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
                .ok()
                .map_err(Into::into)
                .and_then(|()| {
                    let done = own.read(area);
                    unsafe { CoUninitialize() };
                    done
                });
            own.busy.store(false, Ordering::Release);
            match changed {
                Ok(true) => {
                    own.fresh.store(true, Ordering::Release);
                    (own.tells)();
                }
                Ok(false) => {}
                Err(error) => eprintln!("The widgets have no wallpaper: {error}"),
            }
        };
        let started = std::thread::Builder::new()
            .name("wallpaper".into())
            .spawn(work);
        if started.is_err() {
            self.busy.store(false, Ordering::Release);
        }
    }

    fn read(&self, area: CaptureRect) -> Result<bool> {
        self.show(wall(area)?, area)
    }

    /// Whether there is another picture now.
    fn show(&self, wall: Wall, area: CaptureRect) -> Result<bool> {
        let mut seen = self.seen.lock().unwrap();
        let same = seen
            .as_ref()
            .filter(|own| (&own.0, own.1) == (&wall, area))
            .map(|own| own.2);
        if same == Some(true) {
            return Ok(false);
        }
        let picture = draw(&wall, area);
        let whole = picture.is_ok();
        let picture = match picture {
            Ok(own) => own,
            // It is tried again with the next look.
            Err(_) if same.is_some() => return Ok(false),
            Err(error) => {
                eprintln!("The wallpaper can't be read: {error}");
                let plain = Wall {
                    file: None,
                    ..wall.clone()
                };
                draw(&plain, area)?
            }
        };
        self.source.set_region(&picture, 0, 0, area.w, area.h);
        *seen = Some((wall, area, whole));
        Ok(true)
    }
}

fn text(own: PWSTR) -> String {
    let text = unsafe { own.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(own.0.cast())) };
    text
}

fn wall(area: CaptureRect) -> Result<Wall> {
    unsafe {
        let all: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        let how = all.GetPosition()?;
        let color = all.GetBackgroundColor()?.0;
        let mut screens = Vec::new();
        for i in 0..all.GetMonitorDevicePathCount()? {
            let id = HSTRING::from(text(all.GetMonitorDevicePathAt(i)?));
            // One that was there before has no place.
            if let Ok(place) = all.GetMonitorRECT(&id)
                && place.right > place.left
            {
                screens.push((id, place));
            }
        }
        let at = (area.x + area.w as i32 / 2, area.y + area.h as i32 / 2);
        let (id, place) = screens
            .iter()
            .find(|(_, own)| {
                (own.left..own.right).contains(&at.0) && (own.top..own.bottom).contains(&at.1)
            })
            .context("no screen there")?;
        let whole = |a: RECT, b: &(HSTRING, RECT)| RECT {
            left: a.left.min(b.1.left),
            top: a.top.min(b.1.top),
            right: a.right.max(b.1.right),
            bottom: a.bottom.max(b.1.bottom),
        };
        let place = match how {
            DWPOS_SPAN => screens.iter().fold(*place, whole),
            _ => *place,
        };
        let file = all.GetWallpaper(id).map(text).unwrap_or_default();
        let file = (!file.is_empty()).then(|| {
            let path = PathBuf::from(file);
            let at = std::fs::metadata(&path).and_then(|own| own.modified()).ok();
            (path, at)
        });
        Ok(Wall {
            file,
            how,
            color,
            screen: (
                place.left,
                place.top,
                (place.right - place.left) as u32,
                (place.bottom - place.top) as u32,
            ),
        })
    }
}

/// How large a picture is on a screen, and where.
fn fitted(
    how: DESKTOP_WALLPAPER_POSITION,
    (w, h): (u32, u32),
    (wide, high): (u32, u32),
) -> (f64, f64, f64, f64) {
    let (w, h, wide, high) = (f64::from(w), f64::from(h), f64::from(wide), f64::from(high));
    let (a, b) = (wide / w, high / h);
    let (w, h) = match how {
        DWPOS_TILE => return (0., 0., w, h),
        DWPOS_CENTER => (w, h),
        DWPOS_STRETCH => (wide, high),
        DWPOS_FIT => (w * a.min(b), h * a.min(b)),
        _ => (w * a.max(b), h * a.max(b)),
    };
    ((wide - w) / 2., (high - h) / 2., w, h)
}

fn draw(wall: &Wall, area: CaptureRect) -> Result<Pixmap> {
    let mut onto = Pixmap::new(area.w, area.h).context("no room")?;
    let [r, g, b, _] = wall.color.to_le_bytes();
    onto.fill(Color::from_rgba8(r, g, b, 255));
    let Some((file, _)) = &wall.file else {
        return Ok(onto);
    };
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = wic.CreateDecoderFromFilename(
            &HSTRING::from(file.as_os_str()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        ensure!(w > 0 && h > 0, "an empty picture");
        let (left, top, wide, high) = wall.screen;
        let (x, y, fit_w, fit_h) = fitted(wall.how, (w, h), (wide, high));
        let scaler = wic.CreateBitmapScaler()?;
        let (fit_w, fit_h) = (fit_w.round().max(1.) as u32, fit_h.round().max(1.) as u32);
        scaler.Initialize(&frame, fit_w, fit_h, WICBitmapInterpolationModeFant)?;
        let colors = wic.CreateFormatConverter()?;
        colors.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.,
            WICBitmapPaletteTypeCustom,
        )?;
        // Where the picture begins in the area.
        let x = left + x.round() as i32 - area.x;
        let y = top + y.round() as i32 - area.y;
        let mut place = |x: i32, y: i32| part(&colors, (x, y), (fit_w, fit_h), &mut onto);
        if wall.how == DWPOS_TILE {
            let (step_x, step_y) = (fit_w as usize, fit_h as usize);
            for y in (y..area.h as i32).step_by(step_y) {
                for x in (x..area.w as i32).step_by(step_x) {
                    place(x, y)?;
                }
            }
        } else {
            place(x, y)?;
        }
    }
    Ok(onto)
}

/// Puts what can be seen of a picture at `x` and `y`.
fn part(
    from: &IWICBitmapSource,
    (x, y): (i32, i32),
    (w, h): (u32, u32),
    onto: &mut Pixmap,
) -> Result<()> {
    let (left, top) = (x.max(0), y.max(0));
    let right = (x + w as i32).min(onto.width() as i32);
    let bottom = (y + h as i32).min(onto.height() as i32);
    if left >= right || top >= bottom {
        return Ok(());
    }
    let (w, h) = ((right - left) as u32, (bottom - top) as u32);
    let mut own = Pixmap::new(w, h).context("no room")?;
    let area = WICRect {
        X: left - x,
        Y: top - y,
        Width: w as i32,
        Height: h as i32,
    };
    unsafe { from.CopyPixels(&area, w * 4, own.data_mut())? };
    let paint = PixmapPaint::default();
    onto.draw_pixmap(left, top, own.as_ref(), &paint, Transform::identity(), None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fills_or_fits_like_windows_does() {
        use windows::Win32::UI::Shell::DWPOS_FILL;
        let own = |how| fitted(how, (400, 100), (200, 100));
        assert_eq!(own(DWPOS_FILL), (-100., 0., 400., 100.));
        assert_eq!(own(DWPOS_FIT), (0., 25., 200., 50.));
        assert_eq!(own(DWPOS_STRETCH), (0., 0., 200., 100.));
        assert_eq!(own(DWPOS_CENTER), (-100., 0., 400., 100.));
        assert_eq!(own(DWPOS_TILE), (0., 0., 400., 100.));
    }

    #[test]
    fn a_file_that_is_gone_leaves_the_plain_color() {
        let ground = Ground::new(|| ());
        let wall = Wall {
            file: Some(("Z:/nothing/here.png".into(), None)),
            how: DWPOS_CENTER,
            color: 0x0030_2010,
            screen: (0, 0, 100, 100),
        };
        let area = CaptureRect {
            x: 0,
            y: 0,
            w: 4,
            h: 4,
        };
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
        assert!(ground.show(wall.clone(), area).unwrap());
        assert!(!ground.show(wall, area).unwrap());
        let mut first = [0; 4];
        use crate::overlay::FrameSource as _;
        ground
            .source
            .with_latest(&mut |own| first.copy_from_slice(&own.bgra[..4]));
        assert_eq!(first, [0x30, 0x20, 0x10, 255]);
    }

    #[test]
    fn a_piece_of_the_file_lies_where_the_screen_has_it() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("wall.png");
        let mut picture = Pixmap::new(200, 100).unwrap();
        for (i, own) in picture.pixels_mut().iter_mut().enumerate() {
            let x = (i % 200) as u8;
            *own = tiny_skia::PremultipliedColorU8::from_rgba(x, (i / 200) as u8, 9, 255).unwrap();
        }
        picture.save_png(&file).unwrap();
        let wall = Wall {
            file: Some((file, None)),
            how: DWPOS_CENTER,
            color: 0x0030_2010,
            screen: (1000, 0, 100, 200),
        };
        let area = CaptureRect {
            x: 1010,
            y: 40,
            w: 20,
            h: 20,
        };
        let own = draw(&wall, area).unwrap();
        let at = |x, y| {
            let own = own.pixel(x, y).unwrap();
            [own.red(), own.green(), own.blue()]
        };
        assert_eq!(at(0, 0), [0x10, 0x20, 0x30], "above the picture");
        assert_eq!(at(0, 10), [60, 0, 9]);
        assert_eq!(at(19, 19), [79, 9, 9]);
    }
}
