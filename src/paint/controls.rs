use super::*;
use crate::controls::{Link, Shape, TILES, Widget, Widget::*};
use crate::live;

const BLUE: [u8; 4] = [0, 122, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
fn white(a: u8) -> [u8; 4] {
    [255, 255, 255, a]
}

impl Canvas<'_> {
    fn disc(&mut self, x: f32, y: f32, r: f32, color: [u8; 4]) {
        self.fill(&PathBuilder::from_circle(x, y, r).unwrap(), color);
    }
    fn poly(&mut self, points: &[(f32, f32)], color: [u8; 4], width: f32) {
        let mut p = PathBuilder::new();
        p.move_to(points[0].0, points[0].1);
        for &(x, y) in &points[1..] {
            p.line_to(x, y);
        }
        self.line(&p.finish().unwrap(), color, width);
    }
    fn label(&mut self, text: &str, x: f32, cy: f32, size: f32, color: [u8; 4], max: f32) {
        let bold = size.is_sign_negative();
        let size = size.abs();
        let scale = size / 13.;
        // Media metadata and network names may be arbitrarily long or use
        // characters outside Inter. Clip on a glyph boundary and keep an ellipsis.
        let mut text: String = text
            .chars()
            .take(128)
            .map(|ch| {
                if ch.is_control() {
                    ' '
                } else if ch == ' ' || self.fonts.has_glyph(ch) {
                    ch
                } else {
                    '?'
                }
            })
            .collect();
        if text.trim().is_empty() {
            return;
        }
        if self.fonts.width(&text, bold) * scale > max {
            let dots = self.fonts.width("…", bold);
            while !text.is_empty() && (self.fonts.width(&text, bold) + dots) * scale > max {
                text.pop();
            }
            text.push('…');
        }
        let path = self
            .fonts
            .outline(&text, bold, 0., 0.)
            .transform(Transform::from_row(
                scale,
                0.,
                0.,
                scale,
                x,
                cy + size * 0.36,
            ))
            .unwrap();
        self.fill(&path, color);
    }

    fn wifi(&mut self, x: f32, y: f32, s: f32, color: [u8; 4]) {
        for (i, w) in [8.2, 5.05].into_iter().enumerate() {
            let v = y - 1.8 * s + i as f32 * 3.6 * s;
            let mut p = PathBuilder::new();
            p.move_to(x - w * s, v);
            p.cubic_to(
                x - w * 0.42 * s,
                v - 0.59 * w * s,
                x + w * 0.42 * s,
                v - 0.59 * w * s,
                x + w * s,
                v,
            );
            self.line(&p.finish().unwrap(), color, 2.65 * s);
        }
        let mut dot = PathBuilder::new();
        dot.move_to(x - 2.55 * s, y + 4.8 * s);
        dot.cubic_to(
            x - 1.42 * s,
            y + 3.46 * s,
            x + 1.42 * s,
            y + 3.46 * s,
            x + 2.55 * s,
            y + 4.8 * s,
        );
        dot.quad_to(x + 3.1 * s, y + 5.38 * s, x + 2.42 * s, y + 6.05 * s);
        dot.line_to(x + 0.83 * s, y + 7.61 * s);
        dot.quad_to(x, y + 8.38 * s, x - 0.83 * s, y + 7.61 * s);
        dot.line_to(x - 2.42 * s, y + 6.05 * s);
        dot.quad_to(x - 3.1 * s, y + 5.38 * s, x - 2.55 * s, y + 4.8 * s);
        dot.close();
        self.fill(&dot.finish().unwrap(), color);
    }
    fn air(&mut self, x: f32, y: f32, color: [u8; 4], s: f32) {
        for r in [3., 5.8, 8.6] {
            let points: Vec<_> = (0..=36)
                .map(|i| {
                    let a = 2.1 + 5.23 * i as f32 / 36.;
                    (x + r * s * a.cos(), y + r * s * a.sin())
                })
                .collect();
            self.poly(&points, color, s * 1.35);
        }
        self.disc(x, y, 1.23 * s, color);
    }
    fn bluetooth(&mut self, x: f32, y: f32, s: f32, color: [u8; 4]) {
        let points = [
            (-5., -4.),
            (4., 4.),
            (-1., 8.),
            (-1., -8.),
            (4., -4.),
            (-5., 4.),
        ];
        self.poly(
            &points.map(|(dx, dy)| (x + dx * s, y + dy * s)),
            color,
            1.85 * s,
        );
    }
    fn moon(&mut self, x: f32, y: f32, color: [u8; 4]) {
        let mut p = PathBuilder::new();
        p.move_to(x - 3., y - 8.5);
        p.cubic_to(x - 6., y - 1., x + 1., y + 5., x + 8.5, y + 2.5);
        p.cubic_to(x + 6., y + 11., x - 7., y + 11., x - 8.5, y + 2.);
        p.quad_to(x - 10., y - 5.5, x - 3., y - 8.5);
        self.fill(&p.finish().unwrap(), color);
    }
    /// Light that is added to the glass, as in the highlights of macOS.
    fn glow(&mut self, path: &Path, light: u8) {
        self.fill(path, white(light));
        // Premultiplied light without coverage adds to what is behind it.
        let b = path.bounds();
        let px = |v: f32, max: u32| ((v * self.scale) as i32).clamp(0, max as i32) as usize;
        let (w, h) = (self.image.width(), self.image.height());
        let columns = px(b.left(), w)..px(b.right() + 1., w);
        let rows = px(b.top(), h)..px(b.bottom() + 1., h);
        let lines = self.image.data_mut().as_chunks_mut::<4>().0;
        for line in lines
            .chunks_exact_mut(w as usize)
            .take(rows.end)
            .skip(rows.start)
        {
            for p in &mut line[columns.clone()] {
                p[3] = 0;
            }
        }
    }
    fn rule(&mut self, y: f32) {
        self.glow(&round(14., y, 280., 1., 0.5), 20);
    }
    /// The resting Switch of GPUI-Glass, while a live one cannot be shown.
    fn switch(&mut self, on: Option<bool>) {
        let enabled = on == Some(true);
        self.fill(
            &round(240., 9., 54., 24., 12.),
            match on {
                Some(true) => BLUE,
                Some(false) => [235, 235, 245, 76],
                None => [235, 235, 245, 38],
            },
        );
        self.fill(
            &round(if enabled { 260.6 } else { 241.7 }, 10.7, 31.7, 20.6, 10.3),
            white(if on.is_some() { 255 } else { 128 }),
        );
    }
    /// Let a label run out under the chevron instead of through it.
    fn fade_right(&mut self, from: f32, to: f32, top: f32, bottom: f32) {
        let px = |v: f32| (v * self.scale) as usize;
        let (start, end, right) = (px(from), px(to), px(to + 14.));
        let rows = px(top)..px(bottom);
        let stride = self.image.width() as usize;
        for line in self.image.data_mut().as_chunks_mut::<4>().0[..]
            .chunks_exact_mut(stride)
            .take(rows.end)
            .skip(rows.start)
        {
            for (x, p) in line.iter_mut().enumerate().take(right).skip(start) {
                let left = end.saturating_sub(x) * 255 / (end - start);
                *p = p.map(|c| (usize::from(c) * left / 255) as u8);
            }
        }
    }
    fn arrow(&mut self, x: f32, y: f32) {
        self.poly(
            &[(x - 2., y - 4.), (x + 2., y), (x - 2., y + 4.)],
            white(126),
            1.35,
        );
    }
    fn hotspot(&mut self, x: f32, y: f32) {
        for d in [1., -1.] {
            let mut p = PathBuilder::new();
            p.move_to(x - d * 4.5, y + d * 1.7);
            p.cubic_to(
                x - d * 8.6,
                y + d * 1.7,
                x - d * 8.6,
                y - d * 4.7,
                x - d * 4.5,
                y - d * 4.7,
            );
            p.line_to(x, y - d * 4.7);
            p.cubic_to(
                x + d * 4.4,
                y - d * 4.7,
                x + d * 4.4,
                y + d * 1.7,
                x,
                y + d * 1.7,
            );
            self.line(&p.finish().unwrap(), white(165), 1.45);
        }
    }

    fn small_symbol(&mut self, id: Widget, x: f32, y: f32, fg: [u8; 4]) {
        let soft = |a| [fg[0], fg[1], fg[2], a];
        match id {
            Multitasking => {
                for offset in [-7., 0., 7.] {
                    self.fill(&round(x - 14., y + offset - 2.2, 4.6, 4.6, 0.9), fg);
                }
                self.line(&round(x - 5., y - 8., 18., 16., 2.2), soft(146), 2.3);
            }
            Mirror => {
                let mut p = PathBuilder::new();
                p.move_to(x + 7., y - 6.);
                p.line_to(x + 7., y - 8.);
                p.quad_to(x + 7., y - 10.5, x + 4.5, y - 10.5);
                p.line_to(x - 10., y - 10.5);
                p.quad_to(x - 13., y - 10.5, x - 13., y - 7.5);
                p.line_to(x - 13., y + 2.);
                p.quad_to(x - 13., y + 5., x - 10., y + 5.);
                p.line_to(x - 7., y + 5.);
                self.line(&p.finish().unwrap(), fg, 2.4);
                self.line(&round(x - 7., y - 5., 20., 15., 2.5), fg, 2.4);
            }
            Appearance => {
                self.line(&PathBuilder::from_circle(x, y, 10.5).unwrap(), fg, 1.32);
                let mut p = PathBuilder::new();
                p.move_to(x, y - 10.5);
                p.cubic_to(x - 14., y - 10.5, x - 14., y + 10.5, x, y + 10.5);
                p.line_to(x, y - 4.);
                p.cubic_to(x + 5.6, y - 4., x + 5.6, y + 4., x, y + 4.);
                p.cubic_to(x - 5.6, y + 4., x - 5.6, y - 4., x, y - 4.);
                p.close();
                self.fill(&p.finish().unwrap(), fg);
            }
            Taskbar => {
                self.line(&round(x - 11.5, y - 8.5, 23., 17., 3.), soft(142), 2.2);
                self.poly(&[(x - 11., y - 4.7), (x + 11., y - 4.7)], soft(142), 1.7);
                self.fill(&round(x - 7.9, y + 3., 15.8, 3.3, 1.), fg);
            }
            _ => {}
        }
    }

    fn sun(&mut self, x: f32, y: f32, s: f32) {
        self.disc(x, y, 4.1 * s, WHITE);
        for i in 0..8 {
            let (sn, cs) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
            self.poly(
                &[
                    (x + 6.1 * cs, y + 6.1 * sn),
                    (x + (5. + s * 2.9) * cs, y + (5. + s * 2.9) * sn),
                ],
                WHITE,
                1.45 * s,
            );
        }
    }
    fn speaker_in(&mut self, x: f32, y: f32, color: [u8; 4]) {
        let mut p = PathBuilder::new();
        p.move_to(x - 4., y - 1.7);
        for (dx, dy) in [(-2., -1.7), (2., -4.8), (2., 4.8), (-2., 1.7), (-4., 1.7)] {
            p.line_to(x + dx, y + dy);
        }
        p.close();
        self.fill(&p.finish().unwrap(), color);
        for h in [2.2, 4.2] {
            let u = x + 3. + h * 0.6;
            let mut p = PathBuilder::new();
            p.move_to(u, y - h);
            p.quad_to(u + h * 0.76, y, u, y + h);
            self.line(&p.finish().unwrap(), color, 1.3);
        }
    }
    fn speaker(&mut self, x: f32, y: f32, waves: usize, muted: bool) {
        let mut p = PathBuilder::new();
        p.move_to(x - 4., y - 2.);
        for (dx, dy) in [(-2., -2.), (2.7, -6.1), (2.7, 6.1), (-2., 2.), (-4., 2.)] {
            p.line_to(x + dx, y + dy);
        }
        p.close();
        let path = p.finish().unwrap();
        self.fill(&path, WHITE);
        self.line(&path, WHITE, 1.6);
        for i in 0..waves {
            let h = 2.75 + i as f32 * 2.;
            let u = x + 6.2 + i as f32 * 3.;
            let mut p = PathBuilder::new();
            p.move_to(u, y - h);
            p.quad_to(u + h * 0.76, y, u, y + h);
            self.line(&p.finish().unwrap(), WHITE, 1.42);
        }
        if muted {
            self.poly(&[(x - 6., y - 6.), (x + 6., y + 6.)], WHITE, 1.8);
        }
    }

    fn transport(&mut self, x: f32, y: f32, id: Widget, enabled: bool, playing: bool) {
        let color = white(if enabled { 245 } else { 89 });
        if id == Play && playing {
            for dx in [-6., 2.] {
                self.fill(&round(x + dx, y - 8., 4.5, 16., 1.4), color);
            }
            return;
        }
        let (w, h, r) = if id == Play {
            (18., 10.4, 2.)
        } else {
            (11., 6.55, 1.25)
        };
        let d = if id == Previous { -1. } else { 1. };
        let count = if id == Play { 1 } else { 2 };
        let mut p = PathBuilder::new();
        for i in 0..count {
            let l = x + d * w * (i as f32 - count as f32 / 2.);
            let t = l + w * d;
            p.move_to(l, y - h + 1.5 * r);
            p.quad_to(l, y - h - r * 0.15, l + d * r * 1.35, y - h + 0.6 * r);
            p.line_to(t - d * r * 0.7, y - r);
            p.quad_to(t + d * r * 0.75, y, t - d * r * 0.7, y + r);
            p.line_to(l + d * r * 1.35, y + h - 0.6 * r);
            p.quad_to(l, y + h + r * 0.15, l, y + h - 1.5 * r);
            p.close();
        }
        let path = p.finish().unwrap();
        self.fill(&path, color);
    }

    fn level(&mut self, menu: Menu, id: Widget, y: f32, value: u8) {
        let (start, end) = id.track(menu).unwrap();
        let value = f32::from(value) / 100.;
        let x = start + live::fill(value, end - start);
        let height = 4.;
        self.fill(
            &round(start, y - height * 0.5, end - start, height, height / 2.),
            white(45),
        );
        if x > start {
            self.fill(
                &round(start, y - height * 0.5, x - start, height, height / 2.),
                WHITE,
            );
        }
        if menu != Menu::Control {
            self.knob(start + live::center(value, end - start), y);
        }
    }
    fn knob(&mut self, x: f32, y: f32) {
        let (w, h) = live::THUMB;
        let knob = |dy| round(x - w * 0.5, y - h * 0.5 + dy, w, h, h * 0.5);
        self.fill(&knob(1.), [0, 0, 0, 20]);
        self.fill(&knob(0.), WHITE);
    }
}

fn shape(s: Shape) -> Path {
    if s.radius * 2. == s.h {
        round(s.x, s.y, s.w, s.h, s.radius)
    } else {
        continuous(s.x, s.y, s.w, s.h, s.radius)
    }
}
pub(super) fn draw(c: &mut Canvas<'_>, menu: Menu, state: &State) {
    let controls = &state.controls;
    let targets = controls.targets(menu);
    let selected = state.selected.and_then(|i| targets.get(i));
    if let Some(target) = selected {
        let pressed = controls.pressed == Some(target.id);
        let mut s = target.area;
        if matches!(
            target.id,
            Row(_) | PanelSettings | Hotspot | Networks | WifiSettings | DisplaySettings
        ) {
            // Measured on the MacBook. Only rows light up under the pointer.
            let light = if pressed { 36 } else { 20 };
            c.glow(&round(s.x, s.y, s.w, s.h, s.radius), light);
        } else if controls.keyboard && !matches!(target.id, Brightness | Volume) {
            // The pointer shows no ring. macOS only draws one for the keyboard.
            s.x += 1.;
            s.y += 1.;
            s.w -= 2.;
            s.h -= 2.;
            s.radius -= 1.;
            c.line(&shape(s), white(150), 1.5);
        }
    }
    match menu {
        Menu::Network => network(c, state),
        Menu::DisplayDetail => display_detail(c, state),
        Menu::Bluetooth(_) | Menu::Sharing | Menu::Sound(_) => list(c, menu, state),
        _ => center(c, state),
    }
}

fn display_slider(c: &mut Canvas<'_>, state: &State, cy: f32) {
    let controls = &state.controls;
    if let Some(level) = controls.status.brightness {
        c.sun(23., cy, 0.87);
        c.sun(284., cy, 1.05);
        if !controls.bare {
            c.level(Menu::DisplayDetail, Brightness, cy, level);
        }
    } else {
        c.label("Brightness unavailable", 15., cy, 12., white(166), 275.);
    }
}

fn sound_slider(c: &mut Canvas<'_>, menu: Menu, state: &State, cy: f32) {
    let s = &state.controls.status;
    if let Some(level) = s.volume {
        c.speaker(21., cy, 0, s.muted);
        if !state.controls.bare {
            c.level(menu, Volume, cy, if s.muted { 0 } else { level });
        }
        c.speaker(275., cy, 3, false);
    }
}

fn display_detail(c: &mut Canvas<'_>, state: &State) {
    let controls = &state.controls;
    c.label("Display", 14., 23., -13., WHITE, 275.);
    display_slider(c, state, 51.);
    let labels = if controls.sample {
        ["Dark Mode", "Night Shift", "True Tone"]
    } else {
        ["Dark Mode", "Night Light", "HDR"]
    };
    for (i, label) in labels.into_iter().enumerate() {
        let x = 52.5 + 101.5 * i as f32;
        let y = 92.;
        let s = &controls.status;
        let value = [s.dark, s.night, s.hdr][i];
        let on = value == Some(true);
        let fg = match value {
            Some(true) => BLACK,
            Some(false) => WHITE,
            None => white(90),
        };
        c.disc(x, y, 18., if on { WHITE } else { white(46) });
        if i == 0 {
            c.line(&PathBuilder::from_circle(x, y, 7.8).unwrap(), fg, 1.6);
            let mut p = PathBuilder::new();
            p.move_to(x, y - 8.);
            p.cubic_to(x - 10.7, y - 8., x - 10.7, y + 8., x, y + 8.);
            p.line_to(x, y + 3.4);
            p.cubic_to(x + 4.5, y + 3.4, x + 4.5, y - 3.4, x, y - 3.4);
            p.cubic_to(x - 4.5, y - 3.4, x - 4.5, y + 3.4, x, y + 3.4);
            p.close();
            c.fill(&p.finish().unwrap(), fg);
        } else {
            for ray in 0..8 {
                let (s, co) = (ray as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                c.poly(
                    &[(x + 6.6 * co, y + 6.6 * s), (x + 8.6 * co, y + 8.6 * s)],
                    fg,
                    1.6,
                );
            }
            if i == 1 {
                c.line(&PathBuilder::from_circle(x, y, 3.8).unwrap(), fg, 1.);
                let mut moon = PathBuilder::new();
                moon.move_to(x, y - 3.5);
                moon.cubic_to(x - 1., y, x + 1., y + 2., x + 3.5, y + 1.);
                moon.cubic_to(x + 1.5, y + 6., x - 7., y + 1., x, y - 3.5);
                moon.close();
                c.fill(&moon.finish().unwrap(), fg);
            } else {
                for j in -2..=2 {
                    let dy = j as f32 * 1.65;
                    let dx = (15. - dy * dy).sqrt();
                    c.poly(&[(x - dx, y + dy), (x + dx, y + dy)], fg, 1.05);
                }
            }
        }
        let sub = match value {
            Some(true) => "On",
            Some(false) => "Off",
            None => "Unavailable",
        };
        for (text, cy, sz, color) in [
            (label, 122., -11., white(232)),
            (sub, 138., 11., white(116)),
        ] {
            let w = c.fonts.width(text, sz < 0.) * 11. / 13.;
            c.label(text, x - w * 0.5, cy, sz, color, 96.);
        }
    }
    c.rule(157.);
    c.label("Display Settings…", 14., 174., 13., white(232), 270.);
}

fn network(c: &mut Canvas<'_>, state: &State) {
    let controls = &state.controls;
    let s = &controls.status;
    c.label("Wi-Fi", 14., 21., -13., white(236), 190.);
    if !controls.bare {
        c.switch(s.wifi);
    }
    for y in [42.5, 107.5, 172.5, 205.5] {
        c.rule(y - 0.5);
    }
    c.label(
        if controls.sample {
            "Personal Hotspot"
        } else {
            "Mobile Hotspot"
        },
        14.,
        59.,
        -12.,
        white(124),
        272.,
    );
    c.disc(27., 86., 13., white(26));
    c.hotspot(27., 86.);
    c.label(
        if controls.sample {
            "iPhone"
        } else {
            "Share Connection"
        },
        48.,
        86.,
        13.,
        white(232),
        175.,
    );
    if controls.sample {
        for i in 0..4 {
            let h = 4. + i as f32 * 2.25;
            c.fill(
                &round(230. + i as f32 * 4.3, 91.5 - h, 3., h, 1.5),
                white(if i < 2 { 128 } else { 40 }),
            );
        }
        c.label("5G", 252., 86., -10.5, white(140), 18.);
        c.fill(&round(272., 80.5, 20., 10.5, 3.), white(55));
        c.fill(&round(272., 80.5, 14., 10.5, 2.8), white(78));
        c.fill(&round(293., 84., 1.5, 4., 0.75), white(90));
    } else {
        let text = match s.hotspot {
            Some(true) => "On",
            Some(false) => "Off",
            None => "Unavailable",
        };
        let w = c.fonts.width(text, false) * 12. / 13.;
        c.label(text, 293. - w, 86., 12., white(140), 90.);
    }
    let wireless = matches!(s.link, Link::Wireless(..));
    c.label(
        if wireless {
            "Known Network"
        } else {
            "Current Network"
        },
        14.,
        124.,
        -12.,
        white(124),
        270.,
    );
    c.disc(
        27.,
        151.,
        13.,
        if s.link == Link::Offline {
            white(36)
        } else {
            WHITE
        },
    );
    let ink = if s.link == Link::Offline { WHITE } else { BLUE };
    if s.link == Link::Wired {
        c.line(&round(20., 146., 14., 9., 1.6), ink, 1.4);
        c.poly(&[(23., 158.), (31., 158.)], ink, 1.5);
        c.poly(&[(27., 155.), (27., 158.)], ink, 1.5);
    } else {
        c.wifi(27., 151., 0.76, ink)
    }
    c.label(s.link.name(), 48., 151., 13., white(234), 224.);
    if let Link::Wireless(_, true) = s.link {
        c.fill(&round(283., 150., 8.5, 7.5, 1.7), white(120));
        let mut p = PathBuilder::new();
        p.move_to(284.5, 150.);
        p.line_to(284.5, 148.);
        p.cubic_to(284.5, 144.3, 290., 144.3, 290., 148.);
        p.line_to(290., 150.);
        c.line(&p.finish().unwrap(), white(126), 1.15);
    }
    c.label("Other Networks", 14., 189., -12., white(122), 240.);
    c.arrow(290., 189.);
    c.label("Wi-Fi Settings…", 14., 222., 13., white(232), 256.);
}

/// Header, rows and a footer, as in the Bluetooth panel of the recording.
fn list(c: &mut Canvas<'_>, menu: Menu, state: &State) {
    let controls = &state.controls;
    let s = &controls.status;
    let (first, count) = menu.list().unwrap();
    let mut rows: Vec<(&str, bool)> = Vec::new();
    let mut empty = "";
    let footer = match menu {
        Menu::Bluetooth(_) => {
            c.label("Bluetooth", 14., 21., -13., white(236), 190.);
            if !controls.bare {
                c.switch(s.bluetooth);
            }
            rows.extend(s.devices.iter().map(|(name, on)| (name.as_str(), *on)));
            empty = match s.bluetooth {
                None => "No Bluetooth adapter",
                Some(false) => "Bluetooth is off",
                Some(true) => "No paired devices",
            };
            "Bluetooth Settings…"
        }
        Menu::Sharing => {
            let title = if controls.sample {
                "AirDrop"
            } else {
                "Nearby Sharing"
            };
            c.label(title, 14., 21., -13., white(236), 190.);
            if !controls.bare {
                c.switch(Some(s.sharing > 0));
            }
            rows.push(("My Devices Only", s.sharing == 1));
            rows.push(("Everyone Nearby", s.sharing == 2));
            "Nearby Sharing Settings…"
        }
        _ => {
            c.label("Sound", 14., 21., -13., white(236), 270.);
            sound_slider(c, menu, state, 51.);
            c.label("Output", 14., 87., -12., white(124), 270.);
            rows.extend(s.outputs.iter().map(|(_, name, on)| (name.as_str(), *on)));
            empty = "No output devices";
            "Sound Settings…"
        }
    };
    c.rule(if matches!(menu, Menu::Sound(_)) {
        72.
    } else {
        42.
    });
    if rows.is_empty() {
        c.label(empty, 14., first, 13., white(150), 280.);
    }
    for (i, (name, on)) in rows.into_iter().take(count.into()).enumerate() {
        let y = first + i as f32 * Menu::LIST_ROW;
        let ink = if on { BLUE } else { white(220) };
        c.disc(27., y, 13., if on { WHITE } else { white(46) });
        match menu {
            Menu::Bluetooth(_) => c.bluetooth(27., y, 0.78, ink),
            Menu::Sharing => c.air(27., y, ink, 0.76),
            _ => c.speaker_in(24., y, ink),
        }
        c.label(name, 48., y, 13., white(234), 242.);
    }
    c.rule(menu.height() - 35.);
    c.label(footer, 14., menu.height() - 17., 13., white(232), 270.);
}

fn center(c: &mut Canvas<'_>, state: &State) {
    let controls = &state.controls;
    let s = &controls.status;
    for (i, &id) in controls.order.iter().enumerate() {
        let slot = TILES[if i < 3 { i } else { i + 1 }];
        let (cx, cy) = slot.center();
        if i < 3 {
            let (name, subtitle, active) = match id {
                Wifi => (
                    "Wi-Fi",
                    match s.wifi {
                        Some(true) if matches!(s.link, Link::Wireless(..)) => s.link.name(),
                        Some(true) => "On",
                        Some(false) => "Off",
                        None => "Unavailable",
                    },
                    s.wifi == Some(true),
                ),
                Bluetooth => (
                    "Bluetooth",
                    match s.bluetooth {
                        Some(true) => "On",
                        Some(false) => "Off",
                        None => "No Adapter",
                    },
                    s.bluetooth == Some(true),
                ),
                _ => (
                    if controls.sample { "AirDrop" } else { "Nearby" },
                    ["Off", "My Devices", "Everyone"][usize::from(s.sharing.min(2))],
                    s.sharing > 0,
                ),
            };
            let x = 32.;
            let fg = if active { BLUE } else { WHITE };
            c.disc(x, cy, 18., if active { WHITE } else { white(46) });
            match id {
                Wifi => c.wifi(x, cy, 1., fg),
                Bluetooth => c.bluetooth(x, cy, 1., fg),
                _ => c.air(x, cy, fg, 1.),
            }
            c.label(name, 56., cy - 8., -12., white(226), 79.);
            c.label(subtitle, 56., cy + 8., 11.5, white(170), 78.);
            if !controls.editing && state.widget().is_some_and(|w| w.module() == id) {
                c.fade_right(106., 121., cy - 16., cy + 16.);
            }
        } else {
            let bright =
                (id == Appearance && s.dark == Some(true)) || (id == Taskbar && s.taskbar_hidden);
            if bright {
                c.disc(cx, cy, 32., WHITE);
            }
            c.small_symbol(id, cx, cy, if bright { BLACK } else { WHITE });
        }
        if controls.editing {
            let chosen = controls.swap == Some(i);
            c.line(
                &shape(Shape::new(
                    slot.x + 1.5,
                    slot.y + 1.5,
                    slot.w - 3.,
                    slot.h - 3.,
                    slot.radius - 1.5,
                )),
                if chosen { BLUE } else { white(166) },
                if chosen { 3. } else { 1. },
            );
            c.disc(
                slot.x + 10.,
                slot.y + 10.,
                8.,
                if chosen { BLUE } else { [60, 60, 67, 255] },
            );
            c.poly(
                &[(slot.x + 6., slot.y + 10.), (slot.x + 14., slot.y + 10.)],
                WHITE,
                1.3,
            );
            c.poly(
                &[
                    (slot.x + 8., slot.y + 8.),
                    (slot.x + 6., slot.y + 10.),
                    (slot.x + 8., slot.y + 12.),
                ],
                WHITE,
                1.2,
            );
            c.poly(
                &[
                    (slot.x + 12., slot.y + 8.),
                    (slot.x + 14., slot.y + 10.),
                    (slot.x + 12., slot.y + 12.),
                ],
                WHITE,
                1.2,
            );
        }
    }
    c.fill(&continuous(166., 14., 40., 40., 10.), white(34));
    let playing = s.media.as_ref().is_some_and(|(_, playing)| *playing);
    let title = s
        .media
        .as_ref()
        .map(|(name, _)| name.as_str())
        .unwrap_or("Not Playing");
    if s.media.is_some() {
        c.poly(
            &[(181., 40.), (181., 27.), (193., 24.), (193., 37.)],
            white(215),
            2.,
        );
        c.disc(178.5, 40., 3.5, white(220));
        c.disc(190.5, 37., 3.5, white(220));
    }
    c.label(title, 166., 79.5, -12., white(238), 112.);
    for (id, x) in [(Previous, 181.5), (Play, 222.), (Next, 263.)] {
        c.transport(x, 111., id, s.media.is_some(), playing);
    }
    let focused = s.focus == Some(true);
    c.disc(184., 260., 18., if focused { WHITE } else { white(55) });
    c.moon(184., 260., if focused { [88, 86, 214, 255] } else { WHITE });
    c.label(
        "Focus",
        208.,
        if focused { 252. } else { 260. },
        -12.,
        white(232),
        70.,
    );
    if focused {
        c.label("On", 208., 268., 11.5, white(170), 70.);
    }
    level_tile(c, state, Brightness, TILES[9].y);
    level_tile(c, state, Volume, TILES[10].y);
    let title = if controls.editing {
        "Done"
    } else {
        "Edit Controls"
    };
    c.label(
        title,
        146. - c.fonts.width(title, false) * 6. / 13.,
        472.,
        12.,
        white(183),
        91.,
    );
}

fn level_tile(c: &mut Canvas<'_>, state: &State, id: Widget, top: f32) {
    let s = &state.controls.status;
    let y = top + 42.;
    if id == Brightness {
        c.label("Display", 16., top + 19., -12., WHITE, 240.);
        if let Some(level) = s.brightness {
            c.sun(23., y, 0.87);
            c.sun(268., y, 1.05);
            if !state.controls.bare {
                c.level(Menu::Control, id, y, level);
            }
        } else {
            c.label("Display Settings…", 16., y, 12., white(180), 230.);
            c.arrow(269., top + 33.);
        }
    } else {
        c.label("Sound", 16., top + 19., -12., WHITE, 246.);
        if let Some(level) = s.volume {
            c.speaker(21., y, 0, s.muted);
            if !state.controls.bare {
                c.level(Menu::Control, id, y, if s.muted { 0 } else { level });
            }
            c.speaker(225., y, 3, false);
        } else {
            c.label("Sound Settings…", 16., y, 12., white(180), 213.);
        }
        c.disc(265., y, 13., white(54));
        c.air(265., y - 0.8, WHITE, 0.7);
        let mut triangle = PathBuilder::new();
        triangle.move_to(265., y + 0.6);
        triangle.line_to(269.8, y + 6.6);
        triangle.line_to(260.2, y + 6.6);
        triangle.close();
        c.fill(&triangle.finish().unwrap(), WHITE);
    }
}

/// A canvas for one horizontal strip at the left edge of a panel.
fn strip(tile: Shape, fonts: &Fonts, scale: f32) -> (i32, f32, Canvas<'_>) {
    let y = (tile.y * scale).round() as i32;
    let w = (tile.w * scale).round() as u32;
    let h = ((tile.y + tile.h) * scale).round() as u32 - y as u32;
    let c = Canvas {
        image: Pixmap::new(w * POPUP_AA, h * POPUP_AA).unwrap(),
        scale: scale * POPUP_AA as f32,
        fonts,
    };
    (y, tile.y - y as f32 / scale, c)
}

/// What fades in under the pointer. A module that opens gets a chevron and a
/// slider gets its `thumb`, unless a live one shows it. Nothing else reacts to the pointer on macOS.
pub(crate) fn hover(
    id: Widget,
    state: &State,
    fonts: &Fonts,
    scale: f32,
    thumb: bool,
) -> Option<(i32, Pixmap)> {
    let tile = TILES[state.controls.slot(id)?];
    let (y, top, mut c) = strip(tile, fonts, scale);
    let level = match id {
        Display => Brightness,
        Sound => Volume,
        _ => {
            c.arrow(123., top + tile.h * 0.5);
            return Some((y, resolve(c.image, POPUP_AA)));
        }
    };
    let s = &state.controls.status;
    if thumb && let Some(value) = s.level(level) {
        let (start, end) = level.track(Menu::Control)?;
        let value = if id == Sound && s.muted { 0 } else { value };
        let x = start + live::center(f32::from(value) / 100., end - start);
        c.knob(x, top + 42.);
    }
    c.arrow(274., top + 18.);
    Some((y, resolve(c.image, POPUP_AA)))
}

// Drag events repaint only the active slider strip (64 pt in Control Center,
// 35 pt in DisplayDetail / Sound). Use a whole display pixel as the origin at fractional DPI.
pub(crate) fn drag_strip(id: Widget, state: &State, fonts: &Fonts, scale: f32) -> (i32, Pixmap) {
    drag_strip_menu(state.open.unwrap_or(Menu::Control), id, state, fonts, scale)
}

fn drag_strip_menu(
    menu: Menu,
    id: Widget,
    state: &State,
    fonts: &Fonts,
    scale: f32,
) -> (i32, Pixmap) {
    match menu {
        Menu::DisplayDetail => {
            let (y, top, mut c) = strip(Shape::new(0., 35., menu.width(), 35., 0.), fonts, scale);
            display_slider(&mut c, state, top + 16.);
            (y, resolve(c.image, POPUP_AA))
        }
        Menu::Sound(_) => {
            let (y, top, mut c) = strip(Shape::new(0., 35., menu.width(), 35., 0.), fonts, scale);
            sound_slider(&mut c, menu, state, top + 16.);
            (y, resolve(c.image, POPUP_AA))
        }
        _ => {
            let tile = TILES[if id == Brightness { 9 } else { 10 }];
            let (y, top, mut c) = strip(tile, fonts, scale);
            level_tile(&mut c, state, id, top);
            (y, resolve(c.image, POPUP_AA))
        }
    }
}

/// What is written around a level, without the level itself, and where it starts.
pub(crate) fn live_ink(
    id: Widget,
    menu: Menu,
    state: &State,
    fonts: &Fonts,
    scale: f32,
) -> (i32, Pixmap) {
    let mut state = state.clone();
    state.controls.bare = true;
    if menu == Menu::Control {
        drag_strip_menu(Menu::Control, id, &state, fonts, scale)
    } else {
        (0, super::popup(menu, &state, fonts, scale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_updates_match_the_full_control_center() {
        let fonts = Fonts::new();
        let mut state = State::default();
        state.controls.status = crate::controls::Status::sample();
        for (menu, id) in [
            (Menu::Control, Volume),
            (Menu::Control, Brightness),
            (Menu::DisplayDetail, Brightness),
            (Menu::Sound(2), Volume),
        ] {
            state.focus(Some(menu));
            state.select_widget(id);
            state.controls.drag = Some(id);
            for scale in [1.25, 2.] {
                let full = popup(menu, &state, &fonts, scale);
                let (top, patch) = drag_strip(id, &state, &fonts, scale);
                let width = full.width() as usize * 4;
                let pixels = &full.data()[top as usize * width..][..patch.data().len()];
                let difference: u64 = pixels
                    .iter()
                    .zip(patch.data())
                    .map(|(&a, &b)| a.abs_diff(b) as u64)
                    .sum();
                assert!(
                    difference < 1000,
                    "unexpected difference {difference} in {menu:?}/{id:?} at {scale}"
                );
            }
        }
    }
}
