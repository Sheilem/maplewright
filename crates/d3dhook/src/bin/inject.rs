//! Put `d3dhook.dll` into the client.
//!
//! Two modes:
//!
//! ```text
//!   inject <dll> --launch <exe> [args...]   start the client with the hook already in place
//!   inject <dll> [process name | pid]       attach to a client that is already running
//! ```
//!
//! **Launch is the one that works.** The hook has to patch `IDirect3D8::CreateDevice` before the
//! client calls it, and the client calls it within a second of starting - so attaching afterwards
//! is a race we lose every time. Launching creates the process suspended, injects while nothing is
//! running, waits for the DLL to report its hooks are in, and only then lets the main thread go.
//! Attach mode is kept for poking at a live process, not for capture.
//!
//! This must itself be a 32-bit binary, because the client is: a 64-bit process cannot hand a
//! WOW64 process a usable `kernel32` address.

#![allow(non_snake_case)]

use std::ffi::c_void;
use std::path::Path;

type HANDLE = *mut c_void;
type DWORD = u32;

#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(access: DWORD, inherit: i32, pid: DWORD) -> HANDLE;
    fn VirtualAllocEx(p: HANDLE, addr: *mut c_void, size: usize, typ: DWORD, prot: DWORD) -> *mut c_void;
    fn WriteProcessMemory(p: HANDLE, addr: *mut c_void, buf: *const c_void, n: usize, written: *mut usize) -> i32;
    fn CreateRemoteThread(p: HANDLE, sa: *mut c_void, stack: usize, start: *mut c_void, param: *mut c_void, flags: DWORD, id: *mut DWORD) -> HANDLE;
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(m: *mut c_void, name: *const u8) -> *mut c_void;
    fn WaitForSingleObject(h: HANDLE, ms: DWORD) -> DWORD;
    fn GetExitCodeThread(h: HANDLE, code: *mut DWORD) -> i32;
    fn CloseHandle(h: HANDLE) -> i32;
    fn GetLastError() -> DWORD;
    fn CreateToolhelp32Snapshot(flags: DWORD, pid: DWORD) -> HANDLE;
    fn Process32First(snap: HANDLE, e: *mut ProcessEntry) -> i32;
    fn Process32Next(snap: HANDLE, e: *mut ProcessEntry) -> i32;
    fn CreateProcessA(
        app: *const u8,
        cmdline: *mut u8,
        proc_attrs: *mut c_void,
        thread_attrs: *mut c_void,
        inherit: i32,
        flags: DWORD,
        env: *mut c_void,
        cwd: *const u8,
        si: *mut StartupInfoA,
        pi: *mut ProcessInformation,
    ) -> i32;
    fn ResumeThread(h: HANDLE) -> DWORD;
    fn TerminateProcess(h: HANDLE, code: DWORD) -> i32;
    fn Sleep(ms: DWORD);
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

#[repr(C)]
struct StartupInfoA {
    cb: DWORD,
    lpReserved: *mut u8,
    lpDesktop: *mut u8,
    lpTitle: *mut u8,
    dwX: DWORD,
    dwY: DWORD,
    dwXSize: DWORD,
    dwYSize: DWORD,
    dwXCountChars: DWORD,
    dwYCountChars: DWORD,
    dwFillAttribute: DWORD,
    dwFlags: DWORD,
    wShowWindow: u16,
    cbReserved2: u16,
    lpReserved2: *mut u8,
    hStdInput: HANDLE,
    hStdOutput: HANDLE,
    hStdError: HANDLE,
}

#[repr(C)]
struct ProcessInformation {
    hProcess: HANDLE,
    hThread: HANDLE,
    dwProcessId: DWORD,
    dwThreadId: DWORD,
}

const PROCESS_ALL_ACCESS: DWORD = 0x1F0FFF;
const MEM_COMMIT_RESERVE: DWORD = 0x1000 | 0x2000;
const PAGE_READWRITE: DWORD = 0x04;
const TH32CS_SNAPPROCESS: DWORD = 0x02;
const CREATE_SUSPENDED: DWORD = 0x0000_0004;

fn find_pid(name: &str) -> Option<DWORD> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap as isize == -1 {
            return None;
        }
        let mut e: ProcessEntry = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<ProcessEntry>() as DWORD;
        let mut ok = Process32First(snap, &mut e);
        while ok != 0 {
            let end = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let exe = String::from_utf8_lossy(&e.szExeFile[..end]).to_string();
            if exe.eq_ignore_ascii_case(name) {
                CloseHandle(snap);
                return Some(e.th32ProcessID);
            }
            ok = Process32Next(snap, &mut e);
        }
        CloseHandle(snap);
        None
    }
}

/// Write the DLL path into the target and run `LoadLibraryA` on it there.
///
/// This works on a suspended process too: the remote thread runs the loader's own init first, so
/// by the time it reaches `LoadLibraryA` the process is ready to take a DLL - while the client's
/// main thread has still not executed a single instruction.
unsafe fn load_dll_in(h: HANDLE, dll: &str) -> Result<DWORD, String> {
    let mut path = dll.as_bytes().to_vec();
    path.push(0);
    let remote = VirtualAllocEx(h, std::ptr::null_mut(), path.len(), MEM_COMMIT_RESERVE, PAGE_READWRITE);
    if remote.is_null() {
        return Err(format!("VirtualAllocEx failed ({})", GetLastError()));
    }
    let mut written = 0usize;
    if WriteProcessMemory(h, remote, path.as_ptr() as *const c_void, path.len(), &mut written) == 0 {
        return Err(format!("WriteProcessMemory failed ({})", GetLastError()));
    }
    // kernel32 sits at the same address in every process of the same bitness, so our own
    // LoadLibraryA address is valid in the target.
    let k32 = GetModuleHandleA(b"kernel32.dll\0".as_ptr());
    let load = GetProcAddress(k32, b"LoadLibraryA\0".as_ptr());
    if load.is_null() {
        return Err("LoadLibraryA not found".into());
    }
    let mut tid: DWORD = 0;
    let th = CreateRemoteThread(h, std::ptr::null_mut(), 0, load, remote, 0, &mut tid);
    if th.is_null() {
        return Err(format!("CreateRemoteThread failed ({})", GetLastError()));
    }
    WaitForSingleObject(th, 20_000);
    let mut code: DWORD = 0;
    GetExitCodeThread(th, &mut code);
    CloseHandle(th);
    if code == 0 {
        return Err("LoadLibraryA returned NULL - the DLL failed to load in the target".into());
    }
    Ok(code)
}

fn capture_dir() -> String {
    std::env::var("D3DHOOK_DIR").unwrap_or_else(|_| "_d3dcap".into())
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dll = match a.first() {
        Some(d) => d.clone(),
        None => {
            eprintln!("usage: inject <dll> --launch <exe> [args...]");
            eprintln!("       inject <dll> [process name | pid]");
            std::process::exit(2);
        }
    };
    let full = match std::fs::canonicalize(&dll) {
        // Strip the \\?\ prefix canonicalize adds; LoadLibraryA does not want it.
        Ok(p) => p.to_string_lossy().trim_start_matches(r"\\?\").to_string(),
        Err(e) => {
            eprintln!("cannot resolve {dll}: {e}");
            std::process::exit(1);
        }
    };
    println!("dll: {full}");

    if a.get(1).map(|s| s.as_str()) == Some("--launch") {
        let exe = match a.get(2) {
            Some(e) => e.clone(),
            None => {
                eprintln!("--launch needs the client executable path");
                std::process::exit(2);
            }
        };
        launch(&full, &exe, &a[3..]);
    } else {
        let target = a.get(1).cloned().unwrap_or_else(|| "1997.exe".into());
        attach(&full, &target);
    }
}

fn launch(dll: &str, exe: &str, args: &[String]) {
    let exe_path = match std::fs::canonicalize(exe) {
        Ok(p) => p.to_string_lossy().trim_start_matches(r"\\?\").to_string(),
        Err(e) => {
            eprintln!("cannot resolve {exe}: {e}");
            std::process::exit(1);
        }
    };
    // The client loads its WZ files relative to the working directory, so it has to start in its
    // own folder regardless of where this was run from.
    let cwd = Path::new(&exe_path)
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    // The hook's handshake file, removed first so a stale one cannot be mistaken for this run.
    let dir = capture_dir();
    let _ = std::fs::create_dir_all(&dir);
    let ready = format!("{dir}\\ready");
    let _ = std::fs::remove_file(&ready);

    let mut cmdline = format!("\"{exe_path}\"");
    for arg in args {
        cmdline.push(' ');
        cmdline.push_str(arg);
    }
    let mut cmdline = cmdline.into_bytes();
    cmdline.push(0);
    let mut exe_c = exe_path.clone().into_bytes();
    exe_c.push(0);
    let mut cwd_c = cwd.clone().into_bytes();
    cwd_c.push(0);

    println!("launching: {}", String::from_utf8_lossy(&cmdline[..cmdline.len() - 1]));
    println!("cwd: {cwd}");

    unsafe {
        let mut si: StartupInfoA = std::mem::zeroed();
        si.cb = std::mem::size_of::<StartupInfoA>() as DWORD;
        let mut pi: ProcessInformation = std::mem::zeroed();
        let ok = CreateProcessA(
            exe_c.as_ptr(),
            cmdline.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            CREATE_SUSPENDED,
            std::ptr::null_mut(),
            cwd_c.as_ptr(),
            &mut si,
            &mut pi,
        );
        if ok == 0 {
            eprintln!("CreateProcess failed ({})", GetLastError());
            std::process::exit(1);
        }
        println!("created suspended: pid {}", pi.dwProcessId);

        match load_dll_in(pi.hProcess, dll) {
            Ok(base) => println!("injected, module base 0x{base:08x}"),
            Err(e) => {
                eprintln!("{e}");
                TerminateProcess(pi.hProcess, 1);
                std::process::exit(1);
            }
        }

        // Wait for the DLL to say its hooks are installed before the client is allowed to run.
        // Without this the client could reach CreateDevice first and we would be back to
        // capturing nothing.
        let mut waited = 0;
        let state = loop {
            if let Ok(s) = std::fs::read_to_string(&ready) {
                break s.trim().to_string();
            }
            if waited >= 15_000 {
                break String::new();
            }
            Sleep(50);
            waited += 50;
        };
        match state.as_str() {
            "1" => println!("hook ready after {waited} ms"),
            "0" => {
                eprintln!("hook reported install failure - see hook.log");
                TerminateProcess(pi.hProcess, 1);
                std::process::exit(1);
            }
            _ => eprintln!("warning: hook never reported ready; resuming anyway"),
        }

        ResumeThread(pi.hThread);
        println!("resumed. Walk the UI; the capture is in {}", capture_dir());
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
}

fn attach(dll: &str, target: &str) {
    // A numeric argument targets a pid directly. The client can have more than one process of the
    // same name - a small launcher and the actual game - and only one of them renders.
    let pid = match target.parse::<DWORD>() {
        Ok(p) => p,
        Err(_) => match find_pid(target) {
            Some(p) => p,
            None => {
                eprintln!("{target} is not running");
                std::process::exit(1);
            }
        },
    };
    println!("target: {target} pid {pid}");
    unsafe {
        let h = OpenProcess(PROCESS_ALL_ACCESS, 0, pid);
        if h.is_null() {
            eprintln!("OpenProcess failed ({}). Try running as administrator.", GetLastError());
            std::process::exit(1);
        }
        match load_dll_in(h, dll) {
            Ok(base) => println!("injected, module base 0x{base:08x}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        CloseHandle(h);
        eprintln!(
            "note: attaching after the client has made its D3D device captures nothing. \
             Use --launch for capture."
        );
    }
}
