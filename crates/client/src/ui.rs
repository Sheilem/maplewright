//! Minimal UI layer: real MapleStory UI sprites (extracted by `wzui`), a compact built-in
//! bitmap font for typed text, and button hit/hover state. Platform-free like the rest of the
//! core - the shells feed it mouse/keyboard and blit the framebuffer.

use crate::{blend, put, VH, VW};
use std::collections::HashMap;

use crate::font::{ADVANCE, FONT_H, GLYPH_ROWS};

/// Draw a string; `scale` pixel-doubles the glyphs. Returns the advance in pixels.
///
/// Glyphs come from `font.rs`, baked from the same small aliased sans the original UI uses -
/// proportional, so `text_width` has to sum real advances rather than assume a fixed cell.
pub fn text(fb: &mut [u32], x: i32, y: i32, s: &str, color: u32, scale: i32) -> i32 {
    let (mut cx, sc) = (x, scale.max(1));
    let (r, g, b) = ((color >> 16) as u8, (color >> 8) as u8, color as u8);
    for ch in s.chars() {
        let idx = (ch as u32).wrapping_sub(32) as usize;
        if idx >= GLYPH_ROWS.len() {
            continue;
        }
        for (row, bits) in GLYPH_ROWS[idx].iter().enumerate() {
            if *bits == 0 {
                continue;
            }
            for col in 0..16 {
                if bits & (1 << col) == 0 {
                    continue;
                }
                for dy in 0..sc {
                    for dx in 0..sc {
                        let px = cx + col * sc + dx;
                        let py = y + row as i32 * sc + dy;
                        if px >= 0 && py >= 0 && (px as usize) < VW && (py as usize) < VH {
                            put(fb, py as usize * VW + px as usize, r, g, b);
                        }
                    }
                }
            }
        }
        cx += ADVANCE[idx] as i32 * sc;
    }
    cx - x
}

pub fn text_width(s: &str, scale: i32) -> i32 {
    let sc = scale.max(1);
    s.chars()
        .map(|c| {
            let i = (c as u32).wrapping_sub(32) as usize;
            ADVANCE.get(i).copied().unwrap_or(0) as i32 * sc
        })
        .sum()
}

/// Height of a line of text at `scale`.
pub fn text_height(scale: i32) -> i32 {
    FONT_H * scale.max(1)
}


/// A decoded UI sprite.
pub struct Sprite {
    pub w: i32,
    pub h: i32,
    pub rgba: Vec<u8>,
    /// The sprite's anchor, from `ui.txt`. Most UI art is placed by its top-left, but anything
    /// that grows or drifts as it animates is placed by this instead - the selected-channel
    /// marker moves its origin across all four frames so the circle stays put while it is
    /// drawn on.
    pub ox: i32,
    pub oy: i32,
    /// Frame duration in milliseconds, straight from the WZ. `None` marks a resting frame that
    /// holds rather than advancing, which is how the original ends its scroll and button
    /// animations.
    pub delay: Option<i32>,
    /// Alpha keyframes: the frame fades from `a0` to `a1` across its delay.
    pub a0: Option<i32>,
    pub a1: Option<i32>,
    /// `blend = 1` in the WZ: draw additively, because the sprite is light rather than paint.
    pub blend: bool,
}

/// All UI sprites, keyed by the name in `ui.txt`.
#[derive(Default)]
pub struct UiAssets {
    pub imgs: HashMap<String, Sprite>,
}

impl UiAssets {
    /// `imgs` = decoded PNGs, keyed by file name. Every image provided is registered under its
    /// name without the `.png`.
    ///
    /// The `ui.txt` manifest is deliberately NOT the authority on what exists: `wzui` rewrites
    /// it from the WZ, which silently dropped assets produced by other tools (the login
    /// scenery comes from the map renderer, not from `wzui`) and left the screen with a black
    /// background. Anything decoded and handed in here is available.
    pub fn new(manifest: &str, imgs: &[(String, i32, i32, Vec<u8>)]) -> UiAssets {
        // The manifest is read only for origins; existence comes from the images themselves.
        // `name w h ox oy [delay a0 a1 blend]`, where -1 means the property is absent.
        type Meta = (i32, i32, Option<i32>, Option<i32>, Option<i32>, bool);
        let mut meta: HashMap<&str, Meta> = HashMap::new();
        for line in manifest.lines() {
            let t: Vec<&str> = line.split_whitespace().collect();
            if t.len() < 5 {
                continue;
            }
            let num = |i: usize| -> Option<i32> {
                t.get(i).and_then(|v| v.parse::<i32>().ok()).filter(|v| *v >= 0)
            };
            let (Ok(ox), Ok(oy)) = (t[3].parse(), t[4].parse()) else { continue };
            meta.insert(t[0], (ox, oy, num(5), num(6), num(7), num(8) == Some(1)));
        }
        let mut out = UiAssets::default();
        for (name, w, h, rgba) in imgs {
            let key = name.strip_suffix(".png").unwrap_or(name);
            let (ox, oy, delay, a0, a1, blend) =
                meta.get(key).copied().unwrap_or((0, 0, None, None, None, false));
            out.imgs.insert(
                key.to_string(),
                Sprite { w: *w, h: *h, rgba: rgba.clone(), ox, oy, delay, a0, a1, blend },
            );
        }
        out
    }

    /// Frames of an animation, in order.
    ///
    /// Two naming shapes are in play: effects are numbered from zero (`csring_0`, `csring_1`),
    /// while button states keep the plain name for frame 0 and number the rest
    /// (`btgoworld_normal`, `btgoworld_normal_1`). Both are handled here so callers need not care.
    pub fn frames(&self, base: &str) -> Vec<&Sprite> {
        let mut out = Vec::new();
        if self.get(&format!("{base}_0")).is_some() {
            let mut i = 0;
            while let Some(s) = self.get(&format!("{base}_{i}")) {
                out.push(s);
                i += 1;
            }
            return out;
        }
        if let Some(s) = self.get(base) {
            out.push(s);
            let mut i = 1;
            while let Some(s) = self.get(&format!("{base}_{i}")) {
                out.push(s);
                i += 1;
            }
        }
        out
    }

    /// Per-frame delays for an animation, exactly as the WZ specifies them.
    ///
    /// A frame with no delay is a resting state, so it gets an infinite one: the animation
    /// plays through and then holds, which is what the original does.
    pub fn delays(&self, base: &str) -> Vec<f64> {
        self.frames(base)
            .iter()
            .map(|s| s.delay.map(|d| d as f64).unwrap_or(f64::INFINITY))
            .collect()
    }
    pub fn get(&self, name: &str) -> Option<&Sprite> {
        self.imgs.get(name)
    }
    pub fn size(&self, name: &str) -> (i32, i32) {
        self.get(name).map(|s| (s.w, s.h)).unwrap_or((0, 0))
    }
}

/// Draw MapleStory's own mouse pointer.
///
/// The original hides the system cursor and draws a white glove; `over` swaps to the animated
/// pointing hand used when the pointer is on something clickable. Both come from
/// `Basic.img/Cursor`, and their origin is the hotspot, so they are placed by anchor.
pub fn draw_cursor(fb: &mut [u32], ui: &UiAssets, mx: i32, my: i32, over: bool, t: f64) {
    let name = if over {
        let f = frame_at(&ui.delays("cursor_over"), t);
        format!("cursor_over_{f}")
    } else {
        "cursor".to_string()
    };
    if let Some(s) = ui.get(&name).or_else(|| ui.get("cursor")) {
        sprite_anchored(fb, s, mx, my);
    }
}

/// Blit a sprite so its own anchor lands on (ax, ay). Used by anything whose origin moves
/// across an animation.
pub fn sprite_anchored(fb: &mut [u32], s: &Sprite, ax: i32, ay: i32) {
    sprite(fb, s, ax - s.ox, ay - s.oy);
}

/// Alpha-blit a UI sprite at (x, y).
pub fn sprite(fb: &mut [u32], s: &Sprite, x: i32, y: i32) {
    for row in 0..s.h {
        let py = y + row;
        if py < 0 || py >= VH as i32 {
            continue;
        }
        let base = py as usize * VW;
        for col in 0..s.w {
            let px = x + col;
            if px < 0 || px >= VW as i32 {
                continue;
            }
            let si = ((row * s.w + col) * 4) as usize;
            let a = s.rgba[si + 3] as u32;
            if a == 0 {
                continue;
            }
            let idx = base + px as usize;
            if a >= 255 {
                put(fb, idx, s.rgba[si], s.rgba[si + 1], s.rgba[si + 2]);
            } else {
                blend(fb, idx, s.rgba[si], s.rgba[si + 1], s.rgba[si + 2], a);
            }
        }
    }
}

/// Fill a rectangle (used for input-field backgrounds).
pub fn rect(fb: &mut [u32], x: i32, y: i32, w: i32, h: i32, color: u32, alpha: u32) {
    let (r, g, b) = ((color >> 16) as u8, (color >> 8) as u8, color as u8);
    for py in y..(y + h) {
        if py < 0 || py >= VH as i32 {
            continue;
        }
        let base = py as usize * VW;
        for px in x..(x + w) {
            if px < 0 || px >= VW as i32 {
                continue;
            }
            if alpha >= 255 {
                put(fb, base + px as usize, r, g, b);
            } else {
                blend(fb, base + px as usize, r, g, b, alpha);
            }
        }
    }
}

/// A button drawn from MapleStory's normal/mouseOver/pressed sprite set.
pub struct Button {
    pub base: String,
    pub x: i32,
    pub y: i32,
}

impl Button {
    pub fn new(base: &str, x: i32, y: i32) -> Button {
        Button { base: base.to_string(), x, y }
    }
    pub fn hit(&self, ui: &UiAssets, mx: i32, my: i32) -> bool {
        let (w, h) = ui.size(&format!("{}_normal", self.base));
        mx >= self.x && my >= self.y && mx < self.x + w && my < self.y + h
    }
    pub fn draw(&self, fb: &mut [u32], ui: &UiAssets, mx: i32, my: i32, down: bool) {
        self.draw_at(fb, ui, mx, my, down, 0.0);
    }

    /// Draw the button, animating its state if the WZ gave that state more than one frame.
    ///
    /// Several are animations rather than stills - "Enter Channel" pulses on an
    /// 80/100/100/2000ms cycle, world ribbons bounce on hover - so a button drawn from frame 0
    /// alone is visibly deader than the original.
    pub fn draw_at(&self, fb: &mut [u32], ui: &UiAssets, mx: i32, my: i32, down: bool, t: f64) {
        let over = self.hit(ui, mx, my);
        let state = if over && down {
            "pressed"
        } else if over {
            "mouseOver"
        } else {
            "normal"
        };
        let base = format!("{}_{}", self.base, state);
        // Frame timings come from the manifest, so a pulsing button runs at the cadence the
        // original specifies rather than an invented one.
        let delays = ui.delays(&base);
        let name = if delays.len() > 1 {
            match frame_at(&delays, t) {
                0 => base.clone(),
                n => format!("{base}_{n}"),
            }
        } else {
            base.clone()
        };
        if let Some(s) = ui
            .get(&name)
            .or_else(|| ui.get(&base))
            .or_else(|| ui.get(&format!("{}_normal", self.base)))
        {
            sprite(fb, s, self.x, self.y);
        }
    }
}

// ---------------------------------------------------------------------------
// Login screen
// ---------------------------------------------------------------------------
//
// `Login.img/Common/frame` is the 800x600 storybook border (transparent opening measured at
// x 98..711, y 31..491 => 614x461). The scenery is NOT a UI sprite: it is `UI.wz/MapLogin.img`,
// a real map whose tile/object layers are the tree, mushrooms and the wooden signboard (already
// printed with "Login ID"/"Password"), rendered by wzmap and cropped to the opening.
//
// v83 stores NO layout data in the WZ (verified: Login.img has zero position vectors) - the real
// client hardcodes it, and HeavenClient/Journey targets a NEWER UI.wz (`Title_new`) so its
// coordinates do not apply. These positions were measured off an original screenshot warped into
// this exact 800x600 frame space, which is why they are expressed in frame coords.

const FRAME_W: i32 = 800;
const FRAME_H: i32 = 600;
const FRAME_X: i32 = (VW as i32 - FRAME_W) / 2; // 112
const FRAME_Y: i32 = (VH as i32 - FRAME_H) / 2; // 84
const BG_X: i32 = FRAME_X + 98;
const BG_Y: i32 = FRAME_Y + 31;

/// Frame-space coordinate -> screen.
const fn fx(x: i32) -> i32 {
    FRAME_X + x
}
const fn fy(y: i32) -> i32 {
    FRAME_Y + y
}

// The signboard is part of the map art, so its geometry is measurable rather than a matter of
// taste. Scanning the baked scenery for the wood gives, in frame coordinates:
//
//   plank 1 (the one carrying "Login ID" / "Password")  y 236..313, x 387..688
//   plank 2 (Save login ID / Find login ID / Find P/W)  y 318..346, x 387..688
//   plank 3 (Register / Homepage / Quit)                y 359..413, x 389..684
//   the two input slots                                 y 247..270 and 280..303, x 442..593
//
// Buttons are centred on their plank, which is what fixes them sitting slightly high.
const PLANK1: (i32, i32, i32, i32) = (387, 236, 688, 313);
const PLANK2: (i32, i32, i32, i32) = (387, 318, 688, 346);
const PLANK3: (i32, i32, i32, i32) = (389, 359, 684, 413);

/// Y that centres a sprite of height `h` on a plank.
const fn on_plank(plank: (i32, i32, i32, i32), h: i32) -> i32 {
    plank.1 + (plank.3 - plank.1 - h) / 2
}

const FIELD_X: i32 = fx(442);
const FIELD_W: i32 = 151;
const FIELD_H: i32 = 23;
const USER_Y: i32 = fy(247);
const PASS_Y: i32 = fy(280);

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Field {
    User,
    Pass,
}

/// What the shell should do after feeding input in (the screen itself does no I/O).
#[derive(PartialEq)]
pub enum LoginAction {
    None,
    Submit,
    Quit,
}

pub struct LoginScreen {
    /// Milliseconds since the screen opened, driving the light shafts.
    pub time: f64,
    /// Whether "Save login ID" is ticked.
    pub save_id: bool,
    pub user: String,
    pub pass: String,
    pub focus: Field,
    pub status: String,
    pub busy: bool,
    btn_login: Button,
    btn_quit: Button,
    /// Drawn so the board matches the original; not wired to actions yet.
    deco: Vec<Button>,
}

impl Default for LoginScreen {
    fn default() -> Self {
        Self::new()
    }
}

impl LoginScreen {
    pub fn new() -> LoginScreen {
        LoginScreen {
            time: 0.0,
            save_id: false,
            user: String::new(),
            pass: String::new(),
            focus: Field::User,
            status: String::new(),
            busy: false,
            // "Log in" sits at the right end of the top plank, level with the input slots.
            // Positions below are the real client's own, recovered by searching our sprites inside
            // the panel it pre-renders and blits (`login.layout`, err 0). They replace centring
            // each button on the plank it sits on, which was close but consistently ~15px out -
            // visible as a doubled image when the two screens are differenced.
            btn_login: Button::new("btlogin", fx(PLANK1.2 - 89 - 6), fy(on_plank(PLANK1, 42))),
            btn_quit: Button::new("btquit", fx(596), fy(348)),
            deco: vec![
                // Middle plank: three 23px-tall buttons, evenly spread across its width.
                Button::new("btidsave", fx(419), fy(302)),
                Button::new("btidlost", fx(526), fy(301)),
                Button::new("btpwlost", fx(608), fy(302)),
                // Bottom plank: three 38px-tall buttons that nearly fill it.
                Button::new("btnew", fx(396), fy(350)),
                Button::new("bthomepage", fx(496), fy(348)),
            ],
        }
    }

    fn field_mut(&mut self) -> &mut String {
        match self.focus {
            Field::User => &mut self.user,
            Field::Pass => &mut self.pass,
        }
    }

    pub fn type_char(&mut self, c: char) {
        if c.is_ascii() && !c.is_control() {
            let f = self.field_mut();
            if f.len() < 20 {
                f.push(c);
            }
        }
    }
    pub fn backspace(&mut self) {
        self.field_mut().pop();
    }
    /// Clear the focused field (Delete key).
    pub fn clear_field(&mut self) {
        self.field_mut().clear();
    }
    pub fn toggle_focus(&mut self) {
        self.focus = if self.focus == Field::User { Field::Pass } else { Field::User };
    }

    /// Feed a click; returns what the shell should do.
    pub fn click(&mut self, ui: &UiAssets, mx: i32, my: i32) -> LoginAction {
        if self.btn_login.hit(ui, mx, my) {
            return LoginAction::Submit;
        }
        if self.btn_quit.hit(ui, mx, my) {
            return LoginAction::Quit;
        }
        // The first decorative button is "Save login ID"; clicking it toggles the tick.
        if let Some(b) = self.deco.first() {
            if b.hit(ui, mx, my) {
                self.save_id = !self.save_id;
                return LoginAction::None;
            }
        }
        if mx >= FIELD_X && mx < FIELD_X + FIELD_W {
            if my >= USER_Y - 4 && my < USER_Y + FIELD_H + 4 {
                self.focus = Field::User;
            } else if my >= PASS_Y - 4 && my < PASS_Y + FIELD_H + 4 {
                self.focus = Field::Pass;
            }
        }
        LoginAction::None
    }

    pub fn render(&self, fb: &mut [u32], ui: &UiAssets, fe: &FrontEnd, mx: i32, my: i32, down: bool) {
        fe.draw_backdrop(fb, ui);
        draw_title_fx(fb, ui, self.time);
        if fe.busy() {
            return;
        }

        // The signboard already carries the "Login ID"/"Password" labels, so only the typed
        // text is drawn - no boxes over the wood.
        for (y, val, masked) in [(USER_Y, &self.user, false), (PASS_Y, &self.pass, true)] {
            let shown = if masked { "*".repeat(val.chars().count()) } else { val.clone() };
            let ty = y + (FIELD_H - text_height(1)) / 2;
            text(fb, FIELD_X + 6, ty, &shown, 0x2B1A0C, 1);
            let focused = (self.focus == Field::User && y == USER_Y)
                || (self.focus == Field::Pass && y == PASS_Y);
            if focused {
                let cx = FIELD_X + 6 + text_width(&shown, 1);
                rect(fb, cx, ty, 1, text_height(1), 0x2B1A0C, 255);
            }
        }

        // The tick beside "Save login ID". Two frames in the WZ: unticked and ticked.
        if let Some(c) = ui.get(if self.save_id { "check_1" } else { "check_0" }) {
            // The Save-login-ID tick, at the client's own position (`check` at 400,302).
            sprite(fb, c, fx(400), fy(302));
        }
        for b in &self.deco {
            b.draw_at(fb, ui, mx, my, down, self.time);
        }
        self.btn_login.draw_at(fb, ui, mx, my, down, self.time);
        self.btn_quit.draw_at(fb, ui, mx, my, down, self.time);

        let over = self.btn_login.hit(ui, mx, my)
            || self.btn_quit.hit(ui, mx, my)
            || self.deco.iter().any(|b| b.hit(ui, mx, my));
        draw_cursor(fb, ui, mx, my, over, self.time);

        // Status sits on the grass below the board so it never covers the wood.
        if self.busy || !self.status.is_empty() {
            let msg = if self.busy { "connecting..." } else { &self.status };
            let w = text_width(msg, 1);
            text(fb, fx(400) - w / 2, fy(455), msg, 0xFFF6E2, 1);
        }
    }
}

// ---------------------------------------------------------------------------
// Layouts
// ---------------------------------------------------------------------------
//
// v83 hardcodes its UI positions in the executable, so they cannot be read from the WZ. Rather
// than transcribe them into source and then nudge them one pixel at a time forever, `uimatch`
// locates every sprite in a screenshot of the real client and writes the whole screen out as a
// layout file. The client reads that. Correcting a screen means re-running the tool against a
// fresh screenshot, not editing code.

/// One placed sprite: where it goes, and how confident the match was.
pub struct Placed {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub err: f64,
}

/// A screen's static furniture, as measured from the original.
#[derive(Default)]
pub struct Layout {
    pub items: Vec<Placed>,
}

impl Layout {
    /// Parse a `.layout` file: `name x y err` per line, `#` comments ignored.
    pub fn parse(text: &str) -> Layout {
        let mut items = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let t: Vec<&str> = line.split_whitespace().collect();
            if t.len() < 3 {
                continue;
            }
            let (Ok(x), Ok(y)) = (t[1].parse(), t[2].parse()) else { continue };
            items.push(Placed {
                name: t[0].to_string(),
                x,
                y,
                err: t.get(3).and_then(|v| v.parse().ok()).unwrap_or(0.0),
            });
        }
        Layout { items }
    }

    pub fn get(&self, name: &str) -> Option<&Placed> {
        self.items.iter().find(|p| p.name == name)
    }

    /// Position of a sprite, if the layout places it.
    pub fn pos(&self, name: &str) -> Option<(i32, i32)> {
        self.get(name).map(|p| (fx(p.x), fy(p.y)))
    }

    /// Draw every sprite the layout places, skipping ones the caller draws itself (buttons and
    /// anything dynamic), and skipping names the asset set does not have.
    pub fn draw(&self, fb: &mut [u32], ui: &UiAssets, skip: &[&str]) {
        for p in &self.items {
            if skip.iter().any(|s| p.name == *s || p.name.starts_with(s)) {
                continue;
            }
            // Buttons carry state suffixes; the layout stores the base name.
            let sprite_name = if ui.get(&p.name).is_some() {
                p.name.clone()
            } else {
                format!("{}_normal", p.name)
            };
            if let Some(s) = ui.get(&sprite_name) {
                sprite(fb, s, fx(p.x), fy(p.y));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Effects
// ---------------------------------------------------------------------------
//
// Several front-end sprites are marked `blend = 1` in the WZ, which means additive: the light
// shafts over the login screen and the sparkle aura in character select are light, not paint.
// Drawing them with normal alpha makes them look like grey smears.

/// The scenery window inside the storybook frame. Effects are light cast on the scene, so they
/// have to stop at its edge rather than spilling onto the page border.
const SCENE: (i32, i32, i32, i32) = (98, 31, 98 + 614, 31 + 461);

/// Add a sprite's colour to the framebuffer, scaled by `alpha` (0..=255), clipped to the scene.
pub fn sprite_add(fb: &mut [u32], s: &Sprite, x: i32, y: i32, alpha: u32) {
    if alpha == 0 {
        return;
    }
    let (cl, ct, cr, cb) = (fx(SCENE.0), fy(SCENE.1), fx(SCENE.2), fy(SCENE.3));
    for row in 0..s.h {
        let py = y + row;
        if py < ct || py >= cb || py < 0 || py >= VH as i32 {
            continue;
        }
        let base = py as usize * VW;
        for col in 0..s.w {
            let px = x + col;
            if px < cl || px >= cr || px < 0 || px >= VW as i32 {
                continue;
            }
            let si = ((row * s.w + col) * 4) as usize;
            let a = s.rgba[si + 3] as u32 * alpha / 255;
            if a == 0 {
                continue;
            }
            let idx = base + px as usize;
            let d = fb[idx];
            let add = |dst: u32, src: u8| ((dst + src as u32 * a / 255).min(255)) as u32;
            let r = add((d >> 16) & 0xff, s.rgba[si]);
            let g = add((d >> 8) & 0xff, s.rgba[si + 1]);
            let b = add(d & 0xff, s.rgba[si + 2]);
            fb[idx] = (r << 16) | (g << 8) | b;
        }
    }
}

/// A looping frame animation: which frame is showing, given a clock in milliseconds.
pub fn frame_at(delays: &[f64], time_ms: f64) -> usize {
    // An infinite delay marks a resting frame: play up to it, then hold there.
    let holds = delays.iter().any(|d| d.is_infinite());
    let total: f64 = delays.iter().filter(|d| d.is_finite()).sum();
    if total <= 0.0 {
        return if holds { delays.len() - 1 } else { 0 };
    }
    let mut t = if holds { time_ms.min(total) } else { time_ms.rem_euclid(total) };
    for (i, d) in delays.iter().enumerate() {
        if t < *d {
            return i;
        }
        t -= d;
    }
    delays.len() - 1
}

/// The six light shafts over the login screen.
///
/// Each set fades between two alpha values over its frame delay - `a0` and `a1` in the WZ - so
/// they drift in and out of view independently rather than blinking. Positions are not in the
/// data, so they are anchored to the scene's own light source in the upper right, which is the
/// direction the baked rays already come from.
const TITLE_FX: [(i32, i32, f64); 6] = [
    (300, 0, 0.0),
    (180, 0, 1.7),
    (250, 0, 3.1),
    (330, 0, 4.4),
    (150, 0, 5.9),
    (270, 0, 7.3),
];

fn draw_title_fx(fb: &mut [u32], ui: &UiAssets, time_ms: f64) {
    for (set, (x, y, phase)) in TITLE_FX.iter().enumerate() {
        let Some(s) = ui.get(&format!("titlefx_{set}_0")) else { continue };
        // A slow triangle between transparent and the WZ's own peak alpha of 240.
        let period = 5200.0;
        let t = ((time_ms / 1000.0 + phase) * 1000.0).rem_euclid(period) / period;
        let level = if t < 0.5 { t * 2.0 } else { (1.0 - t) * 2.0 };
        // The WZ peaks each shaft at 240, but six of them overlapping washes the sky out;
        // half that keeps them readable as light rather than glare.
        let alpha = (level * 120.0) as u32;
        sprite_add(fb, s, fx(*x), fy(*y), alpha);
    }
}

// ---------------------------------------------------------------------------
// Front-end camera and scroll animations
// ---------------------------------------------------------------------------
//
// The three front-end scenes are not separate pictures: `MapLogin.img` stacks them vertically
// in one map and the original client moves the camera between them. `frontbg` is that whole
// column baked once (614x1656), and these are where each scene starts inside it.
//
// Alongside the pan, the world-select parchment physically unfurls when the screen opens and
// rolls back up when it closes - `Login.img/WorldSelect/scroll` set 0 is the unroll and set 1
// the roll-up, with the frame delays the WZ itself specifies.

/// Y offset of each scene inside `frontbg`.
/// How far down the baked front-end column each scene sits.
///
/// Checked against the real client by differencing the scene window of its own screenshots
/// (`imgdiff`, which reports the shift that would align two images). World select was already
/// exact; login sat 18px low and character select 13px low, which is why those two never quite
/// looked right no matter how the widgets on top of them were nudged. The widgets were fine - the
/// scenery under them was not.
pub const VIEW_LOGIN: f64 = 1195.0 + 18.0;
pub const VIEW_WORLD: f64 = 600.0 + 13.0;
pub const VIEW_CHAR: f64 = 0.0 + 13.0;

/// Where the world-select parchment hangs, found by matching the rolled-up frame against the
/// baked scenery - it is the same scroll, so the animation has to land exactly on it.
/// Where the parchment hangs. Both are the real client's own draw positions, taken from a d3dhook
/// capture (`world.wzlayout`: `WorldSelect/scroll/0/0` at 158,79; `charselect.wzlayout`:
/// `CharSelect/scroll/0/3` at 132,135). The earlier numbers came from template-matching the rolled
/// scroll against the baked scenery, which put the world one 4px right and 13px low.
const WS_SCROLL: (i32, i32) = (158, 79);
/// The character-select parchment is not part of the map art, so it is placed with the panel.
const CS_SCROLL: (i32, i32) = (132, 135);

/// Per-frame delays in milliseconds. The final frame has no delay: it is the resting state.


fn scroll_origin(base: &str) -> (i32, i32) {
    if base.starts_with("scroll_ws") {
        WS_SCROLL
    } else {
        CS_SCROLL
    }
}

struct Scroll {
    base: &'static str,
    frame: usize,
    ms: f64,
    /// A roll-up ends by leaving nothing on screen; an unroll holds its last frame.
    vanish: bool,
}

#[derive(PartialEq, Clone, Copy)]
enum Step {
    Idle,
    Closing,
    Panning,
    Opening,
}

/// Drives the camera and the scroll animations between front-end screens.
pub struct FrontEnd {
    pub cam: f64,
    from: f64,
    to: f64,
    t: f64,
    step: Step,
    scroll: Option<Scroll>,
    open_next: Option<&'static str>,
}

/// How long a pan between two scenes takes, at the speed the scenes are apart.
const PAN_SECONDS: f64 = 0.85;

impl Default for FrontEnd {
    fn default() -> Self {
        Self::new()
    }
}

impl FrontEnd {
    pub fn new() -> FrontEnd {
        FrontEnd {
            cam: VIEW_LOGIN,
            from: VIEW_LOGIN,
            to: VIEW_LOGIN,
            t: 1.0,
            step: Step::Idle,
            scroll: None,
            open_next: None,
        }
    }

    /// Start moving to another scene: roll the current parchment up, pan, then unroll the next.
    /// Either animation may be omitted for a screen that has no parchment.
    pub fn go(&mut self, to: f64, close: Option<&'static str>, open: Option<&'static str>) {
        self.from = self.cam;
        self.to = to;
        self.t = 0.0;
        self.open_next = open;
        match close {
            Some(base) => {
                self.scroll = Some(Scroll { base, frame: 0, ms: 0.0, vanish: true });
                self.step = Step::Closing;
            }
            None => {
                self.scroll = None;
                self.step = Step::Panning;
            }
        }
    }

    /// Play a scroll animation where we already are - used when picking a world unrolls the
    /// channel list without moving the camera.
    pub fn play(&mut self, base: &'static str, vanish: bool) {
        self.scroll = Some(Scroll { base, frame: 0, ms: 0.0, vanish });
        self.step = Step::Opening;
    }

    /// True once a scroll has finished unrolling and is holding its resting frame.
    pub fn scroll_open(&self) -> bool {
        matches!(&self.scroll, Some(sc) if !sc.vanish && sc.frame >= 3)
    }

    /// Put a screen up with no transition, e.g. the very first frame.
    pub fn snap(&mut self, to: f64, open: Option<&'static str>) {
        self.cam = to;
        self.from = to;
        self.to = to;
        self.t = 1.0;
        self.scroll = open.map(|base| Scroll { base, frame: 0, ms: 0.0, vanish: false });
        self.step = if self.scroll.is_some() { Step::Opening } else { Step::Idle };
    }

    /// True while a transition is running. Screens hide their controls until it settles, so a
    /// button cannot be clicked through a moving backdrop.
    pub fn busy(&self) -> bool {
        self.step != Step::Idle
    }

    pub fn update(&mut self, dt: f64, ui: &UiAssets) {
        match self.step {
            Step::Idle => {}
            Step::Closing | Step::Opening => {
                let finished = self.advance_scroll(dt, ui);
                if finished {
                    if self.step == Step::Closing {
                        self.scroll = None;
                        self.step = Step::Panning;
                    } else {
                        self.step = Step::Idle;
                    }
                }
            }
            Step::Panning => {
                self.t = (self.t + dt / PAN_SECONDS).min(1.0);
                // Ease in and out, so the scenery starts and settles gently rather than
                // snapping at either end.
                let e = if self.t < 0.5 {
                    2.0 * self.t * self.t
                } else {
                    1.0 - 2.0 * (1.0 - self.t) * (1.0 - self.t)
                };
                self.cam = self.from + (self.to - self.from) * e;
                if self.t >= 1.0 {
                    self.cam = self.to;
                    match self.open_next.take() {
                        Some(base) => {
                            self.scroll = Some(Scroll { base, frame: 0, ms: 0.0, vanish: false });
                            self.step = Step::Opening;
                        }
                        None => self.step = Step::Idle,
                    }
                }
            }
        }
    }

    /// Step the current scroll animation. Returns true when it has finished.
    fn advance_scroll(&mut self, dt: f64, ui: &UiAssets) -> bool {
        let Some(sc) = self.scroll.as_mut() else { return true };
        let delays = ui.delays(sc.base);
        if delays.len() < 2 {
            return true;
        }
        sc.ms += dt * 1000.0;
        while sc.frame < 3 && sc.ms >= delays[sc.frame] {
            sc.ms -= delays[sc.frame];
            sc.frame += 1;
        }
        sc.frame >= 3
    }

    /// Draw the scenery at the current camera position, then the storybook frame over it.
    pub fn draw_backdrop(&self, fb: &mut [u32], ui: &UiAssets) {
        for y in 0..VH {
            for x in 0..VW {
                put(fb, y * VW + x, 8, 9, 12);
            }
        }
        if let Some(s) = ui.get("frontbg") {
            // The scene window is 614x461; blit the slice of the column the camera is over.
            sprite_clipped(fb, s, BG_X, BG_Y, self.cam.round() as i32, 614, 461);
        }
        if let Some(f) = ui.get("frame") {
            sprite(fb, f, FRAME_X, FRAME_Y);
        }
    }

    /// Draw the parchment mid-animation, if one is playing.
    pub fn draw_scroll(&self, fb: &mut [u32], ui: &UiAssets) {
        let Some(sc) = &self.scroll else { return };
        // A roll-up that has run out is simply gone.
        if sc.vanish && sc.frame >= 3 {
            return;
        }
        let (ox, oy) = scroll_origin(sc.base);
        if let Some(s) = ui.get(&format!("{}_{}", sc.base, sc.frame)) {
            sprite(fb, s, fx(ox), fy(oy));
        }
    }

    /// The parchment's resting frame, drawn once a screen has settled.
    pub fn draw_scroll_rest(&self, fb: &mut [u32], ui: &UiAssets, base: &str) {
        if self.scroll.is_some() {
            return;
        }
        let (ox, oy) = scroll_origin(base);
        if let Some(s) = ui.get(&format!("{base}_3")) {
            sprite(fb, s, fx(ox), fy(oy));
        }
    }
}

/// Blit a horizontal band of a tall sprite: `src_y` rows down, `w` by `h` pixels.
fn sprite_clipped(fb: &mut [u32], s: &Sprite, x: i32, y: i32, src_y: i32, w: i32, h: i32) {
    for row in 0..h {
        let sy = src_y + row;
        let py = y + row;
        if sy < 0 || sy >= s.h || py < 0 || py >= VH as i32 {
            continue;
        }
        let base = py as usize * VW;
        for col in 0..w.min(s.w) {
            let px = x + col;
            if px < 0 || px >= VW as i32 {
                continue;
            }
            let si = ((sy * s.w + col) * 4) as usize;
            let a = s.rgba[si + 3] as u32;
            if a == 0 {
                continue;
            }
            let idx = base + px as usize;
            if a >= 255 {
                put(fb, idx, s.rgba[si], s.rgba[si + 1], s.rgba[si + 2]);
            } else {
                blend(fb, idx, s.rgba[si], s.rgba[si + 1], s.rgba[si + 2], a);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// World select
// ---------------------------------------------------------------------------
//
// The scenery and storybook frame stay on screen from the login onwards - only the overlay
// changes - so both screens below reuse `loginbg` + `frame` at the same offsets.
//
// v83 keeps no layout data in the WZ for these screens either, so the positions here are a
// reconstruction from the sprite sizes and their own origins (`chbackgrn` and `charinfo` both
// carry centre origins, which is what anchors the two panels). The login screen was matched
// against a real screenshot; these two still want the same treatment.

/// A world as the server described it, flattened so the UI never depends on the net crate.
pub struct WorldRow {
    pub id: u8,
    pub name: String,
    pub channels: usize,
}

/// Blit a sprite centred on (cx, cy) - the natural way to place the panels, which store a
/// centre origin rather than a top-left one.
fn sprite_centered(fb: &mut [u32], ui: &UiAssets, name: &str, cx: i32, cy: i32) {
    if let Some(s) = ui.get(name) {
        sprite(fb, s, cx - s.w / 2, cy - s.h / 2);
    }
}

pub enum WorldAction {
    None,
    /// A world was picked; the channel scroll should unroll.
    PickedWorld,
    /// Enter (world id, 0-based channel).
    Enter(u8, u8),
    /// Go back from the channel list to the world list, rolling the scroll up.
    BackToWorlds,
    Back,
}

/// The world screen has two steps, as the original does: choose a world, and only then does the
/// channel scroll unroll to choose a channel.
#[derive(PartialEq, Clone, Copy)]
pub enum WorldStage {
    PickWorld,
    PickChannel,
}

// Positions measured off a screenshot of the real client with `uimatch`, which finds each
// sprite by template matching. Errors were all under 2/255, so these are the original's own
// numbers rather than an approximation.
const RIBBON_W: i32 = 26;
const RIBBON_H: i32 = 95;
/// Distance between hanging world plaques. 27, not the 32 that a 26px plaque plus a guessed 6px
/// gap gives: the real client overlaps them by a pixel. Read off its own render, where the empty
/// plaques sit at x 259, 286, 313 ... 610.
const RIBBON_PITCH: i32 = 27;
/// The rail is always full. Worlds hang on the left and the remaining slots carry a blank plaque -
/// without them the rail looks bare, which was the most visible difference on this screen.
const RIBBON_SLOTS: usize = 15;
/// World ribbons hang from the rail at frame y 104, the first at x 232.
const RIBBON_Y: i32 = 104;
const RIBBON_X0: i32 = 232;
/// "Select a world/channel" sits on the frame's left page.
const STEP_POS: (i32, i32) = (0, 33);
/// "View Recommended" under the step board; "View All Characters" near the bottom.
const VIEWCHOICE_POS: (i32, i32) = (0, 125);
const VIEWALL_POS: (i32, i32) = (0, 425);
// The unfurled parchment, measured off its resting frame: the rod occupies sprite rows
// 80..135 and the paper runs from row 136 down, which puts the writable area at
// frame x 200..648, y 228..491. Everything on this screen is placed inside that.
const PAPER: (i32, i32, i32, i32) = (200, 228, 648, 491);
const CH_PANEL_CX: i32 = 424;
const CH_PANEL_CY: i32 = 300;
/// 4 columns of 92px fit inside the 449px-wide panel; 5 would not.
const CH_COLS: i32 = 4;
const CH_W: i32 = 92;
const CH_H: i32 = 30;
/// Grid origin and pitch: 4 columns 94px apart, rows 32px apart.
///
/// Origin corrected from 278 to 277 by the d3dhook capture. Screenshot matching had put it one
/// pixel low, which is exactly the kind of thing that never converges by eye - and the capture
/// also sorted out several slots the matcher had confused, the channel buttons being twenty
/// near-identical plates that differ only in a printed number.
const CH_GRID: (i32, i32, i32, i32) = (231, 277, 94, 32);
/// Centre of the stat panel. From the real client's own draw list (`charselect.wzlayout`:
/// `UI/Login.img/CharSelect/charInfo` at 152,160, sprite 183x115), not from a reconstruction -
/// the reconstruction had it 75px left and 45px high.
const CHARINFO_CX: i32 = 152 + 183 / 2;
const CHARINFO_CY: i32 = 160 + 115 / 2;
/// The "selected world" plate, on the frame's left page under the step board.
const SELECTWORLD_POS: (i32, i32) = (0, 96);

pub struct WorldSelect {
    /// Milliseconds since the screen opened, driving the button and marker animations.
    pub time: f64,
    pub worlds: Vec<WorldRow>,
    pub world: usize,
    pub channel: usize,
    pub stage: WorldStage,
    btn_enter: Button,
    btn_back: Button,
}

impl WorldSelect {
    pub fn new(worlds: Vec<WorldRow>) -> WorldSelect {
        WorldSelect {
            time: 0.0,
            worlds,
            world: 0,
            channel: 0,
            stage: WorldStage::PickWorld,
            btn_enter: Button::new("btgoworld", fx(516), fy(438)),
            btn_back: Button::new("btstart", fx(VIEWALL_POS.0), fy(VIEWALL_POS.1)),
        }
    }

    fn ribbon_x(&self, i: usize) -> i32 {
        fx(RIBBON_X0) + i as i32 * RIBBON_PITCH
    }

    /// Top-left of channel button `i`, inside the channel panel and below its header.
    ///
    /// Each row is centred on its own contents, so a server with 3 channels gets a tidy
    /// centred row rather than three buttons hugging the left of a 4-wide grid.
    fn channel_xy(&self, i: usize) -> (i32, i32) {
        let (col, row) = (i as i32 % CH_COLS, i as i32 / CH_COLS);
        let (x0, y0, dx, dy) = CH_GRID;
        (fx(x0 + col * dx), fy(y0 + row * dy))
    }

    pub fn channels(&self) -> usize {
        self.worlds.get(self.world).map(|w| w.channels).unwrap_or(0)
    }

    pub fn click(&mut self, ui: &UiAssets, mx: i32, my: i32) -> WorldAction {
        if self.stage == WorldStage::PickWorld {
            for i in 0..self.worlds.len() {
                let x = self.ribbon_x(i);
                if mx >= x && mx < x + RIBBON_W && my >= fy(RIBBON_Y) && my < fy(RIBBON_Y) + RIBBON_H
                {
                    self.world = i;
                    self.channel = 0;
                    self.stage = WorldStage::PickChannel;
                    return WorldAction::PickedWorld;
                }
            }
            if self.btn_back.hit(ui, mx, my) {
                return WorldAction::Back;
            }
            return WorldAction::None;
        }

        for i in 0..self.channels() {
            let (x, y) = self.channel_xy(i);
            if mx >= x && mx < x + CH_W && my >= y && my < y + CH_H {
                self.channel = i;
                return WorldAction::None;
            }
        }
        if self.btn_enter.hit(ui, mx, my) {
            let id = self.worlds.get(self.world).map(|w| w.id).unwrap_or(0);
            return WorldAction::Enter(id, self.channel as u8);
        }
        if self.btn_back.hit(ui, mx, my) {
            self.stage = WorldStage::PickWorld;
            return WorldAction::BackToWorlds;
        }
        WorldAction::None
    }

    pub fn render(&self, fb: &mut [u32], ui: &UiAssets, fe: &FrontEnd, mx: i32, my: i32, down: bool) {
        fe.draw_backdrop(fb, ui);
        // The parchment only exists once a world has been chosen.
        if self.stage == WorldStage::PickChannel {
            fe.draw_scroll_rest(fb, ui, "scroll_wsopen");
        }
        fe.draw_scroll(fb, ui);
        // "Select a world/channel" covers both steps, on the frame's left page.
        if let Some(b) = ui.get("step_1") {
            sprite(fb, b, fx(STEP_POS.0), fy(STEP_POS.1));
        }
        if let Some(b) = ui.get("btviewchoice_normal") {
            sprite(fb, b, fx(VIEWCHOICE_POS.0), fy(VIEWCHOICE_POS.1));
        }
        // The worlds hang from the rail throughout, so the screen never goes blank mid-roll.
        self.draw_ribbons(fb, ui, mx, my);
        if fe.busy() {
            return;
        }

        if self.stage == WorldStage::PickWorld {
            // Step one: pick a world. Its name plate hangs below the ribbons.
            if let Some(w) = self.worlds.get(self.world) {
                if let Some(s) = ui.get(&format!("world_{}", w.id)) {
                    sprite(fb, s, fx(229), fy(221));
                }
            }
            self.btn_back.draw_at(fb, ui, mx, my, down, self.time);
            draw_cursor(fb, ui, mx, my, self.btn_back.hit(ui, mx, my), self.time);
            return;
        }

        // Step two: the parchment has unrolled, so the channels are on it. No separate panel
        // backdrop - the paper is the panel.
        // The world's name plate, measured at frame (229, 221) in the real client.
        if let Some(w) = self.worlds.get(self.world) {
            if let Some(s) = ui.get(&format!("world_{}", w.id)) {
                sprite(fb, s, fx(229), fy(221));
            }
        }
        for i in 0..self.channels() {
            let (x, y) = self.channel_xy(i);
            if let Some(s) = ui.get(&format!("channel_{i}_normal")) {
                sprite(fb, s, x, y);
            }
            if i == self.channel {
                // `chSelect` is the real marker: four frames that grow into place and hold,
                // with the origin drifting as it does. Anchored on the button's centre.
                let f = frame_at(&ui.delays("chselect"), self.time);
                if let Some(s) = ui.get(&format!("chselect_{f}")) {
                    sprite_anchored(fb, s, x + CH_W / 2, y + CH_H / 2);
                }
            }
        }

        self.btn_enter.draw_at(fb, ui, mx, my, down, self.time);
        self.btn_back.draw_at(fb, ui, mx, my, down, self.time);
        let over = self.btn_enter.hit(ui, mx, my) || self.btn_back.hit(ui, mx, my);
        draw_cursor(fb, ui, mx, my, over, self.time);
    }

    /// Draw the hanging world ribbons, which are on screen for both steps.
    fn draw_ribbons(&self, fb: &mut [u32], ui: &UiAssets, mx: i32, my: i32) {
        for (i, w) in self.worlds.iter().enumerate() {
            let x = self.ribbon_x(i);
            let over =
                mx >= x && mx < x + RIBBON_W && my >= fy(RIBBON_Y) && my < fy(RIBBON_Y) + RIBBON_H;
            let state = if i == self.world && self.stage == WorldStage::PickChannel {
                "pressed"
            } else if over {
                "mouseOver"
            } else {
                "normal"
            };
            let base = format!("btworld_{}", w.id);
            if let Some(s) =
                ui.get(&format!("{base}_{state}")).or_else(|| ui.get(&format!("{base}_normal")))
            {
                sprite(fb, s, x, fy(RIBBON_Y));
            }
        }
        // Blank plaques fill the rest of the rail.
        if let Some(s) = ui.get("btworld_e_normal") {
            for i in self.worlds.len()..RIBBON_SLOTS {
                sprite(fb, s, self.ribbon_x(i), fy(RIBBON_Y));
            }
        }
    }

}

// ---------------------------------------------------------------------------
// Character select
// ---------------------------------------------------------------------------

/// A character as the server described it, plus its rendered stand animation.
pub struct CharRow {
    pub id: i32,
    pub name: String,
    pub level: u8,
    pub job: u16,
    pub str_: u16,
    pub dex: u16,
    pub int_: u16,
    pub luk: u16,
    /// Composited paper-doll frames for the `stand` stance. Empty until they arrive.
    pub frames: Vec<crate::Frame>,
}

pub enum CharAction {
    None,
    Select(i32),
    New,
    Delete(i32),
    Back,
}

/// The signpost in the scenery that the character-select buttons hang on.
const SIGNPOST_X: i32 = 585;

/// Where the characters stand, in frame space. The scene opening is x 98..711, and the
/// walkway plank they stand on is 358px down the scenery.
const CHAR_SPACING: i32 = 130;
const CHAR_CENTER_X: i32 = 405;
const CHAR_GROUND_Y: i32 = 389;

pub struct CharSelect {
    pub chars: Vec<CharRow>,
    /// Character slots on the account. Empty ones show a ghost silhouette, as the original does.
    pub slots: usize,
    pub sel: usize,
    /// Milliseconds since the screen opened, for the idle animation.
    pub time: f64,
    btn_select: Button,
    btn_new: Button,
    btn_delete: Button,
    btn_back: Button,
}

impl CharSelect {
    pub fn new(chars: Vec<CharRow>) -> CharSelect {
        CharSelect {
            chars,
            slots: 3,
            sel: 0,
            time: 0.0,
            // The three wooden signs hang on the signpost that is part of the scenery -
            // measured at frame x 568..710 - stacked, not spread along the bottom.
            btn_select: Button::new("btselect", fx(574), fy(148)),
            btn_new: Button::new("btcharnew", fx(574), fy(186)),
            btn_delete: Button::new("btdelete", fx(574), fy(235)),
            // "View All Characters" on the frame's left page, clear of the scene.
            btn_back: Button::new("btstart", fx(-2), fy(426)),
        }
    }

    /// Characters are centred as a row, the way the original spreads them along the walkway.
    fn char_x(&self, i: usize) -> i32 {
        let n = self.slots.max(self.chars.len()).max(1) as i32;
        fx(CHAR_CENTER_X) + (2 * i as i32 - (n - 1)) * CHAR_SPACING / 2
    }

    pub fn click(&mut self, ui: &UiAssets, mx: i32, my: i32) -> CharAction {
        // Clicking a character picks it; clicking the already-picked one enters the game,
        // which is how the original behaves.
        for i in 0..self.chars.len() {
            let x = self.char_x(i);
            if mx >= x - 40 && mx < x + 40 && my >= fy(CHAR_GROUND_Y) - 90 && my < fy(CHAR_GROUND_Y) + 24
            {
                if self.sel == i {
                    return CharAction::Select(self.chars[i].id);
                }
                self.sel = i;
                return CharAction::None;
            }
        }
        if self.btn_select.hit(ui, mx, my) {
            if let Some(c) = self.chars.get(self.sel) {
                return CharAction::Select(c.id);
            }
        }
        if self.btn_new.hit(ui, mx, my) {
            return CharAction::New;
        }
        if self.btn_delete.hit(ui, mx, my) {
            if let Some(c) = self.chars.get(self.sel) {
                return CharAction::Delete(c.id);
            }
        }
        if self.btn_back.hit(ui, mx, my) {
            return CharAction::Back;
        }
        CharAction::None
    }

    /// Draw a name tag centred under (cx, y) from the three-piece sprite set.
    fn nametag(&self, fb: &mut [u32], ui: &UiAssets, cx: i32, y: i32, name: &str) {
        let (lw, _) = ui.size("nametag_0");
        let (rw, _) = ui.size("nametag_2");
        let tw = text_width(name, 1) + 8;
        let total = lw + tw + rw;
        let x = cx - total / 2;
        if let Some(s) = ui.get("nametag_0") {
            sprite(fb, s, x, y);
        }
        if let Some(s) = ui.get("nametag_1") {
            // The middle piece is a narrow slice meant to be repeated to any width.
            let mut px = x + lw;
            while px < x + lw + tw {
                sprite(fb, s, px, y);
                px += s.w;
            }
        }
        if let Some(s) = ui.get("nametag_2") {
            sprite(fb, s, x + lw + tw, y);
        }
        text(fb, x + lw + 4, y + 6, name, 0xFFFFFF, 1);
    }

    pub fn render(&self, fb: &mut [u32], ui: &UiAssets, fe: &FrontEnd, mx: i32, my: i32, down: bool) {
        fe.draw_backdrop(fb, ui);
        fe.draw_scroll(fb, ui);
        // "Select a character", on the frame's left page rather than inside the scene, with the
        // selected world plate under it. Both positions are the client's own, from the capture.
        if let Some(s) = ui.get("step_2") {
            sprite(fb, s, fx(STEP_POS.0), fy(STEP_POS.1));
        }
        if let Some(s) = ui.get("selectworld") {
            sprite(fb, s, fx(SELECTWORLD_POS.0), fy(SELECTWORLD_POS.1));
        }
        if fe.busy() {
            return;
        }

        // Empty slots first: a pale silhouette standing where a character would be.
        for i in self.chars.len()..self.slots.max(self.chars.len()) {
            if let Some(s) = ui.get("cshalo") {
                sprite(fb, s, self.char_x(i) - 25, fy(CHAR_GROUND_Y) - 72);
            }
        }

        for (i, c) in self.chars.iter().enumerate() {
            let cx = self.char_x(i);
            let gy = fy(CHAR_GROUND_Y);
            // The pad's anchor is (29, 7): centred on the sprite, sitting on the feet line.
            let ring = frame_at(&ui.delays("csring"), self.time + i as f64 * 90.0);
            if let Some(s) = ui.get(&format!("csring_{ring}")) {
                sprite(fb, s, cx - 29, gy - 7);
            }
            if !c.frames.is_empty() {
                // Idle animation, offset per slot so the row is not in lockstep.
                let total: f64 = c.frames.iter().map(|f| f.delay as f64).sum();
                let mut t = (self.time + i as f64 * 250.0) % total.max(1.0);
                let mut idx = 0;
                for (n, f) in c.frames.iter().enumerate() {
                    if t < f.delay as f64 {
                        idx = n;
                        break;
                    }
                    t -= f.delay as f64;
                }
                draw_frame(fb, &c.frames[idx], cx, gy);
            }
            if i == self.sel {
                // Sparkles spiral upward off the chosen character. The WZ moves the anchor up
                // 48px across the sequence, so the whole spray drifts as it plays.
                let f = frame_at(&ui.delays("csaura"), self.time);
                let rise = [0.0, 14.0, 30.0, 48.0, 48.0, 30.0][f.min(5)];
                if let Some(s) = ui.get(&format!("csaura_{f}")) {
                    sprite_add(fb, s, cx - 24, gy - s.h - rise as i32, 255);
                }
            }
            self.nametag(fb, ui, cx, gy + 10, &c.name);
        }

        // Stat panel for the selected character. The sprite already carries the JOB / LV. /
        // FAME / STR / INT / DEX / LUK labels and the WORLD RANKING header, so only the values
        // go on top of it, dropped into the table's two value columns.
        if let Some(c) = self.chars.get(self.sel) {
            let (px, py) = (fx(CHARINFO_CX), fy(CHARINFO_CY));
            fe.draw_scroll_rest(fb, ui, "scroll_csopen");
            sprite_centered(fb, ui, "charinfo", px, py);
            let (w, h) = ui.size("charinfo");
            let (x0, y0) = (px - w / 2, py - h / 2);
            // Column x and row pitch measured off the sprite's own table rules.
            let (col_l, col_r, row_h, row_0) = (40, 132, 17, 5);
            let mut put_val = |col: i32, row: i32, s: &str| {
                text(fb, x0 + col, y0 + row_0 + row * row_h, s, 0x2B1A0C, 1);
            };
            put_val(col_l, 0, job_name(c.job));
            put_val(col_l, 1, &c.level.to_string());
            put_val(col_l, 2, &c.str_.to_string());
            put_val(col_l, 3, &c.dex.to_string());
            put_val(col_r, 2, &c.int_.to_string());
            put_val(col_r, 3, &c.luk.to_string());
        }

        self.btn_new.draw_at(fb, ui, mx, my, down, self.time);
        self.btn_delete.draw_at(fb, ui, mx, my, down, self.time);
        self.btn_select.draw_at(fb, ui, mx, my, down, self.time);
        self.btn_back.draw_at(fb, ui, mx, my, down, self.time);
        let over = self.btn_new.hit(ui, mx, my)
            || self.btn_delete.hit(ui, mx, my)
            || self.btn_select.hit(ui, mx, my)
            || self.btn_back.hit(ui, mx, my);
        draw_cursor(fb, ui, mx, my, over, self.time);
    }
}

/// Blit a composited character frame so its foot point lands on (x, y).
pub fn draw_frame(fb: &mut [u32], f: &crate::Frame, x: i32, y: i32) {
    let s = Sprite {
        w: f.w,
        h: f.h,
        rgba: f.img.clone(),
        ox: 0,
        oy: 0,
        delay: None,
        a0: None,
        a1: None,
        blend: false,
    };
    sprite(fb, &s, x - f.footx, y - f.footy);
}

/// v83 job id -> the short name the character panel shows.
pub fn job_name(job: u16) -> &'static str {
    match job {
        0 => "Beginner",
        100 => "Warrior",
        110 | 111 | 112 => "Fighter",
        120 | 121 | 122 => "Page",
        130 | 131 | 132 => "Spearman",
        200 => "Magician",
        210 | 211 | 212 => "Wizard F/P",
        220 | 221 | 222 => "Wizard I/L",
        230 | 231 | 232 => "Cleric",
        300 => "Bowman",
        310 | 311 | 312 => "Hunter",
        320 | 321 | 322 => "Crossbowman",
        400 => "Thief",
        410 | 411 | 412 => "Assassin",
        420 | 421 | 422 => "Bandit",
        500 => "Pirate",
        510 | 511 | 512 => "Brawler",
        520 | 521 | 522 => "Gunslinger",
        900 => "GM",
        910 => "Super GM",
        _ => "Adventurer",
    }
}
