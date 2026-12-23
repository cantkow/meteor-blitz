//! Touch controls (port addition, for the web build on phones and tablets
//! and any touch screen): softened floating twin-stick wheels plus dedicated
//! on-screen buttons for Bomb, Weapon Switch, Boost, and Gravity Gun.
//!
//! A thumb landing in the left or right half below the HUD band takes that
//! side's floating stick, centred where it landed; the base follows gently
//! when dragged past the rim. Move deflection uses a rescaled radial deadzone,
//! soft response curve (`t^1.65`), and light exponential smoothing so small
//! adjustments feel delicate while full throw reaches top speed. Aim smooths
//! direction sweeps and keeps its last heading while held.
//!
//! All raw touch coordinates are converted through `Canvas::touch_to_canvas`
//! (dividing by `dpi_scale()` because `macroquad::input::touches()` returns
//! physical pixels while `Canvas::placement()` is in logical points), and
//! same-frame `Started -> Moved` / `Started -> Ended` overwrites in
//! macroquad's touch map are detected via active touch-id tracking so rapid
//! button taps are never dropped.

use crate::enemies::Weapon;
use crate::gfx::{edge, Canvas, CANVAS_H, CANVAS_W};
use crate::hud::{Align, Font};
use macroquad::prelude::*;
use std::cell::RefCell;

/// Stick radius (canvas units): generous throw for smooth analog control.
const RADIUS: f32 = 46.0;
/// Base starts following gently once thumb exceeds this share of `RADIUS`.
const FOLLOW_SCALE: f32 = 1.15;
/// Below this share of `RADIUS`, move stick is at rest; above it, output
/// rescales smoothly from 0..1 before applying the response curve.
const MOVE_DEAD: f32 = 0.12;
/// Soft response exponent on move stick (1.0 = linear, >1.0 = softer near centre).
const MOVE_CURVE: f32 = 1.65;
/// Exponential smoothing time constants (seconds) for move and aim sticks.
const MOVE_SMOOTH_TAU: f32 = 0.045;
const AIM_SMOOTH_TAU: f32 = 0.030;
/// The aim stick engages/steers once pushed past this share of `RADIUS`.
const AIM_DEAD: f32 = 0.18;
/// Touches above this line belong to the HUD (the pause icon).
const HUD_BAND: f32 = 44.0;
/// Button radius (canvas units); hit radius is generously padded.
const BUTTON: f32 = 20.0;
const BUTTON_HIT: f32 = 1.32;
/// How long (seconds) with zero fingers on screen after active touch play
/// before iOS auto-pause triggers. Short enough to feel immediate while
/// ignoring momentary two-thumb repositions.
const AUTO_PAUSE_DELAY: f32 = 0.22;
/// Minimum stick hold time (s) or drag distance (canvas units) before a single
/// touch counts as engaged gameplay for auto-pause (guards against brief taps
/// lingering from menu/resume buttons).
const ENGAGE_HOLD: f32 = 0.12;
const ENGAGE_TRAVEL: f32 = 6.0;
/// GameScreen::updateStateReady: double tap on the aim side activates gravity gun.
const DOUBLE_TAP: f32 = 0.32;
/// Boost "Tap": a quick tap on the move side when `layout.boost == 0`.
const TAP_TIME: f32 = 0.18;
const TAP_SLOP: f32 = 6.5;
/// Grace period (seconds) after the last touch before synthetic browser
/// mousemove events are allowed to hide the touch HUD.
const MOUSE_HIDE_GRACE: f32 = 0.55;
/// Where the sticks rest when no thumb holds them, from the bottom corners.
#[cfg(target_os = "ios")]
const REST_INSET: Vec2 = vec2(84.0, 62.0);
#[cfg(not(target_os = "ios"))]
const REST_INSET: Vec2 = vec2(68.0, 62.0);

/// Settings > Boost control and Bomb button (`PausePopup`'s settings page).
#[derive(Clone, Copy, PartialEq)]
pub struct Layout {
    /// 0 Tap + left button, 1 button on the left, 2 button on the right.
    pub boost: u8,
    pub bomb: bool,
}

/// Live gameplay state displayed on the touch buttons.
#[derive(Clone, Copy)]
pub struct HudState {
    pub bombs: u32,
    pub boost_ready: bool,
    pub boost_fill: f32,
    pub weapon: Weapon,
    pub gravity_active: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TouchButton {
    Bomb,
    Weapon,
    Boost,
    Gravity,
}

#[derive(Clone, Copy, Default)]
struct Stick {
    id: Option<u64>,
    base: Vec2,
    pos: Vec2,
    held: f32,
    travel: f32,
    /// Raw aim direction past deadzone, kept while thumb holds.
    dir: Option<Vec2>,
    /// Smoothed move vector (left stick) or smoothed aim unit vector (right stick).
    smoothed: Vec2,
}

impl Stick {
    fn grab(&mut self, id: u64, p: Vec2) {
        *self = Stick {
            id: Some(id),
            base: p,
            pos: p,
            ..Stick::default()
        };
    }

    fn drag(&mut self, p: Vec2) {
        self.pos = p;
        let d = p - self.base;
        let len = d.length();
        let follow = RADIUS * FOLLOW_SCALE;
        if len > follow {
            self.base = p - (d / len) * follow;
        }
        self.travel = self.travel.max((p - self.base).length());
        if len > AIM_DEAD * RADIUS {
            self.dir = Some(d / len);
        }
    }

    /// Raw deflection, length 0 to 1.
    fn raw_value(&self) -> Vec2 {
        if self.id.is_none() {
            return Vec2::ZERO;
        }
        ((self.pos - self.base) / RADIUS).clamp_length_max(1.0)
    }

    /// Softened move deflection: radial deadzone rescaled smoothly from 0..1
    /// with a `MOVE_CURVE` power curve so micro-movements are gentle.
    fn curved_move(&self) -> Vec2 {
        soften_move(self.raw_value())
    }
}

/// Maps a raw stick vector (`|v| <= 1`) through a rescaled radial deadzone
/// and soft exponential curve (`t^MOVE_CURVE`) with zero jump at the deadzone.
fn soften_move(raw: Vec2) -> Vec2 {
    let mag = raw.length();
    if mag <= MOVE_DEAD {
        return Vec2::ZERO;
    }
    let t = ((mag - MOVE_DEAD) / (1.0 - MOVE_DEAD)).clamp(0.0, 1.0);
    let soft = t.powf(MOVE_CURVE);
    (raw / mag) * soft
}

fn exp_alpha(dt: f32, tau: f32) -> f32 {
    if dt <= 0.0 || tau <= 0.0 {
        return 1.0;
    }
    1.0 - (-dt / tau).exp()
}

#[derive(Default)]
struct State {
    shown: bool,
    since_touch: f32,
    last_mouse: Vec2,
    layout: Option<Layout>,
    sticks: [Stick; 2],
    /// Touch IDs currently held on each dedicated button (for highlight / release).
    bomb_id: Option<u64>,
    weapon_id: Option<u64>,
    boost_id: Option<u64>,
    gravity_id: Option<u64>,
    /// Touch IDs seen alive on the previous frame (recovers same-frame
    /// `Started -> Moved` and `Started -> Ended` overwrites in macroquad's map).
    seen_ids: Vec<u64>,
    since_aim: f32,
    /// Edge-triggered presses waiting for the next 60 Hz simulation step.
    bomb: bool,
    switch_weapon: bool,
    boost: bool,
    gun: bool,
    /// True once the player has actively engaged touch sticks since unpausing.
    engaged: bool,
    /// Continuous time with zero fingers touching the screen after engaging.
    no_touch_time: f32,
    /// Pending iOS auto-pause trigger once both fingers have been lifted.
    auto_pause: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        shown: cfg!(target_os = "ios"),
        ..State::default()
    });
}

fn rest(side: usize) -> Vec2 {
    if side == 0 {
        vec2(-edge() + REST_INSET.x, CANVAS_H - REST_INSET.y)
    } else {
        vec2(CANVAS_W + edge() - REST_INSET.x, CANVAS_H - REST_INSET.y)
    }
}

/// Centres of all touch action buttons: `(bomb, weapon, boost, gravity)`.
///
/// Positioned in a tight thumb arc hugging each resting stick so Weapon Switch
/// (left inner-upper) and Bomb (right inner-upper) require minimal thumb travel
/// without overlapping the stick wheels or the central playfield.
fn button_positions(layout: Layout) -> (Option<Vec2>, Vec2, Vec2, Vec2) {
    let ls = rest(0);
    let rs = rest(1);
    let left_inner = ls + vec2(60.0, -44.0);
    let right_inner = rs + vec2(-60.0, -44.0);
    let left_upper = ls + vec2(-8.0, -76.0);
    let right_upper = rs + vec2(8.0, -76.0);

    let bomb = layout.bomb.then_some(right_inner);
    let weapon = left_inner;
    let (boost, gravity) = if layout.boost == 2 {
        // User explicitly asked for Boost on the right side: swap upper slots.
        (right_upper, left_upper)
    } else {
        (left_upper, right_upper)
    };
    (bomb, weapon, boost, gravity)
}

fn hit_button(layout: Layout, p: Vec2) -> Option<TouchButton> {
    let (bomb, weapon, boost, gravity) = button_positions(layout);
    let limit = BUTTON * BUTTON_HIT;
    let candidates = [
        bomb.map(|c| (TouchButton::Bomb, c)),
        Some((TouchButton::Weapon, weapon)),
        Some((TouchButton::Boost, boost)),
        Some((TouchButton::Gravity, gravity)),
    ];
    candidates
        .into_iter()
        .flatten()
        .filter_map(|(b, c)| {
            let d = c.distance(p);
            (d < limit).then_some((b, d))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(b, _)| b)
}

impl State {
    fn clear_active(&mut self) {
        self.sticks = Default::default();
        self.bomb_id = None;
        self.weapon_id = None;
        self.boost_id = None;
        self.gravity_id = None;
        self.seen_ids.clear();
        self.bomb = false;
        self.switch_weapon = false;
        self.boost = false;
        self.gun = false;
        self.engaged = false;
        self.no_touch_time = 0.0;
        self.auto_pause = false;
    }

    fn handle_start(&mut self, layout: Layout, id: u64, p: Vec2) {
        if let Some(btn) = hit_button(layout, p) {
            match btn {
                TouchButton::Bomb => {
                    self.bomb_id = Some(id);
                    self.bomb = true;
                }
                TouchButton::Weapon => {
                    self.weapon_id = Some(id);
                    self.switch_weapon = true;
                }
                TouchButton::Boost => {
                    self.boost_id = Some(id);
                    self.boost = true;
                }
                TouchButton::Gravity => {
                    self.gravity_id = Some(id);
                    self.gun = true;
                }
            }
            return;
        }
        if p.y >= HUD_BAND {
            let side = (p.x >= CANVAS_W * 0.5) as usize;
            if self.sticks[side].id.is_none() {
                self.sticks[side].grab(id, p);
                if side == 1 {
                    self.gun |= self.since_aim < DOUBLE_TAP;
                    self.since_aim = 0.0;
                }
            }
        }
    }

    fn handle_end(&mut self, layout: Layout, id: u64, p: Vec2, was_seen: bool) {
        // Recover a fast single-frame tap where `Started` was overwritten by
        // `Ended` in macroquad's touch HashMap before this frame polled.
        if !was_seen {
            if let Some(btn) = hit_button(layout, p) {
                match btn {
                    TouchButton::Bomb => self.bomb = true,
                    TouchButton::Weapon => self.switch_weapon = true,
                    TouchButton::Boost => self.boost = true,
                    TouchButton::Gravity => self.gun = true,
                }
            } else if p.y >= HUD_BAND {
                let side = (p.x >= CANVAS_W * 0.5) as usize;
                if side == 0 && layout.boost == 0 {
                    self.boost = true;
                } else if side == 1 {
                    self.gun |= self.since_aim < DOUBLE_TAP;
                    self.since_aim = 0.0;
                }
            }
            return;
        }

        if let Some(i) = self.sticks.iter().position(|k| k.id == Some(id)) {
            let k = self.sticks[i];
            if i == 0 && layout.boost == 0 && k.held < TAP_TIME && k.travel < TAP_SLOP {
                self.boost = true;
            }
            self.sticks[i].id = None;
            self.sticks[i].dir = None;
            if i == 1 && self.gravity_id.is_none() {
                self.gun = false;
            }
        }
        if self.bomb_id == Some(id) {
            self.bomb_id = None;
        }
        if self.weapon_id == Some(id) {
            self.weapon_id = None;
        }
        if self.boost_id == Some(id) {
            self.boost_id = None;
        }
        if self.gravity_id == Some(id) {
            self.gravity_id = None;
        }
    }

    /// Processes a frame of canvas-space touches `(id, phase, canvas_pos)`.
    fn step_touches(&mut self, dt: f32, layout: Layout, events: &[(u64, TouchPhase, Vec2)]) {
        self.since_aim += dt;
        let prev_seen = std::mem::take(&mut self.seen_ids);
        let mut next_seen = Vec::with_capacity(events.len());

        for &(id, phase, p) in events {
            let was_seen = prev_seen.contains(&id);
            match phase {
                TouchPhase::Started => {
                    self.handle_start(layout, id, p);
                    next_seen.push(id);
                }
                TouchPhase::Moved | TouchPhase::Stationary => {
                    if !was_seen {
                        // Same-frame Started -> Moved overwrite in macroquad.
                        self.handle_start(layout, id, p);
                    }
                    if let Some(i) = self.sticks.iter().position(|k| k.id == Some(id)) {
                        self.sticks[i].drag(p);
                    }
                    next_seen.push(id);
                }
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    self.handle_end(layout, id, p, was_seen);
                }
            }
        }
        self.seen_ids = next_seen;

        // Clean up any touch that vanished without an Ended event.
        for (i, k) in self.sticks.iter_mut().enumerate() {
            if k.id.is_some_and(|id| !self.seen_ids.contains(&id)) {
                k.id = None;
                k.dir = None;
                if i == 1 && self.gravity_id.is_none() {
                    self.gun = false;
                }
            }
            if k.id.is_some() {
                k.held += dt;
            }
        }
        if self.bomb_id.is_some_and(|id| !self.seen_ids.contains(&id)) {
            self.bomb_id = None;
        }
        if self.weapon_id.is_some_and(|id| !self.seen_ids.contains(&id)) {
            self.weapon_id = None;
        }
        if self.boost_id.is_some_and(|id| !self.seen_ids.contains(&id)) {
            self.boost_id = None;
        }
        if self.gravity_id.is_some_and(|id| !self.seen_ids.contains(&id)) {
            self.gravity_id = None;
        }

        // Update softened exponential smoothing for both sticks.
        let target_move = self.sticks[0].curved_move();
        if self.sticks[0].id.is_none() {
            self.sticks[0].smoothed = Vec2::ZERO;
        } else {
            let a = exp_alpha(dt, MOVE_SMOOTH_TAU);
            self.sticks[0].smoothed = self.sticks[0].smoothed.lerp(target_move, a);
        }

        if let Some(target_dir) = self.sticks[1].id.and(self.sticks[1].dir) {
            if self.sticks[1].smoothed.length_squared() < 1e-4 {
                self.sticks[1].smoothed = target_dir;
            } else {
                let a = exp_alpha(dt, AIM_SMOOTH_TAU);
                let blended = self.sticks[1].smoothed.lerp(target_dir, a);
                self.sticks[1].smoothed = blended.try_normalize().unwrap_or(target_dir);
            }
        } else {
            self.sticks[1].smoothed = Vec2::ZERO;
        }

        // Track active touch engagement so iOS can auto-pause when all fingers
        // leave the screen without false-triggering right after stage entry or
        // tapping Resume.
        let both_sticks = self.sticks[0].id.is_some() && self.sticks[1].id.is_some();
        let active_stick = self.sticks.iter().any(|k| {
            k.id.is_some() && (k.held >= ENGAGE_HOLD || k.travel >= ENGAGE_TRAVEL)
        });
        if both_sticks || active_stick {
            self.engaged = true;
        }
        if self.seen_ids.is_empty() {
            if self.engaged {
                self.no_touch_time += dt;
                if self.no_touch_time >= AUTO_PAUSE_DELAY {
                    self.auto_pause = true;
                    self.engaged = false;
                    self.no_touch_time = 0.0;
                }
            }
        } else {
            self.no_touch_time = 0.0;
        }
    }
}

/// Reads this frame's touches. `layout` is `Some` while a game is running
/// unpaused; otherwise the sticks let go and pending presses are dropped.
pub fn poll(dt: f32, layout: Option<Layout>) {
    let raw_touches = touches();
    let (mx, my) = mouse_position();
    let mouse = vec2(mx, my);
    let mapped: Vec<(u64, TouchPhase, Vec2)> = raw_touches
        .iter()
        .map(|t| (t.id, t.phase, Canvas::touch_to_canvas(t.position)))
        .collect();

    STATE.with_borrow_mut(|s| {
        if !mapped.is_empty() {
            s.shown = true;
            s.since_touch = 0.0;
            s.last_mouse = mouse;
        } else {
            s.since_touch += dt;
            let non_touch_input = !get_keys_pressed().is_empty() || crate::pad::any_down();
            let real_mouse_move = !cfg!(target_os = "ios")
                && mouse != s.last_mouse
                && s.since_touch > MOUSE_HIDE_GRACE;
            if non_touch_input || real_mouse_move {
                s.shown = false;
                s.last_mouse = mouse;
            } else if mouse != s.last_mouse {
                // Absorb synthetic mobile mousemove right after touchend.
                s.last_mouse = mouse;
            }
        }
        s.layout = layout;
        let Some(layout) = layout else {
            s.clear_active();
            return;
        };
        s.step_touches(dt, layout, &mapped);
    });
}

/// Whether the touch controls are in use (and drawn).
pub fn shown() -> bool {
    STATE.with_borrow(|s| s.shown)
}

/// The softened move stick vector (length 0..1), like a controller's left stick.
pub fn left() -> Vec2 {
    STATE.with_borrow(|s| s.sticks[0].smoothed)
}

/// The smoothed aim stick direction while held past the aim deadzone.
pub fn aim() -> Option<Vec2> {
    STATE.with_borrow(|s| {
        let k = &s.sticks[1];
        if k.id.is_some() && k.dir.is_some() {
            Some(k.smoothed.try_normalize().unwrap_or_else(|| k.dir.unwrap()))
        } else {
            None
        }
    })
}

/// Takes a pending bomb press.
pub fn take_bomb() -> bool {
    STATE.with_borrow_mut(|s| std::mem::take(&mut s.bomb))
}

/// Takes a pending weapon-switch press.
pub fn take_switch_weapon() -> bool {
    STATE.with_borrow_mut(|s| std::mem::take(&mut s.switch_weapon))
}

/// Takes a pending boost press.
pub fn take_boost() -> bool {
    STATE.with_borrow_mut(|s| std::mem::take(&mut s.boost))
}

/// Takes a pending gravity-gun press (either the GRAV button or aim double tap).
pub fn take_gun() -> bool {
    STATE.with_borrow_mut(|s| std::mem::take(&mut s.gun))
}

/// Whether the dedicated touch Gravity button is currently held down.
pub fn gravity_down() -> bool {
    STATE.with_borrow(|s| s.gravity_id.is_some())
}

/// Takes a pending iOS auto-pause trigger (fires once all fingers are lifted
/// for `AUTO_PAUSE_DELAY` after actively engaging the touch controls).
pub fn take_auto_pause() -> bool {
    STATE.with_borrow_mut(|s| std::mem::take(&mut s.auto_pause))
}

/// Draws the sticks and buttons over the HUD, in canvas coordinates.
pub fn draw(wheel: &Texture2D, font: &Font, hud: HudState) {
    STATE.with_borrow(|s| {
        let Some(layout) = s.layout.filter(|_| s.shown) else {
            return;
        };
        for (i, k) in s.sticks.iter().enumerate() {
            let (base, knob, alpha) = match k.id {
                Some(_) => (k.base, k.pos, 0.72),
                None => (rest(i), rest(i), 0.34),
            };
            let knob = base + (knob - base).clamp_length_max(RADIUS);
            sprite(wheel, base, RADIUS * 1.12, alpha);
            sprite(wheel, knob, RADIUS * 0.46, (alpha + 0.28).min(1.0));
        }

        let (bomb_at, weapon_at, boost_at, gravity_at) = button_positions(layout);
        let draw_btn = |c: Vec2, label: &str, accent: Color, ready: bool, held: bool, sub: Option<&str>| {
            let a = if !ready {
                0.24
            } else if held {
                0.92
            } else {
                0.62
            };
            let fill = Color::new(
                accent.r * 0.16 + 0.04,
                accent.g * 0.16 + 0.06,
                accent.b * 0.16 + 0.10,
                if held { 0.72 } else { a * 0.65 },
            );
            let ring = Color::new(accent.r, accent.g, accent.b, a);
            draw_circle(c.x, c.y, BUTTON, fill);
            draw_circle_lines(c.x, c.y, BUTTON, if held { 2.2 } else { 1.5 }, ring);
            let text_col = Color::new(1.0, 1.0, 1.0, (a + 0.28).min(1.0));
            if let Some(sub) = sub {
                font.text(label, c.x, c.y - 6.4, 0.34, Align::Centre, text_col);
                font.text(sub, c.x, c.y + 1.8, 0.36, Align::Centre, ring);
            } else {
                font.text(label, c.x, c.y - 2.3, 0.36, Align::Centre, text_col);
            }
        };

        if let Some(c) = bomb_at {
            let count = hud.bombs.to_string();
            draw_btn(
                c,
                "BOMB",
                Color::new(1.0, 0.52, 0.22, 1.0),
                hud.bombs > 0,
                s.bomb_id.is_some(),
                Some(&count),
            );
        }

        let (w_label, w_accent) = match hud.weapon {
            Weapon::Cannon => ("CAN", Color::new(0.32, 0.95, 0.55, 1.0)),
            Weapon::Fire => ("FIRE", Color::new(1.0, 0.56, 0.16, 1.0)),
            Weapon::Laser => ("LSR", Color::new(0.32, 0.86, 1.0, 1.0)),
        };
        draw_btn(
            weapon_at,
            "WEAP",
            w_accent,
            true,
            s.weapon_id.is_some(),
            Some(w_label),
        );

        let boost_pct = if hud.boost_ready {
            None
        } else {
            Some(format!("{}", (hud.boost_fill.clamp(0.0, 0.99) * 100.0) as u32))
        };
        draw_btn(
            boost_at,
            "BOOST",
            Color::new(0.28, 0.92, 0.72, 1.0),
            hud.boost_ready,
            s.boost_id.is_some(),
            boost_pct.as_deref(),
        );

        draw_btn(
            gravity_at,
            "GRAV",
            Color::new(0.68, 0.52, 1.0, 1.0),
            true,
            s.gravity_id.is_some() || hud.gravity_active,
            None,
        );
    });
}

fn sprite(tex: &Texture2D, at: Vec2, half: f32, alpha: f32) {
    draw_texture_ex(
        tex,
        at.x - half,
        at.y - half,
        Color::new(1.0, 1.0, 1.0, alpha),
        DrawTextureParams {
            dest_size: Some(vec2(half * 2.0, half * 2.0)),
            ..Default::default()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_base_follows_a_thumb_past_the_rim() {
        let mut k = Stick::default();
        k.grab(1, vec2(100.0, 200.0));
        k.drag(vec2(100.0 + RADIUS * 3.0, 200.0));
        assert!((k.raw_value() - vec2(1.0, 0.0)).length() < 1e-5);
        // Coming back reverses cleanly without crossing the original start point.
        k.drag(vec2(100.0 + RADIUS * 1.5, 200.0));
        assert!(k.raw_value().x < 0.0);
    }

    #[test]
    fn move_stick_is_softened_with_zero_deadzone_jump() {
        assert_eq!(soften_move(vec2(MOVE_DEAD * 0.9, 0.0)), Vec2::ZERO);
        // Barely past the deadzone produces tiny velocity (no sudden jump).
        let just_past = soften_move(vec2(MOVE_DEAD + 0.02, 0.0)).length();
        assert!(just_past > 0.0 && just_past < 0.02, "got {just_past}");
        // Half deflection stays well below 0.5 for fine dodging.
        let half = soften_move(vec2(0.5, 0.0)).length();
        assert!(half > 0.1 && half < 0.35, "got {half}");
        // Full throw reaches 1.0.
        assert!((soften_move(vec2(1.0, 0.0)).length() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn aim_keeps_its_last_direction_inside_the_dead_zone() {
        let mut k = Stick::default();
        k.grab(1, vec2(0.0, 0.0));
        assert_eq!(k.dir, None);
        k.drag(vec2(0.0, -RADIUS));
        k.drag(vec2(0.0, -1.0));
        assert_eq!(k.dir, Some(vec2(0.0, -1.0)));
    }

    #[test]
    fn same_frame_tap_hits_bomb_and_weapon_buttons() {
        let layout = Layout { boost: 0, bomb: true };
        let (bomb_at, weapon_at, boost_at, gravity_at) = button_positions(layout);
        let mut s = State::default();

        // Simulate macroquad overwriting Started with Ended in the same frame.
        s.step_touches(1.0 / 60.0, layout, &[(1, TouchPhase::Ended, bomb_at.unwrap())]);
        assert!(std::mem::take(&mut s.bomb), "bomb fast-tap must fire");

        s.step_touches(1.0 / 60.0, layout, &[(2, TouchPhase::Ended, weapon_at)]);
        assert!(std::mem::take(&mut s.switch_weapon), "weapon fast-tap must fire");

        s.step_touches(1.0 / 60.0, layout, &[(3, TouchPhase::Ended, boost_at)]);
        assert!(std::mem::take(&mut s.boost), "boost fast-tap must fire");

        // Holding gravity keeps gravity_id active until Ended.
        s.step_touches(1.0 / 60.0, layout, &[(4, TouchPhase::Started, gravity_at)]);
        assert!(s.gravity_id == Some(4) && std::mem::take(&mut s.gun));
        s.step_touches(1.0 / 60.0, layout, &[(4, TouchPhase::Ended, gravity_at)]);
        assert!(s.gravity_id.is_none());
    }

    #[test]
    fn same_frame_started_moved_starts_stick() {
        let layout = Layout { boost: 0, bomb: true };
        let mut s = State::default();
        // Touch arrives directly as Moved on frame 1, then drags right on frame 2.
        s.step_touches(1.0 / 60.0, layout, &[(7, TouchPhase::Moved, vec2(100.0, 240.0))]);
        assert_eq!(s.sticks[0].id, Some(7));
        s.step_touches(1.0 / 60.0, layout, &[(7, TouchPhase::Moved, vec2(146.0, 240.0))]);
        assert!(s.sticks[0].smoothed.x > 0.2);
    }

    #[test]
    fn buttons_hug_sticks_without_overlapping() {
        let layout = Layout { boost: 0, bomb: true };
        let (bomb, weapon, boost, gravity) = button_positions(layout);
        let bomb = bomb.unwrap();
        let ls = rest(0);
        let rs = rest(1);
        let min_clear = RADIUS + BUTTON * 0.5;
        assert!(weapon.distance(ls) > min_clear && weapon.distance(ls) < 80.0);
        assert!(bomb.distance(rs) > min_clear && bomb.distance(rs) < 80.0);
        assert!(boost.distance(ls) > min_clear && boost.distance(ls) < 82.0);
        assert!(gravity.distance(rs) > min_clear && gravity.distance(rs) < 82.0);
        assert!(weapon.distance(boost) > BUTTON * 2.8);
        assert!(bomb.distance(gravity) > BUTTON * 2.8);
    }

    #[test]
    fn auto_pause_fires_only_when_both_fingers_lifted_after_play() {
        let layout = Layout { boost: 0, bomb: true };
        let mut s = State::default();
        let dt = 1.0 / 60.0;

        // No touches yet (e.g. just resumed): must never auto-pause.
        for _ in 0..30 {
            s.step_touches(dt, layout, &[]);
        }
        assert!(!s.auto_pause);

        // Engage both sticks.
        let p_left = rest(0);
        let p_right = rest(1);
        s.step_touches(dt, layout, &[(1, TouchPhase::Started, p_left), (2, TouchPhase::Started, p_right)]);
        assert!(s.engaged);

        // Lift only one finger (still holding right stick): must NOT auto-pause.
        s.step_touches(dt, layout, &[(1, TouchPhase::Ended, p_left), (2, TouchPhase::Stationary, p_right)]);
        for _ in 0..30 {
            s.step_touches(dt, layout, &[(2, TouchPhase::Stationary, p_right)]);
        }
        assert!(!s.auto_pause);

        // Lift second finger too: after AUTO_PAUSE_DELAY it triggers once.
        s.step_touches(dt, layout, &[(2, TouchPhase::Ended, p_right)]);
        for _ in 0..20 {
            s.step_touches(dt, layout, &[]);
        }
        assert!(std::mem::take(&mut s.auto_pause));

        // Staying untouched after auto-pause must not re-fire.
        for _ in 0..30 {
            s.step_touches(dt, layout, &[]);
        }
        assert!(!s.auto_pause);
    }
}
