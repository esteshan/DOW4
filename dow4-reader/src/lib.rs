//! dow4-reader: internal IL2CPP memory reader with a Dear ImGui overlay for
//! Dawn of War IV (Unity 6000.3 / IL2CPP / D3D11).
//!
//! Inject with `dow4-inject`. Everything it learns is also written to files in
//! the runtime directory next to the DLL (log, dump.cs, command outputs), so it
//! can be driven and verified without touching the game window.

mod autocast;
mod autoresearch;
mod autounits;
mod production;
mod resourcepoints;
mod stats;
mod matchkind;
mod gmrecord;
mod gamemaster;
mod map;
mod autoretreat;
mod autowargear;
mod buildings;
mod dossier;
mod enemy;
mod il2cpp;
mod index;
mod mem;
mod player;
mod research;
mod shared;
mod theme;
mod ui;
mod units;
mod wargear;
mod weapondata;
mod worker;

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;

use hudhook::hooks::dx11::ImguiDx11Hooks;
use hudhook::hooks::dx12::ImguiDx12Hooks;
use hudhook::windows::Win32::Foundation::HINSTANCE;
use hudhook::windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleA};
use hudhook::windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use hudhook::windows::core::s;

fn module_dir(h: HINSTANCE) -> PathBuf {
    let mut buf = [0u16; 1024];
    let n = unsafe { GetModuleFileNameW(Some(h.into()), &mut buf) } as usize;
    let p = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
    p.parent().map(|d| d.to_path_buf()).unwrap_or_else(std::env::temp_dir)
}

fn start(hmodule: HINSTANCE) {
    let sh = shared::init(module_dir(hmodule));
    log!("==== dow4-reader {} attached; runtime dir {}", env!("CARGO_PKG_VERSION"), sh.runtime_dir.display());

    std::panic::set_hook(Box::new(|info| {
        shared::log(format!("PANIC: {info}"));
    }));

    // Route hudhook's own tracing output into the same log file.
    if let Ok(f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(sh.runtime_dir.join("dow4_reader.log"))
    {
        let _ = tracing_subscriber::fmt()
            .with_writer(Mutex::new(f))
            .with_ansi(false)
            .with_max_level(hudhook::tracing::Level::INFO)
            .try_init();
    }

    let dx11 = unsafe { GetModuleHandleA(s!("d3d11.dll")) }.is_ok();
    let dx12 = unsafe { GetModuleHandleA(s!("d3d12.dll")) }.is_ok();
    log!("graphics modules: d3d11={dx11} d3d12={dx12}");
    let overlay = ui::Overlay::new(sh.clone());
    let builder = hudhook::Hudhook::builder().with_hmodule(hmodule);
    let builder = if dx11 || !dx12 {
        log!("using DX11 Present hook");
        builder.with::<ImguiDx11Hooks>(overlay)
    } else {
        log!("using DX12 Present hook");
        builder.with::<ImguiDx12Hooks>(overlay)
    };
    if let Err(e) = builder.build().apply() {
        log!("failed to apply hooks: {e:?}; ejecting");
        hudhook::eject();
        return;
    }
    log!("hooks applied");

    worker::run(sh);
}

/// # Safety
/// Called by the Windows loader. Does nothing but spawn the init thread:
/// no IL2CPP calls or hooking happen under the loader lock.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(hmodule: HINSTANCE, reason: u32, _: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        let raw = hmodule.0 as usize;
        std::thread::spawn(move || start(HINSTANCE(raw as _)));
    }
    1
}
