//! Log the real client's own Direct3D 8 draw list, so UI coordinates come from the client
//! rather than from measuring pictures of it.
//!
//! v83 keeps art in the WZ and layout in the executable, so the positions cannot be read out of
//! the data files. But the client renders through `d3d8.dll`, whose interfaces are documented and
//! whose vtables are stable - so every sprite it draws can simply be observed: which texture, at
//! which screen rectangle, with which blend, in which order.
//!
//! ## Why this hooks `CreateDevice` and not the device directly
//!
//! The first version created a throwaway device of its own and patched *that* vtable, on the
//! assumption that every device from one `d3d8.dll` shares one. It installed cleanly and captured
//! nothing at all - not even `EndScene`. The client turned out to create its device with
//! `D3DCREATE_HARDWARE_VERTEXPROCESSING` (flags `0x46`) while the dummy used software, and d3d8
//! hands those two different device classes with different vtables.
//!
//! The fix does not need the guess. `IDirect3D8` itself has only one implementation, so patching
//! slot 15 (`CreateDevice`) on a throwaway `IDirect3D8` catches the client's call, and the device
//! that call *returns* is the client's real one - whose vtable we then patch for certain. That only
//! works if we are installed before the client creates its device, which is why `inject.exe`
//! launches the process suspended rather than attaching to a running one.
//!
//! ## Coordinates
//!
//! The client draws with untransformed vertices through a projection, not in screen space, so raw
//! vertex positions are centred on the origin rather than at a pixel. Rather than leave that for a
//! host-side tool to guess at, the world/view/projection matrices and the viewport are tracked as
//! the client sets them and every vertex is put through them here. What the log records is the
//! pixel rectangle on an 800x600 back buffer.
//!
//! ## What comes out, in the capture directory
//!
//! - `draw.log` - the first `AUTO_FRAMES` distinct frames, so a run always yields something.
//! - `frames/<label>.log` - a capture triggered by writing `<label> [count]` into a file named
//!   `capture`. That is how a specific screen or animation is grabbed on demand.
//! - `tex/<id>.bin` - the pixels of every distinct texture, for matching against the WZ sprites.
//!
//! Each quad line is:
//!
//! ```text
//! Q t=<texid> x0 y0 x1 y1 u0 v0 u1 v1 col=<argb> ab=.. sb=.. db=.. tf=.. aop=.. a1=.. a2=.. rhw=..
//! ```
//!
//! Build (the client is 32-bit, so this must be too):
//!   cargo build -p d3dhook --release --target i686-pc-windows-gnu

#![allow(non_snake_case)]

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;

// ---------------------------------------------------------------------------
// Minimal Win32 FFI
// ---------------------------------------------------------------------------

type HMODULE = *mut c_void;
type HWND = *mut c_void;
type HRESULT = i32;
type DWORD = u32;
type UINT = u32;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryA(name: *const u8) -> HMODULE;
    fn GetProcAddress(m: HMODULE, name: *const u8) -> *mut c_void;
    fn VirtualProtect(addr: *mut c_void, size: usize, new: DWORD, old: *mut DWORD) -> i32;
    fn CreateThread(
        attrs: *mut c_void,
        stack: usize,
        start: extern "system" fn(*mut c_void) -> DWORD,
        param: *mut c_void,
        flags: DWORD,
        id: *mut DWORD,
    ) -> *mut c_void;
    fn GetEnvironmentVariableA(name: *const u8, buf: *mut u8, size: DWORD) -> DWORD;
    fn GetCurrentProcessId() -> DWORD;
    fn QueryPerformanceCounter(v: *mut i64) -> i32;
    fn QueryPerformanceFrequency(v: *mut i64) -> i32;
}

/// Milliseconds since the first frame.
///
/// Animation timing is half the point of capturing frames at all: how long the client *holds*
/// each frame is what the WZ `delay` values are supposed to produce, and this is how we check
/// whether they do.
fn now_ms() -> f64 {
    static T0: AtomicI64 = AtomicI64::new(0);
    static FREQ: AtomicI64 = AtomicI64::new(0);
    unsafe {
        let mut t = 0i64;
        QueryPerformanceCounter(&mut t);
        let mut f = FREQ.load(Ordering::Relaxed);
        if f == 0 {
            QueryPerformanceFrequency(&mut f);
            FREQ.store(f.max(1), Ordering::Relaxed);
        }
        let _ = T0.compare_exchange(0, t, Ordering::SeqCst, Ordering::Relaxed);
        (t - T0.load(Ordering::Relaxed)) as f64 * 1000.0 / FREQ.load(Ordering::Relaxed) as f64
    }
}

const PAGE_READWRITE: DWORD = 0x04;

// ---------------------------------------------------------------------------
// Vtable slots. Fixed by the interfaces; see the DX8 headers.
// ---------------------------------------------------------------------------

// IDirect3D8
const D3D8_CREATE_DEVICE: usize = 15;

// IDirect3DDevice8
const DEV_PRESENT: usize = 15;
const DEV_END_SCENE: usize = 35;
const DEV_SET_TRANSFORM: usize = 37;
const DEV_SET_VIEWPORT: usize = 40;
const DEV_SET_RENDER_STATE: usize = 50;
const DEV_SET_TEXTURE: usize = 61;
const DEV_SET_TEXTURE_STAGE_STATE: usize = 63;
const DEV_DRAW_PRIMITIVE: usize = 70;
const DEV_DRAW_INDEXED_PRIMITIVE: usize = 71;
const DEV_DRAW_PRIMITIVE_UP: usize = 72;
const DEV_DRAW_INDEXED_PRIMITIVE_UP: usize = 73;
const DEV_SET_VERTEX_SHADER: usize = 76;
const DEV_SET_STREAM_SOURCE: usize = 83;

// IDirect3DTexture8
const TEX_GET_TYPE: usize = 10;
const TEX_GET_LEVEL_DESC: usize = 14;
const TEX_LOCK_RECT: usize = 16;
const TEX_UNLOCK_RECT: usize = 17;

// IDirect3DVertexBuffer8
const VB_LOCK: usize = 11;
const VB_UNLOCK: usize = 12;

// Render states we care about.
const D3DRS_SRCBLEND: DWORD = 19;
const D3DRS_DESTBLEND: DWORD = 20;
const D3DRS_ALPHABLENDENABLE: DWORD = 27;
const D3DRS_TEXTUREFACTOR: DWORD = 60;

// Transform state types.
const D3DTS_VIEW: DWORD = 2;
const D3DTS_PROJECTION: DWORD = 3;
const D3DTS_WORLD: DWORD = 256;

/// `D3DPRESENT_PARAMETERS`, in the layout d3d8 expects.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct PresentParams {
    BackBufferWidth: UINT,
    BackBufferHeight: UINT,
    BackBufferFormat: u32,
    BackBufferCount: UINT,
    MultiSampleType: u32,
    SwapEffect: u32,
    hDeviceWindow: HWND,
    Windowed: i32,
    EnableAutoDepthStencil: i32,
    AutoDepthStencilFormat: u32,
    Flags: DWORD,
    FullScreen_RefreshRateInHz: UINT,
    FullScreen_PresentationInterval: UINT,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SurfaceDesc {
    Format: u32,
    Type: u32,
    Usage: DWORD,
    Pool: u32,
    Size: UINT,
    MultiSampleType: u32,
    Width: UINT,
    Height: UINT,
}

#[repr(C)]
struct LockedRect {
    Pitch: i32,
    pBits: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Viewport8 {
    X: DWORD,
    Y: DWORD,
    Width: DWORD,
    Height: DWORD,
    MinZ: f32,
    MaxZ: f32,
}

// ---------------------------------------------------------------------------
// Saved originals
// ---------------------------------------------------------------------------

static REAL_CREATE_DEVICE: AtomicUsize = AtomicUsize::new(0);
static REAL_PRESENT: AtomicUsize = AtomicUsize::new(0);
static REAL_END_SCENE: AtomicUsize = AtomicUsize::new(0);
static REAL_SET_TRANSFORM: AtomicUsize = AtomicUsize::new(0);
static REAL_SET_VIEWPORT: AtomicUsize = AtomicUsize::new(0);
static REAL_SET_TEXTURE: AtomicUsize = AtomicUsize::new(0);
static REAL_SET_RENDER_STATE: AtomicUsize = AtomicUsize::new(0);
static REAL_SET_TSS: AtomicUsize = AtomicUsize::new(0);
static REAL_DRAW_PRIMITIVE: AtomicUsize = AtomicUsize::new(0);
static REAL_DRAW_INDEXED_PRIMITIVE: AtomicUsize = AtomicUsize::new(0);
static REAL_DRAW_PRIMITIVE_UP: AtomicUsize = AtomicUsize::new(0);
static REAL_DRAW_INDEXED_PRIMITIVE_UP: AtomicUsize = AtomicUsize::new(0);
static REAL_SET_VERTEX_SHADER: AtomicUsize = AtomicUsize::new(0);
static REAL_SET_STREAM_SOURCE: AtomicUsize = AtomicUsize::new(0);

// ---------------------------------------------------------------------------
// Live render state, as the client last set it
// ---------------------------------------------------------------------------

static CUR_TEXTURE: AtomicUsize = AtomicUsize::new(0);
static CUR_FVF: AtomicU32 = AtomicU32::new(0);
static CUR_STREAM_VB: AtomicUsize = AtomicUsize::new(0);
static CUR_STREAM_STRIDE: AtomicU32 = AtomicU32::new(0);
static RS_SRCBLEND: AtomicU32 = AtomicU32::new(0);
static RS_DSTBLEND: AtomicU32 = AtomicU32::new(0);
static RS_ALPHABLEND: AtomicU32 = AtomicU32::new(0);
static RS_TEXFACTOR: AtomicU32 = AtomicU32::new(0);
static TSS_ALPHAOP: AtomicU32 = AtomicU32::new(0);
static TSS_ALPHAARG1: AtomicU32 = AtomicU32::new(0);
static TSS_ALPHAARG2: AtomicU32 = AtomicU32::new(0);

const IDENT: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 1.0,
];

#[derive(Clone, Copy)]
struct Mats {
    world: [f32; 16],
    view: [f32; 16],
    proj: [f32; 16],
    vp: [f32; 4],
}

static MATS: Mutex<Mats> = Mutex::new(Mats {
    world: IDENT,
    view: IDENT,
    proj: IDENT,
    vp: [0.0, 0.0, 800.0, 600.0],
});

static FRAME: AtomicU32 = AtomicU32::new(0);
static AUTO_KEPT: AtomicU32 = AtomicU32::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);
static DEVICE_HOOKED: AtomicBool = AtomicBool::new(false);
/// Guards against our own re-entrant D3D calls (texture locks) being treated as client draws.
static IN_HOOK: AtomicBool = AtomicBool::new(false);
static NEXT_TEX_ID: AtomicU32 = AtomicU32::new(0);

/// Distinct frames written to `draw.log` before automatic capture stops. Enough to cover start-up
/// and the first screen; anything past that is grabbed deliberately with the trigger file.
const AUTO_FRAMES: u32 = 150;
const MAX_TEXTURES: u32 = 8000;

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

static OUT: Mutex<Option<BufWriter<File>>> = Mutex::new(None);
static TEX_IDS: Mutex<Option<HashMap<usize, u32>>> = Mutex::new(None);
static FRAME_HASHES: Mutex<Option<HashSet<u64>>> = Mutex::new(None);
/// Quads accumulated since the last Present.
static PENDING: Mutex<String> = Mutex::new(String::new());
/// A triggered capture in progress: file being written, and how many frames are left.
static ARMED: Mutex<Option<(String, u32)>> = Mutex::new(None);

fn capture_dir() -> String {
    let mut buf = [0u8; 512];
    let n = unsafe { GetEnvironmentVariableA(b"D3DHOOK_DIR\0".as_ptr(), buf.as_mut_ptr(), 512) };
    if n > 0 && (n as usize) < buf.len() {
        return String::from_utf8_lossy(&buf[..n as usize]).to_string();
    }
    // Default relative to the current directory; override with the D3DHOOK_DIR env var.
    "_d3dcap".to_string()
}

/// Diagnostics, written unbuffered so they survive a crash.
fn note(line: &str) {
    let dir = capture_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(format!("{dir}\\hook.log")) {
        let _ = writeln!(f, "{line}");
    }
}

fn out_write(s: &str) {
    if let Ok(mut g) = OUT.lock() {
        if g.is_none() {
            let dir = capture_dir();
            let _ = fs::create_dir_all(&dir);
            let _ = fs::create_dir_all(format!("{dir}\\tex"));
            let _ = fs::create_dir_all(format!("{dir}\\frames"));
            match File::create(format!("{dir}\\draw.log")) {
                Ok(f) => *g = Some(BufWriter::with_capacity(1 << 20, f)),
                Err(_) => return,
            }
        }
        if let Some(w) = g.as_mut() {
            let _ = w.write_all(s.as_bytes());
            let _ = w.flush();
        }
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

// ---------------------------------------------------------------------------
// Vertex format
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct VtxFmt {
    size: usize,
    /// Byte offset of the first texture coordinate pair, if any.
    uv: Option<usize>,
    /// Byte offset of the diffuse colour, if any.
    col: Option<usize>,
    /// True when position is pre-transformed (XYZRHW) - i.e. already in screen pixels.
    rhw: bool,
}

/// Work out where position, colour and UV sit inside a vertex, from the FVF the client set.
fn decode_fvf(fvf: u32) -> Option<VtxFmt> {
    let pos = match fvf & 0x00e {
        0x002 => 12, // XYZ
        0x004 => 16, // XYZRHW
        0x006 => 16, // XYZB1
        0x008 => 20, // XYZB2
        0x00a => 24, // XYZB3
        0x00c => 28, // XYZB4
        0x00e => 32, // XYZB5
        _ => return None,
    };
    let rhw = (fvf & 0x00e) == 0x004;
    let mut off = pos;
    if fvf & 0x010 != 0 {
        off += 12; // normal
    }
    if fvf & 0x020 != 0 {
        off += 4; // point size
    }
    let col = if fvf & 0x040 != 0 {
        let c = off;
        off += 4;
        Some(c)
    } else {
        None
    };
    if fvf & 0x080 != 0 {
        off += 4; // specular
    }
    let texcount = (fvf >> 8) & 0xf;
    let uv = if texcount > 0 { Some(off) } else { None };
    for i in 0..texcount {
        off += match (fvf >> (16 + i * 2)) & 3 {
            0 => 8,  // float2
            1 => 12, // float3
            2 => 16, // float4
            _ => 4,  // float1
        };
    }
    Some(VtxFmt { size: off, uv, col, rhw })
}

/// Fall back to the stride when the FVF is a real shader handle rather than a format code.
fn fmt_from_stride(stride: usize) -> VtxFmt {
    match stride {
        28 => VtxFmt { size: 28, uv: Some(20), col: Some(16), rhw: true },
        24 => VtxFmt { size: 24, uv: Some(16), col: Some(12), rhw: false },
        20 => VtxFmt { size: 20, uv: Some(12), col: None, rhw: false },
        _ => VtxFmt { size: stride.max(8), uv: None, col: None, rhw: false },
    }
}

fn layout_for(stride: usize) -> VtxFmt {
    let fvf = CUR_FVF.load(Ordering::Relaxed);
    if let Some(f) = decode_fvf(fvf) {
        if f.size == stride || stride == 0 {
            return f;
        }
    }
    fmt_from_stride(stride)
}

fn vertex_count(prim_type: u32, prim_count: u32) -> u32 {
    match prim_type {
        1 => prim_count,
        2 => prim_count * 2,
        3 => prim_count + 1,
        4 => prim_count * 3,
        5 | 6 => prim_count + 2,
        _ => 0,
    }
}

/// How many vertices make up one sprite, when the draw is a batch of quads.
fn group_size(prim_type: u32, vcount: u32) -> u32 {
    match prim_type {
        4 if vcount % 6 == 0 => 6, // triangle list: two triangles per sprite
        5 | 6 if vcount == 4 => 4, // a single strip or fan quad
        _ => vcount,
    }
}

// ---------------------------------------------------------------------------
// Screen mapping
// ---------------------------------------------------------------------------

fn mat_mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut r = [0.0f32; 16];
    for i in 0..4 {
        for j in 0..4 {
            let mut s = 0.0;
            for k in 0..4 {
                s += a[i * 4 + k] * b[k * 4 + j];
            }
            r[i * 4 + j] = s;
        }
    }
    r
}

/// The projection the client happens to be using, collapsed into one matrix plus the viewport.
///
/// The client draws sprites as untransformed geometry, so a raw vertex is not a pixel. Doing the
/// transform here means the log speaks in back-buffer pixels and nothing downstream has to know
/// or guess how the client set up its camera.
#[derive(Clone, Copy)]
struct Screen {
    m: [f32; 16],
    vp: [f32; 4],
}

fn current_screen() -> Screen {
    let m = match MATS.lock() {
        Ok(g) => {
            let wv = mat_mul(&g.world, &g.view);
            Screen { m: mat_mul(&wv, &g.proj), vp: g.vp }
        }
        Err(_) => Screen { m: IDENT, vp: [0.0, 0.0, 800.0, 600.0] },
    };
    m
}

impl Screen {
    fn project(&self, x: f32, y: f32, z: f32) -> Option<(f32, f32)> {
        let m = &self.m;
        let cx = x * m[0] + y * m[4] + z * m[8] + m[12];
        let cy = x * m[1] + y * m[5] + z * m[9] + m[13];
        let cw = x * m[3] + y * m[7] + z * m[11] + m[15];
        if !cw.is_finite() || cw.abs() < 1e-9 {
            return None;
        }
        let (w, h) = (self.vp[2], self.vp[3]);
        Some((
            (cx / cw * 0.5 + 0.5) * w + self.vp[0],
            (0.5 - cy / cw * 0.5) * h + self.vp[1],
        ))
    }
}

// ---------------------------------------------------------------------------
// Quad emission
// ---------------------------------------------------------------------------

/// Read one group of vertices and append a `Q` line describing its screen rectangle.
///
/// A sprite is an axis-aligned quad, so its bounding box *is* the sprite: no need to care which
/// corner each vertex is, or how the triangles wind.
unsafe fn emit_group(buf: &mut String, base: *const u8, f: &VtxFmt, n: u32, sc: &Screen, tex: i64) {
    if n == 0 {
        return;
    }
    let (mut x0, mut y0) = (f32::MAX, f32::MAX);
    let (mut x1, mut y1) = (f32::MIN, f32::MIN);
    let (mut u0, mut v0) = (f32::MAX, f32::MAX);
    let (mut u1, mut v1) = (f32::MIN, f32::MIN);
    let mut col: u32 = 0xFFFF_FFFF;
    for i in 0..n as usize {
        let v = base.add(i * f.size);
        let x = (v as *const f32).read_unaligned();
        let y = (v.add(4) as *const f32).read_unaligned();
        let z = (v.add(8) as *const f32).read_unaligned();
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let (sx, sy) = if f.rhw {
            (x, y)
        } else {
            match sc.project(x, y, if z.is_finite() { z } else { 0.0 }) {
                Some(p) => p,
                None => return,
            }
        };
        x0 = x0.min(sx);
        y0 = y0.min(sy);
        x1 = x1.max(sx);
        y1 = y1.max(sy);
        if let Some(o) = f.uv {
            let u = (v.add(o) as *const f32).read_unaligned();
            let t = (v.add(o + 4) as *const f32).read_unaligned();
            if u.is_finite() && t.is_finite() {
                u0 = u0.min(u);
                v0 = v0.min(t);
                u1 = u1.max(u);
                v1 = v1.max(t);
            }
        }
        if i == 0 {
            if let Some(o) = f.col {
                col = (v.add(o) as *const u32).read_unaligned();
            }
        }
    }
    if u0 > u1 {
        u0 = 0.0;
        v0 = 0.0;
        u1 = 1.0;
        v1 = 1.0;
    }
    let _ = writeln!(
        buf,
        "Q t={tex} x0={x0:.2} y0={y0:.2} x1={x1:.2} y1={y1:.2} \
         u0={u0:.5} v0={v0:.5} u1={u1:.5} v1={v1:.5} \
         col={col:08x} ab={} sb={} db={} tf={:08x} aop={} a1={} a2={} rhw={}",
        RS_ALPHABLEND.load(Ordering::Relaxed),
        RS_SRCBLEND.load(Ordering::Relaxed),
        RS_DSTBLEND.load(Ordering::Relaxed),
        RS_TEXFACTOR.load(Ordering::Relaxed),
        TSS_ALPHAOP.load(Ordering::Relaxed),
        TSS_ALPHAARG1.load(Ordering::Relaxed),
        TSS_ALPHAARG2.load(Ordering::Relaxed),
        if f.rhw { 1 } else { 0 },
    );
}

unsafe fn emit_vertices(base: *const u8, f: &VtxFmt, prim_type: u32, vcount: u32) {
    if base.is_null() || vcount == 0 || vcount > 8192 {
        return;
    }
    let sc = current_screen();
    let tex = tex_id_of(CUR_TEXTURE.load(Ordering::Relaxed));
    let mut buf = String::with_capacity(256);
    let g = group_size(prim_type, vcount);
    let mut i = 0;
    while i + g <= vcount {
        emit_group(&mut buf, base.add(i as usize * f.size), f, g, &sc, tex);
        i += g;
    }
    if i < vcount {
        emit_group(&mut buf, base.add(i as usize * f.size), f, vcount - i, &sc, tex);
    }
    if let Ok(mut p) = PENDING.lock() {
        p.push_str(&buf);
    }
}

// ---------------------------------------------------------------------------
// Texture identification
// ---------------------------------------------------------------------------

fn bytes_per_pixel(fmt: u32) -> usize {
    match fmt {
        20 => 3,                // R8G8B8
        21 | 22 => 4,           // A8R8G8B8, X8R8G8B8
        23 | 24 | 25 | 26 => 2, // R5G6B5, X1R5G5B5, A1R5G5B5, A4R4G4B4
        28 | 41 | 50 => 1,      // A8, L8, P8
        _ => 0,                 // compressed or unknown: record but do not dump
    }
}

/// Give each distinct texture pointer a small id. The first time one is seen, save its pixels so a
/// host-side tool can identify it against the sprites `wzui` extracts.
fn tex_id_of(ptr: usize) -> i64 {
    if ptr == 0 {
        return -1;
    }
    let mut g = match TEX_IDS.lock() {
        Ok(g) => g,
        Err(_) => return -2,
    };
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(&id) = map.get(&ptr) {
        return id as i64;
    }
    let id = NEXT_TEX_ID.fetch_add(1, Ordering::Relaxed);
    map.insert(ptr, id);
    drop(g);
    if id < MAX_TEXTURES {
        unsafe { dump_texture(ptr, id) };
    }
    id as i64
}

unsafe fn dump_texture(ptr: usize, id: u32) {
    let obj = ptr as *mut c_void;
    let vt = *(obj as *const *const usize);
    if vt.is_null() {
        return;
    }
    // Only 2D textures. D3DRTYPE_TEXTURE == 3.
    type GetTypeFn = unsafe extern "system" fn(*mut c_void) -> u32;
    let get_type: GetTypeFn = std::mem::transmute(*vt.add(TEX_GET_TYPE));
    if get_type(obj) != 3 {
        out_write(&format!("TEX id={id} ptr={ptr:08x} nottexture\n"));
        return;
    }

    type GetLevelDescFn = unsafe extern "system" fn(*mut c_void, UINT, *mut SurfaceDesc) -> HRESULT;
    let get_desc: GetLevelDescFn = std::mem::transmute(*vt.add(TEX_GET_LEVEL_DESC));
    let mut d = SurfaceDesc::default();
    if get_desc(obj, 0, &mut d) < 0 {
        out_write(&format!("TEX id={id} ptr={ptr:08x} nodesc\n"));
        return;
    }

    let bpp = bytes_per_pixel(d.Format);
    if bpp == 0 || d.Width == 0 || d.Height == 0 || d.Width > 4096 || d.Height > 4096 {
        out_write(&format!(
            "TEX id={id} ptr={ptr:08x} w={} h={} fmt={} pool={} nodump\n",
            d.Width, d.Height, d.Format, d.Pool
        ));
        return;
    }

    type LockRectFn =
        unsafe extern "system" fn(*mut c_void, UINT, *mut LockedRect, *const c_void, DWORD) -> HRESULT;
    type UnlockRectFn = unsafe extern "system" fn(*mut c_void, UINT) -> HRESULT;
    let lock: LockRectFn = std::mem::transmute(*vt.add(TEX_LOCK_RECT));
    let unlock: UnlockRectFn = std::mem::transmute(*vt.add(TEX_UNLOCK_RECT));

    let mut lr = LockedRect { Pitch: 0, pBits: std::ptr::null_mut() };
    // D3DLOCK_READONLY, so a managed texture is not marked dirty by our peeking.
    let hr = lock(obj, 0, &mut lr, std::ptr::null(), 0x10);
    if hr < 0 || lr.pBits.is_null() {
        out_write(&format!(
            "TEX id={id} ptr={ptr:08x} w={} h={} fmt={} pool={} lockfail=0x{hr:08x}\n",
            d.Width, d.Height, d.Format, d.Pool
        ));
        return;
    }

    let row = d.Width as usize * bpp;
    let mut pixels = Vec::with_capacity(row * d.Height as usize);
    for y in 0..d.Height as usize {
        let src = (lr.pBits as *const u8).add(y * lr.Pitch as usize);
        pixels.extend_from_slice(std::slice::from_raw_parts(src, row));
    }
    unlock(obj, 0);

    let hash = fnv1a(&pixels);
    // A tiny header keeps the host tool honest about what it is looking at.
    let mut file = Vec::with_capacity(pixels.len() + 16);
    file.extend_from_slice(b"D3TX");
    file.extend_from_slice(&d.Width.to_le_bytes());
    file.extend_from_slice(&d.Height.to_le_bytes());
    file.extend_from_slice(&d.Format.to_le_bytes());
    file.extend_from_slice(&pixels);
    let _ = fs::write(format!("{}\\tex\\{id}.bin", capture_dir()), &file);

    out_write(&format!(
        "TEX id={id} ptr={ptr:08x} w={} h={} fmt={} pool={} hash={hash:016x}\n",
        d.Width, d.Height, d.Format, d.Pool
    ));
}

// ---------------------------------------------------------------------------
// Device hooks
// ---------------------------------------------------------------------------

macro_rules! real {
    ($slot:ident, $ty:ty) => {
        std::mem::transmute::<usize, $ty>($slot.load(Ordering::Relaxed))
    };
}

type PresentFn =
    unsafe extern "system" fn(*mut c_void, *const c_void, *const c_void, HWND, *const c_void) -> HRESULT;
type EndSceneFn = unsafe extern "system" fn(*mut c_void) -> HRESULT;
type SetTransformFn = unsafe extern "system" fn(*mut c_void, DWORD, *const f32) -> HRESULT;
type SetViewportFn = unsafe extern "system" fn(*mut c_void, *const Viewport8) -> HRESULT;
type SetTextureFn = unsafe extern "system" fn(*mut c_void, DWORD, *mut c_void) -> HRESULT;
type SetRenderStateFn = unsafe extern "system" fn(*mut c_void, DWORD, DWORD) -> HRESULT;
type SetTssFn = unsafe extern "system" fn(*mut c_void, DWORD, DWORD, DWORD) -> HRESULT;
type SetVertexShaderFn = unsafe extern "system" fn(*mut c_void, DWORD) -> HRESULT;
type SetStreamSourceFn = unsafe extern "system" fn(*mut c_void, UINT, *mut c_void, UINT) -> HRESULT;
type DrawPrimitiveFn = unsafe extern "system" fn(*mut c_void, u32, UINT, UINT) -> HRESULT;
type DrawIndexedPrimitiveFn =
    unsafe extern "system" fn(*mut c_void, u32, UINT, UINT, UINT, UINT) -> HRESULT;
type DrawPrimitiveUpFn =
    unsafe extern "system" fn(*mut c_void, u32, UINT, *const c_void, UINT) -> HRESULT;
type DrawIndexedPrimitiveUpFn = unsafe extern "system" fn(
    *mut c_void,
    u32,
    UINT,
    UINT,
    UINT,
    *const c_void,
    u32,
    *const c_void,
    UINT,
) -> HRESULT;

unsafe extern "system" fn hk_set_transform(dev: *mut c_void, state: DWORD, m: *const f32) -> HRESULT {
    if !m.is_null() {
        let mut v = [0.0f32; 16];
        std::ptr::copy_nonoverlapping(m, v.as_mut_ptr(), 16);
        if let Ok(mut g) = MATS.lock() {
            match state {
                D3DTS_WORLD => g.world = v,
                D3DTS_VIEW => g.view = v,
                D3DTS_PROJECTION => g.proj = v,
                _ => {}
            }
        }
    }
    real!(REAL_SET_TRANSFORM, SetTransformFn)(dev, state, m)
}

unsafe extern "system" fn hk_set_viewport(dev: *mut c_void, vp: *const Viewport8) -> HRESULT {
    if !vp.is_null() {
        let v = *vp;
        if let Ok(mut g) = MATS.lock() {
            g.vp = [v.X as f32, v.Y as f32, v.Width as f32, v.Height as f32];
        }
    }
    real!(REAL_SET_VIEWPORT, SetViewportFn)(dev, vp)
}

unsafe extern "system" fn hk_set_texture(dev: *mut c_void, stage: DWORD, tex: *mut c_void) -> HRESULT {
    if stage == 0 {
        CUR_TEXTURE.store(tex as usize, Ordering::Relaxed);
        // Save the pixels here rather than at draw time, so the read-back never happens in the
        // middle of a draw call.
        if !tex.is_null() && !IN_HOOK.swap(true, Ordering::SeqCst) {
            tex_id_of(tex as usize);
            IN_HOOK.store(false, Ordering::SeqCst);
        }
    }
    real!(REAL_SET_TEXTURE, SetTextureFn)(dev, stage, tex)
}

unsafe extern "system" fn hk_set_render_state(dev: *mut c_void, state: DWORD, value: DWORD) -> HRESULT {
    match state {
        D3DRS_SRCBLEND => RS_SRCBLEND.store(value, Ordering::Relaxed),
        D3DRS_DESTBLEND => RS_DSTBLEND.store(value, Ordering::Relaxed),
        D3DRS_ALPHABLENDENABLE => RS_ALPHABLEND.store(value, Ordering::Relaxed),
        D3DRS_TEXTUREFACTOR => RS_TEXFACTOR.store(value, Ordering::Relaxed),
        _ => {}
    }
    real!(REAL_SET_RENDER_STATE, SetRenderStateFn)(dev, state, value)
}

unsafe extern "system" fn hk_set_tss(dev: *mut c_void, stage: DWORD, ty: DWORD, value: DWORD) -> HRESULT {
    if stage == 0 {
        match ty {
            5 => TSS_ALPHAOP.store(value, Ordering::Relaxed),
            6 => TSS_ALPHAARG1.store(value, Ordering::Relaxed),
            7 => TSS_ALPHAARG2.store(value, Ordering::Relaxed),
            _ => {}
        }
    }
    real!(REAL_SET_TSS, SetTssFn)(dev, stage, ty, value)
}

unsafe extern "system" fn hk_set_vertex_shader(dev: *mut c_void, handle: DWORD) -> HRESULT {
    CUR_FVF.store(handle, Ordering::Relaxed);
    real!(REAL_SET_VERTEX_SHADER, SetVertexShaderFn)(dev, handle)
}

unsafe extern "system" fn hk_set_stream_source(
    dev: *mut c_void,
    stream: UINT,
    vb: *mut c_void,
    stride: UINT,
) -> HRESULT {
    if stream == 0 {
        CUR_STREAM_VB.store(vb as usize, Ordering::Relaxed);
        CUR_STREAM_STRIDE.store(stride, Ordering::Relaxed);
    }
    real!(REAL_SET_STREAM_SOURCE, SetStreamSourceFn)(dev, stream, vb, stride)
}

unsafe extern "system" fn hk_draw_primitive_up(
    dev: *mut c_void,
    prim_type: u32,
    prim_count: UINT,
    data: *const c_void,
    stride: UINT,
) -> HRESULT {
    if capturing() {
        let f = layout_for(stride as usize);
        emit_vertices(data as *const u8, &f, prim_type, vertex_count(prim_type, prim_count));
    }
    real!(REAL_DRAW_PRIMITIVE_UP, DrawPrimitiveUpFn)(dev, prim_type, prim_count, data, stride)
}

unsafe extern "system" fn hk_draw_indexed_primitive_up(
    dev: *mut c_void,
    prim_type: u32,
    min_index: UINT,
    num_vertices: UINT,
    prim_count: UINT,
    indices: *const c_void,
    index_fmt: u32,
    vertices: *const c_void,
    stride: UINT,
) -> HRESULT {
    if capturing() {
        let f = layout_for(stride as usize);
        // The index buffer only reorders vertices inside the declared range, so bounding that
        // range gives the same answer as following the indices and cannot walk off the buffer.
        emit_vertices(
            (vertices as *const u8).add(min_index as usize * f.size),
            &f,
            prim_type,
            num_vertices,
        );
    }
    real!(REAL_DRAW_INDEXED_PRIMITIVE_UP, DrawIndexedPrimitiveUpFn)(
        dev, prim_type, min_index, num_vertices, prim_count, indices, index_fmt, vertices, stride,
    )
}

/// Read vertices back out of the bound vertex buffer, for the non-UP draw paths.
unsafe fn with_stream_vertices(first: UINT, count: UINT, prim_type: u32) {
    let vb = CUR_STREAM_VB.load(Ordering::Relaxed);
    let stride = CUR_STREAM_STRIDE.load(Ordering::Relaxed) as usize;
    if vb == 0 || stride == 0 || count == 0 || count > 8192 {
        return;
    }
    let obj = vb as *mut c_void;
    let vt = *(obj as *const *const usize);
    if vt.is_null() {
        return;
    }
    type LockFn = unsafe extern "system" fn(*mut c_void, UINT, UINT, *mut *mut u8, DWORD) -> HRESULT;
    type UnlockFn = unsafe extern "system" fn(*mut c_void) -> HRESULT;
    let lock: LockFn = std::mem::transmute(*vt.add(VB_LOCK));
    let unlock: UnlockFn = std::mem::transmute(*vt.add(VB_UNLOCK));
    let mut p: *mut u8 = std::ptr::null_mut();
    if lock(obj, (first as usize * stride) as UINT, (count as usize * stride) as UINT, &mut p, 0x10) < 0
        || p.is_null()
    {
        return;
    }
    let f = layout_for(stride);
    emit_vertices(p, &f, prim_type, count);
    unlock(obj);
}

unsafe extern "system" fn hk_draw_primitive(
    dev: *mut c_void,
    prim_type: u32,
    start: UINT,
    count: UINT,
) -> HRESULT {
    if capturing() {
        with_stream_vertices(start, vertex_count(prim_type, count), prim_type);
    }
    real!(REAL_DRAW_PRIMITIVE, DrawPrimitiveFn)(dev, prim_type, start, count)
}

unsafe extern "system" fn hk_draw_indexed_primitive(
    dev: *mut c_void,
    prim_type: u32,
    min_index: UINT,
    num_vertices: UINT,
    start_index: UINT,
    prim_count: UINT,
) -> HRESULT {
    if capturing() {
        with_stream_vertices(min_index, num_vertices, prim_type);
    }
    real!(REAL_DRAW_INDEXED_PRIMITIVE, DrawIndexedPrimitiveFn)(
        dev, prim_type, min_index, num_vertices, start_index, prim_count,
    )
}

unsafe extern "system" fn hk_end_scene(dev: *mut c_void) -> HRESULT {
    if let Ok(mut p) = PENDING.lock() {
        p.push_str("SCENE\n");
    }
    real!(REAL_END_SCENE, EndSceneFn)(dev)
}

/// Whether this draw is worth recording at all: skip once automatic capture is done and nothing
/// has been armed, so a long session costs almost nothing.
fn capturing() -> bool {
    if IN_HOOK.load(Ordering::Relaxed) {
        return false;
    }
    if AUTO_KEPT.load(Ordering::Relaxed) < AUTO_FRAMES {
        return true;
    }
    matches!(ARMED.lock().as_deref(), Ok(Some(_)))
}

/// A capture is asked for by writing `<label> [frames]` into a file named `capture` in the capture
/// directory. Doing it through the filesystem rather than a hotkey means a capture can be driven
/// from a script, in step with whatever is being done to the client.
fn poll_trigger() {
    let dir = capture_dir();
    let path = format!("{dir}\\capture");
    let Ok(body) = fs::read_to_string(&path) else { return };
    let _ = fs::remove_file(&path);
    let mut it = body.split_whitespace();
    let Some(label) = it.next() else { return };
    let label: String = label.chars().filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect();
    if label.is_empty() {
        return;
    }
    let frames: u32 = it.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let file = format!("{dir}\\frames\\{label}.log");
    let _ = fs::create_dir_all(format!("{dir}\\frames"));
    let _ = fs::write(&file, b"");
    if let Ok(mut g) = ARMED.lock() {
        *g = Some((file, frames.clamp(1, 3000)));
    }
    note(&format!("capture armed: {label} for {frames} frame(s)"));
}

unsafe extern "system" fn hk_present(
    dev: *mut c_void,
    src: *const c_void,
    dst: *const c_void,
    hwnd: HWND,
    dirty: *const c_void,
) -> HRESULT {
    let n = FRAME.fetch_add(1, Ordering::Relaxed);
    let t = now_ms();
    poll_trigger();

    let body = match PENDING.lock() {
        Ok(mut p) => std::mem::take(&mut *p),
        Err(_) => String::new(),
    };

    if !body.is_empty() {
        let quads = body.lines().filter(|l| l.starts_with("Q ")).count();
        let armed = match ARMED.lock() {
            Ok(mut g) => match g.take() {
                Some((file, left)) => {
                    if left > 1 {
                        *g = Some((file.clone(), left - 1));
                    } else {
                        note(&format!("capture finished: {file}"));
                    }
                    Some(file)
                }
                None => None,
            },
            Err(_) => None,
        };
        if let Some(file) = armed {
            // Triggered captures keep every frame, so an animation's timing survives.
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&file) {
                let _ = writeln!(f, "FRAME {n} t={t:.2} quads={quads}");
                let _ = f.write_all(body.as_bytes());
            }
        } else if AUTO_KEPT.load(Ordering::Relaxed) < AUTO_FRAMES {
            // Most frames repeat exactly, so keeping only novel ones turns start-up into one
            // record per distinct screen state instead of one per refresh.
            let h = fnv1a(body.as_bytes());
            let novel = match FRAME_HASHES.lock() {
                Ok(mut g) => g.get_or_insert_with(HashSet::new).insert(h),
                Err(_) => true,
            };
            if novel {
                let kept = AUTO_KEPT.fetch_add(1, Ordering::Relaxed);
                out_write(&format!("FRAME {n} t={t:.2} kept={kept} quads={quads} hash={h:016x}\n"));
                out_write(&body);
            }
        }
    }
    real!(REAL_PRESENT, PresentFn)(dev, src, dst, hwnd, dirty)
}

// ---------------------------------------------------------------------------
// CreateDevice hook - where the client's real device is caught
// ---------------------------------------------------------------------------

type CreateDeviceFn = unsafe extern "system" fn(
    *mut c_void,
    UINT,
    u32,
    HWND,
    DWORD,
    *mut PresentParams,
    *mut *mut c_void,
) -> HRESULT;

unsafe fn patch(vtable: *mut usize, slot: usize, new: usize) -> usize {
    let entry = vtable.add(slot);
    let mut old_prot: DWORD = 0;
    VirtualProtect(entry as *mut c_void, 4, PAGE_READWRITE, &mut old_prot);
    let prev = *entry;
    *entry = new;
    VirtualProtect(entry as *mut c_void, 4, old_prot, &mut old_prot);
    prev
}

unsafe fn hook_device(device: *mut c_void) {
    if DEVICE_HOOKED.swap(true, Ordering::SeqCst) {
        note("device already hooked, skipping");
        return;
    }
    let vt = *(device as *mut *mut usize);
    note(&format!("client device {:08x}, vtable {:08x}", device as usize, vt as usize));

    macro_rules! hook {
        ($slot:expr, $save:ident, $f:ident) => {
            $save.store(patch(vt, $slot, $f as *const () as usize), Ordering::SeqCst);
        };
    }
    hook!(DEV_PRESENT, REAL_PRESENT, hk_present);
    hook!(DEV_END_SCENE, REAL_END_SCENE, hk_end_scene);
    hook!(DEV_SET_TRANSFORM, REAL_SET_TRANSFORM, hk_set_transform);
    hook!(DEV_SET_VIEWPORT, REAL_SET_VIEWPORT, hk_set_viewport);
    hook!(DEV_SET_TEXTURE, REAL_SET_TEXTURE, hk_set_texture);
    hook!(DEV_SET_RENDER_STATE, REAL_SET_RENDER_STATE, hk_set_render_state);
    hook!(DEV_SET_TEXTURE_STAGE_STATE, REAL_SET_TSS, hk_set_tss);
    hook!(DEV_SET_VERTEX_SHADER, REAL_SET_VERTEX_SHADER, hk_set_vertex_shader);
    hook!(DEV_SET_STREAM_SOURCE, REAL_SET_STREAM_SOURCE, hk_set_stream_source);
    hook!(DEV_DRAW_PRIMITIVE, REAL_DRAW_PRIMITIVE, hk_draw_primitive);
    hook!(DEV_DRAW_INDEXED_PRIMITIVE, REAL_DRAW_INDEXED_PRIMITIVE, hk_draw_indexed_primitive);
    hook!(DEV_DRAW_PRIMITIVE_UP, REAL_DRAW_PRIMITIVE_UP, hk_draw_primitive_up);
    hook!(
        DEV_DRAW_INDEXED_PRIMITIVE_UP,
        REAL_DRAW_INDEXED_PRIMITIVE_UP,
        hk_draw_indexed_primitive_up
    );
    note("device hooks installed");
}

unsafe extern "system" fn hk_create_device(
    d3d: *mut c_void,
    adapter: UINT,
    devtype: u32,
    hwnd: HWND,
    flags: DWORD,
    pp: *mut PresentParams,
    out: *mut *mut c_void,
) -> HRESULT {
    let hr = real!(REAL_CREATE_DEVICE, CreateDeviceFn)(d3d, adapter, devtype, hwnd, flags, pp, out);
    if hr >= 0 && !out.is_null() && !(*out).is_null() {
        if !pp.is_null() {
            let p = *pp;
            // The back buffer size is the client's true render resolution - the frame of
            // reference every coordinate in the log is measured in.
            out_write(&format!(
                "DEVICE backbuffer={}x{} fmt={} windowed={} devtype={} flags={:08x}\n",
                p.BackBufferWidth, p.BackBufferHeight, p.BackBufferFormat, p.Windowed, devtype, flags
            ));
            if let Ok(mut g) = MATS.lock() {
                g.vp = [0.0, 0.0, p.BackBufferWidth as f32, p.BackBufferHeight as f32];
            }
            note(&format!(
                "CreateDevice backbuffer={}x{} windowed={} devtype={} flags={flags:08x}",
                p.BackBufferWidth, p.BackBufferHeight, p.Windowed, devtype
            ));
        }
        hook_device(*out);
    } else {
        note(&format!("CreateDevice failed hr=0x{hr:08x}"));
    }
    hr
}

// ---------------------------------------------------------------------------
// Installation
// ---------------------------------------------------------------------------

unsafe fn install() -> bool {
    let d3d8 = LoadLibraryA(b"d3d8.dll\0".as_ptr());
    if d3d8.is_null() {
        note("d3d8.dll could not be loaded");
        return false;
    }
    let create = GetProcAddress(d3d8, b"Direct3DCreate8\0".as_ptr());
    if create.is_null() {
        note("Direct3DCreate8 not found");
        return false;
    }
    type Create8 = unsafe extern "system" fn(UINT) -> *mut c_void;
    let create: Create8 = std::mem::transmute(create);
    // Our own IDirect3D8, kept alive for the life of the process: it is only a handle on the
    // vtable, which is shared with the one the client will make.
    let d3d = create(220); // D3D_SDK_VERSION for DX8.1
    if d3d.is_null() {
        note("Direct3DCreate8 returned null");
        return false;
    }
    let vt = *(d3d as *mut *mut usize);
    note(&format!("IDirect3D8 {:08x}, vtable {:08x}", d3d as usize, vt as usize));

    REAL_CREATE_DEVICE.store(
        patch(vt, D3D8_CREATE_DEVICE, hk_create_device as *const () as usize),
        Ordering::SeqCst,
    );
    note("CreateDevice hooked; waiting for the client to make its device");
    true
}

extern "system" fn worker(_: *mut c_void) -> DWORD {
    unsafe {
        note(&format!("--- d3dhook attached to pid {}", GetCurrentProcessId()));
        let ok = install();
        // The injector waits for this before letting the client's main thread run, so the hook is
        // guaranteed to be in place before CreateDevice is called.
        let _ = fs::write(format!("{}\\ready", capture_dir()), if ok { b"1" } else { b"0" });
        if !ok {
            note("install failed");
        }
    }
    0
}

#[no_mangle]
pub extern "system" fn DllMain(_h: HMODULE, reason: DWORD, _r: *mut c_void) -> i32 {
    if reason == 1 && !INSTALLED.swap(true, Ordering::SeqCst) {
        // The work has to happen off the loader lock, because it calls LoadLibrary.
        unsafe {
            let mut id: DWORD = 0;
            CreateThread(std::ptr::null_mut(), 0, worker, std::ptr::null_mut(), 0, &mut id);
        }
    }
    1
}
