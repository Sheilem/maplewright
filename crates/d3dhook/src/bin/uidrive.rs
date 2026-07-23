//! Drive the hooked client through its screens, triggering captures along the way.
//!
//! Walking the UI by hand does not scale: there are three front-end screens and then a dozen
//! in-game windows, each of which wants its own capture, and any change to the hook means doing
//! the whole walk again. A script makes a capture session repeatable and reviewable.
//!
//!   uidrive <script> [pid]
//!
//! Commands, one per line, `#` starts a comment:
//!
//! ```text
//!   find <exe>         locate the client window by process name (default 1997.exe)
//!   focus              bring it to the foreground - input goes to the foreground window
//!   wait <ms>          sleep
//!   cap <label> [n]    ask the hook for a capture of the next n frames into frames/<label>.log
//!   text <string>      type it
//!   key <name|vk>      press and release one key
//!   click <x> <y>      left click, in client-area pixels
//!   move <x> <y>       move the pointer there without clicking
//!   shot <name>        save the client area to shots/<name>.bmp
//! ```
//!
//! `shot` matters as much as `cap`: it is the picture the draw list is supposed to describe, so
//! any disagreement between our renderer and the original has a reference to be judged against.
//!
//! `cap` returns immediately and the capture runs over the following frames, so putting it before
//! a `click` records what the click does, animation and all.

#![allow(non_snake_case)]

use std::ffi::c_void;

type HWND = *mut c_void;
type DWORD = u32;

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(cb: extern "system" fn(HWND, isize) -> i32, param: isize) -> i32;
    fn GetWindowThreadProcessId(h: HWND, pid: *mut DWORD) -> DWORD;
    fn IsWindowVisible(h: HWND) -> i32;
    fn GetClientRect(h: HWND, r: *mut Rect) -> i32;
    fn ClientToScreen(h: HWND, p: *mut Point) -> i32;
    fn SetForegroundWindow(h: HWND) -> i32;
    fn ShowWindow(h: HWND, cmd: i32) -> i32;
    fn SetCursorPos(x: i32, y: i32) -> i32;
    fn SendInput(n: u32, inputs: *const InputRaw, size: i32) -> u32;
    fn MapVirtualKeyA(code: u32, map_type: u32) -> u32;
    fn VkKeyScanA(ch: i8) -> i16;
}

#[link(name = "user32")]
extern "system" {
    fn GetDC(h: HWND) -> *mut c_void;
    fn ReleaseDC(h: HWND, dc: *mut c_void) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(dc: *mut c_void) -> *mut c_void;
    fn CreateCompatibleBitmap(dc: *mut c_void, w: i32, h: i32) -> *mut c_void;
    fn SelectObject(dc: *mut c_void, obj: *mut c_void) -> *mut c_void;
    fn BitBlt(dst: *mut c_void, x: i32, y: i32, w: i32, h: i32, src: *mut c_void, sx: i32, sy: i32, rop: DWORD) -> i32;
    fn GetDIBits(dc: *mut c_void, bmp: *mut c_void, start: u32, lines: u32, bits: *mut u8, bi: *mut BitmapInfoHeader, usage: u32) -> i32;
    fn DeleteObject(obj: *mut c_void) -> i32;
    fn DeleteDC(dc: *mut c_void) -> i32;
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_ppm: i32,
    y_ppm: i32,
    clr_used: u32,
    clr_important: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn Sleep(ms: DWORD);
    fn CreateToolhelp32Snapshot(flags: DWORD, pid: DWORD) -> *mut c_void;
    fn Process32First(snap: *mut c_void, e: *mut ProcessEntry) -> i32;
    fn Process32Next(snap: *mut c_void, e: *mut ProcessEntry) -> i32;
    fn CloseHandle(h: *mut c_void) -> i32;
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

/// `INPUT` flattened: the union is six DWORDs either way, and packing it by hand avoids needing
/// two struct definitions that must agree on size.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct InputRaw {
    typ: u32,
    d: [u32; 6],
}

#[repr(C)]
struct ProcessEntry {
    dwSize: DWORD,
    cntUsage: DWORD,
    th32ProcessID: DWORD,
    th32DefaultHeapID: usize,
    th32ModuleID: DWORD,
    cntThreads: DWORD,
    th32ParentProcessID: DWORD,
    pcPriClassBase: i32,
    dwFlags: DWORD,
    szExeFile: [u8; 260],
}

const INPUT_MOUSE: u32 = 0;
const INPUT_KEYBOARD: u32 = 1;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const KEYEVENTF_SCANCODE: u32 = 0x0008;
const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;

static mut WANT_PID: DWORD = 0;
static mut FOUND: HWND = std::ptr::null_mut();

extern "system" fn enum_cb(h: HWND, _: isize) -> i32 {
    unsafe {
        let mut pid: DWORD = 0;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == WANT_PID && IsWindowVisible(h) != 0 {
            let mut r = Rect::default();
            GetClientRect(h, &mut r);
            // The client makes helper windows too; the render window is the big one.
            if r.right - r.left >= 640 && r.bottom - r.top >= 480 {
                FOUND = h;
                return 0;
            }
        }
        1
    }
}

fn find_pid(name: &str) -> Option<DWORD> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(0x02, 0);
        if snap as isize == -1 {
            return None;
        }
        let mut e: ProcessEntry = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<ProcessEntry>() as DWORD;
        let mut ok = Process32First(snap, &mut e);
        let mut best = None;
        while ok != 0 {
            let end = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            if String::from_utf8_lossy(&e.szExeFile[..end]).eq_ignore_ascii_case(name) {
                best = Some(e.th32ProcessID);
            }
            ok = Process32Next(snap, &mut e);
        }
        CloseHandle(snap);
        best
    }
}

fn find_window(pid: DWORD) -> HWND {
    unsafe {
        WANT_PID = pid;
        FOUND = std::ptr::null_mut();
        EnumWindows(enum_cb, 0);
        FOUND
    }
}

fn send(inputs: &[InputRaw]) {
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<InputRaw>() as i32,
        );
    }
}

/// Press a virtual key, sending the scancode alongside it.
///
/// The client reads some input through DirectInput, which sees scancodes and ignores anything
/// injected as a bare virtual key, so both have to be present.
fn key(vk: u32, up: bool) -> InputRaw {
    let scan = unsafe { MapVirtualKeyA(vk, 0) };
    let mut i = InputRaw { typ: INPUT_KEYBOARD, ..Default::default() };
    i.d[0] = (vk & 0xFFFF) | (scan << 16);
    i.d[1] = KEYEVENTF_SCANCODE | if up { KEYEVENTF_KEYUP } else { 0 };
    i
}

fn tap(vk: u32) {
    send(&[key(vk, false)]);
    unsafe { Sleep(30) };
    send(&[key(vk, true)]);
    unsafe { Sleep(30) };
}

fn type_text(s: &str) {
    for ch in s.chars() {
        if !ch.is_ascii() {
            continue;
        }
        let vks = unsafe { VkKeyScanA(ch as i8) };
        if vks == -1 {
            continue;
        }
        let vk = (vks & 0xFF) as u32;
        let shift = (vks >> 8) & 1 != 0;
        if shift {
            send(&[key(0x10, false)]); // VK_SHIFT
        }
        tap(vk);
        if shift {
            send(&[key(0x10, true)]);
        }
    }
}

fn vk_of(name: &str) -> Option<u32> {
    if let Ok(n) = name.parse::<u32>() {
        return Some(n);
    }
    Some(match name.to_ascii_lowercase().as_str() {
        "tab" => 0x09,
        "enter" | "return" => 0x0D,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "backspace" => 0x08,
        s if s.len() == 1 => {
            let c = s.chars().next().unwrap().to_ascii_uppercase();
            if c.is_ascii_alphanumeric() {
                c as u32
            } else {
                return None;
            }
        }
        _ => return None,
    })
}

fn capture_dir() -> String {
    std::env::var("D3DHOOK_DIR").unwrap_or_else(|_| "_d3dcap".into())
}

/// Copy the client's client-area off the screen into a 24-bit BMP.
///
/// It has to come from the desktop DC rather than the window's own: the client renders through
/// Direct3D, and blitting a D3D window's DC gives back nothing.
fn screenshot(origin: Point, w: i32, h: i32, path: &str) -> Result<(), String> {
    if w <= 0 || h <= 0 {
        return Err("window has no size".into());
    }
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp);
        BitBlt(mem, 0, 0, w, h, screen, origin.x, origin.y, 0x00CC_0020); // SRCCOPY
        SelectObject(mem, old);

        let stride = ((w * 3 + 3) / 4 * 4) as usize;
        let mut bits = vec![0u8; stride * h as usize];
        let mut bi = BitmapInfoHeader {
            size: 40,
            width: w,
            height: h, // positive: rows bottom-up, which is what BMP wants anyway
            planes: 1,
            bit_count: 24,
            ..Default::default()
        };
        let got = GetDIBits(mem, bmp, 0, h as u32, bits.as_mut_ptr(), &mut bi, 0);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
        if got == 0 {
            return Err("GetDIBits failed".into());
        }

        let mut file = Vec::with_capacity(54 + bits.len());
        file.extend_from_slice(b"BM");
        file.extend_from_slice(&((54 + bits.len()) as u32).to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&54u32.to_le_bytes());
        file.extend_from_slice(&40u32.to_le_bytes());
        file.extend_from_slice(&w.to_le_bytes());
        file.extend_from_slice(&h.to_le_bytes());
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&24u16.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(&(bits.len() as u32).to_le_bytes());
        file.extend_from_slice(&[0u8; 16]);
        file.extend_from_slice(&bits);
        std::fs::write(path, &file).map_err(|e| e.to_string())
    }
}

fn trigger(label: &str, frames: u32) {
    let path = format!("{}\\capture", capture_dir());
    // The hook consumes and deletes this on its next Present.
    let _ = std::fs::write(&path, format!("{label} {frames}"));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(script_path) = args.first() else {
        eprintln!("usage: uidrive <script> [pid]");
        std::process::exit(2);
    };
    let script = match std::fs::read_to_string(script_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot read {script_path}: {e}");
            std::process::exit(1);
        }
    };

    let mut pid: DWORD = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut hwnd: HWND = std::ptr::null_mut();
    let mut origin = Point::default();

    for (n, raw) in script.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let cmd = parts.next().unwrap();
        let rest: Vec<&str> = parts.collect();
        let num = |i: usize| -> i32 { rest.get(i).and_then(|s| s.parse().ok()).unwrap_or(0) };

        match cmd {
            "find" => {
                let exe = rest.first().copied().unwrap_or("1997.exe");
                if pid == 0 {
                    pid = match find_pid(exe) {
                        Some(p) => p,
                        None => {
                            eprintln!("line {}: {exe} is not running", n + 1);
                            std::process::exit(1);
                        }
                    };
                }
                // The window does not exist the instant the process does; give it a while.
                for _ in 0..200 {
                    hwnd = find_window(pid);
                    if !hwnd.is_null() {
                        break;
                    }
                    unsafe { Sleep(100) };
                }
                if hwnd.is_null() {
                    eprintln!("line {}: no render window for pid {pid}", n + 1);
                    std::process::exit(1);
                }
                unsafe {
                    let mut p = Point::default();
                    ClientToScreen(hwnd, &mut p);
                    origin = p;
                    let mut r = Rect::default();
                    GetClientRect(hwnd, &mut r);
                    println!(
                        "window {:08x} pid {pid} client {}x{} at {},{}",
                        hwnd as usize,
                        r.right - r.left,
                        r.bottom - r.top,
                        p.x,
                        p.y
                    );
                }
            }
            "focus" => unsafe {
                ShowWindow(hwnd, 9); // SW_RESTORE
                SetForegroundWindow(hwnd);
                Sleep(300);
                // Its position can change when it is brought forward.
                let mut p = Point::default();
                ClientToScreen(hwnd, &mut p);
                origin = p;
            },
            "wait" => unsafe { Sleep(num(0).max(0) as u32) },
            "cap" => {
                let label = rest.first().copied().unwrap_or("cap");
                let frames = rest.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
                trigger(label, frames);
                println!("  cap {label} x{frames}");
            }
            "shot" => {
                let name = rest.first().copied().unwrap_or("shot");
                let dir = format!("{}\\shots", capture_dir());
                let _ = std::fs::create_dir_all(&dir);
                let mut r = Rect::default();
                unsafe { GetClientRect(hwnd, &mut r) };
                let path = format!("{dir}\\{name}.bmp");
                match screenshot(origin, r.right - r.left, r.bottom - r.top, &path) {
                    Ok(()) => println!("  shot {name}"),
                    Err(e) => eprintln!("line {}: shot failed: {e}", n + 1),
                }
            }
            "text" => type_text(&rest.join(" ")),
            "key" => match vk_of(rest.first().copied().unwrap_or("")) {
                Some(vk) => tap(vk),
                None => eprintln!("line {}: unknown key", n + 1),
            },
            "move" | "click" => unsafe {
                let (x, y) = (origin.x + num(0), origin.y + num(1));
                SetCursorPos(x, y);
                Sleep(60);
                if cmd == "click" {
                    let mut down = InputRaw { typ: INPUT_MOUSE, ..Default::default() };
                    down.d[3] = MOUSEEVENTF_LEFTDOWN;
                    let mut up = InputRaw { typ: INPUT_MOUSE, ..Default::default() };
                    up.d[3] = MOUSEEVENTF_LEFTUP;
                    send(&[down]);
                    Sleep(50);
                    send(&[up]);
                    Sleep(60);
                }
                println!("  {cmd} {} {}", num(0), num(1));
            },
            _ => eprintln!("line {}: unknown command {cmd}", n + 1),
        }
    }
    println!("script done");
}
