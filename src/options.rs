//! The Options screen (port addition): the main menu's SETTINGS button,
//! which did nothing in the port before. Display, audio and gameplay
//! options on one page, and the control bindings on another (HELP opens
//! that page directly).
//!
//! Keyboard: arrows/WASD move, Left/Right adjust, Enter toggles or opens,
//! Esc goes back. Controller: D-pad or left stick, A, B. Mouse: hover
//! selects, click activates, sliders drag.

use macroquad::prelude::*;

use crate::bindings::{self, Action, Bindings, ACTIONS};
use crate::gfx::{edge, Canvas, CANVAS_H, CANVAS_W};
use crate::hud::{Align, Font};
use crate::icons;
use crate::pad::{self, Button};
use crate::pause::{Settings, FPS_CAPS, MAX_HUD_SCALE, MAX_ZOOM, RESOLUTIONS};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Main,
    Controls,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Fullscreen,
    Resolution,
    Widescreen,
    Bloom,
    VisualFx,
    Particles,
    FrameRate,
    Zoom,
    HudScale,
    Music,
    Effects,
    Shake,
    Tutorial,
    ReduceFlashes,
    ColourAssist,
    ButtonIcons,
    Vibration,
    Controls,
    Back,
    /// A bindings row: the action, and which column (false keyboard/mouse,
    /// true controller) is selected.
    Bind(Action),
    Reset,
}

const MAIN_ROWS: [Row; 19] = [
    Row::Fullscreen,
    Row::Resolution,
    Row::Widescreen,
    Row::Bloom,
    Row::VisualFx,
    Row::Particles,
    Row::FrameRate,
    Row::Zoom,
    Row::HudScale,
    Row::Music,
    Row::Effects,
    Row::Shake,
    Row::Tutorial,
    Row::ReduceFlashes,
    Row::ColourAssist,
    Row::ButtonIcons,
    Row::Vibration,
    Row::Controls,
    Row::Back,
];

/// Layout, in canvas units.
const TITLE_Y: f32 = 10.0;
const MAIN_TOP: f32 = 40.0;
const MAIN_PITCH: f32 = 20.0;
/// Rows that fit above the help line; a longer list scrolls.
const VISIBLE_ROWS: usize = 13;
const BIND_TOP: f32 = 52.0;
const BIND_PITCH: f32 = 20.0;
const ROW_SCALE: f32 = 0.6;
const LABEL_X: f32 = 40.0;
const VALUE_X: f32 = 440.0;
const SLIDER_X: f32 = 240.0;
const SLIDER_W: f32 = 200.0;
// The binding columns fit the 480-wide canvas, so the 3:2 view shows them
// whole: the widest cells are "Q or mouse wheel" and "Start or View".
const KEY_COL_X: f32 = 218.0;
const PAD_COL_X: f32 = 360.0;
const COL_W: f32 = 130.0;
const STEP: f32 = 0.05;

pub struct Options {
    pub page: Page,
    selected: usize,
    /// The first row shown (the list scrolls past VISIBLE_ROWS).
    scroll: usize,
    /// On the Controls page: the controller column is selected.
    pad_column: bool,
    /// Waiting for the input to bind to this action.
    capturing: Option<Action>,
    dragging: bool,
    alpha: f32,
    /// Where Back goes: the Options main page, or out (HELP opened the
    /// Controls page directly).
    controls_only: bool,
}

/// What the caller should do after an update.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Outcome {
    /// Something changed: play the button sound.
    Click,
    Close,
}

impl Options {
    pub fn new(page: Page) -> Options {
        Options {
            page,
            selected: 0,
            scroll: 0,
            pad_column: false,
            capturing: None,
            dragging: false,
            alpha: 0.0,
            controls_only: page == Page::Controls,
        }
    }

    fn rows(&self) -> Vec<Row> {
        match self.page {
            Page::Main => MAIN_ROWS
                .iter()
                .copied()
                .filter(|r| !cfg!(target_os = "ios") || !matches!(r, Row::Fullscreen | Row::Resolution))
                .collect(),
            Page::Controls => ACTIONS
                .iter()
                .map(|&a| Row::Bind(a))
                .chain([Row::Reset, Row::Back])
                .collect(),
        }
    }

    /// The row's hit area (row `i` of the whole list, placed by the scroll).
    fn rect(&self, i: usize) -> Rect {
        let (top, pitch) = match self.page {
            Page::Main => (MAIN_TOP, MAIN_PITCH),
            Page::Controls => (BIND_TOP, BIND_PITCH),
        };
        let at = i as f32 - self.scroll as f32;
        Rect::new(LABEL_X - 10.0, top + at * pitch - 4.0, VALUE_X - LABEL_X + 20.0, pitch - 2.0)
    }

    /// The rows on screen.
    fn visible(&self, n: usize) -> std::ops::Range<usize> {
        self.scroll..(self.scroll + VISIBLE_ROWS).min(n)
    }

    /// Scrolls just enough to show the selected row.
    fn reveal(&mut self, n: usize) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + VISIBLE_ROWS {
            self.scroll = self.selected + 1 - VISIBLE_ROWS;
        }
        self.scroll = self.scroll.min(n.saturating_sub(VISIBLE_ROWS));
    }

    pub fn update(&mut self, dt: f32, settings: &mut Settings) -> Option<Outcome> {
        self.alpha = (self.alpha + dt * 4.0).min(1.0);
        if let Some(action) = self.capturing {
            return self.capture(action);
        }
        let rows = self.rows();
        let nav = pad::nav(dt);
        let pressed = |keys: &[KeyCode], b: Button| {
            keys.iter().any(|&k| is_key_pressed(k)) || pad::pressed(b) || nav == Some(b)
        };
        let up = pressed(&[KeyCode::Up, KeyCode::W], Button::Up);
        let down = pressed(&[KeyCode::Down, KeyCode::S], Button::Down);
        let left = pressed(&[KeyCode::Left, KeyCode::A], Button::Left);
        let right = pressed(&[KeyCode::Right, KeyCode::D], Button::Right);
        if up {
            self.selected = (self.selected + rows.len() - 1) % rows.len();
        }
        if down {
            self.selected = (self.selected + 1) % rows.len();
        }
        // The mouse wheel scrolls a long list, keeping the selection on it.
        let wheel = mouse_wheel().1;
        if wheel != 0.0 && rows.len() > VISIBLE_ROWS {
            let max = rows.len() - VISIBLE_ROWS;
            self.scroll = if wheel < 0.0 { (self.scroll + 1).min(max) } else { self.scroll.saturating_sub(1) };
            self.selected = self.selected.clamp(self.scroll, self.scroll + VISIBLE_ROWS - 1);
        } else {
            self.reveal(rows.len());
        }
        let mut outcome = None;
        let row = rows[self.selected];
        if left || right {
            let step = if right { STEP } else { -STEP };
            match row {
                Row::Music | Row::Effects | Row::Shake | Row::Zoom | Row::HudScale => {
                    let v = slider(row, settings);
                    set_slider(row, settings, (v + step).clamp(0.0, 1.0));
                }
                Row::Bind(_) => self.pad_column = right,
                Row::FrameRate => settings.fps = cycle(&FPS_CAPS, settings.fps, right),
                Row::Resolution => settings.resolution = cycle_resolution(settings.resolution, right),
                Row::Particles => settings.particles = settings.particles.cycle(right),
                Row::ButtonIcons => settings.button_icons = cycle_icons(settings.button_icons, right),
                Row::Vibration => settings.rumble = !settings.rumble,
                _ => {}
            }
        }

        // Mouse & touch: hover selects; a click/tap selects and activates;
        // sliders follow a drag; scroll arrows and top-left Back work by tap.
        let mouse = Canvas::mouse();
        let pressed_left = is_mouse_button_pressed(MouseButton::Left);
        if pressed_left && Rect::new(LABEL_X - 18.0, 2.0, 82.0, 28.0).contains(mouse) {
            return Some(self.back());
        }
        if pressed_left && rows.len() > VISIBLE_ROWS && mouse.x >= VALUE_X + 2.0 && mouse.x <= VALUE_X + 44.0 {
            let max = rows.len() - VISIBLE_ROWS;
            if mouse.y < CANVAS_H * 0.5 && self.scroll > 0 {
                self.scroll = self.scroll.saturating_sub(3);
                self.selected = self.selected.clamp(self.scroll, self.scroll + VISIBLE_ROWS - 1);
                return Some(Outcome::Click);
            } else if mouse.y >= CANVAS_H * 0.5 && self.scroll < max {
                self.scroll = (self.scroll + 3).min(max);
                self.selected = self.selected.clamp(self.scroll, self.scroll + VISIBLE_ROWS - 1);
                return Some(Outcome::Click);
            }
        }
        let hovered = self.visible(rows.len()).find(|&i| self.rect(i).contains(mouse));
        if mouse_delta_position() != Vec2::ZERO || pressed_left {
            if let Some(i) = hovered {
                self.selected = i;
                if let Row::Bind(_) = rows[i] {
                    self.pad_column = mouse.x >= PAD_COL_X - 8.0;
                }
            }
        }
        let row = rows[self.selected];
        let click = pressed_left && hovered.is_some();
        if pressed_left {
            self.dragging = hovered.is_some_and(|i| matches!(rows[i], Row::Music | Row::Effects | Row::Shake | Row::Zoom | Row::HudScale));
        }
        if !is_mouse_button_down(MouseButton::Left) {
            self.dragging = false;
        }
        if self.dragging {
            set_slider(row, settings, ((mouse.x - SLIDER_X) / SLIDER_W).clamp(0.0, 1.0));
        } else if click || pad::pressed(Button::A) || pad::enter_pressed() {
            outcome = self.activate(row, settings);
        }

        // Clear a binding: Delete or Backspace, or the controller's X.
        if let Row::Bind(action) = row {
            if is_key_pressed(KeyCode::Delete) || is_key_pressed(KeyCode::Backspace) || pad::pressed(Button::X) {
                let mut b = bindings::current();
                b.clear(action, self.pad_column);
                apply(b);
                outcome = Some(Outcome::Click);
            }
        }
        if is_key_pressed(KeyCode::Escape) || pad::pressed(Button::B) {
            outcome = Some(self.back());
        }
        outcome
    }

    fn back(&mut self) -> Outcome {
        if self.page == Page::Controls && !self.controls_only {
            self.page = Page::Main;
            self.selected = MAIN_ROWS.iter().position(|&r| r == Row::Controls).unwrap_or(0);
            self.reveal(MAIN_ROWS.len());
            Outcome::Click
        } else {
            Outcome::Close
        }
    }

    fn activate(&mut self, row: Row, settings: &mut Settings) -> Option<Outcome> {
        match row {
            Row::Fullscreen => {
                settings.fullscreen = !settings.fullscreen;
                set_fullscreen(settings.fullscreen);
            }
            Row::Widescreen => settings.widescreen = !settings.widescreen,
            Row::Bloom => settings.bloom = !settings.bloom,
            Row::VisualFx => settings.visual_fx = !settings.visual_fx,
            Row::Particles => settings.particles = settings.particles.cycle(true),
            Row::FrameRate => settings.fps = cycle(&FPS_CAPS, settings.fps, true),
            Row::Resolution => settings.resolution = cycle_resolution(settings.resolution, true),
            Row::Tutorial => settings.tutorial = !settings.tutorial,
            Row::ReduceFlashes => settings.reduce_flashes = !settings.reduce_flashes,
            Row::ColourAssist => settings.colour_assist = !settings.colour_assist,
            Row::ButtonIcons => settings.button_icons = cycle_icons(settings.button_icons, true),
            Row::Vibration => {
                settings.rumble = !settings.rumble;
                if settings.rumble {
                    pad::rumble(0.5, 0.5, 0.25);
                }
            }
            Row::Music | Row::Effects | Row::Shake | Row::Zoom | Row::HudScale => return None,
            Row::Controls => {
                self.page = Page::Controls;
                self.selected = 0;
                self.scroll = 0;
                self.pad_column = false;
            }
            Row::Back => return Some(self.back()),
            Row::Bind(action) => self.capturing = Some(action),
            Row::Reset => apply(Bindings::default()),
        }
        Some(Outcome::Click)
    }

    /// Waiting for an input: the next key, mouse button, wheel or pad
    /// button becomes the binding (in its own column); Escape cancels.
    fn capture(&mut self, action: Action) -> Option<Outcome> {
        if is_key_pressed(KeyCode::Escape) {
            self.capturing = None;
            return Some(Outcome::Click);
        }
        let input = bindings::captured()?;
        let mut b = bindings::current();
        b.set(action, input);
        apply(b);
        self.pad_column = input.is_pad();
        self.capturing = None;
        Some(Outcome::Click)
    }

    pub fn draw(&self, canvas: &Canvas, font: &Font, settings: &Settings) {
        let a = self.alpha;
        let white = Color::new(1.0, 1.0, 1.0, a);
        let dim = Color::new(0.7, 0.7, 0.75, a);
        // A dark band over the backdrop, across a wide view.
        let e = edge();
        canvas.fill_rect(-e, 0.0, CANVAS_W + 2.0 * e, CANVAS_H, Color::new(0.0, 0.0, 0.0, 0.7 * a));
        let title = match self.page {
            Page::Main => "Options",
            Page::Controls => "Controls",
        };
        let title_scale = if self.page == Page::Controls { 0.8 } else { 1.0 };
        font.text(title, 240.0, TITLE_Y, title_scale, Align::Centre, white);
        font.text("< Back", LABEL_X, TITLE_Y + 6.0, 0.55, Align::Left, dim);
        let rows = self.rows();
        if let Some(r) = rows.get(self.selected) {
            let rect = self.rect(self.selected);
            canvas.fill_rect(rect.x, rect.y, rect.w, rect.h, Color::new(1.0, 1.0, 1.0, 0.12 * a));
            if let Row::Bind(_) = r {
                let x = if self.pad_column { PAD_COL_X } else { KEY_COL_X };
                frame(canvas, Rect::new(x - 6.0, rect.y, COL_W, rect.h), white);
            }
        }
        let b = bindings::current();
        if self.page == Page::Controls {
            font.text("Keyboard", KEY_COL_X, BIND_TOP - 16.0, 0.45, Align::Left, dim);
            font.text("Controller", PAD_COL_X, BIND_TOP - 16.0, 0.45, Align::Left, dim);
        }
        for i in self.visible(rows.len()) {
            let row = rows[i];
            let y = self.rect(i).y + 6.0;
            let label = match row {
                Row::Fullscreen => "Fullscreen",
                Row::Resolution => "Resolution",
                Row::Widescreen => "Widescreen",
                Row::Bloom => "Bloom",
                Row::VisualFx => "Lighting and effects",
                Row::Particles => "Particle style",
                Row::FrameRate => "Frame rate cap",
                Row::Zoom => "Playfield zoom",
                Row::HudScale => "HUD size",
                Row::Music => "Music",
                Row::Effects => "Sound effects",
                Row::Shake => "Screen shake",
                Row::Tutorial => "Tutorial before first game",
                Row::ReduceFlashes => "Reduce flashes",
                Row::ColourAssist => "Colour assist",
                Row::ButtonIcons => "Button icons",
                Row::Vibration => "Vibration",
                Row::Controls => "Controls",
                Row::Back => "Back",
                Row::Bind(action) => action.label(),
                Row::Reset => "Reset to defaults",
            };
            font.text(label, LABEL_X, y, ROW_SCALE, Align::Left, white);
            match row {
                Row::Fullscreen => on_off(font, settings.fullscreen, y, white),
                Row::Resolution => font.text(&resolution_name(settings.resolution), VALUE_X, y, ROW_SCALE, Align::Right, white),
                Row::Widescreen => on_off(font, settings.widescreen, y, white),
                Row::Bloom => on_off(font, settings.bloom, y, white),
                Row::VisualFx => on_off(font, settings.visual_fx, y, white),
                Row::Particles => {
                    font.text(settings.particles.label(), VALUE_X, y, ROW_SCALE, Align::Right, white)
                }
                Row::FrameRate => {
                    let fps = if settings.fps == 0 { "Unlimited".to_owned() } else { settings.fps.to_string() };
                    font.text(&fps, VALUE_X, y, ROW_SCALE, Align::Right, white)
                }
                Row::Tutorial => on_off(font, settings.tutorial, y, white),
                Row::ReduceFlashes => on_off(font, settings.reduce_flashes, y, white),
                Row::ColourAssist => on_off(font, settings.colour_assist, y, white),
                Row::Vibration => on_off(font, settings.rumble, y, white),
                Row::ButtonIcons => {
                    let style = match settings.button_icons {
                        icons::AUTO => format!("Auto {}", icons::detected_style().name()),
                        v => icons::STYLES[v as usize - 1].name().to_owned(),
                    };
                    font.text(&style, VALUE_X, y, ROW_SCALE, Align::Right, white)
                }
                Row::Music | Row::Effects | Row::Shake | Row::Zoom | Row::HudScale => {
                    let v = slider(row, settings);
                    let mid = y + 4.0;
                    canvas.fill_rect(SLIDER_X, mid - 1.0, SLIDER_W, 2.0, dim);
                    canvas.fill_rect(SLIDER_X, mid - 1.0, SLIDER_W * v, 2.0, white);
                    canvas.fill_rect(SLIDER_X + SLIDER_W * v - 3.0, mid - 6.0, 6.0, 12.0, white);
                }
                Row::Bind(action) => {
                    let waiting = self.capturing == Some(action);
                    let names = |inputs: &[bindings::Input]| {
                        if inputs.is_empty() {
                            "None".to_owned()
                        } else {
                            inputs.iter().map(|x| x.name()).collect::<Vec<_>>().join(" or ")
                        }
                    };
                    let (k, p) = if waiting {
                        let prompt = "Press a key or button".to_owned();
                        if self.pad_column { (names(b.keys(action)), prompt) } else { (prompt, names(b.pads(action))) }
                    } else {
                        (names(b.keys(action)), names(b.pads(action)))
                    };
                    // The fixed inputs fill an empty cell, dimmed.
                    let cell = |text: &str, x: f32, fixed: Option<&str>| match fixed {
                        Some(f) if text == "None" => font.text(f, x, y + 1.0, 0.4, Align::Left, dim),
                        _ => font.text(text, x, y + 1.0, 0.4, Align::Left, white),
                    };
                    let (key_fixed, pad_fixed) = match action {
                        Action::Up | Action::Down | Action::Left | Action::Right => (None, Some("Left stick")),
                        Action::Pause => (Some("Esc"), None),
                        _ => (None, None),
                    };
                    cell(&k, KEY_COL_X, key_fixed);
                    cell(&p, PAD_COL_X, pad_fixed);
                }
                _ => {}
            }
        }
        // Arrows on the right when rows are scrolled off above or below.
        let more = |y: f32, up: bool| {
            let (tip, base) = if up { (y, y + 6.0) } else { (y + 6.0, y) };
            canvas.draw_triangles(
                vec![
                    Vertex::new(VALUE_X + 14.0, base, 0.0, 0.0, 0.0, dim),
                    Vertex::new(VALUE_X + 26.0, base, 0.0, 0.0, 0.0, dim),
                    Vertex::new(VALUE_X + 20.0, tip, 0.0, 0.0, 0.0, dim),
                ],
                vec![0, 1, 2],
                None,
                false,
            );
        };
        if self.scroll > 0 {
            more(self.rect(self.scroll).y + 4.0, true);
        }
        if self.scroll + VISIBLE_ROWS < rows.len() {
            more(self.rect(self.scroll + VISIBLE_ROWS - 1).y + 6.0, false);
        }
        let icon = |b| icons::char_of(b);
        let (a, x, back) = (icon(Button::A), icon(Button::X), icon(Button::B));
        let help = match (self.page, self.capturing.is_some()) {
            (_, true) => "Esc cancels".to_owned(),
            (Page::Controls, false) => format!("Enter or {a} rebinds   Delete or {x} clears   Esc or {back} back"),
            (Page::Main, false) => format!("Enter or {a} selects   Left and Right adjust   Esc or {back} back"),
        };
        font.text(&help, 240.0, CANVAS_H - 12.0, 0.4, Align::Centre, dim);
    }
}

/// The next (or previous) resolution, wrapping. The first entry is the
/// window's own size, then the fixed presets from low to 4K.
fn cycle_resolution(current: Option<(u32, u32)>, up: bool) -> Option<(u32, u32)> {
    let mut list = vec![None];
    list.extend(RESOLUTIONS.iter().map(|&r| Some(r)));
    let i = list.iter().position(|&r| r == current).unwrap_or(0);
    let n = list.len();
    list[if up { (i + 1) % n } else { (i + n - 1) % n }]
}

fn resolution_name(res: Option<(u32, u32)>) -> String {
    match res {
        Some((w, h)) => format!("{}x{}", w, h),
        None => "Window".to_owned(),
    }
}

/// The next (or previous) choice in `list` (frame-rate caps), wrapping.
fn cycle(list: &[u32], value: u32, up: bool) -> u32 {
    let i = list.iter().position(|&v| v == value).unwrap_or(0);
    let n = list.len();
    list[if up { (i + 1) % n } else { (i + n - 1) % n }]
}

/// Options > Button icons: Auto, then each style, wrapping.
fn cycle_icons(value: u8, up: bool) -> u8 {
    let n = icons::STYLES.len() as u8 + 1;
    if up { (value + 1) % n } else { (value + n - 1) % n }
}

fn on_off(font: &Font, on: bool, y: f32, color: Color) {
    font.text(if on { "On" } else { "Off" }, VALUE_X, y, ROW_SCALE, Align::Right, color);
}

fn frame(canvas: &Canvas, r: Rect, c: Color) {
    canvas.fill_rect(r.x, r.y, r.w, 1.0, c);
    canvas.fill_rect(r.x, r.y + r.h - 1.0, r.w, 1.0, c);
    canvas.fill_rect(r.x, r.y, 1.0, r.h, c);
    canvas.fill_rect(r.x + r.w - 1.0, r.y, 1.0, r.h, c);
}

fn slider(row: Row, s: &Settings) -> f32 {
    match row {
        Row::Music => s.music,
        Row::Effects => s.effects,
        // The zoom and HUD sliders run from 1x at the left to their maximum.
        Row::Zoom => (s.zoom - 1.0) / (MAX_ZOOM - 1.0),
        Row::HudScale => (s.hud_scale - 1.0) / (MAX_HUD_SCALE - 1.0),
        _ => s.shake,
    }
}

fn set_slider(row: Row, s: &mut Settings, v: f32) {
    match row {
        Row::Music => s.music = v,
        Row::Effects => s.effects = v,
        Row::Zoom => s.zoom = 1.0 + v * (MAX_ZOOM - 1.0),
        Row::HudScale => s.hud_scale = 1.0 + v * (MAX_HUD_SCALE - 1.0),
        _ => s.shake = v,
    }
}

/// Installs and saves new bindings.
fn apply(b: Bindings) {
    b.save();
    bindings::install(b);
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_cycles_through_window_and_presets() {
        assert_eq!(cycle_resolution(None, true), Some((854, 480)));
        assert_eq!(cycle_resolution(Some((854, 480)), true), Some((1280, 720)));
        assert_eq!(cycle_resolution(Some((1920, 1080)), true), Some((2560, 1440)));
        assert_eq!(cycle_resolution(Some((3840, 2160)), true), None);
        assert_eq!(cycle_resolution(None, false), Some((3840, 2160)));
        assert_eq!(cycle_resolution(Some((1280, 720)), false), Some((854, 480)));
    }

    #[test]
    fn resolution_labels_show_the_size() {
        assert_eq!(resolution_name(None), "Window");
        assert_eq!(resolution_name(Some((3840, 2160))), "3840x2160");
    }

    #[test]
    fn the_visible_rows_fit_above_the_help_line() {
        let bottom = MAIN_TOP + (VISIBLE_ROWS as f32 - 1.0) * MAIN_PITCH + MAIN_PITCH;
        assert!(bottom <= CANVAS_H - 12.0);
    }

    #[test]
    fn the_list_scrolls_to_show_the_selection() {
        let mut o = Options::new(Page::Main);
        let n = MAIN_ROWS.len();
        o.selected = n - 1;
        o.reveal(n);
        assert_eq!(o.scroll, n - VISIBLE_ROWS);
        assert!(o.visible(n).contains(&(n - 1)));
        o.selected = 0;
        o.reveal(n);
        assert_eq!(o.scroll, 0);
    }
}
