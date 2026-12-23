// Release builds on Windows open no console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! Meteor Blitz — a port of the 2009 iPhone game. Window, screens, and loop.

mod arrow;
mod bindings;
mod bonus;
mod boss;
mod bursts;
mod depot;
mod enemies;
mod gas;
mod gfx;
mod gpu_fluid;
mod gravity;
mod hud;
mod icons;
mod lobber;
mod menu;
mod name_entry;
mod options;
mod mine;
mod pad;
mod particles;
mod paths;
mod pause;
mod play;
mod progress;
mod scores;
mod seeker;
mod shyguy;
mod snake;
mod stats;
mod touch;
mod tower;
mod tutorial;
mod waves;
mod weapons;

use std::collections::HashMap;
#[cfg(all(not(target_arch = "wasm32"), not(target_os = "macos"), not(target_os = "ios")))]
use std::time::{Duration, Instant};

use macroquad::audio::{
    load_sound, play_sound, set_sound_volume, stop_sound, PlaySoundParams, Sound,
};
use macroquad::prelude::*;

use gfx::Canvas;
use hud::{Font, HudAssets};
use menu::{MenuAssets, MenuBackdrop, MenuButton, MenuScreen};
use name_entry::NameEntry;
use options::{Options, Outcome as OptionsOutcome, Page as OptionsPage};
use pause::{Action, Page, Pause, PauseAssets, Settings};
use play::{Play, PlayAssets, RockArt, SOUND_ROCK, UPGRADES};
use progress::Progress;
use tutorial::Tutorial;
use scores::Scores;
use stats::{Outcome as StatsOutcome, StageEnd, Stats, StatsScreen, Tab as StatsTab, Toasts};

/// macOS frame pacing for the blocking event loop: a repeating run-loop
/// timer at the frame-rate cap schedules the next frame and posts an empty
/// application event to wake the loop. Between frames the loop waits in
/// `nextEventMatchingMask`, which lets the run loop turn outside any frame:
/// GameController's main-queue updates arrive there, and a click on the
/// menu bar opens its menu there. (Turning the run loop inside a frame let
/// that menu open mid-frame; AppKit then redrew the window, which started a
/// second frame inside the first, and macroquad aborted.) The timer runs in
/// the default mode only, so it pauses while a menu is open.
#[cfg(target_os = "macos")]
mod frame_timer {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, Encode, Encoding};
    use std::cell::Cell;
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f64,
        y: f64,
    }

    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFRunLoopDefaultMode: *const c_void;
        fn CFRunLoopGetMain() -> *mut c_void;
        fn CFAbsoluteTimeGetCurrent() -> f64;
        fn CFRunLoopTimerCreate(
            allocator: *const c_void,
            fire_date: f64,
            interval: f64,
            flags: usize,
            order: isize,
            callout: extern "C" fn(*mut c_void, *mut c_void),
            context: *mut c_void,
        ) -> *mut c_void;
        fn CFRunLoopAddTimer(run_loop: *mut c_void, timer: *mut c_void, mode: *const c_void);
        fn CFRunLoopTimerInvalidate(timer: *mut c_void);
        fn CFRelease(object: *const c_void);
    }

    /// NSEventTypeApplicationDefined.
    const APPLICATION_DEFINED: u64 = 15;
    /// The interval for an uncapped run (MB_FPS=0).
    const UNCAPPED: f64 = 0.001;

    thread_local! {
        static TIMER: Cell<(*mut c_void, f64)> = const { Cell::new((std::ptr::null_mut(), 0.0)) };
    }

    extern "C" fn tick(_timer: *mut c_void, _info: *mut c_void) {
        macroquad::miniquad::window::schedule_update();
        unsafe {
            let event: *mut AnyObject = msg_send![
                class!(NSEvent),
                otherEventWithType: APPLICATION_DEFINED,
                location: Point { x: 0.0, y: 0.0 },
                modifierFlags: 0u64,
                timestamp: 0.0f64,
                windowNumber: 0isize,
                context: std::ptr::null_mut::<AnyObject>(),
                subtype: 0i16,
                data1: 0isize,
                data2: 0isize
            ];
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![app, postEvent: event, atStart: Bool::NO];
        }
    }

    /// Runs the timer at `fps` (0: uncapped), replacing it when the rate
    /// changes.
    pub fn set_rate(fps: f64) {
        let interval = if fps > 0.0 { 1.0 / fps } else { UNCAPPED };
        TIMER.with(|t| {
            let (old, old_interval) = t.get();
            if !old.is_null() && old_interval == interval {
                return;
            }
            unsafe {
                if !old.is_null() {
                    CFRunLoopTimerInvalidate(old);
                    CFRelease(old);
                }
                let timer = CFRunLoopTimerCreate(
                    std::ptr::null(),
                    CFAbsoluteTimeGetCurrent() + interval,
                    interval,
                    0,
                    0,
                    tick,
                    std::ptr::null_mut(),
                );
                CFRunLoopAddTimer(CFRunLoopGetMain(), timer, kCFRunLoopDefaultMode);
                t.set((timer, interval));
            }
        });
    }
}

/// A sound's file: on desktop the cleaned WAV from tools/clean_audio.py; on
/// the web the MP3 from tools/web_audio.py (11.5 MB of WAV is 1.6 MB of MP3
/// to download).
fn sound_path(name: &str) -> String {
    if cfg!(target_arch = "wasm32") {
        format!("assets/web-audio/{name}.mp3")
    } else {
        format!("assets/audio/{name}.wav")
    }
}

/// The window and taskbar icon (tools/make-icon.py), built in.
fn window_icon() -> macroquad::miniquad::conf::Icon {
    fn rgba<const N: usize>(png: &[u8]) -> [u8; N] {
        let img = Image::from_file_with_format(png, Some(ImageFormat::Png)).expect("icon png");
        let mut out = [0u8; N];
        out.copy_from_slice(&img.bytes);
        out
    }
    macroquad::miniquad::conf::Icon {
        small: rgba(include_bytes!("../assets/icon/icon-16.png")),
        medium: rgba(include_bytes!("../assets/icon/icon-32.png")),
        big: rgba(include_bytes!("../assets/icon/icon-64.png")),
    }
}



fn window_conf() -> Conf {
    // MB_WINDOW=480x320 gives a 1:1 window for pixel comparisons with the
    // original's frames (the F12 export is then exactly 480x320).
    let (width, height, high_dpi) = match std::env::var("MB_WINDOW").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    }) {
        Some((w, h)) => (w, h, false),
        // A Steam Deck's panel is 1280x800 (Steam sets SteamDeck=1 there).
        None if std::env::var("SteamDeck").is_ok_and(|v| v == "1") => (1280, 800, true),
        None => (1280, 720, true),
    };
    Conf {
        window_title: "Meteor Blitz".to_owned(),
        window_width: width,
        window_height: height,
        high_dpi,
        window_resizable: true,
        sample_count: 4,
        // macOS: miniquad paces frames with a CVDisplayLink on the main
        // display (60 Hz here, wherever the window is), which would cap the
        // 120/144 options. In blocking mode it drops that pacer, waits for
        // events, and draws when an update is scheduled: `frame_timer`
        // schedules one at the Options cap.
        icon: Some(window_icon()),
        platform: macroquad::miniquad::conf::Platform {
            blocking_event_loop: cfg!(target_os = "macos"),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The original's menu screens, by `Director` screen id.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    /// MainMenuScreen (2)
    Main,
    /// PlayScreen (3): arcade or survival
    Mode,
    /// LevelSelectScreen (4): world
    World,
    /// StageSelectScreen (14): stage of `world`
    Stage(usize),
    /// HighScoresSelectScreen: arcade or survival scores.
    ScoresSelect,
    /// HighScoresScreen: the table for `mode` (0 arcade, 1 survival), local
    /// or global.
    ScoresTable(usize, bool),
}

/// sounds.raw holds effects 1-17 (music.raw is id 0).
const SOUND_COUNT: usize = 17;
/// Shortest time between two starts of the same effect, in seconds.
const EFFECT_GAP: f64 = 0.08;
/// Rock explosions (three sounds, so `EFFECT_GAP` lets all three overlap)
/// sounding at once at most; more are dropped, so a bomb on a full field
/// stays an explosion instead of a wall of noise. `ROCK_VOICE_TIME` is the
/// longest of them (sound_12, 0.63 s).
const ROCK_VOICES: usize = 3;
const ROCK_VOICE_TIME: f64 = 0.63;
/// Audio::play id for button presses.
const SOUND_BUTTON: usize = 9;

/// `Global::level` for survival (worlds are 0-5).
const SURVIVAL: usize = 6;

enum Screen {
    Menu(MenuKind),
    Game,
    /// `labelEnterName`: asked once a run qualifies for the local table.
    NameEntry(NameEntry),
    Options(Options),
    /// Stats & achievements (port addition).
    Stats(StatsScreen),
}

/// A finished run waiting on the name step before its results popup.
struct PendingRun {
    cleared: bool,
    world: usize,
    stage: usize,
    score: u64,
    multiplier: u32,
    time: f32,
    bonus: f32,
    survival: bool,
}

/// Where a menu goes once its fade-out finishes.
#[derive(Clone, Copy)]
enum Next {
    Menu(MenuKind),
    /// World (or SURVIVAL) and stage.
    Game(usize, usize),
    Options(OptionsPage),
    /// HELP: the tutorial, then back to the main menu.
    Tutorial,
    Stats,
}

/// Menu art by file stem (`assets/ui/<name>.png`).
type Ui = HashMap<String, Texture2D>;

/// The art path: the 4x copy generated by `tools/upscale4x.py` when the HD
/// path is on (`MB_HD=0` selects the originals, `MB_HD=8` the experimental
/// 8x set from `tools/upscale8x.py`), else the original file. The generated
/// set is complete, so a missing copy is a setup error.
fn art_path(hd_rel: &str, original: &str) -> String {
    let scale = gfx::asset_scale();
    if scale >= 8.0 {
        format!("assets/8x/{}", hd_rel)
    } else if scale > 1.0 {
        format!("assets/4x/{}", hd_rel)
    } else {
        original.to_owned()
    }
}

/// Multi-frame sprite atlases: kept un-mipmapped so adjacent frames never
/// bleed across mip levels.
const ATLAS_SPRITES: &[&str] = &["rock4A", "freeze4", "cinder4", "shyGuyFrames", "bigBonus"];

fn hd_mipmaps() -> bool {
    gfx::asset_scale() > 1.0 && !cfg!(target_arch = "wasm32")
}

async fn load_ui(name: &str) -> Texture2D {
    let path = art_path(&format!("ui/{}.png", name), &format!("assets/ui/{}.png", name));
    load_mipmapped(
        &path,
        macroquad::miniquad::TextureWrap::Clamp,
        name != "ngage" && hd_mipmaps(),
    )
    .await
}

async fn load_ui_set() -> Ui {
    let mut names: Vec<String> = Vec::new();
    for b in [
        "Play",
        "HighScores",
        "Settings",
        "Help",
        "Arcade",
        "Survival",
        "Back",
        "Local",
        "Global",
    ] {
        names.push(format!("button{}", b));
        names.push(format!("button{}Down", b));
    }
    for label in [
        "labelTitle",
        "labelSelectMode",
        "labelSelectWorld",
        "labelSelectStage",
        "labelLocalArcadeScores",
        "labelGlobalArcadeScores",
        "labelLocalSurvivalScores",
        "labelGlobalSurvivalScores",
        "labelEnterName",
    ] {
        names.push(label.to_owned());
    }
    for world in 1..=6 {
        names.push(format!("buttonArcade{}", world));
        if world > 1 {
            names.push(format!("buttonArcade{}Locked", world));
        }
        for stage in 1..=5 {
            names.push(format!("buttonStage{}.{}", world, stage));
            if stage > 1 {
                names.push(format!("buttonStage{}.{}.Locked", world, stage));
            }
        }
    }
    let mut ui = Ui::new();
    for name in names {
        let tex = load_ui(&name).await;
        ui.insert(name, tex);
    }
    // Art for the port's text-only buttons (the score table's tabs).
    ui.insert("blank".to_owned(), Texture2D::from_rgba8(1, 1, &[0, 0, 0, 0]));
    ui
}

async fn load_menu_assets() -> MenuAssets {
    // MB_BG_BASE / MB_BG_DECAL_TEX override the pair while matching the
    // emulator frame (the original loads space4deep + fogRed).
    let base = std::env::var("MB_BG_BASE").unwrap_or_else(|_| "space4deep".to_owned());
    let decal = std::env::var("MB_BG_DECAL_TEX").unwrap_or_else(|_| "fogRed".to_owned());
    let menu = MenuAssets {
        space: load_texture_file(&base).await,
        fog: load_texture_file(&decal).await,
        horizon: load_ui("horizon").await,
        white: Texture2D::from_rgba8(1, 1, &[255, 255, 255, 255]),
    };
    menu
}

/// `Global::BACK_BUTTON_X/Y`: the back arrow sits at (2, 2).
const BACK_XY: f32 = 2.0;

fn button(ui: &Ui, up: &str, down: &str, x: f32, y: f32, w: f32, h: f32, event: u8) -> MenuButton {
    MenuButton {
        up: ui[up].clone(),
        down: ui[down].clone(),
        rect: Rect::new(x, y, w, h),
        event,
    }
}

/// Builds a menu screen with the original's layout (rects and events from
/// the screen constructors in the iOS binary).
fn build_menu(kind: MenuKind, ui: &Ui, progress: &Progress, fade_backdrop: bool) -> MenuScreen {
    let back = |event| {
        button(
            ui,
            "buttonBack",
            "buttonBackDown",
            BACK_XY,
            BACK_XY,
            34.0,
            34.0,
            event,
        )
    };
    match kind {
        MenuKind::Main => MenuScreen::new(
            ui["labelTitle"].clone(),
            15.0,
            vec![
                button(
                    ui,
                    "buttonPlay",
                    "buttonPlayDown",
                    160.0,
                    176.0,
                    160.0,
                    128.0,
                    0,
                ),
                button(
                    ui,
                    "buttonHighScores",
                    "buttonHighScoresDown",
                    16.0,
                    176.0,
                    128.0,
                    128.0,
                    1,
                ),
                button(
                    ui,
                    "buttonSettings",
                    "buttonSettingsDown",
                    336.0,
                    176.0,
                    127.0,
                    57.0,
                    2,
                ),
                button(
                    ui,
                    "buttonHelp",
                    "buttonHelpDown",
                    336.0,
                    246.0,
                    127.0,
                    57.0,
                    3,
                ),
                // Port addition: the stats and achievements link, drawn as
                // text in the lower left (`draw_stats_link`).
                MenuButton {
                    up: ui["blank"].clone(),
                    down: ui["blank"].clone(),
                    rect: STATS_LINK,
                    event: STATS_LINK_EVENT,
                },
            ],
            fade_backdrop,
        ),
        MenuKind::Mode => MenuScreen::new(
            ui["labelSelectMode"].clone(),
            0.0,
            vec![
                button(
                    ui,
                    "buttonArcade",
                    "buttonArcadeDown",
                    47.0,
                    118.0,
                    175.0,
                    128.0,
                    0,
                ),
                button(
                    ui,
                    "buttonSurvival",
                    "buttonSurvivalDown",
                    258.0,
                    118.0,
                    175.0,
                    128.0,
                    1,
                ),
                back(2),
            ],
            fade_backdrop,
        ),
        MenuKind::World => {
            // Columns at 30 / 176.5 / 320 (the middle one 127 wide), rows at 55 / 185.
            let slots = [
                (30.0, 55.0, 130.0),
                (176.5, 54.0, 127.0),
                (320.0, 55.0, 130.0),
                (30.0, 185.0, 130.0),
                (176.5, 185.0, 127.0),
                (320.0, 185.0, 130.0),
            ];
            let mut buttons = Vec::new();
            for (i, (x, y, w)) in slots.into_iter().enumerate() {
                let world = i + 1;
                let unlocked = i == 0 || progress.unlocked >= i * 5;
                let name = if unlocked {
                    format!("buttonArcade{}", world)
                } else {
                    format!("buttonArcade{}Locked", world)
                };
                buttons.push(button(
                    ui,
                    &name,
                    &name,
                    x,
                    y,
                    w,
                    114.0,
                    if unlocked { world as u8 } else { 0 },
                ));
            }
            buttons.push(back(7));
            MenuScreen::new(ui["labelSelectWorld"].clone(), -9.0, buttons, fade_backdrop)
        }
        MenuKind::Stage(world) => {
            let slots = [
                (30.0, 55.0),
                (176.5, 54.0),
                (320.0, 55.0),
                (100.0, 185.0),
                (250.0, 185.0),
            ];
            let mut buttons = Vec::new();
            for (i, (x, y)) in slots.into_iter().enumerate() {
                let stage = i + 1;
                let unlocked = i == 0 || progress.unlocked >= world * 5 + i;
                let name = if unlocked {
                    format!("buttonStage{}.{}", world + 1, stage)
                } else {
                    format!("buttonStage{}.{}.Locked", world + 1, stage)
                };
                buttons.push(button(
                    ui,
                    &name,
                    &name,
                    x,
                    y,
                    127.0,
                    121.0,
                    if unlocked { stage as u8 } else { 0 },
                ));
            }
            buttons.push(back(6));
            MenuScreen::new(ui["labelSelectStage"].clone(), -9.0, buttons, fade_backdrop)
        }
        // HighScoresSelectScreen: the same two-choice layout as PlayScreen.
        MenuKind::ScoresSelect => MenuScreen::new(
            ui["labelSelectMode"].clone(),
            0.0,
            vec![
                button(ui, "buttonArcade", "buttonArcadeDown", 47.0, 118.0, 175.0, 128.0, 0),
                button(ui, "buttonSurvival", "buttonSurvivalDown", 258.0, 118.0, 175.0, 128.0, 1),
                back(2),
            ],
            fade_backdrop,
        ),
        // HighScoresScreen: the mode's label, the rows (drawn by `scores`),
        // and the Local/Global tabs.
        MenuKind::ScoresTable(mode, global) => {
            let label = match (mode, global) {
                (0, false) => "labelLocalArcadeScores",
                (0, true) => "labelGlobalArcadeScores",
                (1, false) => "labelLocalSurvivalScores",
                _ => "labelGlobalSurvivalScores",
            };
            MenuScreen::new(
                ui[label].clone(),
                0.0,
                vec![
                    button(ui, "buttonLocal", "buttonLocalDown", 16.0, 258.0, 126.0, 54.0, 1),
                    button(ui, "buttonGlobal", "buttonGlobalDown", 338.0, 258.0, 126.0, 54.0, 2),
                    back(6),
                    // Port addition: Arcade / Survival tabs between them
                    // (drawn by `draw_scores_tabs`; the art is a blank pixel).
                    MenuButton { up: ui["blank"].clone(), down: ui["blank"].clone(), rect: SCORES_TABS[0], event: SCORES_ARCADE_TAB },
                    MenuButton { up: ui["blank"].clone(), down: ui["blank"].clone(), rect: SCORES_TABS[1], event: SCORES_SURVIVAL_TAB },
                ],
                fade_backdrop,
            )
        }
    }
}

/// The score table's Arcade / Survival tabs (port addition: the original
/// picked the table on a separate screen), between the Local and Global
/// buttons.
const SCORES_TABS: [Rect; 2] = [
    Rect { x: 148.0, y: 262.0, w: 90.0, h: 46.0 },
    Rect { x: 242.0, y: 262.0, w: 90.0, h: 46.0 },
];
const SCORES_ARCADE_TAB: u8 = 3;
const SCORES_SURVIVAL_TAB: u8 = 4;
const TAB_SCALE: f32 = 0.5;

/// The tabs' labels, the shown table's lit and underlined.
fn draw_scores_tabs(canvas: &Canvas, font: &Font, survival: bool, alpha: f32) {
    for (i, (rect, label)) in SCORES_TABS.iter().zip(["Arcade", "Survival"]).enumerate() {
        let on = (i == 1) == survival;
        let c = if on { Color::new(1.0, 1.0, 1.0, alpha) } else { Color::new(0.6, 0.6, 0.7, alpha) };
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        font.text(label, cx, cy - 4.0, TAB_SCALE, hud::Align::Centre, c);
        if on {
            let w = font.width(label, TAB_SCALE);
            canvas.fill_rect(cx - w * 0.5, cy + 8.0, w, 1.5, c);
        }
    }
}

/// Font size for footer links on the main menu, in canvas units.
const LINK_TEXT_SIZE: f32 = 12.0;

/// The version and build date, set small in the main menu's lower right
/// corner (port addition), e.g. "v1.0.8 2026-11-02".
const VERSION_TEXT: f32 = 10.0;
const VERSION_MARGIN: f32 = 6.0;

fn draw_version(font: &macroquad::text::Font, alpha: f32) {
    let text = format!("v{} {}", env!("CARGO_PKG_VERSION"), env!("MB_BUILD_DATE"));
    let k = gfx::pixel_scale().max(1.0);
    let size = (VERSION_TEXT * k).round() as u16;
    let w = measure_text(&text, Some(font), size, 1.0 / k).width;
    draw_text_ex(
        &text,
        gfx::CANVAS_W + gfx::edge() - VERSION_MARGIN - w,
        gfx::CANVAS_H - VERSION_MARGIN,
        TextParams {
            font: Some(font),
            font_size: size,
            font_scale: 1.0 / k,
            color: Color::new(0.9, 0.9, 1.0, 0.6 * alpha),
            ..Default::default()
        },
    );
}

/// The main menu's stats and achievements link, lower left (port
/// addition).
const STATS_LINK: Rect = Rect { x: 8.0, y: 304.0, w: 118.0, h: 16.0 };
const STATS_LINK_EVENT: u8 = 5;
const STATS_LINK_TEXT: &str = "Stats & achievements";

fn draw_stats_link(font: &macroquad::text::Font, alpha: f32) {
    let k = gfx::pixel_scale().max(1.0);
    let r = STATS_LINK;
    draw_text_ex(
        STATS_LINK_TEXT,
        r.x + 2.0,
        r.y + 12.0,
        TextParams {
            font: Some(font),
            font_size: (LINK_TEXT_SIZE * k).round() as u16,
            font_scale: 1.0 / k,
            color: Color::new(0.9, 0.9, 1.0, alpha),
            ..Default::default()
        },
    );
}

/// Whether a game starts with the tutorial: the original ran it before
/// World 1 Stage 1 and survival until help had been seen; the port runs it
/// there while the Options screen's Tutorial option is on.
fn starts_with_tutorial(settings: &Settings, world: usize, stage: usize) -> bool {
    settings.tutorial && ((world == 0 && stage == 1) || world == SURVIVAL)
}

/// The screen a menu event leads to (`handleEvent` of each screen class).
fn menu_event(kind: MenuKind, event: u8) -> Option<Next> {
    match (kind, event) {
        (MenuKind::Main, 0) => Some(Next::Menu(MenuKind::Mode)),
        // SETTINGS opens the port's Options screen; HELP its Controls page.
        (MenuKind::Main, 2) => Some(Next::Options(OptionsPage::Main)),
        // HELP plays the tutorial (as the original's did); the controls
        // are under SETTINGS > Controls.
        (MenuKind::Main, 3) => Some(Next::Tutorial),
        (MenuKind::Main, STATS_LINK_EVENT) => Some(Next::Stats),
        // HIGH SCORES opens the arcade table; its tabs switch to survival.
        (MenuKind::Main, 1) => Some(Next::Menu(MenuKind::ScoresTable(0, false))),
        (MenuKind::ScoresSelect, 0) => Some(Next::Menu(MenuKind::ScoresTable(0, false))),
        (MenuKind::ScoresSelect, 1) => Some(Next::Menu(MenuKind::ScoresTable(1, false))),
        (MenuKind::ScoresSelect, 2) => Some(Next::Menu(MenuKind::Main)),
        (MenuKind::ScoresTable(mode, _), 1) => Some(Next::Menu(MenuKind::ScoresTable(mode, false))),
        (MenuKind::ScoresTable(mode, _), 2) => Some(Next::Menu(MenuKind::ScoresTable(mode, true))),
        (MenuKind::ScoresTable(_, global), SCORES_ARCADE_TAB) => Some(Next::Menu(MenuKind::ScoresTable(0, global))),
        (MenuKind::ScoresTable(_, global), SCORES_SURVIVAL_TAB) => Some(Next::Menu(MenuKind::ScoresTable(1, global))),
        (MenuKind::ScoresTable(..), 6) => Some(Next::Menu(MenuKind::Main)),
        (MenuKind::Mode, 0) => Some(Next::Menu(MenuKind::World)),
        (MenuKind::Mode, 1) => Some(Next::Game(SURVIVAL, 1)),
        (MenuKind::Mode, 2) => Some(Next::Menu(MenuKind::Main)),
        (MenuKind::World, 7) => Some(Next::Menu(MenuKind::Mode)),
        (MenuKind::World, w @ 1..=6) => Some(Next::Menu(MenuKind::Stage(w as usize - 1))),
        (MenuKind::Stage(_), 6) => Some(Next::Menu(MenuKind::World)),
        (MenuKind::Stage(world), s @ 1..=5) => Some(Next::Game(world, s as usize)),
        _ => None,
    }
}

/// Sprites unpacked from the original sheet by `tools/decode_sheet.py`.
async fn load_sprite(name: &str) -> Texture2D {
    let path = art_path(
        &format!("sprites/{}.png", name),
        &format!("original/sprites/{}.png", name),
    );
    load_mipmapped(
        &path,
        macroquad::miniquad::TextureWrap::Clamp,
        !ATLAS_SPRITES.contains(&name) && hd_mipmaps(),
    )
    .await
}

async fn load_texture_file(name: &str) -> Texture2D {
    let path = art_path(
        &format!("textures/{}.png", name),
        &format!("original/textures/{}.png", name),
    );
    load_terrain(&path).await
}

thread_local! {
    /// Textures already created, by path (avoids duplicate GPU uploads).
    static TEX_CACHE: std::cell::RefCell<HashMap<String, Texture2D>> = Default::default();
    /// Images `predecode_hd_assets` decoded ahead of GPU upload.
    static DECODED: std::cell::RefCell<HashMap<String, Image>> = Default::default();
}

/// Decodes the HD terrain, normal, sprite and UI PNGs on worker threads
/// before the loaders upload them: decoding hundreds of 8x PNGs one by one
/// adds seconds to startup, while parallel decoding keeps it snappy.
#[cfg(not(target_arch = "wasm32"))]
fn predecode_hd_assets() {
    if gfx::asset_scale() <= 1.0 {
        return;
    }
    let textures = [
        "blue", "clouds", "fire", "crust", "green", "craters", "fogBlackRed", "fogGreen",
        "space4deep", "fogRed",
    ];
    let normals = ["blue", "fire", "green", "craters", "space4deep"];
    let mut paths: Vec<String> = textures
        .iter()
        .map(|n| art_path(&format!("textures/{}.png", n), ""))
        .chain(normals.iter().map(|n| art_path(&format!("normals/{}.png", n), "")))
        .collect();
    paths.push(art_path("ngage.png", ""));
    for sub in ["sprites", "ui"] {
        let dir = art_path(sub, "");
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|e| e == "png") {
                    if let Some(s) = p.to_str() {
                        paths.push(s.to_owned());
                    }
                }
            }
        }
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(paths.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let paths_ref = &paths;
    let next_ref = &next;
    let decoded: Vec<(String, Image)> = std::thread::scope(|s| {
        let jobs: Vec<_> = (0..workers)
            .map(|_| {
                s.spawn(move || {
                    let mut out = Vec::new();
                    loop {
                        let i = next_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(path) = paths_ref.get(i) else { break };
                        if let Ok(bytes) = std::fs::read(path) {
                            if let Ok(image) = Image::from_file_with_format(&bytes, Some(ImageFormat::Png)) {
                                out.push((path.clone(), image));
                            }
                        }
                    }
                    out
                })
            })
            .collect();
        jobs.into_iter()
            .flat_map(|job| job.join().unwrap_or_default())
            .collect()
    });
    DECODED.with(|m| m.borrow_mut().extend(decoded));
}

/// Drops any leftover pre-decoded CPU images once GPU uploads finish.
fn clear_predecoded() {
    DECODED.with(|m| m.borrow_mut().clear());
}

/// Uploads a PNG through miniquad with explicit wrap mode and optional
/// trilinear mipmaps. Macroquad's `load_texture` allocates no mip levels, so
/// HD terrain and sprites minified at 1080p/720p or zoomed-out views alias
/// and shimmer without this. Each file is uploaded once and shared.
async fn load_mipmapped(
    path: &str,
    wrap: macroquad::miniquad::TextureWrap,
    mipmaps: bool,
) -> Texture2D {
    use macroquad::miniquad::{
        MipmapFilterMode, TextureAccess, TextureFormat, TextureKind, TextureParams, TextureSource,
    };
    if let Some(tex) = TEX_CACHE.with(|m| m.borrow().get(path).cloned()) {
        return tex;
    }
    let image = match DECODED.with(|m| m.borrow_mut().remove(path)) {
        Some(image) => image,
        None => load_image(path).await.unwrap(),
    };
    let gl = unsafe { get_internal_gl() };
    let id = gl.quad_context.new_texture(
        TextureAccess::Static,
        TextureSource::Bytes(&image.bytes),
        TextureParams {
            kind: TextureKind::Texture2D,
            format: TextureFormat::RGBA8,
            wrap,
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            mipmap_filter: if mipmaps { MipmapFilterMode::Linear } else { MipmapFilterMode::None },
            width: image.width as u32,
            height: image.height as u32,
            allocate_mipmaps: mipmaps,
            sample_count: 0,
        },
    );
    if mipmaps {
        gl.quad_context.texture_generate_mipmaps(id);
    }
    let tex = Texture2D::from_miniquad_texture(id);
    TEX_CACHE.with(|m| m.borrow_mut().insert(path.to_owned(), tex.clone()));
    tex
}

/// A backdrop texture or normal map: repeating, with trilinear mipmaps for
/// the HD sets.
async fn load_terrain(path: &str) -> Texture2D {
    load_mipmapped(path, macroquad::miniquad::TextureWrap::Repeat, hd_mipmaps()).await
}

/// GameScreen::loadTextures: each element's small-rock atlas and the medium,
/// large and extra-large rotation frames (EnemyManager::sharedNew).
async fn load_rock_art(atlas: &str, prefix: &str) -> RockArt {
    let frames = |family: u32, count: u32| {
        let names: Vec<String> = (1..=count)
            .map(|i| format!("{}{}.{}", prefix, family, i))
            .collect();
        names
    };
    let medium_family = if prefix == "rock" {
        "rock3A".to_owned()
    } else {
        format!("{}3", prefix)
    };
    let mut medium = Vec::new();
    for i in 1..=30 {
        medium.push(load_sprite(&format!("{}.{}", medium_family, i)).await);
    }
    let mut large = Vec::new();
    for name in frames(2, 23) {
        large.push(load_sprite(&name).await);
    }
    let mut extra_large = Vec::new();
    for name in frames(1, 30) {
        extra_large.push(load_sprite(&name).await);
    }
    RockArt {
        small: load_sprite(atlas).await,
        medium,
        large,
        extra_large,
    }
}

async fn load_play_assets() -> PlayAssets {
    let mut ship = Vec::new();
    let mut ship_ready = Vec::new();
    for i in 1..=9 {
        ship.push(load_sprite(&format!("ship.{}", i)).await);
        ship_ready.push(load_sprite(&format!("shipBoostReady.{}", i)).await);
    }
    // GameScreen::GameScreen: Background(base, decal) per world, survival in space.
    let pairs = [
        ("blue", "clouds"),
        ("fire", "crust"),
        ("green", "clouds"),
        ("craters", "fogBlackRed"),
        ("craters", "fogGreen"),
        ("space4deep", "fogRed"),
        ("space4deep", "fogRed"),
    ];
    let mut backdrops = Vec::new();
    let mut normals = Vec::new();
    for (base, decal) in pairs {
        backdrops.push((
            load_texture_file(base).await,
            load_texture_file(decal).await,
        ));
        // tools/normalmaps.py: the base's relief, for the lit ground.
        let path = art_path(&format!("normals/{}.png", base), &format!("assets/normals/{}.png", base));
        normals.push(load_terrain(&path).await);
    }
    let font_png = art_path("ngage.png", "assets/ui/ngage.png");
    let font_dat = art_path("ngage.dat", "original/app/ngage.dat");
    let font = Font::new(
        load_mipmapped(&font_png, macroquad::miniquad::TextureWrap::Clamp, false).await,
        &load_file(&font_dat).await.unwrap(),
        gfx::asset_scale(),
    );
    PlayAssets {
        hud: HudAssets {
            font,
            ship_counter: load_sprite("shipCounter").await,
            bomb_counter: load_sprite("bombCounter").await,
            ring: load_sprite("bonus").await,
            pause: load_sprite("pause").await,
        },
        rocks: [
            load_rock_art("rock4A", "rock").await,
            load_rock_art("freeze4", "freeze").await,
            load_rock_art("cinder4", "cinder").await,
        ],
        ship,
        ship_ready,
        shield: load_sprite("shield").await,
        aim: load_sprite("aim").await,
        cannon: load_sprite("fire100").await,
        flame: load_sprite("fire").await,
        laser: load_sprite("laser").await,
        spark: load_sprite("fire200").await,
        depot: load_sprite("depot").await,
        mine: load_sprite("mine").await,
        arrow: load_sprite("arrow").await,
        tower: load_sprite("tower.1").await,
        seeker: load_sprite("seeker").await,
        lobber: load_sprite("lobber").await,
        shy_guy: load_sprite("shyGuyFrames").await,
        snake_head: load_sprite("pillHead.1").await,
        snake_body: load_sprite("pillBody.1").await,
        boss: {
            let mut frames = Vec::new();
            for i in 1..=8 {
                frames.push(load_sprite(&format!("bossInside.{}", i)).await);
            }
            frames
        },
        boss_piece: load_sprite("ball").await,
        indicator: load_sprite("indicator").await,
        wheel: load_sprite("wheelMove.128x128").await,
        depot_label: load_sprite("labelBonus").await,
        power: load_sprite("bigBonus").await,
        power_labels: [
            load_sprite("labelLife").await,
            load_sprite("labelShield").await,
            load_sprite("labelBomb").await,
            load_sprite("labelSlow").await,
            load_sprite("labelRings").await,
        ],
        systems: load_file("original/app/systems.dat")
            .await
            .expect("systems.dat"),
        backdrops,
        normals,
        soft_dot: play::soft_dot_texture(),
    }
}

async fn load_pause_assets() -> PauseAssets {
    // Use the crisp HD font when running with HD assets; keep the 1x linear
    // atlas when MB_HD=0 for original emulator comparisons.
    let font_png = art_path("ngage.png", "assets/ui/ngage.png");
    let font_dat = art_path("ngage.dat", "original/app/ngage.dat");
    let label_font = Font::new(
        load_mipmapped(&font_png, macroquad::miniquad::TextureWrap::Clamp, false).await,
        &load_file(&font_dat).await.unwrap(),
        gfx::asset_scale(),
    );
    label_font.set_filter(FilterMode::Linear);
    PauseAssets {
        button: load_ui("button").await,
        label_font,
        white: Texture2D::from_rgba8(1, 1, &[255, 255, 255, 255]),
        peg: load_ui("peg").await,
        upgrade_bg: load_ui("buttonUpgradeBackground").await,
        upgrade_icons: [
            load_ui("buttonUpgradeStandard").await,
            load_ui("buttonUpgradeFire").await,
            load_ui("buttonUpgradeLaser").await,
            load_ui("buttonUpgradeSpeed").await,
            load_ui("buttonUpgradeBoost").await,
            load_ui("buttonUpgradeGravityGun").await,
        ],
        upgrade_disabled: [
            load_ui("buttonUpgradeStandardDisabled").await,
            load_ui("buttonUpgradeFireDisabled").await,
            load_ui("buttonUpgradeLaserDisabled").await,
            load_ui("buttonUpgradeSpeedDisabled").await,
            load_ui("buttonUpgradeBoostDisabled").await,
            load_ui("buttonUpgradeGravityGunDisabled").await,
        ],
        auto_pause: [
            load_ui("buttonAutoPause").await,
            load_ui("buttonAutoPauseDisabled").await,
        ],
        auto_upgrade: [
            load_ui("buttonAutoUpgrade").await,
            load_ui("buttonAutoUpgradeDisabled").await,
        ],
        auto_gravity: [
            load_ui("buttonAutoGravityGun").await,
            load_ui("buttonAutoGravityGunDisabled").await,
        ],
        shake: [
            load_ui("buttonShakeBomb").await,
            load_ui("buttonShakeBoost").await,
            load_ui("buttonShakeDisabled").await,
        ],
        boost: [
            load_ui("buttonBoostTap").await,
            load_ui("buttonBoostButtonLeft").await,
            load_ui("buttonBoostButtonRight").await,
        ],
        bomb: [
            load_ui("buttonBomb").await,
            load_ui("buttonBombDisabled").await,
        ],
    }
}

#[macroquad::main(window_conf)]
async fn main() {
    // The data directory (the repo, a release bundle, or MB_ROOT) and the
    // save folder.
    paths::init();
    let mut settings = Settings::load();
    // MB_WINDOW sets a test window; MB_RESOLUTION overrides the saved
    // resolution (a preset like 3840x2160, or "window").
    let window_override = std::env::var_os("MB_WINDOW").is_some();
    let mut resolution_override = false;
    if let Ok(value) = std::env::var("MB_RESOLUTION") {
        if value.eq_ignore_ascii_case("window") || value.eq_ignore_ascii_case("auto") {
            settings.resolution = None;
            resolution_override = true;
        } else if let Some(res) = pause::parse_resolution(&value) {
            settings.resolution = Some(res);
            resolution_override = true;
        }
    }
    if window_override && !resolution_override {
        settings.resolution = None;
    }
    if let Some((w, h)) = settings.resolution {
        if !window_override || resolution_override {
            gfx::set_window_resolution(w, h);
        }
    }
    gfx::set_render_height(settings.resolution.map_or(0, |(_, h)| h));
    // MB_DUMP_SETTINGS prints the loaded settings and exits, for checking
    // persistence without a GUI.
    if std::env::var_os("MB_DUMP_SETTINGS").is_some() {
        eprintln!("settings: {}", settings.to_text().replace('\n', " "));
        std::process::exit(0);
    }
    #[cfg(not(target_arch = "wasm32"))]
    predecode_hd_assets();
    let ui = load_ui_set().await;
    let menu_assets = load_menu_assets().await;
    let play_assets = load_play_assets().await;
    let pause_assets = load_pause_assets().await;
    clear_predecoded();
    let link_font = load_ttf_font_from_bytes(include_bytes!("../assets/fonts/Rajdhani-Bold.ttf"))
        .expect("Rajdhani-Bold.ttf");
    let music = load_sound(&sound_path("music")).await.unwrap();
    let mut sounds: Vec<Option<Sound>> = vec![None];
    for id in 1..=SOUND_COUNT {
        sounds.push(Some(
            load_sound(&sound_path(&format!("sound_{:02}", id)))
                .await
                .unwrap(),
        ));
    }
    // An effect does not restart within EFFECT_GAP of its last start, so a
    // burst (30 rings collected at once) plays once instead of stacking
    // into one very loud sound.
    let last_played: Vec<std::cell::Cell<f64>> =
        (0..=SOUND_COUNT).map(|_| std::cell::Cell::new(f64::NEG_INFINITY)).collect();
    // When each sounding rock explosion ends.
    let rock_voices = std::cell::RefCell::new(Vec::<f64>::new());
    let play_effect = |id: usize, volume: f32| {
        let now = get_time();
        if let Some(last) = last_played.get(id) {
            if now - last.get() < EFFECT_GAP {
                return;
            }
        }
        if SOUND_ROCK.contains(&id) {
            let mut voices = rock_voices.borrow_mut();
            voices.retain(|&end| end > now);
            if voices.len() >= ROCK_VOICES {
                return;
            }
            voices.push(now + ROCK_VOICE_TIME);
        }
        if let Some(last) = last_played.get(id) {
            last.set(now);
        }
        if let Some(Some(sound)) = sounds.get(id) {
            play_sound(
                sound,
                PlaySoundParams {
                    looped: false,
                    volume,
                },
            );
        }
    };
    let canvas = Canvas::new();
    let mut backdrop = MenuBackdrop::new();
    let mut progress = Progress::load();
    let mut scores = Scores::load();
    let mut stats = Stats::load(progress.unlocked);
    let mut toasts = Toasts::default();
    // Stats not yet written, and seconds since they last were.
    let mut stats_dirty = false;
    let mut stats_age = 0.0f32;
    // Closing the window (or Esc on the main menu) writes unsaved stats
    // before the process ends.
    prevent_quit();

    if settings.fullscreen {
        set_fullscreen(true);
    }
    bindings::install(bindings::Bindings::load());

    let mut screen = Screen::Menu(MenuKind::Main);
    let mut menu_screen = build_menu(MenuKind::Main, &ui, &progress, true);
    let mut menu_next: Option<Next> = None;
    let mut game: Option<Play> = None;
    let mut pause: Option<Pause> = None;
    let mut pending: Option<PendingRun> = None;
    // Where a game that opened with the tutorial goes once it ends.
    let mut after_tutorial: Option<Next> = None;
    let mut music_on = false;
    let mut frame_count: u32 = 0;
    let restart_at: Option<u32> = std::env::var("MB_RESTART_AT").ok().and_then(|v| v.parse().ok());
    let burst_test: Option<u32> = std::env::var("MB_BURST_TEST").ok().and_then(|v| v.parse().ok());
    // MB_START=<world>.<stage> (1-based, world 7 = survival) boots straight
    // into a stage, for scripted frame comparisons.
    if let Some((w, s)) = std::env::var("MB_START").ok().and_then(|v| {
        let (w, s) = v.split_once('.')?;
        Some((w.parse::<usize>().ok()?, s.parse::<usize>().ok()?))
    }) {
        game = Some(Play::new(
            w.saturating_sub(1).min(SURVIVAL),
            s,
            progress.best,
            &play_assets,
        ));
        screen = Screen::Game;
    }
    // MB_MENU=<main|mode|options|controls|scores|scores-*|name> opens a
    // screen directly.
    if let Ok(name) = std::env::var("MB_MENU") {
        game = None;
        if name == "name" {
            screen = Screen::NameEntry(NameEntry::new(22410));
        } else if name == "stats" || name == "achievements" {
            let tab = if name == "stats" { StatsTab::Stats } else { StatsTab::Achievements };
            screen = Screen::Stats(StatsScreen::new(tab));
        } else if name == "options" || name == "controls" || name == "help" {
            let page = if name == "options" { OptionsPage::Main } else { OptionsPage::Controls };
            screen = Screen::Options(Options::new(page));
        } else {
            let kind = match name.as_str() {
                "mode" => MenuKind::Mode,
                "scores" => MenuKind::ScoresSelect,
                "scores-arcade" => MenuKind::ScoresTable(0, false),
                "scores-survival" => MenuKind::ScoresTable(1, false),
                "scores-global" => MenuKind::ScoresTable(0, true),
                "main" => MenuKind::Main,
                "world" => MenuKind::World,
                "stage" => MenuKind::Stage(0),
                _ => MenuKind::Main,
            };
            screen = Screen::Menu(kind);
            menu_screen = build_menu(kind, &ui, &progress, true);
            // MB_FOCUS=<n> shows the controller focus frame in captures.
            if let Ok(v) = std::env::var("MB_FOCUS") {
                if let Ok(i) = v.parse::<usize>() {
                    menu_screen.set_focus(Some(i));
                }
            }
        }
    }
    // MB_TUTORIAL=<step> runs the tutorial from that step (0 = the start),
    // then World 1 Stage 1.
    if let Some(step) = std::env::var("MB_TUTORIAL").ok().and_then(|v| v.parse().ok()) {
        game = Some(Play::tutorial(progress.best, &play_assets, Tutorial::start_at(step)));
        after_tutorial = Some(Next::Game(0, 1));
        screen = Screen::Game;
    }
    // MB_PAUSE opens a popup for screenshot runs.
    if let Ok(kind) = std::env::var("MB_PAUSE") {
        pause = Some(match kind.as_str() {
            "upgrade" => Pause::menu_page(Page::Upgrade),
            "clear" => Pause::results(true, 0, 1, 12345, 2, 42.0, 108.0),
            "gameover" => Pause::results(false, 0, 1, 12345, 2, 42.0, 0.0),
            "controls" => Pause::menu_page(Page::Controls),
            _ => Pause::menu(),
        });
    }
    // The popup only draws on the game screen; start a stage when MB_START
    // (or MB_MENU) did not, so MB_PAUSE captures the popup itself.
    if pause.is_some() && game.is_none() {
        game = Some(Play::new(0, 1, progress.best, &play_assets));
        screen = Screen::Game;
    }
    // MB_PAUSE_FRAME=<n> holds that popup back until frame n, so the game
    // behind it has flown in and drawn the planet.
    let pause_frame: u32 = std::env::var("MB_PAUSE_FRAME").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut held_pause = if pause_frame > 0 { pause.take() } else { None };

    // MB_ZOOM=<1.0-1.5> overrides Options > Playfield zoom for a run.
    let zoom_override: Option<f32> = std::env::var("MB_ZOOM")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .map(|z| z.clamp(1.0, pause::MAX_ZOOM));
    let icons_override: Option<u8> = std::env::var("MB_ICONS").ok().and_then(|v| v.parse::<u8>().ok()).map(|v| v.min(3));
    // MB_PROF prints update and draw CPU time per window; MB_PROF_FRAMES=N
    // exits after N frames, for unattended benchmarks.
    let prof = std::env::var_os("MB_PROF").is_some();
    let prof_frames: u32 = std::env::var("MB_PROF_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut prof_update = 0.0f64;
    let mut prof_draw = 0.0f64;
    let mut prof_max_update = 0.0f64;
    let mut prof_max_draw = 0.0f64;
    let mut prof_dt = 0.0f64;
    let mut prof_window = 0u32;
    // Read once: env lookups take the process environment lock.
    let shot_frame: u32 = std::env::var("MB_SHOT_FRAME")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let shot_path = std::env::var("MB_SHOT").ok();
    let auto_name = std::env::var("MB_NAME").ok();
    // The simulation runs at the original's 60 Hz; frames are drawn at the
    // Options frame-rate cap (60, 120 or 144), blending between steps.
    // miniquad's display-link pacing is not reliable (an occluded or
    // unfocused window can run the loop uncapped and peg a core), so pace it
    // here; vsync still holds it to the display's refresh. MB_FPS overrides
    // the cap (0 = uncapped, for benchmarks). Screenshot runs stay uncapped
    // unless MB_FPS is given, so MB_SHOT_FRAME keeps selecting the same
    // simulation state as before pacing existed.
    #[cfg(all(not(target_arch = "wasm32"), not(target_os = "ios")))]
    let fps_override: Option<f64> = std::env::var("MB_FPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .or(if shot_path.is_some() { Some(0.0) } else { None });
    #[cfg(all(not(target_arch = "wasm32"), not(target_os = "macos"), not(target_os = "ios")))]
    let mut next_deadline = Instant::now();

    loop {
        let dt = get_frame_time().min(0.05);
        let t0 = get_time();
        pad::poll();
        // Touch sticks and buttons work while a game runs unpaused, laid
        // out by the settings page's Boost and Bomb options.
        let playing = matches!(screen, Screen::Game) && pause.is_none() && game.is_some();
        touch::poll(
            dt,
            playing.then_some(touch::Layout {
                boost: settings.boost_control,
                bomb: settings.bomb_button,
            }),
        );
        // MB_ICONS=<0-3> overrides Options > Button icons for captures.
        icons::set_setting(icons_override.unwrap_or(settings.button_icons));
        // F11 or Alt+Enter toggles fullscreen, remembered across launches.
        let alt = is_key_down(KeyCode::LeftAlt) || is_key_down(KeyCode::RightAlt);
        if is_key_pressed(KeyCode::F11) || (alt && is_key_pressed(KeyCode::Enter)) {
            settings.fullscreen = !settings.fullscreen;
            set_fullscreen(settings.fullscreen);
            settings.save();
        }
        if music_on {
            set_sound_volume(&music, settings.music);
        }

        // `labelEnterName`: Enter files the run and opens its results popup;
        // Escape skips and the table keeps the default name.
        let mut confirmed: Option<String> = None;
        if let Screen::NameEntry(ref mut entry) = screen {
            if let Some(name) = &auto_name {
                // MB_NAME=<name> confirms the field for scripted runs.
                entry.name = name.clone();
                confirmed = Some(entry.name.clone());
            } else if entry.update() {
                confirmed = Some(entry.name.clone());
            }
        }
        if let Some(name) = confirmed {
            eprintln!("name entry confirmed: {:?}", name);
            if let Some(run) = pending.take() {
                scores.insert(run.survival, &scores::sanitize(&name), run.score);
                scores.save();
                pause = Some(Pause::results(
                    run.cleared,
                    run.world,
                    run.stage,
                    run.score,
                    run.multiplier,
                    run.time,
                    run.bonus,
                ));
            }
            screen = Screen::Game;
        }

        match screen {
            Screen::Menu(kind) => {
                backdrop.update(dt);
                // Esc or a controller's B goes back one level, like each
                // menu's back button.
                let back = match kind {
                    MenuKind::Mode => Some(2),
                    MenuKind::World => Some(7),
                    MenuKind::Stage(_) => Some(6),
                    MenuKind::ScoresSelect => Some(2),
                    MenuKind::ScoresTable(..) => Some(6),
                    MenuKind::Main => None,
                };
                let pad_back = back.filter(|_| {
                    menu_screen.fx.ready()
                        && menu_next.is_none()
                        && (is_key_pressed(KeyCode::Escape) || pad::pressed(pad::Button::B))
                });
                if let Some(event) = menu_screen.update(dt).or(pad_back) {
                    play_effect(SOUND_BUTTON, settings.effects);
                    if let Some(next) = menu_event(kind, event) {
                        menu_next = Some(next);
                        menu_screen.fx.leave();
                    }
                }
                // Esc on the main menu quits (port addition).
                if kind == MenuKind::Main && menu_screen.fx.ready() && is_key_pressed(KeyCode::Escape) {
                    macroquad::miniquad::window::order_quit();
                }
                if kind == MenuKind::Main
                    && menu_screen.fx.ready()
                    && (pad::enter_pressed() || pad::pressed(pad::Button::Start))
                {
                    menu_next = Some(Next::Menu(MenuKind::Mode));
                    menu_screen.fx.leave();
                }
                if menu_screen.fx.done() {
                    match menu_next.take() {
                        Some(Next::Menu(next)) => {
                            menu_screen = build_menu(next, &ui, &progress, false);
                            screen = Screen::Menu(next);
                        }
                        next @ (Some(Next::Game(..)) | Some(Next::Tutorial)) => {
                            game = Some(match next {
                                // MainMenuScreen::handleEvent(3): HELP plays
                                // the tutorial, then returns to the menu.
                                Some(Next::Tutorial) => {
                                    after_tutorial = None;
                                    Play::tutorial(progress.best, &play_assets, Tutorial::start())
                                }
                                Some(Next::Game(world, stage)) if starts_with_tutorial(&settings, world, stage) => {
                                    after_tutorial = Some(Next::Game(world, stage));
                                    Play::tutorial(progress.best, &play_assets, Tutorial::start())
                                }
                                Some(Next::Game(world, stage)) => Play::new(world, stage, progress.best, &play_assets),
                                _ => unreachable!(),
                            });
                            screen = Screen::Game;
                            if !music_on {
                                play_sound(
                                    &music,
                                    PlaySoundParams {
                                        looped: true,
                                        volume: settings.music,
                                    },
                                );
                                music_on = true;
                            }
                        }
                        Some(Next::Options(page)) => screen = Screen::Options(Options::new(page)),
                        Some(Next::Stats) => screen = Screen::Stats(StatsScreen::new(StatsTab::Stats)),
                        None => menu_screen = build_menu(kind, &ui, &progress, false),
                    }
                }
            }
            Screen::Stats(ref mut page) => {
                backdrop.update(dt);
                match page.update(dt) {
                    Some(StatsOutcome::Click) => play_effect(SOUND_BUTTON, settings.effects),
                    Some(StatsOutcome::Close) => {
                        play_effect(SOUND_BUTTON, settings.effects);
                        menu_screen = build_menu(MenuKind::Main, &ui, &progress, false);
                        screen = Screen::Menu(MenuKind::Main);
                    }
                    None => {}
                }
            }
            Screen::Options(ref mut options) => {
                backdrop.update(dt);
                let before = settings;
                let outcome = options.update(dt, &mut settings);
                if settings != before {
                    if settings.resolution != before.resolution {
                        if let Some((w, h)) = settings.resolution {
                            gfx::set_window_resolution(w, h);
                        }
                    }
                    settings.save();
                }
                match outcome {
                    Some(OptionsOutcome::Click) => play_effect(SOUND_BUTTON, settings.effects),
                    Some(OptionsOutcome::Close) => {
                        play_effect(SOUND_BUTTON, settings.effects);
                        menu_screen = build_menu(MenuKind::Main, &ui, &progress, false);
                        screen = Screen::Menu(MenuKind::Main);
                    }
                    None => {}
                }
            }
            Screen::Game => {
                if pause.is_some() {
                    let before = settings;
                    let action = match (pause.as_mut(), game.as_mut()) {
                        (Some(p), Some(g)) => p.update(dt, g, &mut settings),
                        _ => None,
                    };
                    // `PausePopup::save`: options are written through as soon
                    // as they change, not when the popup closes.
                    if settings != before {
                        settings.save();
                    }
                    match action {
                        Some(Action::Resume) => pause = None,
                        Some(Action::Leave) => {
                            let kind = match game.as_ref() {
                                // HELP's tutorial came from the main menu.
                                Some(g) if g.is_tutorial() && after_tutorial.is_none() => MenuKind::Main,
                                Some(g) if g.world < SURVIVAL => MenuKind::Stage(g.world),
                                _ => MenuKind::Mode,
                            };
                            game = None;
                            pause = None;
                            after_tutorial = None;
                            stop_sound(&music);
                            music_on = false;
                            menu_screen = build_menu(kind, &ui, &progress, true);
                            screen = Screen::Menu(kind);
                        }
                        Some(Action::Restart) => {
                            pause = None;
                            if let Some(g) = game.as_mut() {
                                if !g.restart_stage(&play_assets) {
                                    *g = Play::new(g.world, g.stage, progress.best, &play_assets);
                                }
                            }
                        }
                        Some(Action::NextStage) => {
                            pause = None;
                            // `GameScreen::handleEvent` starts the next stage
                            // in the same screen, so the run's score, rings
                            // and upgrades stay.
                            let advanced = game
                                .as_mut()
                                .is_some_and(|g| g.advance_stage(&play_assets));
                            if !advanced {
                                let kind = match game.as_ref() {
                                    Some(g) if g.world < SURVIVAL => MenuKind::Stage(g.world),
                                    _ => MenuKind::Mode,
                                };
                                game = None;
                                stop_sound(&music);
                                music_on = false;
                                menu_screen = build_menu(kind, &ui, &progress, true);
                                screen = Screen::Menu(kind);
                            }
                        }
                        None => {}
                    }
                    if let Some(g) = game.as_mut() {
                        g.update_visuals(dt);
                        for id in g.sounds.drain(..) {
                            play_effect(id, settings.effects);
                        }
                    }
                } else if let Some(g) = game.as_mut() {
                    g.set_shake_scale(settings.shake);
                    g.fx = settings.visual_fx && std::env::var_os("MB_FX_OFF").is_none();
                    g.zoom = play::fit_zoom(zoom_override.unwrap_or(settings.zoom));
                    g.hud_scale = settings.hud_scale;
                    g.reduce_flashes = settings.reduce_flashes;
                    g.colour_assist = settings.colour_assist;
                    g.auto_upgrade = settings.auto_upgrade;
                    let desired_particles = if std::env::var_os("MB_GAS").is_some() {
                        pause::ParticleStyle::GasPhysics
                    } else if std::env::var_os("MB_PHYSICS").is_some() {
                        pause::ParticleStyle::Physics
                    } else if std::env::var_os("MB_CLASSIC").is_some() {
                        pause::ParticleStyle::Classic
                    } else {
                        settings.particles
                    };
                    if g.particles == pause::ParticleStyle::GasPhysics
                        && desired_particles != pause::ParticleStyle::GasPhysics
                    {
                        g.fluid.clear();
                    }
                    g.particles = desired_particles;
                    g.update(dt);
                    for id in g.sounds.drain(..) {
                        play_effect(id, settings.effects);
                    }
                    for (strong, weak, seconds) in g.rumbles.drain(..) {
                        if settings.rumble {
                            pad::rumble(strong, weak, seconds);
                        }
                    }
                    if g.tutorial_complete() {
                        // WaveManager::isStageComplete for level 7: go on
                        // to the game the tutorial was opened for.
                        if let Some(Next::Game(world, stage)) = after_tutorial.take() {
                            *g = Play::new(world, stage, progress.best, &play_assets);
                        } else {
                            game = None;
                            stop_sound(&music);
                            music_on = false;
                            menu_screen = build_menu(MenuKind::Main, &ui, &progress, true);
                            screen = Screen::Menu(MenuKind::Main);
                        }
                    } else if let Some(cleared) = g.result() {
                        let run = PendingRun {
                            cleared,
                            world: g.world,
                            stage: g.stage,
                            score: g.score,
                            multiplier: g.multiplier,
                            time: g.stage_time(),
                            bonus: g.time_bonus(),
                            survival: g.world == SURVIVAL,
                        };
                        if !g.is_tutorial() {
                            toasts.push(&stats.stage_end(&StageEnd {
                                cleared,
                                survival: g.world == SURVIVAL,
                                world: g.world,
                                stage: g.stage,
                                score: g.score,
                                deaths: g.stage_deaths(),
                            }));
                            stats_dirty = true;
                            stats_age = f32::MAX;
                        }
                        if g.world < SURVIVAL {
                            progress.unlocked = progress.unlocked.max(g.world * 5 + g.stage);
                            progress.best = progress.best.max(g.score);
                            progress.save();
                        }
                        // MB_AUTONEXT=1: scripted runs skip the results and
                        // upgrade popups and advance at once, to check what
                        // carries into the next stage. The last stage keeps
                        // the normal results path.
                        let auto_next = std::env::var_os("MB_AUTONEXT").is_some()
                            && run.cleared
                            && game.as_ref().is_some_and(|g| g.next_stage().is_some());
                        if auto_next {
                            if let Some(g) = game.as_mut() {
                                // MB_BUY=<index> buys one upgrade before the
                                // advance, to check that purchases carry.
                                if let Some(u) = std::env::var("MB_BUY")
                                    .ok()
                                    .and_then(|v| v.parse::<usize>().ok())
                                    .and_then(|n| UPGRADES.get(n).copied())
                                {
                                    g.upgrade_points += 1000;
                                    g.buy_upgrade(u);
                                }
                                g.apply_time_bonus(run.bonus);
                                let advanced = g.advance_stage(&play_assets);
                                eprintln!(
                                    "advance: ok {} world {} stage {} score {} rings {} points {} upgrades {:?}",
                                    advanced,
                                    g.world,
                                    g.stage,
                                    g.score,
                                    g.rings,
                                    g.upgrade_points,
                                    g.upgrade_levels()
                                );
                                if advanced {
                                    pause = None;
                                } else {
                                    pause = Some(Pause::results(
                                        run.cleared,
                                        run.world,
                                        run.stage,
                                        run.score,
                                        run.multiplier,
                                        run.time,
                                        run.bonus,
                                    ));
                                }
                            }
                        } else if {
                            // The name step belongs to the end of a run, not
                            // to a stage clear that continues. Asking after
                            // every stage interrupted the run mid-play.
                            let run_ends = !run.cleared
                                || game.as_ref().is_some_and(|g| g.next_stage().is_none());
                            run_ends && scores.qualifies(run.survival, run.score)
                        } {
                            screen = Screen::NameEntry(NameEntry::new(run.score));
                            pending = Some(run);
                        } else {
                            pause = Some(Pause::results(
                                run.cleared,
                                run.world,
                                run.stage,
                                run.score,
                                run.multiplier,
                                run.time,
                                run.bonus,
                            ));
                        }
                    } else {
                        let pad_pause = bindings::pressed(bindings::Action::Pause);
                        let icon = hud::pause_rect(settings.hud_scale);
                        let clicked = is_mouse_button_pressed(MouseButton::Left)
                            && icon.contains(Canvas::mouse());
                        let auto_pause = touch::take_auto_pause()
                            && cfg!(target_os = "ios")
                            && settings.auto_pause
                            && touch::shown()
                            && g.is_ready();
                        if (is_key_pressed(KeyCode::Escape) || pad_pause || clicked || auto_pause)
                            && g.can_pause()
                        {
                            pause = Some(Pause::menu());
                        }
                    }
                }
            }
            Screen::NameEntry(_) => {}
        }

        // Lifetime stats (port addition): take what the game counted this
        // frame (the tutorial counts nothing), and write them out away from
        // play, every 30 s during it, and at once after an unlock.
        if let Some(g) = game.as_mut() {
            let tally = std::mem::take(&mut g.tally);
            if !g.is_tutorial() && tally != Default::default() {
                let new = stats.add(&tally);
                if !new.is_empty() {
                    stats_age = f32::MAX;
                }
                toasts.push(&new);
                stats_dirty = true;
            }
        }
        if is_quit_requested() {
            if stats_dirty {
                stats.save();
            }
            std::process::exit(0);
        }
        stats_age += dt;
        if stats_dirty && (!matches!(screen, Screen::Game) || stats_age >= 30.0) {
            stats.save();
            stats_dirty = false;
            stats_age = 0.0;
        }
        toasts.update(dt);

        let t1 = get_time();

        gfx::set_widescreen(settings.widescreen);
        gfx::set_render_height(settings.resolution.map_or(0, |(_, h)| h));
        if matches!(screen, Screen::Game) {
            if let Some(g) = game.as_mut() {
                canvas.step_fluid(&mut g.fluid);
            }
        }
        canvas.begin();
        // The glow comes from the world's emitters; a popup hides them.
        canvas.set_bloom(settings.bloom && pause.is_none());
        let fx_on = settings.visual_fx && std::env::var_os("MB_FX_OFF").is_none();
        canvas.set_menu_fx(fx_on);
        canvas.set_backdrop_style(6.0, get_time() as f32);
        match screen {
            Screen::Menu(kind) => {
                menu_screen.draw(&canvas, &menu_assets, &backdrop);
                if kind == MenuKind::Main {
                    draw_stats_link(&link_font, menu_screen.fx.alpha);
                    draw_version(&link_font, menu_screen.fx.alpha);
                }
                if let MenuKind::ScoresTable(mode, _) = kind {
                    draw_scores_tabs(&canvas, &play_assets.hud.font, mode == 1, menu_screen.fx.alpha);
                }
                if let MenuKind::ScoresTable(mode, global) = kind {
                    scores::draw_rows(
                        &play_assets.hud.font,
                        &scores,
                        mode == 1,
                        global,
                        menu_screen.fx.alpha,
                    );
                }
            }
            Screen::Game => {
                if let Some(g) = game.as_ref() {
                    g.draw(&canvas, &play_assets);
                    if pause.is_none() {
                        touch::draw(&play_assets.wheel, &play_assets.hud.font, g.touch_hud());
                    }
                    if let Some(p) = pause.as_ref() {
                        p.draw(&canvas, &pause_assets, g, &settings);
                    }
                }
            }
            Screen::NameEntry(ref entry) => entry.draw(
                &canvas,
                &menu_assets,
                &backdrop,
                &ui["labelEnterName"],
                &play_assets.hud.font,
            ),
            Screen::Options(ref options) => {
                backdrop.draw(&canvas, &menu_assets, 1.0);
                options.draw(&canvas, &play_assets.hud.font, &settings);
            }
            Screen::Stats(ref page) => {
                backdrop.draw(&canvas, &menu_assets, 1.0);
                page.draw(&canvas, &play_assets.hud.font, &link_font, &stats);
            }
        }
        toasts.draw(&canvas, &play_assets.hud.font, &link_font);
        canvas.end();
        let t2 = get_time();

        if prof {
            let update_ms = (t1 - t0) * 1000.0;
            let draw_ms = (t2 - t1) * 1000.0;
            prof_update += update_ms;
            prof_draw += draw_ms;
            prof_max_update = prof_max_update.max(update_ms);
            prof_max_draw = prof_max_draw.max(draw_ms);
            prof_dt += dt as f64;
            prof_window += 1;
            if prof_window == 120 {
                let n = prof_window as f64;
                eprintln!(
                    "perf: update {:.2}ms avg / {:.2}ms max, draw {:.2}ms avg / {:.2}ms max, frame {:.2}ms ({:.1} fps)",
                    prof_update / n,
                    prof_max_update,
                    prof_draw / n,
                    prof_max_draw,
                    prof_dt * 1000.0 / n,
                    n / prof_dt
                );
                prof_update = 0.0;
                prof_draw = 0.0;
                prof_max_update = 0.0;
                prof_max_draw = 0.0;
                prof_dt = 0.0;
                prof_window = 0;
            }
        }

        // F12 saves the frame for pixel comparison against emulator frames;
        // MB_SHOT=<file> saves frame MB_SHOT_FRAME (default 20) there and exits.
        frame_count += 1;
        if frame_count == pause_frame {
            pause = held_pause.take();
        }
        // MB_BURST_TEST=<frame>: test explosions and impacts beside the ship.
        if burst_test == Some(frame_count) {
            if let Some(g) = game.as_mut() {
                g.burst_test();
            }
        }
        // MB_RESTART_AT=<frame>: Pause > Restart at that frame, printing the
        // run before and after, for checking what Restart puts back.
        if restart_at == Some(frame_count) {
            if let Some(g) = game.as_mut() {
                let line = |g: &Play| {
                    format!(
                        "{}.{} score {} lives {} bombs {} rings {} points {} upgrades {:?}",
                        g.world, g.stage, g.score, g.lives, g.bombs, g.rings, g.upgrade_points, g.upgrade_levels()
                    )
                };
                let before = line(g);
                let kept = g.restart_stage(&play_assets);
                eprintln!("restart: kept run {} before {} after {}", kept, before, line(g));
            }
        }
        let auto_shot = shot_path.as_deref().filter(|_| frame_count == shot_frame);
        if auto_shot.is_some() {
            if let Some(g) = game.as_ref() {
                eprintln!("shot: ship at {:?} score {} mult {} bombs {} lives {}", g.ship_pos(), g.score, g.multiplier, g.bombs, g.lives);
            }
            eprintln!(
                "shot: pause {} name entry {}",
                pause.is_some(),
                matches!(screen, Screen::NameEntry(_))
            );
            if let Screen::NameEntry(ref entry) = screen {
                eprintln!("shot: name buffer {:?}", entry.name);
            }
        }
        if is_key_pressed(KeyCode::F12) || auto_shot.is_some() {
            let _ = std::fs::create_dir_all("shots");
            let name = auto_shot
                .map(str::to_owned)
                .unwrap_or_else(|| format!("shots/port_{}.png", (get_time() * 1000.0) as u64));
            get_screen_data().export_png(&name);
            if auto_shot.is_some() {
                std::process::exit(0);
            }
        }
        if prof && prof_frames > 0 && frame_count >= prof_frames {
            if let Some(g) = game.as_ref() {
                eprintln!(
                    "perf: end score {} rings {} ship {:?}",
                    g.score,
                    g.rings,
                    g.ship_pos()
                );
            }
            if prof_window > 0 {
                let n = prof_window as f64;
                eprintln!(
                    "perf: final update {:.2}ms avg / {:.2}ms max, draw {:.2}ms avg / {:.2}ms max, frame {:.2}ms",
                    prof_update / n,
                    prof_max_update,
                    prof_draw / n,
                    prof_max_draw,
                    prof_dt * 1000.0 / n
                );
            }
            std::process::exit(0);
        }
        #[cfg(all(not(target_arch = "wasm32"), not(target_os = "ios")))]
        let target_fps = fps_override.unwrap_or(settings.fps as f64);
        // macOS: the frame timer asks for the next frame, so the event loop
        // waits (and the run loop turns) between frames.
        #[cfg(target_os = "macos")]
        frame_timer::set_rate(target_fps);
        next_frame().await;
        #[cfg(all(not(target_arch = "wasm32"), not(target_os = "macos"), not(target_os = "ios")))]
        {
            if target_fps > 0.0 {
                let period = Duration::from_secs_f64(1.0 / target_fps);
                next_deadline += period;
                let now = Instant::now();
                if next_deadline > now {
                    std::thread::sleep(next_deadline - now);
                } else if now.duration_since(next_deadline) > period {
                    // A long stall (window drag, shader compile): resynchronise
                    // instead of trying to catch up frame by frame.
                    next_deadline = now;
                }
            }
        }
    }
}
