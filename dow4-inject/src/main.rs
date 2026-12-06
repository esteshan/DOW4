//! dow4-inject: injects dow4-reader into DawnOfWar4.exe and talks to it
//! through command files in the runtime directory.
//!
//! Usage:
//!   dow4-inject inject [--dll PATH]   copy the DLL to runtime/ under a unique name and load it
//!   dow4-inject eject                 ask the reader to detach and unload
//!   dow4-inject status                is the reader loaded? (lists modules)
//!   dow4-inject log [N]               last N log lines (default 40)
//!   dow4-inject dump                  rewrite runtime/dump.cs
//!   dow4-inject find TEXT             classes whose full name contains TEXT
//!   dow4-inject statics CLASS...      static field values of classes (full names)
//!   dow4-inject inspect ADDR...       instance field values of objects (hex)
//!   dow4-inject scale VALUE           overlay size: 0.6, 60% (range 40%-150%)
//!   dow4-inject player                local player snapshot (same data as the PLAYER page)
//!   dow4-inject page NAME             switch overlay page: player|units|classes|memory|log
//!   dow4-inject units                 local player's units (same data as the UNITS page)
//!   dow4-inject buildings             local player's buildings (same data as the BUILDINGS page)
//!   dow4-inject enemy                 enemy players: resources, units, buildings (ENEMY page)
//!   dow4-inject wargear               upgrade slots of the local player's units and buildings (WARGEAR page)
//!   dow4-inject autowargear ARGS      WARGEAR > AUTO: status|on|off|kind K on|off|reserve req|power N|test EID SLOT
//!   dow4-inject research              research options of the local player's buildings
//!   dow4-inject autoresearch ARGS     BUILDINGS > AUTO: status|on|off|reserve req|power N|test EID OPTIONID
//!   dow4-inject map                   unit/building positions, fight zones, enemy squads at our base (MAP page)
//!   dow4-inject stats                 game statistics per slot and unit type, match outcome (read-only)
//!   dow4-inject gm ARGS               GAMEMASTER: history | report | on|off | record on|off
//!   dow4-inject production            our production buildings, their unit options and production entries
//!   dow4-inject autounits ARGS        BUILDINGS > AUTO smart unit purchase: report (read-only)|status|on|off|reserve req|power N|test EID OPTIONID
//!   dow4-inject overlay               overlay state: visible (INSERT), frames, battle live, open dossier
//!   dow4-inject autoretreat ARG       UNITS > AUTO retreat: status | on | off | pct N | test UNITID
//!   dow4-inject autocast ARG          UNITS > AUTO: scan | on | off | status | hook | reinforce on|off | one EID ABILITY
//!   dow4-inject unit ID|NAME [open]   full dossier of one unit (health, models, veterancy, upgrades, weapons, abilities);
//!                                     `open` also shows it in the overlay
//!   dow4-inject theme KEY|auto        faction theme: imperial|spacemarine|ork|necron|admech|guard
//!   dow4-inject enum CLASS...         value/name pairs of enum classes
//!   dow4-inject dict ADDR...          Dictionary layout and entries
//!   dow4-inject hex ADDR [BYTES]      Guarded hex dump (the MEMORY page)
//!   dow4-inject clean                 delete copied DLLs that aren't loaded

mod gmfit;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs, thread};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, PROCESSENTRY32W,
    Process32FirstW, Process32NextW, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, GetExitCodeThread, LPTHREAD_START_ROUTINE, OpenProcess, PROCESS_CREATE_THREAD,
    PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
    WaitForSingleObject,
};
use windows::core::{s, w};

const GAME_EXE: &str = "DawnOfWar4.exe";
const DLL_PREFIX: &str = "dow4_reader";

type R<T> = Result<T, String>;

fn wstr(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

fn find_pid(exe: &str) -> R<u32> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).map_err(|e| e.to_string())?;
        let mut pe = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = None;
        if Process32FirstW(snap, &mut pe).is_ok() {
            loop {
                if wstr(&pe.szExeFile).eq_ignore_ascii_case(exe) {
                    found = Some(pe.th32ProcessID);
                    break;
                }
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found.ok_or_else(|| format!("{exe} is not running"))
    }
}

/// (name, path) of every module loaded in `pid`.
fn modules(pid: u32) -> R<Vec<(String, String)>> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid)
            .map_err(|e| format!("module snapshot: {e}"))?;
        let mut me = MODULEENTRY32W { dwSize: size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
        let mut out = Vec::new();
        if Module32FirstW(snap, &mut me).is_ok() {
            loop {
                out.push((wstr(&me.szModule), wstr(&me.szExePath)));
                if Module32NextW(snap, &mut me).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        Ok(out)
    }
}

fn loaded_readers(pid: u32) -> R<Vec<String>> {
    Ok(modules(pid)?
        .into_iter()
        .filter(|(n, _)| n.to_ascii_lowercase().starts_with(DLL_PREFIX))
        .map(|(_, p)| p)
        .collect())
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Classic LoadLibraryW + CreateRemoteThread injection.
fn load_library_remote(pid: u32, dll: &Path) -> R<u32> {
    unsafe {
        let proc = Handle(
            OpenProcess(
                PROCESS_CREATE_THREAD
                    | PROCESS_QUERY_INFORMATION
                    | PROCESS_VM_OPERATION
                    | PROCESS_VM_WRITE
                    | PROCESS_VM_READ,
                false,
                pid,
            )
            .map_err(|e| format!("OpenProcess: {e}"))?,
        );
        let wide: Vec<u16> = dll.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
        let bytes = wide.len() * 2;
        let remote = VirtualAllocEx(proc.0, None, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if remote.is_null() {
            return Err("VirtualAllocEx failed".into());
        }
        let result = (|| {
            WriteProcessMemory(proc.0, remote, wide.as_ptr() as *const c_void, bytes, None)
                .map_err(|e| format!("WriteProcessMemory: {e}"))?;
            // kernel32 is mapped at the same base in every process for this boot session.
            let k32 = GetModuleHandleW(w!("kernel32.dll")).map_err(|e| e.to_string())?;
            let llw = GetProcAddress(k32, s!("LoadLibraryW")).ok_or("LoadLibraryW not found")?;
            let start: LPTHREAD_START_ROUTINE = Some(std::mem::transmute(llw));
            let th = Handle(
                CreateRemoteThread(proc.0, None, 0, start, Some(remote), 0, None)
                    .map_err(|e| format!("CreateRemoteThread: {e}"))?,
            );
            if WaitForSingleObject(th.0, 30_000) != WAIT_OBJECT_0 {
                return Err("LoadLibraryW thread timed out".into());
            }
            let mut code = 0u32;
            GetExitCodeThread(th.0, &mut code).map_err(|e| e.to_string())?;
            if code == 0 {
                return Err("LoadLibraryW returned NULL in the target (DLL failed to load)".into());
            }
            Ok(code)
        })();
        let _ = VirtualFreeEx(proc.0, remote, 0, MEM_RELEASE);
        result
    }
}

struct Paths {
    dll: PathBuf,
    runtime: PathBuf,
}

fn paths(dll_override: Option<PathBuf>) -> Paths {
    // The exe lives in <workspace>/target/<profile>/; the DLL is built next to it.
    let exe_dir = env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    let workspace = exe_dir.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or(exe_dir.clone());
    Paths {
        dll: dll_override.unwrap_or_else(|| exe_dir.join("dow4_reader.dll")),
        runtime: workspace.join("runtime"),
    }
}

fn log_lines(rt: &Path) -> Vec<String> {
    fs::read_to_string(rt.join("dow4_reader.log")).unwrap_or_default().lines().map(String::from).collect()
}

fn cmd_inject(p: &Paths, force: bool) -> R<()> {
    let pid = find_pid(GAME_EXE)?;
    let already = loaded_readers(pid)?;
    if !already.is_empty() && !force {
        return Err(format!("reader already loaded: {already:?} (eject first, or --force)"));
    }
    if !p.dll.exists() {
        return Err(format!("{} not found; run `cargo build --release` first", p.dll.display()));
    }
    fs::create_dir_all(&p.runtime).map_err(|e| e.to_string())?;
    // Stale command files from a previous session (e.g. cmd_eject) would fire immediately.
    for e in fs::read_dir(&p.runtime).map_err(|e| e.to_string())?.flatten() {
        if e.file_name().to_string_lossy().starts_with("cmd_") {
            let _ = fs::remove_file(e.path());
        }
    }
    // Unique copy so the build output is never locked by the game.
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let copy = p.runtime.join(format!("{DLL_PREFIX}_{stamp}.dll"));
    fs::copy(&p.dll, &copy).map_err(|e| format!("copy DLL: {e}"))?;
    let start_line = log_lines(&p.runtime).len();
    println!("injecting {} into {GAME_EXE} (pid {pid})", copy.display());
    let h = load_library_remote(pid, &copy)?;
    println!("LoadLibraryW ok (module low bits 0x{h:08X}); waiting for reader to report…");

    let t0 = Instant::now();
    let mut shown = start_line;
    while t0.elapsed() < Duration::from_secs(180) {
        let lines = log_lines(&p.runtime);
        for l in lines.iter().skip(shown) {
            println!("  | {l}");
        }
        shown = shown.max(lines.len());
        let new = &lines[start_line.min(lines.len())..];
        if new.iter().any(|l| l.contains("wrote") && l.contains("dump.cs")) {
            println!("reader is up.");
            return Ok(());
        }
        if new.iter().any(|l| l.contains("index build failed") || l.contains("failed to apply hooks") || l.contains("PANIC")) {
            return Err("reader reported an error (see log above)".into());
        }
        thread::sleep(Duration::from_millis(300));
    }
    Err("timed out waiting for the reader to finish indexing".into())
}

fn cmd_eject(p: &Paths) -> R<()> {
    let pid = find_pid(GAME_EXE)?;
    if loaded_readers(pid)?.is_empty() {
        println!("reader not loaded");
        return Ok(());
    }
    fs::write(p.runtime.join("cmd_eject"), "").map_err(|e| e.to_string())?;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(20) {
        thread::sleep(Duration::from_millis(250));
        if loaded_readers(pid)?.is_empty() {
            println!("ejected.");
            return Ok(());
        }
    }
    Err("reader still loaded after 20s (is the game rendering frames? eject happens on the next Present)".into())
}

/// Write a command file and wait for the worker to produce its output file.
fn request(p: &Paths, cmd: &str, body: &str, out: &str, print_body: bool) -> R<()> {
    let pid = find_pid(GAME_EXE)?;
    if loaded_readers(pid)?.is_empty() {
        return Err("reader not loaded; run `dow4-inject inject`".into());
    }
    let out_path = p.runtime.join(out);
    let _ = fs::remove_file(&out_path);
    fs::write(p.runtime.join(cmd), body).map_err(|e| e.to_string())?;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(60) {
        thread::sleep(Duration::from_millis(150));
        if let Ok(text) = fs::read_to_string(&out_path) {
            if print_body {
                // Ignore a closed pipe (e.g. `| Select-Object -First N`) instead of panicking.
                let _ = std::io::Write::write_all(&mut std::io::stdout(), text.as_bytes());
            } else {
                println!("wrote {} ({} bytes, {} lines)", out_path.display(), text.len(), text.lines().count());
            }
            return Ok(());
        }
    }
    Err(format!("no {out} after 60s"))
}

fn run() -> R<()> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let mut dll = None;
    let mut force = false;
    if let Some(i) = args.iter().position(|a| a == "--dll") {
        dll = args.get(i + 1).map(PathBuf::from);
        args.drain(i..(i + 2).min(args.len()));
    }
    if let Some(i) = args.iter().position(|a| a == "--force") {
        force = true;
        args.remove(i);
    }
    let p = paths(dll);
    let rest = args.get(1..).unwrap_or(&[]).join("\n");
    match args.first().map(String::as_str) {
        Some("inject") => cmd_inject(&p, force),
        Some("eject") => cmd_eject(&p),
        Some("status") => {
            let pid = find_pid(GAME_EXE)?;
            let r = loaded_readers(pid)?;
            println!("{GAME_EXE} pid {pid}; reader loaded: {}", if r.is_empty() { "no".into() } else { r.join(", ") });
            println!("runtime dir: {}", p.runtime.display());
            Ok(())
        }
        Some("log") => {
            let n: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(40);
            let l = log_lines(&p.runtime);
            for line in &l[l.len().saturating_sub(n)..] {
                println!("{line}");
            }
            Ok(())
        }
        Some("dump") => request(&p, "cmd_dump", "", "dump.cs", false),
        Some("find") => request(&p, "cmd_find", &args.get(1..).unwrap_or(&[]).join(" "), "find.txt", true),
        Some("statics") => request(&p, "cmd_statics", &rest, "statics.txt", true),
        Some("inspect") => request(&p, "cmd_inspect", &rest, "inspect.txt", true),
        Some("scale") => request(&p, "cmd_scale", &rest, "scale.txt", true),
        Some("player") => request(&p, "cmd_player", "", "player.txt", true),
        Some("page") => request(&p, "cmd_page", &rest, "page.txt", true),
        Some("theme") => request(&p, "cmd_theme", &rest, "theme.txt", true),
        Some("units") => request(&p, "cmd_units", "", "units.txt", true),
        Some("buildings") => request(&p, "cmd_buildings", "", "buildings.txt", true),
        Some("enemy") => request(&p, "cmd_enemy", "", "enemy.txt", true),
        Some("wargear") => request(&p, "cmd_wargear", "", "wargear.txt", true),
        Some("autowargear") => request(&p, "cmd_autowargear", &rest, "autowargear.txt", true),
        Some("research") => request(&p, "cmd_research", "", "research.txt", true),
        Some("autoresearch") => request(&p, "cmd_autoresearch", &rest, "autoresearch.txt", true),
        Some("production") => request(&p, "cmd_production", "", "production.txt", true),
        Some("stats") => request(&p, "cmd_stats", "", "stats.txt", true),
        Some("map") => request(&p, "cmd_map", "", "map.txt", true),
        Some("gm") if args.get(1).is_some_and(|a| a == "fit") => {
            // Out of process: learn from the recordings, write runtime/gm/model.txt.
            let report = gmfit::fit(&p.runtime.join("gm"))?;
            print!("{report}");
            Ok(())
        }
        Some("gm") => request(&p, "cmd_gm", &rest, "gm.txt", true),
        Some("autounits") => request(&p, "cmd_autounits", &rest, "autounits.txt", true),
        Some("overlay") => request(&p, "cmd_overlay", "", "overlay.txt", true),
        Some("autoretreat") => request(&p, "cmd_autoretreat", &rest, "autoretreat.txt", true),
        Some("autocast") => request(&p, "cmd_autocast", &rest, "autocast.txt", true),
        Some("unit") => request(&p, "cmd_unit", &args.get(1..).unwrap_or(&[]).join(" "), "unit.txt", true),
        Some("enum") => request(&p, "cmd_enum", &rest, "enum.txt", true),
        Some("dict") => request(&p, "cmd_dict", &rest, "dict.txt", true),
        Some("hex") => request(&p, "cmd_hex", &rest, "hex.txt", true),
        Some("clean") => {
            let loaded: Vec<String> =
                find_pid(GAME_EXE).ok().and_then(|pid| loaded_readers(pid).ok()).unwrap_or_default();
            for e in fs::read_dir(&p.runtime).map_err(|e| e.to_string())?.flatten() {
                let path = e.path();
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let in_use = loaded.iter().any(|l| l.eq_ignore_ascii_case(&path.to_string_lossy()));
                if name.starts_with(DLL_PREFIX) && name.ends_with(".dll") && !in_use {
                    match fs::remove_file(&path) {
                        Ok(_) => println!("removed {name}"),
                        Err(err) => println!("kept {name}: {err}"),
                    }
                }
            }
            Ok(())
        }
        _ => Err("usage: dow4-inject <inject [--dll PATH] [--force] | eject | status | log [N] | dump | find TEXT | statics CLASS... | inspect ADDR... | scale VALUE | player | units | buildings | enemy | wargear | autowargear ARGS | research | autoresearch ARGS | production | autounits ARGS | stats | map | gm history|report|on|off|record on|off | unit ID|NAME | page NAME | theme KEY|auto | enum CLASS... | dict ADDR... | hex ADDR [BYTES] | clean>".into()),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
