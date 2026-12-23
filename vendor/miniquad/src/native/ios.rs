//! MacOs implementation is basically a mix between
//! sokol_app's objective C code and Makepad's (<https://github.com/makepad/makepad/blob/live/platform/src/platform/apple>)
//! platform implementation
//!
use {
    crate::{
        conf::{self, AppleGfxApi, Conf},
        event::{EventHandler, KeyCode, KeyMods, TouchPhase},
        fs,
        native::{
            apple::{
                apple_util::{self, *},
                frameworks::{self, *},
            },
            NativeDisplayData,
        },
        native_display,
    },
    std::{
        cell::RefCell,
        os::raw::c_void,
        sync::{
            atomic::{AtomicU32, Ordering},
            mpsc, Arc, Mutex,
        },
    },
};

/// Updated at the start of every `glkView:drawInRect:` because `GLKView`
/// can recreate its default framebuffer on rotation or foldable display changes.
pub(crate) static CURRENT_DEFAULT_FB: AtomicU32 = AtomicU32::new(0);

struct MainThreadState {
    quit: bool,
    paused: bool,
    update_requested: bool,
    view: *mut Object,
    keymods: KeyMods,
    cur_msg: Message,
}

struct IosDisplay {
    view: ObjcId,
    view_ctrl: ObjcId,
    _textfield_dlg: ObjcId,
    textfield: ObjcId,
    gfx_api: conf::AppleGfxApi,

    event_handler: Option<Box<dyn EventHandler>>,
    _gles2: bool,
    f: Option<Box<dyn 'static + FnOnce() -> Box<dyn EventHandler>>>,
    state: Arc<Mutex<MainThreadState>>,
    rx: mpsc::Receiver<Message>,
    requests_rx: mpsc::Receiver<crate::native::Request>,
    display_link: ObjcId,
}

impl IosDisplay {
    fn show_keyboard(&mut self, show: bool) {
        unsafe {
            if show {
                msg_send_![self.textfield, becomeFirstResponder];
            } else {
                msg_send_![self.textfield, resignFirstResponder];
            }
        }
    }

    fn init_event_handler(&mut self) {
        let f = self.f.take().unwrap();

        if self.gfx_api == AppleGfxApi::OpenGl {
            crate::native::gl::load_gl_funcs(|proc| {
                let name = std::ffi::CString::new(proc).unwrap();

                unsafe { get_proc_address(name.as_ptr() as _) }
            });
        }

        self.event_handler = Some(f());
    }
}

fn get_window_payload(this: &Object) -> &mut IosDisplay {
    unsafe {
        let ptr: *mut c_void = *this.get_ivar("display_ptr");
        &mut *(ptr as *mut IosDisplay)
    }
}

#[derive(Debug, Clone, Copy)]
enum Message {
    Resize {
        width: i32,
        height: i32,
    },
    Touch {
        phase: TouchPhase,
        touch_id: u64,
        x: f32,
        y: f32,
    },
    Character {
        character: u32,
    },
    KeyDown {
        keycode: KeyCode,
    },
    KeyUp {
        keycode: KeyCode,
    },
    Pause,
    Resume,
    Destroy,
    ShowKeyboard(bool),
}
unsafe impl Send for Message {}

thread_local! {
    static MESSAGES_TX: RefCell<Option<mpsc::Sender<Message>>> = const { RefCell::new(None) };
}

impl MainThreadState {
    fn process_request(&mut self, request: crate::native::Request) {
        use crate::native::Request::*;

        match request {
            ScheduleUpdate => {
                self.update_requested = true;
            }
            SetImePosition { .. } => {
                // IME position control not applicable on iOS
            }
            SetImeEnabled(..) => {
                // IME enable/disable not applicable on iOS
            }
            ShowKeyboard(show) => {
                send_message(Message::ShowKeyboard(show));
            }
            _ => {}
        }
    }
}

fn send_message(message: Message) {
    MESSAGES_TX.with(|tx| {
        if let Some(tx) = tx.borrow_mut().as_mut() {
            let _ = tx.send(message);
        }
    })
}

pub fn define_glk_or_mtk_view(superclass: &Class) -> *const Class {
    let mut decl = ClassDecl::new("QuadView", superclass).unwrap();

    fn on_touch(this: &Object, touches: ObjcId, phase: TouchPhase) {
        unsafe {
            let size: u64 = msg_send![touches, count];
            let enumerator: ObjcId = msg_send![touches, objectEnumerator];

            for _ in 0..size {
                let ios_touch: ObjcId = msg_send![enumerator, nextObject];
                // Use the UITouch pointer as a stable ID instead of loop index
                let touch_id = ios_touch as u64;
                let mut ios_pos: NSPoint = msg_send![ios_touch, locationInView: this];

                let scale: f64 = native_display().lock().unwrap().dpi_scale as f64;
                ios_pos.x *= scale;
                ios_pos.y *= scale;

                send_message(Message::Touch {
                    phase,
                    touch_id,
                    x: ios_pos.x as f32,
                    y: ios_pos.y as f32,
                });
            }
        }
    }
    extern "C" fn touches_began(this: &Object, _: Sel, touches: ObjcId, _: ObjcId) {
        on_touch(this, touches, TouchPhase::Started);
    }

    extern "C" fn touches_moved(this: &Object, _: Sel, touches: ObjcId, _: ObjcId) {
        on_touch(this, touches, TouchPhase::Moved);
    }

    extern "C" fn touches_ended(this: &Object, _: Sel, touches: ObjcId, _: ObjcId) {
        on_touch(this, touches, TouchPhase::Ended);
    }

    extern "C" fn touches_canceled(this: &Object, _: Sel, touches: ObjcId, _: ObjcId) {
        on_touch(this, touches, TouchPhase::Cancelled);
    }

    extern "C" fn process_message(this: &Object, _: Sel, _: ObjcId) {
        let payload = get_window_payload(this);
        if payload.event_handler.is_none() {
            payload.init_event_handler();
        }
        let msg = {
            let state = payload.state.lock().unwrap();
            state.cur_msg
        };
        match msg {
            Message::Pause => {
                let mut state = payload.state.lock().unwrap();
                state.paused = true;
            }
            Message::Resume => {
                let mut state = payload.state.lock().unwrap();
                state.paused = false;
            }
            Message::Destroy => {
                let mut state = payload.state.lock().unwrap();
                state.quit = true;
            }
            Message::ShowKeyboard(show) => {
                payload.show_keyboard(show);
            }
            Message::Touch {
                phase,
                touch_id,
                x,
                y,
            } => {
                if let Some(ref mut event_handler) = payload.event_handler {
                    event_handler.touch_event(phase, touch_id, x, y);
                }
            }
            Message::Character { character } => {
                if let Some(character) = char::from_u32(character) {
                    if let Some(ref mut event_handler) = payload.event_handler {
                        event_handler.char_event(character, Default::default(), false);
                    }
                }
            }
            Message::KeyDown { keycode } => {
                let mut state = payload.state.lock().unwrap();
                match keycode {
                    KeyCode::LeftShift | KeyCode::RightShift => state.keymods.shift = true,
                    KeyCode::LeftControl | KeyCode::RightControl => state.keymods.ctrl = true,
                    KeyCode::LeftAlt | KeyCode::RightAlt => state.keymods.alt = true,
                    KeyCode::LeftSuper | KeyCode::RightSuper => state.keymods.logo = true,
                    _ => {}
                }
                if let Some(ref mut event_handler) = payload.event_handler {
                    event_handler.key_down_event(keycode, state.keymods, false);
                }
            }
            Message::KeyUp { keycode } => {
                let mut state = payload.state.lock().unwrap();
                match keycode {
                    KeyCode::LeftShift | KeyCode::RightShift => state.keymods.shift = false,
                    KeyCode::LeftControl | KeyCode::RightControl => state.keymods.ctrl = false,
                    KeyCode::LeftAlt | KeyCode::RightAlt => state.keymods.alt = false,
                    KeyCode::LeftSuper | KeyCode::RightSuper => state.keymods.logo = false,
                    _ => {}
                }
                if let Some(ref mut event_handler) = payload.event_handler {
                    event_handler.key_up_event(keycode, state.keymods);
                }
            }
            Message::Resize { width, height } => {
                if let Some(ref mut event_handler) = payload.event_handler {
                    event_handler.resize_event(width as _, height as _);
                }
            }
        }
    }

    unsafe {
        decl.add_method(sel!(isOpaque), yes as extern "C" fn(&Object, Sel) -> BOOL);
        decl.add_method(
            sel!(touchesBegan: withEvent:),
            touches_began as extern "C" fn(&Object, Sel, ObjcId, ObjcId),
        );
        decl.add_method(
            sel!(touchesMoved: withEvent:),
            touches_moved as extern "C" fn(&Object, Sel, ObjcId, ObjcId),
        );
        decl.add_method(
            sel!(touchesEnded: withEvent:),
            touches_ended as extern "C" fn(&Object, Sel, ObjcId, ObjcId),
        );
        decl.add_method(
            sel!(touchesCanceled: withEvent:),
            touches_canceled as extern "C" fn(&Object, Sel, ObjcId, ObjcId),
        );
        decl.add_method(
            sel!(processMessage:),
            process_message as extern "C" fn(&Object, Sel, ObjcId),
        );
    }

    decl.add_ivar::<*mut c_void>("display_ptr");
    decl.register()
}

unsafe fn get_proc_address(name: *const u8) -> Option<unsafe extern "C" fn()> {
    mod libc {
        use std::ffi::{c_char, c_int, c_void};

        pub const RTLD_LAZY: c_int = 1;
        extern "C" {
            pub fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
            pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        }
    }
    static mut OPENGL: *mut std::ffi::c_void = std::ptr::null_mut();

    if OPENGL.is_null() {
        OPENGL = libc::dlopen(
            b"/System/Library/Frameworks/OpenGLES.framework/OpenGLES\0".as_ptr() as _,
            libc::RTLD_LAZY,
        );
    }

    assert!(!OPENGL.is_null());

    let symbol = libc::dlsym(OPENGL, name as _);
    if symbol.is_null() {
        return None;
    }
    Some(unsafe { std::mem::transmute_copy(&symbol) })
}

pub fn define_glk_or_mtk_view_dlg(superclass: &Class) -> *const Class {
    let mut decl = ClassDecl::new("QuadViewDlg", superclass).unwrap();

    extern "C" fn on_display_link(this: &Object, _: Sel, _: ObjcId) {
        let payload = get_window_payload(this);
        while let Ok(request) = payload.requests_rx.try_recv() {
            let mut s = payload.state.lock().unwrap();
            s.process_request(request);
        }
        let paused = payload.state.lock().unwrap().paused;
        while let Ok(msg) = payload.rx.try_recv() {
            match msg {
                Message::Pause => {
                    payload.state.lock().unwrap().paused = true;
                }
                Message::Resume => {
                    payload.state.lock().unwrap().paused = false;
                }
                Message::Destroy => {
                    payload.state.lock().unwrap().quit = true;
                }
                Message::ShowKeyboard(show) => {
                    payload.show_keyboard(show);
                }
                Message::Touch {
                    phase,
                    touch_id,
                    x,
                    y,
                } => {
                    if let Some(ref mut event_handler) = payload.event_handler {
                        event_handler.touch_event(phase, touch_id, x, y);
                    }
                }
                Message::Character { character } => {
                    if let Some(character) = char::from_u32(character) {
                        if let Some(ref mut event_handler) = payload.event_handler {
                            event_handler.char_event(character, Default::default(), false);
                        }
                    }
                }
                Message::KeyDown { keycode } => {
                    let keymods = {
                        let mut state = payload.state.lock().unwrap();
                        match keycode {
                            KeyCode::LeftShift | KeyCode::RightShift => state.keymods.shift = true,
                            KeyCode::LeftControl | KeyCode::RightControl => {
                                state.keymods.ctrl = true
                            }
                            KeyCode::LeftAlt | KeyCode::RightAlt => state.keymods.alt = true,
                            KeyCode::LeftSuper | KeyCode::RightSuper => state.keymods.logo = true,
                            _ => {}
                        }
                        state.keymods
                    };
                    if let Some(ref mut event_handler) = payload.event_handler {
                        event_handler.key_down_event(keycode, keymods, false);
                    }
                }
                Message::KeyUp { keycode } => {
                    let keymods = {
                        let mut state = payload.state.lock().unwrap();
                        match keycode {
                            KeyCode::LeftShift | KeyCode::RightShift => {
                                state.keymods.shift = false
                            }
                            KeyCode::LeftControl | KeyCode::RightControl => {
                                state.keymods.ctrl = false
                            }
                            KeyCode::LeftAlt | KeyCode::RightAlt => state.keymods.alt = false,
                            KeyCode::LeftSuper | KeyCode::RightSuper => state.keymods.logo = false,
                            _ => {}
                        }
                        state.keymods
                    };
                    if let Some(ref mut event_handler) = payload.event_handler {
                        event_handler.key_up_event(keycode, keymods);
                    }
                }
                Message::Resize { width, height } => {
                    if let Some(ref mut event_handler) = payload.event_handler {
                        event_handler.resize_event(width as _, height as _);
                    }
                }
            }
        }
        if !paused {
            unsafe {
                // Keep GLKView contentScaleFactor synced to the active window's
                // screen (important on foldable dual-display devices).
                let win: ObjcId = msg_send![payload.view, window];
                if !win.is_null() {
                    let screen: ObjcId = msg_send![win, screen];
                    if !screen.is_null() && native_display().lock().unwrap().high_dpi {
                        let s: f64 = msg_send![screen, scale];
                        let cur: f64 = msg_send![payload.view, contentScaleFactor];
                        if s > 0.0 && (s - cur).abs() > 0.01 {
                            msg_send_![payload.view, setContentScaleFactor: s];
                        }
                    }
                }
                match payload.gfx_api {
                    AppleGfxApi::OpenGl => {
                        msg_send_![payload.view, display];
                    }
                    AppleGfxApi::Metal => {
                        msg_send_![payload.view, draw];
                    }
                }
            }
        }
    }

    extern "C" fn draw_in_rect(this: &Object, _: Sel, _: ObjcId, _: NSRect) {
        let payload = get_window_payload(this);

        // Capture GLKView's live framebuffer binding every frame (GLKView can
        // recreate its FBO on rotation or foldable display transitions).
        if payload.gfx_api == AppleGfxApi::OpenGl && payload.event_handler.is_some() {
            let mut fb: crate::native::gl::GLint = 0;
            unsafe {
                crate::native::gl::glGetIntegerv(
                    crate::native::gl::GL_FRAMEBUFFER_BINDING,
                    &mut fb,
                );
            }
            if fb >= 0 {
                CURRENT_DEFAULT_FB.store(fb as u32, Ordering::Relaxed);
            }
        }

        let view_rect: NSRect = unsafe { msg_send![payload.view, bounds] };
        let (screen_width, screen_height, dpi_scale) = unsafe {
            let mut dw: isize = 0;
            let mut dh: isize = 0;
            if payload.gfx_api == AppleGfxApi::OpenGl {
                dw = msg_send![payload.view, drawableWidth];
                dh = msg_send![payload.view, drawableHeight];
            }
            if dw > 0 && dh > 0 {
                let scale = if view_rect.size.width > 1.0 {
                    (dw as f32 / view_rect.size.width as f32).max(0.5)
                } else {
                    let csf: f64 = msg_send![payload.view, contentScaleFactor];
                    (csf as f32).max(1.0)
                };
                (dw as i32, dh as i32, scale)
            } else {
                let win: ObjcId = msg_send![payload.view, window];
                let screen: ObjcId = if !win.is_null() {
                    let s: ObjcId = msg_send![win, screen];
                    if !s.is_null() {
                        s
                    } else {
                        msg_send![class!(UIScreen), mainScreen]
                    }
                } else {
                    msg_send![class!(UIScreen), mainScreen]
                };
                let rect = if view_rect.size.width > 1.0 && view_rect.size.height > 1.0 {
                    view_rect
                } else {
                    msg_send![screen, bounds]
                };
                let scale: f64 = if native_display().lock().unwrap().high_dpi {
                    msg_send![screen, scale]
                } else {
                    msg_send![payload.view, contentScaleFactor]
                };
                (
                    (rect.size.width * scale).round() as i32,
                    (rect.size.height * scale).round() as i32,
                    (scale as f32).max(0.5),
                )
            }
        };

        let resized = {
            let mut d = native_display().lock().unwrap();
            let changed = d.screen_width != screen_width
                || d.screen_height != screen_height
                || (d.dpi_scale - dpi_scale).abs() > 0.01;
            if changed {
                d.screen_width = screen_width;
                d.screen_height = screen_height;
                d.dpi_scale = dpi_scale;
            }
            changed
        };

        if payload.event_handler.is_none() {
            payload.init_event_handler();
            if payload.gfx_api == AppleGfxApi::OpenGl {
                let mut fb: crate::native::gl::GLint = 0;
                unsafe {
                    crate::native::gl::glGetIntegerv(
                        crate::native::gl::GL_FRAMEBUFFER_BINDING,
                        &mut fb,
                    );
                }
                if fb >= 0 {
                    CURRENT_DEFAULT_FB.store(fb as u32, Ordering::Relaxed);
                }
            }
        }

        if let Some(ref mut event_handler) = payload.event_handler {
            if resized {
                log(&format!(
                    "[MB_IOS] resize view=({:.1}x{:.1}) drawable=({}x{}) dpi={:.3} fb={}",
                    view_rect.size.width,
                    view_rect.size.height,
                    screen_width,
                    screen_height,
                    dpi_scale,
                    CURRENT_DEFAULT_FB.load(Ordering::Relaxed)
                ));
                event_handler.resize_event(screen_width as f32, screen_height as f32);
            }
            event_handler.update();
            event_handler.draw();
            let mut s = payload.state.lock().unwrap();
            s.update_requested = false;
        }
    }
    // wrapper to make sel! macros happy
    extern "C" fn draw_in_rect2(this: &Object, s: Sel, o: ObjcId) {
        draw_in_rect(this, s, o, NSRect::new(0.0, 0.0, 0.0, 0.0));
    }

    unsafe {
        decl.add_method(
            sel!(onDisplayLink:),
            on_display_link as extern "C" fn(&Object, Sel, ObjcId),
        );
        decl.add_method(
            sel!(glkView: drawInRect:),
            draw_in_rect as extern "C" fn(&Object, Sel, ObjcId, NSRect),
        );

        decl.add_method(
            sel!(drawInMTKView:),
            draw_in_rect2 as extern "C" fn(&Object, Sel, ObjcId),
        );
    }

    decl.add_ivar::<*mut c_void>("display_ptr");
    decl.register()
}

// metal or opengl view and the objects required to collect all the window events
struct View {
    view: ObjcId,
    view_dlg: ObjcId,
    view_ctrl: ObjcId,
    // this view failed to create gles3 context, but succeeded with gles2
    _gles2: bool,
}

fn define_view_controller() -> *const Class {
    let superclass = class!(UIViewController);
    let mut decl = ClassDecl::new("QuadViewController", superclass).unwrap();
    extern "C" fn prefers_status_bar_hidden(_: &Object, _: Sel) -> BOOL {
        YES
    }
    extern "C" fn prefers_home_indicator_auto_hidden(_: &Object, _: Sel) -> BOOL {
        YES
    }
    extern "C" fn preferred_screen_edges(_: &Object, _: Sel) -> usize {
        // UIRectEdgeAll = 15 so edge swipes near sticks do not hijack gameplay.
        15
    }
    extern "C" fn supported_orientations(_: &Object, _: Sel) -> usize {
        // UIInterfaceOrientationMaskLandscape = Left (16) | Right (8) = 24.
        24
    }
    extern "C" fn should_autorotate(_: &Object, _: Sel) -> BOOL {
        YES
    }
    unsafe {
        decl.add_method(
            sel!(prefersStatusBarHidden),
            prefers_status_bar_hidden as extern "C" fn(&Object, Sel) -> BOOL,
        );
        decl.add_method(
            sel!(prefersHomeIndicatorAutoHidden),
            prefers_home_indicator_auto_hidden as extern "C" fn(&Object, Sel) -> BOOL,
        );
        decl.add_method(
            sel!(preferredScreenEdgesDeferringSystemGestures),
            preferred_screen_edges as extern "C" fn(&Object, Sel) -> usize,
        );
        decl.add_method(
            sel!(supportedInterfaceOrientations),
            supported_orientations as extern "C" fn(&Object, Sel) -> usize,
        );
        decl.add_method(
            sel!(shouldAutorotate),
            should_autorotate as extern "C" fn(&Object, Sel) -> BOOL,
        );
    }
    decl.register()
}

unsafe fn create_opengl_view(screen_rect: NSRect, _sample_count: i32, high_dpi: bool) -> View {
    let glk_view_obj: ObjcId = msg_send![define_glk_or_mtk_view(class!(GLKView)), alloc];
    let glk_view_obj: ObjcId = msg_send![glk_view_obj, initWithFrame: screen_rect];

    let glk_view_dlg_obj: ObjcId = msg_send![define_glk_or_mtk_view_dlg(class!(NSObject)), alloc];
    let glk_view_dlg_obj: ObjcId = msg_send![glk_view_dlg_obj, init];

    let eagl_context_obj: ObjcId = msg_send![class!(EAGLContext), alloc];
    let mut eagl_context_obj: ObjcId = msg_send![eagl_context_obj, initWithAPI: 3];
    let mut gles2 = false;
    if eagl_context_obj.is_null() {
        eagl_context_obj = msg_send![eagl_context_obj, initWithAPI: 2];
        gles2 = true;
    }

    msg_send_![
        glk_view_obj,
        setDrawableColorFormat: frameworks::GLKViewDrawableColorFormatRGBA8888
    ];
    msg_send_![
        glk_view_obj,
        setDrawableDepthFormat: frameworks::GLKViewDrawableDepthFormat::FormatNone as i32
    ];
    msg_send_![
        glk_view_obj,
        setDrawableStencilFormat: frameworks::GLKViewDrawableStencilFormat::FormatNone as i32
    ];
    msg_send_![glk_view_obj, setContext: eagl_context_obj];

    msg_send_![glk_view_obj, setDelegate: glk_view_dlg_obj];
    msg_send_![glk_view_obj, setEnableSetNeedsDisplay: NO];
    msg_send_![glk_view_obj, setAutoresizingMask: 18usize];
    msg_send_![glk_view_obj, setUserInteractionEnabled: YES];
    msg_send_![glk_view_obj, setMultipleTouchEnabled: YES];
    if high_dpi {
        let main_screen: ObjcId = msg_send![class!(UIScreen), mainScreen];
        let scale: f64 = msg_send![main_screen, scale];

        msg_send_![glk_view_obj, setContentScaleFactor: scale];
    } else {
        msg_send_![glk_view_obj, setContentScaleFactor: 1.0];
    }

    let view_ctrl_obj: ObjcId = msg_send![define_view_controller(), alloc];
    let view_ctrl_obj: ObjcId = msg_send![view_ctrl_obj, init];

    msg_send_![view_ctrl_obj, setView: glk_view_obj];

    View {
        view: glk_view_obj,
        view_dlg: glk_view_dlg_obj,
        view_ctrl: view_ctrl_obj,
        _gles2: gles2,
    }
}

unsafe fn create_metal_view(screen_rect: NSRect, _sample_count: i32, _high_dpi: bool) -> View {
    let mtk_view_obj: ObjcId = msg_send![define_glk_or_mtk_view(class!(MTKView)), alloc];
    let mtk_view_obj: ObjcId = msg_send![mtk_view_obj, initWithFrame: screen_rect];

    let mtk_view_dlg_obj: ObjcId = msg_send![define_glk_or_mtk_view_dlg(class!(NSObject)), alloc];
    let mtk_view_dlg_obj: ObjcId = msg_send![mtk_view_dlg_obj, init];

    let view_ctrl_obj: ObjcId = msg_send![define_view_controller(), alloc];
    let view_ctrl_obj: ObjcId = msg_send![view_ctrl_obj, init];

    msg_send_![view_ctrl_obj, setView: mtk_view_obj];

    msg_send_![mtk_view_obj, setEnableSetNeedsDisplay: YES];
    msg_send_![mtk_view_obj, setPaused: YES];
    msg_send_![mtk_view_obj, setPreferredFramesPerSecond:60];
    msg_send_![mtk_view_obj, setDelegate: mtk_view_dlg_obj];
    let device = MTLCreateSystemDefaultDevice();
    msg_send_![mtk_view_obj, setDevice: device];
    msg_send_![mtk_view_obj, setUserInteractionEnabled: YES];
    msg_send_![mtk_view_obj, setMultipleTouchEnabled: YES];
    msg_send_![mtk_view_obj, setAutoresizingMask: 18usize];

    View {
        view: mtk_view_obj,
        view_dlg: mtk_view_dlg_obj,
        view_ctrl: view_ctrl_obj,

        _gles2: false,
    }
}

struct IosClipboard;
impl crate::native::Clipboard for IosClipboard {
    fn get(&mut self) -> Option<String> {
        None
    }
    fn set(&mut self, _data: &str) {}
}

unsafe fn setup_window(window_obj: ObjcId, screen_rect: NSRect) {
    let Some((f, conf)) = RUN_ARGS.take() else {
        return;
    };

    let main_screen: ObjcId = msg_send![class!(UIScreen), mainScreen];
    let (init_w, init_h, init_dpi) = if conf.high_dpi {
        let scale: f64 = msg_send![main_screen, scale];
        (
            (screen_rect.size.width * scale).round() as i32,
            (screen_rect.size.height * scale).round() as i32,
            scale as f32,
        )
    } else {
        (
            screen_rect.size.width.round() as i32,
            screen_rect.size.height.round() as i32,
            1.0f32,
        )
    };

    let view = match conf.platform.apple_gfx_api {
        AppleGfxApi::OpenGl => {
            create_opengl_view(screen_rect, conf.sample_count, conf.high_dpi)
        }
        AppleGfxApi::Metal => {
            create_metal_view(screen_rect, conf.sample_count, conf.high_dpi)
        }
    };

    let (textfield_dlg, textfield) = {
        let textfield_dlg = msg_send_![msg_send_![define_textfield_dlg(), alloc], init];
        let textfield = msg_send_![
            msg_send_![class!(UITextField), alloc],
            initWithFrame:NSRect::new(10.0, 10.0, 100.0, 50.0)];
        msg_send_![textfield, setAutocapitalizationType:0]; // UITextAutocapitalizationTypeNone
        msg_send_![textfield, setAutocorrectionType:1]; // UITextAutocorrectionTypeNo
        msg_send_![textfield, setSpellCheckingType:1]; // UITextSpellCheckingTypeNo
        msg_send_![textfield, setHidden: YES];
        msg_send_![textfield, setDelegate: textfield_dlg];
        // to make backspace work - with empty text there is no event on text removal
        msg_send_![textfield, setText: apple_util::str_to_nsstring("x")];
        msg_send_![view.view, addSubview: textfield];

        let notification_center = msg_send_![class!(NSNotificationCenter), defaultCenter];
        msg_send_![notification_center, addObserver:textfield_dlg
                   selector:sel!(keyboardWasShown:)
                   name:UIKeyboardDidShowNotification object:nil];
        msg_send_![notification_center, addObserver:textfield_dlg
                   selector:sel!(keyboardWillBeHidden:)
                   name:UIKeyboardWillHideNotification object:nil];
        msg_send_![notification_center, addObserver:textfield_dlg
                   selector:sel!(keyboardDidChangeFrame:)
                   name:UIKeyboardDidChangeFrameNotification object:nil];
        (textfield_dlg, textfield)
    };

    let (tx, rx) = std::sync::mpsc::channel();

    MESSAGES_TX.with(move |messages_tx| *messages_tx.borrow_mut() = Some(tx));

    let clipboard = Box::new(IosClipboard);
    let (tx, requests_rx) = std::sync::mpsc::channel();
    crate::set_display(NativeDisplayData {
        high_dpi: conf.high_dpi,
        dpi_scale: init_dpi,
        gfx_api: conf.platform.apple_gfx_api,
        blocking_event_loop: conf.platform.blocking_event_loop,
        view: view.view,
        ..NativeDisplayData::new(init_w, init_h, tx, clipboard)
    });

    let state_original = Arc::new(Mutex::new(MainThreadState {
        quit: false,
        paused: false,
        update_requested: true,
        view: view.view,
        keymods: KeyMods {
            shift: false,
            ctrl: false,
            alt: false,
            logo: false,
        },
        cur_msg: Message::Resume,
    }));

    let payload = Box::new(IosDisplay {
        view: view.view,
        view_ctrl: view.view_ctrl,
        textfield,
        _textfield_dlg: textfield_dlg,
        gfx_api: conf.platform.apple_gfx_api,

        f: Some(Box::new(f)),
        event_handler: None,
        _gles2: view._gles2,
        state: state_original.clone(),
        rx,
        requests_rx,
        display_link: nil,
    });
    let payload_ptr = Box::into_raw(payload) as *mut std::ffi::c_void;

    (*view.view).set_ivar("display_ptr", payload_ptr);
    (*view.view_dlg).set_ivar("display_ptr", payload_ptr);
    (*textfield_dlg).set_ivar("display_ptr", payload_ptr);

    let black: ObjcId = msg_send![class!(UIColor), blackColor];
    msg_send_![window_obj, setBackgroundColor: black];
    msg_send_![view.view, setBackgroundColor: black];
    msg_send_![window_obj, setRootViewController: view.view_ctrl];
    msg_send_![window_obj, makeKeyAndVisible];

    // Drive rendering with a main-thread CADisplayLink synced to vsync
    // (eliminates shearing/tearing and background-thread GLKView races).
    extern "C" {
        static NSRunLoopCommonModes: ObjcId;
    }
    let display_link: ObjcId = msg_send![
        class!(CADisplayLink),
        displayLinkWithTarget: view.view_dlg
        selector: sel!(onDisplayLink:)
    ];
    let run_loop: ObjcId = msg_send![class!(NSRunLoop), mainRunLoop];
    msg_send_![display_link, addToRunLoop: run_loop forMode: NSRunLoopCommonModes];
    (*(payload_ptr as *mut IosDisplay)).display_link = display_link;

    // Optional Simulator verification hook: MB_TOUCH_SCRIPT="ms:phase:id:xfrac:yfrac;..."
    // injects real Touch messages in physical screen pixels through the exact
    // same pipeline as UIKit touchesBegan/Moved/Ended. Inactive when unset.
    if let Ok(script) = std::env::var("MB_TOUCH_SCRIPT") {
        let tx_script = MESSAGES_TX.with(|t| t.borrow().clone());
        if let Some(tx_script) = tx_script {
            std::thread::spawn(move || {
                let mut elapsed_ms: u64 = 0;
                for item in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                    let parts: Vec<&str> = item.split(':').collect();
                    if parts.len() != 5 {
                        continue;
                    }
                    let Ok(at_ms) = parts[0].parse::<u64>() else { continue };
                    let phase = match parts[1] {
                        "S" => TouchPhase::Started,
                        "M" => TouchPhase::Moved,
                        "E" => TouchPhase::Ended,
                        _ => continue,
                    };
                    let Ok(touch_id) = parts[2].parse::<u64>() else { continue };
                    let Ok(xf) = parts[3].parse::<f32>() else { continue };
                    let Ok(yf) = parts[4].parse::<f32>() else { continue };
                    if at_ms > elapsed_ms {
                        std::thread::sleep(std::time::Duration::from_millis(at_ms - elapsed_ms));
                        elapsed_ms = at_ms;
                    }
                    let (sw, sh) = {
                        let d = native_display().lock().unwrap();
                        (d.screen_width as f32, d.screen_height as f32)
                    };
                    let _ = tx_script.send(Message::Touch {
                        phase,
                        touch_id,
                        x: xf * sw,
                        y: yf * sh,
                    });
                }
            });
        }
    }
}

pub fn define_scene_delegate() -> *const Class {
    let superclass = class!(UIResponder);
    let mut decl = ClassDecl::new("QuadSceneDelegate", superclass).unwrap();

    extern "C" fn get_window(this: &Object, _: Sel) -> ObjcId {
        unsafe { *this.get_ivar("window") }
    }

    extern "C" fn set_window(this: &mut Object, _: Sel, win: ObjcId) {
        unsafe {
            this.set_ivar("window", win);
        }
    }

    extern "C" fn will_connect(
        this: &mut Object,
        _: Sel,
        scene: ObjcId,
        _: ObjcId,
        _: ObjcId,
    ) {
        unsafe {
            let window_obj: ObjcId = msg_send![class!(UIWindow), alloc];
            let window_obj: ObjcId = msg_send![window_obj, initWithWindowScene: scene];
            let screen_rect: NSRect = msg_send![window_obj, bounds];
            this.set_ivar("window", window_obj);
            setup_window(window_obj, screen_rect);
        }
    }

    extern "C" fn scene_did_become_active(_: &Object, _: Sel, _: ObjcId) {
        send_message(Message::Resume);
    }

    extern "C" fn scene_will_resign_active(_: &Object, _: Sel, _: ObjcId) {
        send_message(Message::Pause);
    }

    unsafe {
        decl.add_ivar::<ObjcId>("window");
        decl.add_method(
            sel!(window),
            get_window as extern "C" fn(&Object, Sel) -> ObjcId,
        );
        decl.add_method(
            sel!(setWindow:),
            set_window as extern "C" fn(&mut Object, Sel, ObjcId),
        );
        decl.add_method(
            sel!(scene: willConnectToSession: options:),
            will_connect as extern "C" fn(&mut Object, Sel, ObjcId, ObjcId, ObjcId),
        );
        decl.add_method(
            sel!(sceneDidBecomeActive:),
            scene_did_become_active as extern "C" fn(&Object, Sel, ObjcId),
        );
        decl.add_method(
            sel!(sceneWillResignActive:),
            scene_will_resign_active as extern "C" fn(&Object, Sel, ObjcId),
        );
    }
    let cls = decl.register();
    unsafe {
        extern "C" {
            fn objc_getProtocol(name: *const std::ffi::c_char) -> *const c_void;
            fn class_addProtocol(cls: *const Class, protocol: *const c_void) -> BOOL;
        }
        for pname in [b"UIWindowSceneDelegate\0".as_ptr(), b"UISceneDelegate\0".as_ptr()] {
            let proto = objc_getProtocol(pname as *const std::ffi::c_char);
            if !proto.is_null() {
                class_addProtocol(cls, proto);
            }
        }
    }
    cls
}

pub fn define_app_delegate() -> *const Class {
    let superclass = class!(NSObject);
    let mut decl = ClassDecl::new("NSAppDelegate", superclass).unwrap();

    extern "C" fn did_finish_launching_with_options(
        _: &Object,
        _: Sel,
        _: ObjcId,
        _: ObjcId,
    ) -> BOOL {
        YES
    }

    extern "C" fn application_did_become_active(_: &Object, _: Sel, _: ObjcId) {
        send_message(Message::Resume);
    }

    extern "C" fn application_will_resign_active(_: &Object, _: Sel, _: ObjcId) {
        send_message(Message::Pause);
    }

    unsafe {
        decl.add_method(
            sel!(application: didFinishLaunchingWithOptions:),
            did_finish_launching_with_options
                as extern "C" fn(&Object, Sel, ObjcId, ObjcId) -> BOOL,
        );
        decl.add_method(
            sel!(applicationDidBecomeActive:),
            application_did_become_active as extern "C" fn(&Object, Sel, ObjcId),
        );
        decl.add_method(
            sel!(applicationWillResignActive:),
            application_will_resign_active as extern "C" fn(&Object, Sel, ObjcId),
        );
    }
    decl.register()
}

fn define_textfield_dlg() -> *const Class {
    let superclass = class!(NSObject);
    let mut decl = ClassDecl::new("NSTexfieldDlg", superclass).unwrap();

    // those 3 callbacks are for resizing the canvas when keyboard is opened
    // which is not currenlty supported by miniquad
    extern "C" fn keyboard_was_shown(_: &Object, _: Sel, _notif: ObjcId) {}
    extern "C" fn keyboard_will_be_hidden(_: &Object, _: Sel, _notif: ObjcId) {}
    extern "C" fn keyboard_did_change_frame(_: &Object, _: Sel, _notif: ObjcId) {}

    extern "C" fn should_change_characters_in_range(
        _: &Object,
        _: Sel,
        _textfield: ObjcId,
        _range: NSRange,
        string: ObjcId,
    ) -> BOOL {
        unsafe {
            let len: u64 = msg_send![string, length];
            if len > 0 {
                for i in 0..len {
                    let c: u16 = msg_send![string, characterAtIndex: i];

                    match c {
                        c if c >= 32 && !(0xD800..=0xDFFF).contains(&c) => {
                            send_message(Message::Character {
                                character: c as u32,
                            })
                        }
                        10 => {
                            send_message(Message::KeyDown {
                                keycode: crate::event::KeyCode::Enter,
                            });
                            send_message(Message::KeyUp {
                                keycode: crate::event::KeyCode::Enter,
                            });
                        }
                        32 => {
                            send_message(Message::Character {
                                character: ' ' as u32,
                            });
                            send_message(Message::KeyDown {
                                keycode: crate::event::KeyCode::Space,
                            });
                            send_message(Message::KeyUp {
                                keycode: crate::event::KeyCode::Space,
                            });
                        }
                        _ => {}
                    }
                }
            } else {
                send_message(Message::KeyDown {
                    keycode: crate::event::KeyCode::Backspace,
                });
                send_message(Message::KeyUp {
                    keycode: crate::event::KeyCode::Backspace,
                });
            }
        }
        NO
    }

    unsafe {
        decl.add_method(
            sel!(keyboardWasShown:),
            keyboard_was_shown as extern "C" fn(&Object, Sel, ObjcId),
        );
        decl.add_method(
            sel!(keyboardWillBeHidden:),
            keyboard_will_be_hidden as extern "C" fn(&Object, Sel, ObjcId),
        );
        decl.add_method(
            sel!(keyboardDidChangeFrame:),
            keyboard_did_change_frame as extern "C" fn(&Object, Sel, ObjcId),
        );
        decl.add_method(
            sel!(textField: shouldChangeCharactersInRange: replacementString:),
            should_change_characters_in_range
                as extern "C" fn(&Object, Sel, ObjcId, NSRange, ObjcId) -> BOOL,
        );
    }
    decl.add_ivar::<*mut c_void>("display_ptr");
    decl.register()
}

pub fn log(message: &str) {
    let nsstring = apple_util::str_to_nsstring(message);
    let _: () = unsafe { frameworks::NSLog(nsstring) };
}

pub fn load_file<F: Fn(crate::fs::Response) + 'static>(path: &str, on_loaded: F) {
    // Support nested bundle paths (e.g. assets/4x/ngage.dat) directly via the
    // filesystem after paths::init() sets cwd to the app bundle directory.
    if let Ok(bytes) = std::fs::read(path) {
        on_loaded(Ok(bytes));
        return;
    }
    let path = std::path::Path::new(&path);
    let path_without_extension = path.with_extension("");
    let path_without_extension = path_without_extension.to_str().unwrap();
    let extension = path.extension().unwrap_or_default().to_str().unwrap();

    unsafe {
        let nsstring = apple_util::str_to_nsstring(&format!(
            "loading: {} {}",
            path_without_extension, extension
        ));
        let _: () = frameworks::NSLog(nsstring);

        let main_bundle: ObjcId = msg_send![class!(NSBundle), mainBundle];
        let resource = apple_util::str_to_nsstring(path_without_extension);
        let type_ = apple_util::str_to_nsstring(extension);
        let file_path: ObjcId = msg_send![main_bundle, pathForResource:resource ofType:type_];
        if file_path.is_null() {
            on_loaded(Err(fs::Error::IOSAssetNoSuchFile));
            return;
        }
        let file_data: ObjcId = msg_send![class!(NSData), dataWithContentsOfFile: file_path];
        if file_data.is_null() {
            on_loaded(Err(fs::Error::IOSAssetNoData));
            return;
        }
        let bytes: *mut u8 = msg_send![file_data, bytes];
        if bytes.is_null() {
            on_loaded(Err(fs::Error::IOSAssetNoData));
            return;
        }
        let length: usize = msg_send![file_data, length];
        let slice = std::slice::from_raw_parts(bytes, length);
        on_loaded(Ok(slice.to_vec()))
    }
}

// this is the way to pass argument to UiApplicationMain
// this static will be used exactly once, to .take() the "run" arguments
#[allow(clippy::type_complexity)]
static mut RUN_ARGS: Option<(Box<dyn FnOnce() -> Box<dyn EventHandler>>, Conf)> = None;

pub unsafe fn run<F>(conf: Conf, f: F)
where
    F: 'static + FnOnce() -> Box<dyn EventHandler>,
{
    RUN_ARGS = Some((Box::new(f), conf));

    std::panic::set_hook(Box::new(|info| {
        let nsstring = apple_util::str_to_nsstring(&format!("{:?}", info));
        let _: () = frameworks::NSLog(nsstring);
    }));

    let argc = 1;
    let mut argv = b"Miniquad\0" as *const u8 as *mut i8;

    let _ = define_scene_delegate();
    let class: ObjcId = msg_send!(define_app_delegate(), class);
    let class_string = frameworks::NSStringFromClass(class as _);

    UIApplicationMain(argc, &mut argv, nil, class_string);
}
