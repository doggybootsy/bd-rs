//! bd_ui's standalone backend on `gpui-pre` (docs/ui-framework.md §8).
//!
//! A [`Host`] view fills a GPUI window: it owns one [`bd_ui::Ui`], feeds it
//! the window size and input, and draws its paint list with GPUI's own
//! primitives (quads, shadows, shaped text, SVG). Everything else (styles,
//! layout, events, focus, editing) is the portable runtime, so the same
//! components behave the same here and inside Discord.
//!
//! Not yet: raster `<img>` (drawn as nothing), rounded clip corners (GPUI
//! content masks are rectangles), IME composition (typed characters only).

pub use gpui;
pub use gpui_platform;

use bd_ui::render::Font as UiFont;
use bd_ui::{El, Modifiers, PaintOp, Rect, TextMeasure, Ui};
use gpui::{
    App, AppContext, BorderStyle, Bounds, BoxShadow, Context, Corners, Edges, FocusHandle, Focusable, Font, FontStyle, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Render, ScrollDelta, ScrollEvent, SharedString, Styled, TextAlign, TextRun, TransformationMatrix, Window, WindowBounds, WindowOptions, canvas, div, point, px, quad, size,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// What a standalone window needs.
pub struct Options {
    pub title: String,
    pub width: f32,
    pub height: f32,
    /// PNG for the Dock / taskbar icon (macOS: applied at launch; leave it
    /// `None` inside an app bundle, whose own icon is better). Draw it on the
    /// macOS icon grid: the body at ~80% with a transparent margin.
    pub icon_png: Option<&'static [u8]>,
    /// The same for dark mode (used when the system appearance is dark)
    pub icon_png_dark: Option<&'static [u8]>,
    /// No native title bar: the app draws its own (macOS keeps the traffic
    /// lights). Mark the bar `window-control="drag"` and window buttons
    /// `window-control="close|min|max"`; the CSS variables
    /// `--titlebar-inset-left` / `--titlebar-height` say where the traffic
    /// lights are (0 / 32px elsewhere).
    pub custom_titlebar: bool,
    /// (name, css): the app's own stylesheets (lowest origin, so themes and
    /// Custom CSS override them, as for Phoenix's own styles)
    pub stylesheets: Vec<(String, String)>,
}

impl Default for Options {
    fn default() -> Self {
        Options { title: "bd_ui".into(), width: 900.0, height: 600.0, icon_png: None, icon_png_dark: None, custom_titlebar: false, stylesheets: vec![] }
    }
}

/// Open one window showing `root()` and run the app until it quits.
pub fn run(opts: Options, root: impl FnOnce() -> El + 'static) {
    let icon = opts.icon_png;
    let icon_dark = opts.icon_png_dark;
    gpui_platform::application().run(move |cx: &mut App| {
        let icon = if is_dark_appearance() { icon_dark.or(icon) } else { icon };
        if let Some(png) = icon {
            set_app_icon(png);
        }
        
        app_lifecycle(cx, &opts.title);

        let bounds = Bounds::centered(None, size(px(opts.width), px(opts.height)), cx);
        let title = SharedString::from(opts.title.clone());

        let custom = opts.custom_titlebar;
        let wopts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some(title),
                appears_transparent: custom,
                traffic_light_position: custom.then(|| point(px(12.0), px(12.0))),
            }),
            // Linux: the app draws the decorations
            window_decorations: custom.then_some(gpui::WindowDecorations::Client),
            ..Default::default()
        };
    
        let sheets = opts.stylesheets;
    
        cx.open_window(wopts, move |window, cx| {
            let host = cx.new(|cx| {
                let mut h = Host::new(root(), &sheets, window, cx);
                h.custom_titlebar = custom;
                h
            });
            let focus = host.read(cx).focus.clone();
            window.focus(&focus, cx);
            host
        })
        .expect("open window");

        cx.activate(true);
    });
}

gpui::actions!(bd_ui, [Quit, CloseWindow]);

/// Standalone-app behaviour: Cmd+Q quits, Cmd+W closes the window (with an
/// app menu showing both), and closing the last window ends the process
/// instead of macOS's keep-running-in-the-Dock.
fn app_lifecycle(cx: &mut App, title: &str) {
    cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
    cx.on_action(|_: &CloseWindow, cx: &mut App| {
        // the active window, or (app not frontmost) the last one opened
        if let Some(w) = cx.active_window().or_else(|| cx.windows().last().copied()) {
            let _ = w.update(cx, |_, window, _| window.remove_window());
        }
    });
    let (quit, close) = if cfg!(target_os = "macos") { ("cmd-q", "cmd-w") } else { ("ctrl-q", "ctrl-w") };
    cx.bind_keys([gpui::KeyBinding::new(quit, Quit, None), gpui::KeyBinding::new(close, CloseWindow, None)]);
    cx.set_menus([gpui::Menu::new(title.to_owned()).items([
        gpui::MenuItem::action("Close Window", CloseWindow),
        gpui::MenuItem::separator(),
        gpui::MenuItem::action(format!("Quit {title}"), Quit),
    ])]);
    cx.on_window_closed(|cx: &mut App, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
}

/// The GPUI view that hosts one [`Ui`].
pub struct Host {
    ui: Rc<RefCell<Ui>>,
    custom_titlebar: bool,
    /// last title bar metrics given to CSS (inset, height)
    titlebar: Rc<Cell<(f32, f32)>>,
    measures: Rc<MeasureCache>,
    focus: FocusHandle,
    /// window position of the canvas (pointer events are window-relative)
    origin: Rc<Cell<(f32, f32)>>,
    _wake: gpui::Task<()>,
}

impl Host {
    pub fn new(root: El, stylesheets: &[(String, String)], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut ui = Ui::new(root);
        for (name, css) in stylesheets {
            for e in ui.add_stylesheet(bd_css::Origin::Base, name, css) {
                eprintln!("{name}:{}:{}: {}", e.line, e.column, e.message);
            }
        }
        
        // tasks woken from any thread -> a redraw on the UI thread
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        
        bd_ui::task::set_wake_hook(move || {
            let _ = tx.unbounded_send(());
        });

        let wake = cx.spawn_in(window, async move |this, cx| {
            use futures::StreamExt;
            while rx.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });

        Host { ui: Rc::new(RefCell::new(ui)), custom_titlebar: false, titlebar: Rc::new(Cell::new((-1.0, -1.0))), measures: Rc::new(MeasureCache::default()), focus: cx.focus_handle(), origin: Rc::new(Cell::new((0.0, 0.0))), _wake: wake }
    }

    /// The hosted UI (queries, tests, live stylesheet edits).
    pub fn ui(&self) -> std::cell::RefMut<'_, Ui> {
        self.ui.borrow_mut()
    }

    fn local(&self, p: gpui::Point<Pixels>) -> (f32, f32) {
        let (ox, oy) = self.origin.get();
        (f32::from(p.x) - ox, f32::from(p.y) - oy)
    }
}

impl Focusable for Host {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn mods(m: &gpui::Modifiers) -> Modifiers {
    Modifiers { shift: m.shift, ctrl: m.control, alt: m.alt, platform: m.platform }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui.clone();
        let origin = self.origin.clone();
        let measures = self.measures.clone();
        let custom = self.custom_titlebar;
        let titlebar = self.titlebar.clone();
        let prepaint_ui = self.ui.clone();
        div()
            .track_focus(&self.focus)
            .size_full()
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let (x, y) = this.local(e.position);
                this.ui.borrow_mut().pointer_move(x, y);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    let (x, y) = this.local(e.position);
                    // `window-control` regions act on the window itself
                    let control = this.ui.borrow().window_control_at(x, y);
                    match control.as_deref() {
                        Some("drag") if e.click_count >= 2 => {
                            if cfg!(target_os = "macos") { window.titlebar_double_click() } else { window.zoom_window() }
                            return;
                        }
                        Some("drag") => {
                            window.start_window_move();
                            return;
                        }
                        Some("close") => {
                            window.remove_window();
                            return;
                        }
                        Some("min") => {
                            window.minimize_window();
                            return;
                        }
                        Some("max") => {
                            window.zoom_window();
                            return;
                        }
                        _ => {}
                    }
                    this.ui.borrow_mut().pointer_down(x, y);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| {
                    let (x, y) = this.local(e.position);
                    this.ui.borrow_mut().pointer_up(x, y);
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                let (x, y) = this.local(e.position);
                let (dx, dy) = match e.delta {
                    ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
                    ScrollDelta::Lines(l) => (l.x * 20.0, l.y * 20.0),
                };
                // GPUI: positive = content moves down; bd_ui: positive = scroll down
                if trace() {
                    eprintln!("bd_ui_gpui: scroll at ({x}, {y}) delta ({dx}, {dy})");
                }
                this.ui.borrow_mut().wheel(x, y, -dx, -dy);
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let k = &e.keystroke;
                let m = mods(&k.modifiers);
                let mut ui = this.ui.borrow_mut();
                ui.key_down(&key_name(&k.key), m);
                if !m.platform
                    && !m.ctrl
                    && let Some(ch) = &k.key_char
                {
                    ui.text_input(ch);
                }
                cx.notify();
            }))
            .child(
                canvas(
                    move |bounds, window, _| {
                        // platforms that hit-test window controls natively (Windows):
                        // hitboxes now (prepaint), registered as controls in paint
                        let mut controls = vec![];
                        if custom {
                            let o = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                            let (areas, blockers) = prepaint_ui.borrow().window_control_rects();
                            for (r, kind) in areas {
                                let area = match kind.as_str() {
                                    "close" => gpui::WindowControlArea::Close,
                                    "min" => gpui::WindowControlArea::Min,
                                    "max" => gpui::WindowControlArea::Max,
                                    _ => gpui::WindowControlArea::Drag,
                                };
                                controls.push((area, window.insert_hitbox(rect_bounds(o, r), gpui::HitboxBehavior::Normal)));
                            }
                            for r in blockers {
                                window.insert_hitbox(rect_bounds(o, r), gpui::HitboxBehavior::Normal);
                            }
                        }
                        controls
                    },
                    move |bounds, controls, window, cx| {
                        for (area, hb) in controls {
                            window.insert_window_control_hitbox(area, hb);
                        }
                        origin.set((f32::from(bounds.origin.x), f32::from(bounds.origin.y)));
                        if custom {
                            let m = titlebar_metrics(window);
                            if m != titlebar.get() {
                                titlebar.set(m);
                                let css = format!(":root {{ --titlebar-inset-left: {}px; --titlebar-height: {}px; }}", m.0, m.1);
                                ui.borrow_mut().set_stylesheet("bd-titlebar", &css);
                            }
                        }
                        
                        let mut ui = ui.borrow_mut();
                        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                        ui.set_viewport_if_changed(w, h);
                        let ops = ui.frame(&Measure { window, cache: &measures }).to_vec();
                        let more = ui.needs_frame();
                        drop(ui);
                        if trace() {
                            let texts: Vec<String> = ops.iter().filter_map(|op| if let PaintOp::Text { rect, text, .. } = op { Some(format!("{text:?}@{:.0},{:.0}", rect.x, rect.y)) } else { None }).take(8).collect();
                            eprintln!("bd_ui_gpui: frame {w}x{h} at {:?}: {} ops; text {}", (f32::from(bounds.origin.x), f32::from(bounds.origin.y)), ops.len(), texts.join(" "));
                        }
                        let o = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                        let mut i = 0;
                        draw(&ops, &mut i, o, 1.0, window, cx);
                        if more {
                            window.request_animation_frame();
                        }
                    },
                )
                .size_full(),
            )
    }
}

/// `BD_UI_TRACE=1`: log input and frames to stderr.
fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("BD_UI_TRACE").is_some())
}

/// GPUI key names → bd_ui's (`"left"`, `"enter"`, `"a"`, …; already matching
/// for the keys bd_ui handles).
fn key_name(k: &str) -> String {
    match k {
        "space" => " ".into(),
        other => other.to_ascii_lowercase(),
    }
}

// ------------------------------------------------------------------ text

fn gpui_font(f: &UiFont) -> Font {
    let family = f
        .families
        .iter()
        .map(|s| s.trim_matches(|c| c == '"' || c == '\''))
        .find(|s| !s.is_empty())
        .map(|s| match s {
            "system-ui" | "sans-serif" | "-apple-system" | "BlinkMacSystemFont" => ".SystemUIFont",
            "monospace" => "Menlo",
            other => other,
        })
        .unwrap_or(".SystemUIFont")
        .to_string();
    Font {
        family: family.into(),
        features: Default::default(),
        fallbacks: None,
        weight: FontWeight(f.weight),
        style: if f.italic { FontStyle::Italic } else { FontStyle::Normal },
    }
}

fn run_for(text: &str, font: &UiFont, color: Hsla) -> TextRun {
    TextRun { len: text.len(), font: gpui_font(font), color, background_color: None, underline: None, strikethrough: None }
}

/// Text sizes by (text, font, wrap width): the same string in the same font
/// always measures the same, so re-renders don't re-shape it.
type MeasureKey = (String, String, [u32; 4], bool, Option<u32>);

#[derive(Default)]
struct MeasureCache(RefCell<std::collections::HashMap<MeasureKey, (f32, f32)>>);

struct Measure<'a> {
    window: &'a Window,
    cache: &'a MeasureCache,
}

impl TextMeasure for Measure<'_> {
    fn measure(&self, text: &str, font: &UiFont, max_width: Option<f32>) -> (f32, f32) {
        let key: MeasureKey = (
            text.to_owned(),
            font.families.join(","),
            [font.size.to_bits(), font.weight.to_bits(), font.line_height.to_bits(), 0],
            font.italic,
            max_width.map(|w| (w * 4.0).round() as u32),
        );
        if let Some(&v) = self.cache.0.borrow().get(&key) {
            return v;
        }
        let v = self.shape(text, font, max_width);
        let mut c = self.cache.0.borrow_mut();
        if c.len() > 50_000 {
            c.clear();
        }
        c.insert(key, v);
        v
    }
}

impl Measure<'_> {
    fn shape(&self, text: &str, font: &UiFont, max_width: Option<f32>) -> (f32, f32) {
        let line_h = font.line_height.max(1.0);
        let run = run_for(text, font, gpui::black());
        let Ok(lines) = self.window.text_system().shape_text(SharedString::from(text.to_owned()), px(font.size), &[run], max_width.map(px), None) else {
            return (0.0, line_h);
        };
        let (mut w, mut h) = (0f32, 0f32);
        for l in &lines {
            let s = l.size(px(line_h));
            w = w.max(f32::from(s.width));
            h += f32::from(s.height);
        }
        (w.ceil(), h.max(line_h))
    }
}

// ------------------------------------------------------------------ paint

fn hsla(c: bd_css::values::Rgba, opacity: f32) -> Hsla {
    gpui::Rgba { r: c.r, g: c.g, b: c.b, a: c.a * opacity }.into()
}

fn bounds(o: (f32, f32), r: Rect) -> Bounds<Pixels> {
    Bounds { origin: point(px(o.0 + r.x), px(o.1 + r.y)), size: size(px(r.w), px(r.h)) }
}

fn corners(r: [f32; 4]) -> Corners<Pixels> {
    Corners { top_left: px(r[0]), top_right: px(r[1]), bottom_right: px(r[2]), bottom_left: px(r[3]) }
}

/// Draw ops from `*i` until the matching pop (or the end); clips and opacity
/// nest like the paint list does.
fn draw(ops: &[PaintOp], i: &mut usize, o: (f32, f32), opacity: f32, window: &mut Window, cx: &mut App) {
    while *i < ops.len() {
        let op = &ops[*i];
        *i += 1;
        match op {
            PaintOp::PopClip | PaintOp::PopOpacity => return,
            PaintOp::PushClip { rect, .. } => {
                let mask = gpui::ContentMask { bounds: bounds(o, *rect) };
                window.with_content_mask(Some(mask), |window| draw(ops, i, o, opacity, window, cx));
            }
            PaintOp::PushOpacity(a) => draw(ops, i, o, opacity * a, window, cx),
            PaintOp::Shadow { rect, radii, shadow, .. } => {
                let s = BoxShadow {
                    color: hsla(shadow.color, opacity),
                    offset: point(px(shadow.x), px(shadow.y)),
                    blur_radius: px(shadow.blur),
                    spread_radius: px(shadow.spread),
                    inset: shadow.inset,
                };
                if shadow.inset {
                    window.paint_inset_shadows(bounds(o, *rect), corners(*radii), &[s]);
                } else {
                    window.paint_drop_shadows(bounds(o, *rect), corners(*radii), &[s]);
                }
            }
            PaintOp::Quad { rect, background, border_widths, border_colors, radii, .. } => {
                let bg = background.map(|c| hsla(c, opacity)).unwrap_or(gpui::transparent_black());
                let bw = Edges { top: px(border_widths[0]), right: px(border_widths[1]), bottom: px(border_widths[2]), left: px(border_widths[3]) };
                // GPUI quads have one border colour: use the first visible side's
                let bc = (0..4).find(|&s| border_widths[s] > 0.0).map(|s| hsla(border_colors[s], opacity)).unwrap_or(gpui::transparent_black());
                window.paint_quad(quad(bounds(o, *rect), corners(*radii), bg, bw, bc, BorderStyle::Solid));
            }
            PaintOp::Text { rect, text, color, font, align, .. } => {
                let line_h = px(font.line_height.max(1.0));
                let run = run_for(text, font, hsla(*color, opacity));
                // wrap like measure() did: at the box width (+1 px for rounding)
                let wrap = Some(px(rect.w + 1.0));
                let Ok(lines) = window.text_system().shape_text(SharedString::from(text.clone()), px(font.size), &[run], wrap, None) else { continue };
                let mut y = o.1 + rect.y;
                let align = match align {
                    bd_ui::TextAlign::Left => TextAlign::Left,
                    bd_ui::TextAlign::Center => TextAlign::Center,
                    bd_ui::TextAlign::Right => TextAlign::Right,
                };
                // each line placed within the box's width
                let line_box = Some(bounds(o, *rect));
                for l in &lines {
                    let _ = l.paint(point(px(o.0 + rect.x), px(y)), line_h, align, line_box, window, cx);
                    y += f32::from(l.size(line_h).height);
                }
            }
            PaintOp::Svg { rect, src, color, .. } => {
                if let Ok(bytes) = std::fs::read(src) {
                    let _ = window.paint_svg(bounds(o, *rect), SharedString::from(src.clone()), Some(&bytes), TransformationMatrix::unit(), hsla(*color, opacity), cx);
                }
            }
            PaintOp::Image { .. } => {}
        }
    }
}

fn rect_bounds(o: (f32, f32), r: Rect) -> Bounds<Pixels> {
    Bounds { origin: point(px(o.0 + r.x), px(o.1 + r.y)), size: size(px(r.w), px(r.h)) }
}

/// (left inset clear of the traffic lights, title bar height) for a custom
/// title bar.
fn titlebar_metrics(window: &Window) -> (f32, f32) {
    if window.is_fullscreen() {
        return (0.0, 32.0);
    }
    match traffic_lights_bounds(window) {
        Some(b) => {
            let (x, y, w, h) = (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
            ((x + w + 12.0).round(), (2.0 * y + h).round().max(28.0))
        }
        None => (0.0, 32.0),
    }
}

/// The traffic lights' frame in window coordinates (top-left origin).
#[cfg(target_os = "macos")]
fn traffic_lights_bounds(window: &Window) -> Option<Bounds<Pixels>> {
    use objc2_app_kit::{NSView, NSWindowButton};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let RawWindowHandle::AppKit(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    // SAFETY: the window handle's NSView lives as long as the window.
    let view: &NSView = unsafe { &*(h.ns_view.as_ptr() as *const NSView) };
    let ns_window = view.window()?;
    let close = ns_window.standardWindowButton(NSWindowButton::CloseButton)?;
    let zoom = ns_window.standardWindowButton(NSWindowButton::ZoomButton)?;
    // window coordinates (AppKit: bottom-left origin)
    let c = close.convertRect_toView(close.bounds(), None);
    let z = zoom.convertRect_toView(zoom.bounds(), None);
    let height = view.frame().size.height;
    // flip to GPUI's top-left origin
    let x = c.origin.x;
    let top = height - (c.origin.y + c.size.height);
    let w = (z.origin.x + z.size.width) - x;
    Some(Bounds::new(point(px(x as f32), px(top as f32)), size(px(w as f32), px(c.size.height as f32))))
}

#[cfg(not(target_os = "macos"))]
fn traffic_lights_bounds(_window: &Window) -> Option<Bounds<Pixels>> {
    None
}

/// The Dock icon (`NSApplication.applicationIconImage`).
#[cfg(target_os = "macos")]
fn set_app_icon(png: &[u8]) {
    use std::ffi::{CString, c_char, c_void};
    type Id = *mut c_void;
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Id;
        fn objc_msgSend();
    }
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}
    let cls = |n: &str| unsafe { objc_getClass(CString::new(n).unwrap().as_ptr()) };
    let sel = |n: &str| unsafe { sel_registerName(CString::new(n).unwrap().as_ptr()) };
    // SAFETY: objc_msgSend called through the exact signature of each method.
    unsafe {
        let send0: extern "C" fn(Id, Id) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let send1: extern "C" fn(Id, Id, Id) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let send_bytes: extern "C" fn(Id, Id, *const c_void, usize) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let data = send_bytes(cls("NSData"), sel("dataWithBytes:length:"), png.as_ptr().cast(), png.len());
        let image = send1(send0(cls("NSImage"), sel("alloc")), sel("initWithData:"), data);
        if image.is_null() {
            return;
        }
        let app = send0(cls("NSApplication"), sel("sharedApplication"));
        send1(app, sel("setApplicationIconImage:"), image);
    }
}

#[cfg(not(target_os = "macos"))]
fn set_app_icon(_png: &[u8]) {}

/// The system is in dark mode (macOS: `NSApp.effectiveAppearance`).
#[cfg(target_os = "macos")]
fn is_dark_appearance() -> bool {
    use std::ffi::{CStr, CString, c_char, c_void};
    type Id = *mut c_void;
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Id;
        fn objc_msgSend();
    }
    let cls = |n: &str| unsafe { objc_getClass(CString::new(n).unwrap().as_ptr()) };
    let sel = |n: &str| unsafe { sel_registerName(CString::new(n).unwrap().as_ptr()) };
    // SAFETY: objc_msgSend through each method's exact signature; nil-checked.
    unsafe {
        let send0: extern "C" fn(Id, Id) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let utf8: extern "C" fn(Id, Id) -> *const c_char = std::mem::transmute(objc_msgSend as *const ());
        let app = send0(cls("NSApplication"), sel("sharedApplication"));
        let appearance = send0(app, sel("effectiveAppearance"));
        if appearance.is_null() {
            return false;
        }
        let name = send0(appearance, sel("name"));
        if name.is_null() {
            return false;
        }
        let s = utf8(name, sel("UTF8String"));
        !s.is_null() && CStr::from_ptr(s).to_string_lossy().contains("Dark")
    }
}

#[cfg(not(target_os = "macos"))]
fn is_dark_appearance() -> bool {
    false
}
