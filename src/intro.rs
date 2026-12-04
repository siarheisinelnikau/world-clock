//! The launch intro: a steel globe-clock whose ring draws itself, hour marks pop in
//! clockwise, meridians slide by and the hands sweep from 12 to the current time. The mark
//! then flies toward the viewer while the window opens from the dial's centre and the desktop
//! clock cards appear. It follows the family design of Desktop Radio's intro (same author,
//! GPLv3): time-based, so a late paint skips frames instead of stretching the intro.

use crate::{
    canvas::{Area, Canvas, Color, Gradient, Layer, alpha, mix, multiply, rgb},
    theme::Theme,
};
use std::time::Instant;

pub const FRAME_MS: u32 = 15;
/// The intro card in logical pixels, with a margin for its soft shadow.
pub const WIDTH: f32 = 480.;
pub const HEIGHT: f32 = 420.;
pub const MARGIN: f32 = 28.;
const CORNER: f32 = 8.;
const CARD: Area = Area::new(0., 0., WIDTH, HEIGHT);

/// The window fades in over this time.
const ENTRY_END: f32 = 150.;
const RING_START: f32 = 60.;
const RING_END: f32 = 560.;
const GLOBE_START: f32 = 100.;
const SPIN_END: f32 = 1250.;
const TICKS_START: f32 = 170.;
const TICK_STAGGER: f32 = 30.;
const BOSS_START: f32 = 300.;
const HANDS_START: f32 = 300.;
const HOUR_SWEEP: (f32, f32) = (380., 820.);
const MINUTE_SWEEP: (f32, f32) = (430., 880.);
const PINS_START: f32 = 640.;
const PIN_STAGGER: f32 = 60.;
const GLINT: (f32, f32) = (380., 1080.);
const TEXT_EXIT: (f32, f32) = (1210., 1380.);
const LEAVE: (f32, f32) = (1320., 1640.);
/// The window opens from the dial's centre between these times, then closes.
const OPEN_START: f32 = 1380.;
const OPEN_END: f32 = 1720.;
/// The desktop cards appear one after another while the mark leaves.
const CARDS_START: f32 = 1300.;
const CARD_MS: f32 = 300.;
const CARDS_SPREAD: f32 = 180.;
pub const END_MS: f32 = CARDS_START + CARDS_SPREAD + CARD_MS;
/// A click or key runs the ending over this time.
const DISMISS_MS: f32 = 340.;
/// The solid share of the opening; the rest is a soft edge.
const IRIS_CLEAR: f32 = 0.68;

const WARM: Color = rgb(0xe1c992);
const WHITE: Color = rgb(0xffffff);
const BLACK: Color = rgb(0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    t: f32,
    dismissed: f32,
}

impl Frame {
    pub const fn at(millis: f32) -> Self {
        Self {
            t: millis,
            dismissed: 0.,
        }
    }

    /// The window's own opacity while it fades in.
    pub fn entry(self) -> f32 {
        DECELERATE.at(span(self.t, 0., ENTRY_END))
    }

    fn leave(self) -> f32 {
        span(self.t, LEAVE.0, LEAVE.1).max(self.dismissed)
    }

    fn open(self) -> f32 {
        span(self.t, OPEN_START, OPEN_END).max(self.dismissed)
    }

    /// The intro window has opened completely and can be removed.
    pub fn opened(self) -> bool {
        self.open() >= 1.
    }

    /// The desktop cards stay hidden until the ending begins.
    pub fn cards_shown(self) -> bool {
        self.t >= CARDS_START || self.dismissed > 0.
    }

    /// How the desktop card at `ordinal` of `count` appears.
    pub fn card(self, ordinal: usize, count: usize) -> CardPose {
        let delay = if count > 1 {
            CARDS_SPREAD.min(60. * (count - 1) as f32) * ordinal.min(count - 1) as f32
                / (count - 1) as f32
        } else {
            0.
        };
        let start = CARDS_START + delay;
        let lead = 0.4 * delay / CARDS_SPREAD;
        let progress =
            span(self.t, start, start + CARD_MS).max(span(self.dismissed, lead, lead + 0.6));
        let remaining = 1. - DECELERATE.at(progress);
        CardPose {
            opacity: DECELERATE.at(span(progress, 0., 0.7)),
            scale: 1. - 0.08 * remaining,
            rise: 10. * remaining,
        }
    }
}

/// A desktop card during its appearance; `rise` is in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardPose {
    pub opacity: f32,
    pub scale: f32,
    pub rise: f32,
}

impl CardPose {
    pub const SETTLED: Self = Self {
        opacity: 1.,
        scale: 1.,
        rise: 0.,
    };
}

pub struct Animation {
    started: Instant,
    dismissed: Option<Instant>,
    frame: Frame,
}

impl Animation {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            dismissed: None,
            frame: Frame::at(0.),
        }
    }

    pub fn frame(&self) -> Frame {
        self.frame
    }

    /// Runs the ending at once; later requests keep the first one's pace.
    pub fn dismiss(&mut self, now: Instant) {
        self.dismissed.get_or_insert(now);
    }

    /// Moves to the wall-clock time `now`; true once the intro is over.
    pub fn advance(&mut self, now: Instant) -> bool {
        let millis = |since: Instant| now.saturating_duration_since(since).as_secs_f64() * 1000.;
        let t = millis(self.started);
        let dismissed = self
            .dismissed
            .map_or(0., |at| millis(at) / f64::from(DISMISS_MS));
        // A missed paint skips frames rather than stretching the visible intro.
        self.frame = Frame {
            t: t.min(f64::from(END_MS)) as f32,
            dismissed: dismissed.min(1.) as f32,
        };
        t >= f64::from(END_MS) || dismissed >= 1.
    }
}

const STANDARD: Curve = Curve(0.4, 0., 0.2, 1.);
const DECELERATE: Curve = Curve(0., 0., 0.2, 1.);
const ACCELERATE: Curve = Curve(0.4, 0., 1., 1.);
const BACK: Curve = Curve(0.34, 1.56, 0.64, 1.);

#[derive(Clone, Copy)]
struct Curve(f32, f32, f32, f32);

impl Curve {
    fn at(self, x: f32) -> f32 {
        if x <= 0. || x >= 1. {
            return x.clamp(0., 1.);
        }
        let value = |t: f32, p: f32, q: f32| {
            let u = 1. - t;
            3. * u * u * t * p + 3. * u * t * t * q + t * t * t
        };
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..17 {
            let mid = (lo + hi) * 0.5;
            if value(mid, self.0, self.2) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        value((lo + hi) * 0.5, self.1, self.3)
    }
}

fn span(t: f32, from: f32, to: f32) -> f32 {
    ((t - from) / (to - from)).clamp(0., 1.)
}

fn ease(t: f32, from: f32, to: f32) -> f32 {
    STANDARD.at(span(t, from, to))
}

fn charge(t: f32) -> f32 {
    ease(t, 740., 860.) * (1. - ease(t, 940., 1120.))
}

#[derive(Clone, Copy)]
pub struct Palette {
    window: Color,
    text: Color,
    muted: Color,
    outline: Color,
    accent: Color,
    is_light: bool,
}

impl Palette {
    /// The Settings window colours and the mint of the app icon.
    pub fn for_theme(theme: Theme) -> Self {
        if theme == Theme::Light {
            Self {
                window: rgb(0xf6f8fa),
                text: rgb(0x1e2630),
                muted: rgb(0x5b6673),
                outline: rgb(0xc9d1da),
                accent: rgb(0x16956f),
                is_light: true,
            }
        } else {
            Self {
                window: rgb(0x1a1d21),
                text: rgb(0xeaf0f4),
                muted: rgb(0xa3acb7),
                outline: rgb(0x3a414a),
                accent: rgb(0x7ee8c4),
                is_light: false,
            }
        }
    }

    fn metal(self) -> Metal {
        if self.is_light {
            Metal {
                dark: mix(self.text, self.accent, 0.15),
                body: mix(self.muted, self.accent, 0.15),
                light: mix(self.window, self.accent, 0.12),
            }
        } else {
            let steel = mix(self.muted, self.outline, 0.30);
            Metal {
                dark: mix(mix(steel, self.window, 0.78), self.accent, 0.12),
                body: mix(steel, self.window, 0.32),
                light: mix(steel, WHITE, 0.86),
            }
        }
    }

    /// Night, dawn, day and dusk on the 24-hour band.
    fn sky(self) -> [Color; 4] {
        if self.is_light {
            [rgb(0x4a5888), rgb(0xd6ab5c), rgb(0xf0c95e), rgb(0xd5835a)]
        } else {
            [rgb(0x3a4778), WARM, rgb(0xf6eed6), rgb(0xe09a6e)]
        }
    }
}

struct Metal {
    dark: Color,
    body: Color,
    light: Color,
}

impl Metal {
    fn tone(&self, level: f32) -> Color {
        if level < 0.5 {
            mix(self.dark, self.body, level * 2.)
        } else {
            mix(self.body, self.light, (level - 0.5) * 2.)
        }
    }
}

// The block of mark, title, band and caption, centred in the card.
const MARK: f32 = 150.;
const UNIT: f32 = MARK / 120.;
const TITLE_HEIGHT: f32 = 30.;
const CAPTION_HEIGHT: f32 = 18.;
const TOP: f32 =
    (HEIGHT - (MARK + 16. + TITLE_HEIGHT + 16. + 4. + 12. + CAPTION_HEIGHT)) * 0.5 - 6.;
const TITLE_TOP: f32 = TOP + MARK + 16.;
const BAND_Y: f32 = TITLE_TOP + TITLE_HEIGHT + 16.;
const CAPTION_TOP: f32 = BAND_Y + 4. + 12.;
const HALF_BAND: f32 = 100.;
/// The dial's centre: where the charge blooms, the pulses start and the window opens.
const FOCUS: (f32, f32) = (WIDTH * 0.5, TOP + 60. * UNIT);

// The mark in its own 120 x 120 units.
const C: (f32, f32) = (60., 60.);
const RING_OUT: f32 = 52.;
const RING_IN: f32 = 42.5;
const RING_MID: f32 = (RING_OUT + RING_IN) * 0.5;
const GLOBE: f32 = 41.5;
const PINS: [f32; 3] = [52., 172., 292.];

pub struct Scene {
    t: f32,
    reveal: f32,
    leave: f32,
    open: f32,
    strength: f32,
    text: f32,
    /// Local time in hours, 0..24.
    hours: f32,
}

impl Scene {
    pub fn new(frame: Frame, hours: f32) -> Self {
        let t = frame.t;
        let leave = frame.leave();
        Self {
            t,
            reveal: ease(t, 40., 360.),
            leave,
            open: STANDARD.at(frame.open()),
            strength: 1. - STANDARD.at(leave),
            text: (1. - ease(t, TEXT_EXIT.0, TEXT_EXIT.1))
                * (1. - STANDARD.at((frame.dismissed * 2.).min(1.))),
            hours: hours.rem_euclid(24.),
        }
    }

    /// The opening, as its centre and outer radius in card pixels.
    pub fn iris(&self) -> Option<((f32, f32), f32)> {
        if self.open <= 0. {
            return None;
        }
        let reach = [(0., 0.), (WIDTH, 0.), (0., HEIGHT), (WIDTH, HEIGHT)]
            .into_iter()
            .map(|(x, y)| (x - FOCUS.0).hypot(y - FOCUS.1))
            .fold(0., f32::max);
        Some((FOCUS, (reach * self.open / IRIS_CLEAR).max(1.)))
    }

    /// The strengths of the halo and the charge glow of the `Base`.
    pub fn base(&self) -> [f32; 2] {
        [self.reveal * self.strength, charge(self.t) * self.strength]
    }

    /// The moving parts of the backdrop, over the `Base`; the opening removes them too.
    pub fn backdrop(&self, canvas: &mut Canvas, p: Palette) {
        let t = self.t;
        let out = self.strength;
        let opacity = self.reveal * out;
        canvas.clipped(CARD, CORNER, |canvas| {
            for (begin, brightness) in [(760., 1.), (880., 0.7)] {
                let pulse = span(t, begin, begin + 420.);
                if pulse > 0. && pulse < 1. {
                    canvas.arcs(
                        Area::around(FOCUS, MARK * (0.10 + 1.05 * STANDARD.at(pulse))),
                        &[0.],
                        360.,
                        1.5,
                        alpha(p.accent, 0.5 * (1. - pulse).powi(2) * brightness * out),
                    );
                }
            }
            let shadow_y = TOP + (C.1 + RING_OUT + 4.) * UNIT;
            canvas.glow(
                Area::new(
                    FOCUS.0 - MARK * 0.33,
                    shadow_y - MARK * 0.035,
                    MARK * 0.66,
                    MARK * 0.07,
                ),
                [
                    (
                        0.,
                        alpha(BLACK, if p.is_light { 0.20 } else { 0.62 } * opacity),
                    ),
                    (1., 0),
                ],
            );
        });
    }

    /// The mark, which flies toward the viewer, and the text block.
    pub fn foreground(&self, canvas: &mut Canvas, p: Palette, caption: &str) {
        if self.strength > 0. && self.reveal > 0. {
            let flight = 1. + 0.32 * ACCELERATE.at(self.leave);
            let origin = (FOCUS.0 - C.0 * UNIT, TOP);
            canvas.transformed(FOCUS, (flight, flight), FOCUS, |canvas| {
                canvas.transformed(origin, (UNIT, UNIT), (0., 0.), |canvas| {
                    self.mark(canvas, p);
                });
            });
        }
        if self.text <= 0. {
            return;
        }
        let t = self.t;
        let charged = charge(t);
        let title = ease(t, 140., 420.);
        if title > 0. {
            canvas.text(
                Area::new(
                    16.,
                    TITLE_TOP + 4. * (1. - title),
                    WIDTH - 32.,
                    TITLE_HEIGHT,
                ),
                "World Clock",
                24,
                true,
                alpha(mix(p.text, p.accent, charged * 0.85), title * self.text),
            );
        }
        self.band(canvas, p, charged);
        let shown = ease(t, 500., 760.);
        if shown > 0. {
            canvas.text(
                Area::new(
                    16.,
                    CAPTION_TOP + 6. * (1. - shown),
                    WIDTH - 32.,
                    CAPTION_HEIGHT,
                ),
                caption,
                14,
                false,
                alpha(p.muted, shown * self.text),
            );
        }
    }

    fn mark(&self, canvas: &mut Canvas, p: Palette) {
        let metal = p.metal();
        self.globe(canvas, p, &metal);
        self.ticks(canvas, p, &metal);
        self.ring(canvas, p, &metal);
        self.pins(canvas, p);
        self.hands(canvas, p, &metal);
        self.boss(canvas, p, &metal);
    }

    fn globe(&self, canvas: &Canvas, p: Palette, metal: &Metal) {
        let t = self.t;
        let shown = ease(t, GLOBE_START, GLOBE_START + 300.) * self.strength;
        if shown <= 0. {
            return;
        }
        // Deep teal glass, so light steel marks read on it in both themes.
        let (core, rim) = if p.is_light {
            (mix(p.accent, p.text, 0.30), mix(p.accent, p.text, 0.72))
        } else {
            (
                mix(p.window, p.accent, 0.22),
                mix(mix(p.window, BLACK, 0.45), p.accent, 0.04),
            )
        };
        let spot = (C.0 - 14., C.1 - 16.);
        if let Some(body) = canvas.radial_gradient(
            Area::around(spot, GLOBE * 1.62),
            spot,
            [
                (0., alpha(core, shown)),
                (0.55, alpha(mix(core, rim, 0.55), shown)),
                (1., alpha(rim, shown)),
            ],
        ) {
            canvas.gradient_ellipse(Area::around(C, GLOBE), &body);
        }
        let charged = charge(t);
        let line = if p.is_light {
            mix(p.window, p.accent, 0.25)
        } else {
            mix(p.accent, metal.light, 0.30)
        };
        let glow = 1. + 0.7 * charged;
        // Lines of latitude stay level while the meridians slide past.
        for latitude in [-60_f32, -30., 0., 30., 60.] {
            let (sin, cos) = latitude.to_radians().sin_cos();
            let y = C.1 - GLOBE * sin;
            let half = GLOBE * cos * 0.985;
            let strength = if latitude == 0. { 0.42 } else { 0.26 };
            canvas.line(
                (C.0 - half, y),
                (C.0 + half, y),
                alpha(line, strength * glow * shown),
                0.7,
            );
        }
        let spin = -150. * (1. - DECELERATE.at(span(t, GLOBE_START - 20., SPIN_END)));
        for meridian in 0..12 {
            let longitude = (meridian as f32 * 30. + spin).to_radians();
            let (sin, cos) = longitude.sin_cos();
            if cos <= 0. {
                continue;
            }
            let color = alpha(line, (0.16 + 0.50 * cos) * glow * shown);
            let half = GLOBE * sin.abs();
            if half < 0.6 {
                canvas.line((C.0, C.1 - GLOBE), (C.0, C.1 + GLOBE), color, 0.75);
            } else {
                canvas.arcs(
                    Area::new(C.0 - half, C.1 - GLOBE, half * 2., GLOBE * 2.),
                    &[if sin > 0. { -90. } else { 90. }],
                    180.,
                    0.75,
                    color,
                );
            }
        }
        let spot = (C.0 - 13., C.1 - 19.);
        canvas.glow(
            Area::new(spot.0 - 15., spot.1 - 8., 30., 16.),
            [
                (
                    0.,
                    alpha(WHITE, if p.is_light { 0.20 } else { 0.11 } * shown),
                ),
                (1., 0),
            ],
        );
    }

    fn ticks(&self, canvas: &Canvas, p: Palette, metal: &Metal) {
        let t = self.t;
        let charged = charge(t);
        for hour in 0..12 {
            let start = TICKS_START + hour as f32 * TICK_STAGGER;
            let shown = ease(t, start, start + 120.) * self.strength;
            if shown <= 0. {
                continue;
            }
            let grow = BACK.at(span(t, start, start + 260.));
            let major = hour % 3 == 0;
            let length = if major { 8.5 } else { 5. };
            let width = if major { 2.7 } else { 1.7 };
            let outer = RING_IN - 2.6;
            let turns = hour as f32 / 12.;
            let from = dial(outer, turns);
            let to = dial(outer - length * grow, turns);
            canvas.line(
                (from.0 + 0.5, from.1 + 0.8),
                (to.0 + 0.5, to.1 + 0.8),
                alpha(BLACK, if p.is_light { 0.18 } else { 0.45 } * shown),
                width,
            );
            canvas.line(from, to, alpha(metal.tone(0.93), shown), width);
            if charged > 0. {
                canvas.line(
                    from,
                    to,
                    alpha(multiply(metal.tone(0.93), p.accent), 0.82 * charged * shown),
                    width,
                );
            }
        }
    }

    fn ring(&self, canvas: &Canvas, p: Palette, metal: &Metal) {
        let t = self.t;
        let drawn = DECELERATE.at(span(t, RING_START, RING_END));
        let shown = ease(t, RING_START - 40., RING_START + 140.) * self.strength;
        if drawn <= 0. || shown <= 0. {
            return;
        }
        let charged = charge(t);
        let sweep = 360. * drawn;
        let area = Area::around(C, RING_MID);
        let width = RING_OUT - RING_IN;
        // The ring's depth, offset like a shadow cast toward the lower right.
        if let Some(depth) = Gradient::linear(
            (C.0 - RING_OUT, C.1 - RING_OUT),
            (C.0 + RING_OUT, C.1 + RING_OUT),
            [
                (0., alpha(metal.tone(0.55), 0.9 * shown)),
                (0.5, alpha(metal.tone(0.), 0.9 * shown)),
                (1., alpha(metal.tone(0.2), 0.9 * shown)),
            ],
        ) {
            canvas.gradient_arcs(
                Area::around((C.0 + 0.9, C.1 + 1.5), RING_MID),
                &[-90.],
                sweep,
                width,
                &depth,
            );
        }
        let bevel = [
            (0., 1.),
            (0.38, 0.80),
            (0.57, 0.30),
            (0.72, 0.97),
            (1., 0.56),
        ];
        for (strength, tint) in [(shown, false), (shown * charged * 0.82, true)] {
            if strength <= 0. {
                continue;
            }
            let tone = |level| {
                let color = metal.tone(level);
                alpha(
                    if tint {
                        multiply(color, p.accent)
                    } else {
                        color
                    },
                    strength,
                )
            };
            if let Some(face) = Gradient::linear(
                (C.0 - RING_OUT, C.1 - RING_OUT),
                (C.0 + RING_OUT, C.1 + RING_OUT),
                bevel.map(|(position, level)| (position, tone(level))),
            ) {
                canvas.gradient_arcs(area, &[-90.], sweep, width, &face);
            }
            // A turned groove around the middle of the ring, lit from the other side.
            if let Some(groove) = Gradient::linear(
                (C.0 - RING_OUT, C.1 - RING_OUT),
                (C.0 + RING_OUT, C.1 + RING_OUT),
                bevel.map(|(position, level)| (1. - position, tone(level * 0.85))),
            ) {
                canvas.gradient_arcs(area, &[-90.], sweep, 2.2, &groove);
            }
        }
        let edge = alpha(metal.tone(0.98), 0.55 * shown);
        for radius in [RING_OUT - 0.3, RING_IN + 0.3] {
            canvas.arcs(Area::around(C, radius), &[-90.], sweep, 0.5, edge);
        }
        canvas.arcs(
            Area::around(C, RING_IN - 0.5),
            &[-90.],
            sweep,
            0.9,
            alpha(BLACK, if p.is_light { 0.16 } else { 0.42 } * shown),
        );
        if let Some(shine) = glint(t, p.accent, (0.66 - 0.30 * charged) * shown) {
            canvas.gradient_arcs(area, &[-90.], sweep, width, &shine);
        }
    }

    fn pins(&self, canvas: &mut Canvas, p: Palette) {
        let t = self.t;
        let charged = charge(t);
        for (index, turns) in PINS.into_iter().enumerate() {
            let start = PINS_START + index as f32 * PIN_STAGGER;
            let shown = ease(t, start, start + 140.) * self.strength;
            if shown <= 0. {
                continue;
            }
            let pop = BACK.at(span(t, start, start + 280.));
            let at = dial(RING_MID, turns / 360.);
            canvas.transformed(at, (pop, pop), at, |canvas| {
                canvas.glow(
                    Area::around(at, 9.),
                    [
                        (0., alpha(p.accent, (0.40 + 0.35 * charged) * shown)),
                        (0.5, alpha(p.accent, (0.10 + 0.10 * charged) * shown)),
                        (1., 0),
                    ],
                );
                canvas.ellipse(
                    Area::around((at.0 + 0.3, at.1 + 0.6), 3.5),
                    alpha(BLACK, 0.35 * shown),
                );
                let highlight = (at.0 - 1., at.1 - 1.2);
                if let Some(gem) = canvas.radial_gradient(
                    Area::around(highlight, 4.8),
                    highlight,
                    [
                        (0., alpha(mix(p.accent, WHITE, 0.70), shown)),
                        (0.5, alpha(p.accent, shown)),
                        (1., alpha(mix(p.accent, BLACK, 0.45), shown)),
                    ],
                ) {
                    canvas.gradient_ellipse(Area::around(at, 3.2), &gem);
                }
            });
        }
    }

    fn hands(&self, canvas: &Canvas, p: Palette, metal: &Metal) {
        let t = self.t;
        let shown = ease(t, HANDS_START, HANDS_START + 120.) * self.strength;
        if shown <= 0. {
            return;
        }
        let charged = charge(t);
        let hour = (self.hours % 12.) / 12. * BACK.at(span(t, HOUR_SWEEP.0, HOUR_SWEEP.1));
        let minute = self.hours.fract() * BACK.at(span(t, MINUTE_SWEEP.0, MINUTE_SWEEP.1));
        for (turns, length, width) in [(hour, 25., 3.5), (minute, 36., 2.6)] {
            let kite = [
                (0., -length),
                (-width, -length * 0.16),
                (0., 6.5),
                (width, -length * 0.16),
            ]
            .map(|point| {
                let (x, y) = rotate(point, turns);
                (x + C.0, y + C.1)
            });
            let [tip, left_edge, tail, right_edge] = kite;
            let shade = alpha(BLACK, if p.is_light { 0.20 } else { 0.42 } * shown);
            canvas.polygon(&kite.map(|(x, y)| (x + 1.1, y + 1.8)), shade);
            // Two facets lit from the upper left, so the steel changes as the hand turns.
            let (sin, cos) = (turns * std::f32::consts::TAU).sin_cos();
            let left = 0.5 + 0.5 * (0.6 * cos + 0.8 * sin);
            for (strength, tint) in [(shown, false), (shown * charged * 0.82, true)] {
                if strength <= 0. {
                    continue;
                }
                let tone = |level: f32| {
                    let color = metal.tone(level.clamp(0., 1.));
                    alpha(
                        if tint {
                            multiply(color, p.accent)
                        } else {
                            color
                        },
                        strength,
                    )
                };
                for (facet, light) in [
                    ([tip, left_edge, tail], left),
                    ([tip, tail, right_edge], 1. - left),
                ] {
                    if let Some(steel) = Gradient::linear(
                        tail,
                        tip,
                        [
                            (0., tone(0.12 + 0.70 * light)),
                            (1., tone(0.25 + 0.75 * light)),
                        ],
                    ) {
                        canvas.gradient_polygon(&facet, &steel);
                    }
                }
            }
            canvas.outline(&kite, alpha(metal.tone(0.98), 0.45 * shown), 0.45);
            canvas.line(tail, tip, alpha(metal.tone(1.), 0.30 * shown), 0.35);
            if let Some(shine) = glint(t, p.accent, (0.66 - 0.30 * charged) * shown) {
                canvas.gradient_polygon(&kite, &shine);
            }
        }
    }

    fn boss(&self, canvas: &mut Canvas, p: Palette, metal: &Metal) {
        let t = self.t;
        let shown = ease(t, BOSS_START, BOSS_START + 160.) * self.strength;
        if shown <= 0. {
            return;
        }
        let pop = BACK.at(span(t, BOSS_START, BOSS_START + 260.));
        let charged = charge(t);
        canvas.transformed(C, (pop, pop), C, |canvas| {
            let halo = (0.35 + 0.65 * charged) * shown;
            canvas.glow(
                Area::around(C, 12.),
                [
                    (0., alpha(p.accent, 0.55 * halo)),
                    (0.45, alpha(p.accent, 0.16 * halo)),
                    (1., 0),
                ],
            );
            let highlight = (C.0 - 1.4, C.1 - 1.6);
            for (strength, tint) in [(shown, false), (shown * charged * 0.82, true)] {
                if strength <= 0. {
                    continue;
                }
                let stops = [(0., 1.), (0.55, 0.66), (1., 0.16)].map(|(position, level)| {
                    let color = metal.tone(level);
                    (
                        position,
                        alpha(
                            if tint {
                                multiply(color, p.accent)
                            } else {
                                color
                            },
                            strength,
                        ),
                    )
                });
                if let Some(gloss) =
                    canvas.radial_gradient(Area::around(highlight, 6.2), highlight, stops)
                {
                    canvas.gradient_ellipse(Area::around(C, 4.4), &gloss);
                }
            }
            canvas.ellipse(
                Area::around(C, 1.5),
                alpha(mix(p.accent, WHITE, 0.25 * (1. - charged)), shown),
            );
        });
    }

    /// The 24-hour band: night, dawn, day and dusk, with a needle at the current time.
    fn band(&self, canvas: &mut Canvas, p: Palette, charged: f32) {
        let t = self.t;
        let out = self.text;
        let drawn = ease(t, 420., 700.);
        if drawn <= 0. {
            return;
        }
        let center = WIDTH * 0.5;
        let [night, dawn, day, dusk] = p.sky();
        let strength = 0.92 * out;
        if let Some(sky) = Gradient::linear(
            (center - HALF_BAND, 0.),
            (center + HALF_BAND, 0.),
            [
                (0., alpha(night, strength)),
                (0.2, alpha(night, strength)),
                (0.29, alpha(dawn, strength)),
                (0.5, alpha(day, strength)),
                (0.71, alpha(dusk, strength)),
                (0.8, alpha(night, strength)),
                (1., alpha(night, strength)),
            ],
        ) {
            canvas.gradient_panel(
                Area::new(
                    center - HALF_BAND * drawn,
                    BAND_Y,
                    2. * HALF_BAND * drawn,
                    4.,
                ),
                2.,
                &sky,
            );
        }
        for hour in 0..=8_i32 {
            let distance = (hour - 4).abs() as f32 / 4.;
            let appear = ((drawn - distance) * 6.).clamp(0., 1.);
            if appear <= 0. {
                continue;
            }
            let x = center - HALF_BAND + hour as f32 * HALF_BAND / 4.;
            let major = hour % 2 == 0;
            canvas.line(
                (x, BAND_Y - if major { 8. } else { 4.5 }),
                (x, BAND_Y - 2.),
                alpha(
                    p.accent,
                    (if major { 0.55 } else { 0.34 })
                        * (1. - 0.5 * distance * distance)
                        * appear
                        * out,
                ),
                if major { 1.3 } else { 1. },
            );
        }
        let visible = ease(t, 450., 650.) * out;
        if visible <= 0. {
            return;
        }
        let now = self.hours / 24.;
        let x = center + (now - 0.5) * 2. * HALF_BAND * BACK.at(span(t, 450., 780.));
        canvas.glow(
            Area::around((x, BAND_Y + 1.), 16.),
            [
                (
                    0.,
                    alpha(p.accent, 0.45 * (0.45 + 0.55 * charged) * visible),
                ),
                (1., 0),
            ],
        );
        let needle = if p.is_light {
            mix(p.accent, p.text, 0.25 * (1. - charged))
        } else {
            mix(WHITE, p.accent, 0.55 + 0.45 * charged)
        };
        canvas.panel(
            Area::new(x - 1., BAND_Y - 9., 2., 17.),
            1.,
            alpha(needle, visible),
            None,
        );
    }
}

/// A point at `radius` from the dial's centre, `turns` clockwise from 12 o'clock.
fn dial(radius: f32, turns: f32) -> (f32, f32) {
    let (sin, cos) = (turns * std::f32::consts::TAU).sin_cos();
    (C.0 + radius * sin, C.1 - radius * cos)
}

/// Rotates a point about the dial's centre (0, 0) by `turns` clockwise.
fn rotate((x, y): (f32, f32), turns: f32) -> (f32, f32) {
    let (sin, cos) = (turns * std::f32::consts::TAU).sin_cos();
    (x * cos - y * sin, x * sin + y * cos)
}

/// One diagonal stripe of light over the steel, in the mark's units.
fn glint(t: f32, accent: Color, opacity: f32) -> Option<Gradient> {
    if !(GLINT.0..=GLINT.1).contains(&t) || opacity <= 0. {
        return None;
    }
    // One stripe on a 30:-17 axis, padded with transparency to prevent brush tiling.
    let x = -50. + 220. * span(t, GLINT.0, GLINT.1);
    let first = (x + 150.) / 450.;
    let last = first + (30. * 30. + 17. * 17.) / (30. * 450.);
    let shine = alpha(mix(WHITE, accent, 0.10), opacity);
    let clear = alpha(shine, 0.);
    Gradient::linear(
        (-150., 85.),
        (300., -170.),
        [
            (0., clear),
            (first, clear),
            ((first + last) * 0.5, shine),
            (last, clear),
            (1., clear),
        ],
    )
}

/// The still parts of every frame, drawn once: the card's soft shadow, the card and its
/// corner lights (all removed by the opening), and the halo and the charge glow behind the
/// mark at full strength, as premultiplied pixels.
pub struct Base {
    halo: Vec<u32>,
    charge: Vec<u32>,
    width: usize,
    /// The halo's and the charge's extent in pixels: left, top, right, bottom.
    halo_box: [usize; 4],
    charge_box: [usize; 4],
    /// The shadow, card and lights, without and with the full halo.
    plain: Vec<u32>,
    full: Vec<u32>,
}

impl Base {
    /// Draws the parts into `layer` (which the canvas draws into) at `scale`.
    pub fn draw(canvas: &mut Canvas, layer: &mut Layer, p: Palette, scale: f32) -> Self {
        let offset = MARGIN * scale;
        let mut capture = |draw: &dyn Fn(&mut Canvas)| {
            layer.pixels().fill(0);
            canvas.transformed((offset, offset), (scale, scale), (0., 0.), |canvas| {
                draw(canvas)
            });
            canvas.flush();
            layer.pixels().to_vec()
        };
        let card = capture(&|canvas| {
            canvas.panel(CARD, CORNER, p.window, None);
            let border = if p.is_light {
                alpha(BLACK, 0.12)
            } else {
                alpha(WHITE, 0.09)
            };
            canvas.panel(CARD.inset(0.5, 0.5), CORNER - 0.5, 0, Some(border));
        });
        let lights = capture(&|canvas| {
            canvas.clipped(CARD, CORNER, |canvas| {
                let edge = WIDTH.min(HEIGHT);
                canvas.glow(
                    Area::around((WIDTH * 0.94, HEIGHT * 0.06), edge * 1.1),
                    [
                        (0., alpha(p.accent, 0.09)),
                        (0.5, alpha(p.accent, 0.025)),
                        (1., 0),
                    ],
                );
                canvas.glow(
                    Area::around((WIDTH * 0.03, HEIGHT * 0.98), edge * 0.85),
                    [(0., alpha(WARM, 0.035)), (1., 0)],
                );
            });
        });
        let halo = capture(&|canvas| {
            canvas.clipped(CARD, CORNER, |canvas| {
                canvas.glow(
                    Area::around(FOCUS, MARK * 1.25),
                    [
                        (0., mix(p.window, p.accent, 0.30)),
                        (0.5, alpha(mix(p.window, p.accent, 0.13), 0.64)),
                        (1., 0),
                    ],
                );
            });
        });
        let charge = capture(&|canvas| {
            canvas.clipped(CARD, CORNER, |canvas| {
                canvas.glow(
                    Area::around(FOCUS, MARK * 1.25 * 0.9),
                    [
                        (0., alpha(p.accent, 0.42)),
                        (0.45, alpha(p.accent, 0.12)),
                        (1., 0),
                    ],
                );
            });
        });
        let shadow = shadow(layer.width, layer.height, scale, p.is_light);
        Self::new(layer.width as usize, [shadow, card, lights, halo, charge])
    }

    fn new(width: usize, [shadow, card, lights, halo, charge]: [Vec<u32>; 5]) -> Self {
        let plain: Vec<u32> = shadow
            .iter()
            .zip(&card)
            .zip(&lights)
            .map(|((&shadow, &card), &light)| over(over(shadow, card), light))
            .collect();
        let mut base = Self {
            width,
            halo_box: extent(&halo, width),
            charge_box: extent(&charge, width),
            full: plain.clone(),
            plain,
            halo,
            charge,
        };
        let mut full = std::mem::take(&mut base.full);
        base.overlay(&mut full, &base.halo, base.halo_box, 1.);
        base.full = full;
        base
    }

    /// Writes the base of a frame with the halo and the charge glow at the strengths that
    /// `Scene::base` gives. Each changes only within its own extent.
    pub fn lay(&self, pixels: &mut [u32], [halo, charge]: [f32; 2]) {
        if halo >= 1. {
            pixels.copy_from_slice(&self.full);
        } else {
            pixels.copy_from_slice(&self.plain);
            self.overlay(pixels, &self.halo, self.halo_box, halo);
        }
        self.overlay(pixels, &self.charge, self.charge_box, charge);
    }

    fn overlay(&self, pixels: &mut [u32], layer: &[u32], extent: [usize; 4], strength: f32) {
        let amount = (strength.clamp(0., 1.) * 256.) as u32;
        let [left, top, right, bottom] = extent;
        if amount == 0 {
            return;
        }
        for row in top..bottom {
            let span = row * self.width + left..row * self.width + right;
            for (pixel, &color) in pixels[span.clone()].iter_mut().zip(&layer[span]) {
                *pixel = over(*pixel, scale(color, amount));
            }
        }
    }
}

/// The smallest box, left, top, right and bottom, holding every visible pixel.
fn extent(pixels: &[u32], width: usize) -> [usize; 4] {
    let mut extent = [width, usize::MAX, 0, 0];
    for (index, &pixel) in pixels.iter().enumerate() {
        if pixel != 0 {
            let (x, y) = (index % width, index / width);
            extent = [
                extent[0].min(x),
                extent[1].min(y),
                extent[2].max(x + 1),
                y + 1,
            ];
        }
    }
    if extent[1] == usize::MAX {
        [0; 4]
    } else {
        extent
    }
}

/// `color` over `below`, both premultiplied.
fn over(below: u32, color: u32) -> u32 {
    color + scale(below, 256 - (color >> 24))
}

/// Multiplies all four channels by `amount` / 256 (0..=256), two channels at a time.
fn scale(pixel: u32, amount: u32) -> u32 {
    let red_blue = (((pixel & 0x00ff_00ff) * amount) >> 8) & 0x00ff_00ff;
    let alpha_green = (((pixel >> 8) & 0x00ff_00ff) * amount) & 0xff00_ff00;
    red_blue | alpha_green
}

/// A soft shadow under the card, as premultiplied black pixels of a layer of
/// `width` x `height` drawn at `scale` (physical pixels per logical pixel).
fn shadow(width: i32, height: i32, scale: f32, light: bool) -> Vec<u32> {
    let strength = if light { 0.16 } else { 0.34 };
    let blur = 22.;
    let (half_w, half_h) = (WIDTH * 0.5, HEIGHT * 0.5);
    let center = (MARGIN + half_w, MARGIN + half_h + 4.);
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let px = (x as f32 + 0.5) / scale - center.0;
            let py = (y as f32 + 0.5) / scale - center.1;
            let qx = px.abs() - (half_w - CORNER);
            let qy = py.abs() - (half_h - CORNER);
            let outside = qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - CORNER;
            let falloff = (1. - (outside / blur).clamp(0., 1.)).powi(3);
            pixels.push(((strength * falloff * 255.).round() as u32) << 24);
        }
    }
    pixels
}

/// Opens a soft round hole: transparent within `IRIS_CLEAR` of `radius`, feathered to the edge.
pub fn cut_iris(pixels: &mut [u32], width: i32, height: i32, center: (f32, f32), radius: f32) {
    let clear = radius * IRIS_CLEAR;
    let top = ((center.1 - radius).floor() as i32).clamp(0, height);
    let bottom = ((center.1 + radius).ceil() as i32).clamp(0, height);
    let left = ((center.0 - radius).floor() as i32).clamp(0, width);
    let right = ((center.0 + radius).ceil() as i32).clamp(0, width);
    for y in top..bottom {
        let row = &mut pixels[(y * width) as usize..((y + 1) * width) as usize];
        let dy = y as f32 + 0.5 - center.1;
        // The solid middle of the row is cleared at once; only the soft edge is measured.
        let (from, to) = if dy.abs() < clear {
            let half = (clear * clear - dy * dy).sqrt();
            (
                ((center.0 - half - 0.5).ceil() as i32).clamp(left, right),
                ((center.0 + half - 0.5).floor() as i32 + 1).clamp(left, right),
            )
        } else {
            (left, left)
        };
        row[from as usize..to as usize].fill(0);
        for x in (left..from).chain(to..right) {
            let pixel = &mut row[x as usize];
            let distance = (x as f32 + 0.5 - center.0).hypot(dy);
            if distance >= radius {
                continue;
            }
            let edge = ((distance - clear) / (radius - clear)).clamp(0., 1.);
            let keep = edge * edge * (3. - 2. * edge);
            *pixel = scale_pixel(*pixel, keep);
        }
    }
}

/// Multiplies a premultiplied pixel, alpha included, by `amount`.
pub fn scale_pixel(pixel: u32, amount: f32) -> u32 {
    if amount <= 0. {
        return 0;
    }
    if amount >= 1. {
        return pixel;
    }
    scale(pixel, (amount * 256.) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn dismissed(t: f32, dismissed: f32) -> Frame {
        Frame { t, dismissed }
    }

    #[test]
    fn cards_stay_hidden_until_the_ending_and_settle_by_the_end() {
        for count in [1, 2, 4, 12] {
            for millis in [0., 15., 400., 900., CARDS_START - 1.] {
                let frame = Frame::at(millis);
                assert!(!frame.cards_shown());
                for ordinal in 0..count {
                    assert_eq!(frame.card(ordinal, count).opacity, 0.);
                }
            }
            let ending = Frame::at(CARDS_START + 120.);
            assert!(ending.cards_shown());
            let first = ending.card(0, count);
            assert!(first.opacity > 0. && first.scale < 1. && first.rise > 0.);
            if count > 1 {
                assert!(ending.card(count - 1, count).opacity < first.opacity);
            }
            for ordinal in 0..count {
                assert_eq!(Frame::at(END_MS).card(ordinal, count), CardPose::SETTLED);
            }
        }
    }

    #[test]
    fn intro_window_stays_closed_until_the_iris() {
        for millis in [0., 120., 800., OPEN_START] {
            let scene = Scene::new(Frame::at(millis), 10.);
            assert!(scene.iris().is_none());
            assert!(!Frame::at(millis).opened());
        }
        let (center, radius) = Scene::new(Frame::at(1550.), 10.).iris().unwrap();
        assert_eq!(center, FOCUS);
        assert!(radius > 1.);
        assert!(Frame::at(OPEN_END).opened());
    }

    #[test]
    fn late_paint_does_not_extend_the_intro() {
        let start = Instant::now();
        let mut animation = Animation::new(start);
        assert!(!animation.advance(start + Duration::from_millis(250)));
        assert_eq!(animation.frame(), Frame::at(250.));
        assert!(!animation.advance(start + Duration::from_millis(1779)));
        assert!(animation.advance(start + Duration::from_millis(1780)));
        assert!(animation.advance(start + Duration::from_secs(4)));
        assert_eq!(animation.frame(), Frame::at(END_MS));
        assert!(animation.frame().opened());
    }

    #[test]
    fn skip_runs_the_ending_at_once() {
        let start = Instant::now();
        let mut animation = Animation::new(start);
        assert!(!animation.advance(start + Duration::from_millis(200)));
        animation.dismiss(start + Duration::from_millis(200));
        // A second request does not restart the ending.
        animation.dismiss(start + Duration::from_millis(300));
        assert!(!animation.advance(start + Duration::from_millis(370)));
        let midway = animation.frame();
        assert!(midway.cards_shown() && !midway.opened());
        let scene = Scene::new(midway, 10.);
        assert!(scene.iris().is_some() && scene.strength < 1. && scene.text == 0.);
        assert!(animation.advance(start + Duration::from_millis(540)));
        let ended = animation.frame();
        assert!(ended.opened());
        for ordinal in 0..12 {
            assert_eq!(ended.card(ordinal, 12), CardPose::SETTLED);
        }
        // Skipping during the entry still ends within the dismissal time.
        let ending = dismissed(30., 1.);
        assert!(ending.opened() && ending.card(3, 4) == CardPose::SETTLED);
    }

    #[test]
    fn dial_geometry_turns_clockwise_from_twelve() {
        assert_eq!(Scene::new(Frame::at(1000.), 27.5).hours, 3.5);
        assert_eq!(Scene::new(Frame::at(1000.), -1.).hours, 23.);
        let near = |(x, y): (f32, f32), (ex, ey): (f32, f32)| {
            assert!((x - ex).abs() < 1e-4 && (y - ey).abs() < 1e-4, "{x},{y}");
        };
        near(dial(10., 0.), (C.0, C.1 - 10.));
        near(dial(10., 0.25), (C.0 + 10., C.1));
        near(rotate((0., -10.), 0.25), (10., 0.));
        near(rotate((0., -10.), 0.5), (0., 10.));
    }

    #[test]
    fn the_iris_is_clear_inside_soft_at_the_edge_and_leaves_the_rest() {
        let (width, height) = (40, 10);
        let mut pixels = vec![0xff40_8020; (width * height) as usize];
        cut_iris(&mut pixels, width, height, (5., 5.), 4.);
        assert_eq!(pixels[(5 * width + 5) as usize], 0);
        let edge = pixels[(5 * width + 8) as usize];
        assert!(edge != 0 && edge >> 24 < 0xff);
        assert_eq!(pixels[(5 * width + 30) as usize], 0xff40_8020);
        assert_eq!(scale_pixel(0x8040_2010, 0.5), 0x4020_1008);
    }

    #[test]
    fn the_base_reuses_its_frames_and_changes_the_halo_and_charge_in_place() {
        let shade = shadow(20, 20, 0.05, false);
        assert!(shade.iter().all(|pixel| pixel & 0x00ff_ffff == 0));
        let count = shade.len();
        let mut halo = vec![0; count];
        halo[45] = 0x8040_4040;
        let base = Base::new(
            20,
            [
                shade,
                vec![0; count],
                vec![0x2010_2018; count],
                halo,
                vec![0x4000_4020; count],
            ],
        );
        assert_eq!(base.halo_box, [5, 2, 6, 3]);
        assert_eq!(base.charge_box, [0, 0, 20, 20]);
        let mut frame = vec![0; count];
        base.lay(&mut frame, [1., 0.]);
        assert_eq!(frame, base.full);
        base.lay(&mut frame, [0., 0.]);
        assert_eq!(frame, base.plain);
        assert!(frame[45] >> 24 < base.full[45] >> 24);
        base.lay(&mut frame, [1., 1.]);
        assert!(frame.iter().zip(&base.full).all(|(a, b)| a >> 24 > b >> 24));
        assert_eq!(over(0xff10_2030, 0x8040_4040) >> 24, 0xff);
        assert_eq!(over(0, 0x8040_4040), 0x8040_4040);
    }
}
