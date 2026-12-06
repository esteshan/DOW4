//! Guarded memory access. Every read of game memory goes through `read_bytes`,
//! which uses ReadProcessMemory on our own process: a bad pointer returns
//! `None` instead of an access violation that would take the game down.

use std::ffi::c_void;

use hudhook::windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use hudhook::windows::Win32::System::Threading::GetCurrentProcess;

pub fn read_bytes(addr: usize, buf: &mut [u8]) -> bool {
    if addr < 0x10000 || buf.is_empty() {
        return false;
    }
    let mut got = 0usize;
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            addr as *const c_void,
            buf.as_mut_ptr() as *mut c_void,
            buf.len(),
            Some(&mut got),
        )
    };
    ok.is_ok() && got == buf.len()
}

pub fn read<T: Copy>(addr: usize) -> Option<T> {
    let mut v = std::mem::MaybeUninit::<T>::uninit();
    let buf = unsafe {
        std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, std::mem::size_of::<T>())
    };
    if read_bytes(addr, buf) { Some(unsafe { v.assume_init() }) } else { None }
}

pub fn read_ptr(addr: usize) -> Option<usize> {
    read::<usize>(addr)
}

/// Read an IL2CPP System.String given the object address and the runtime's
/// object header size (from `il2cpp_object_header_size`).
/// Layout: [header][i32 length][utf16 chars...]
pub fn read_il2cpp_string(obj: usize, header: usize, max_chars: usize) -> Option<String> {
    if obj == 0 {
        return None;
    }
    let len = read::<i32>(obj + header)?;
    if !(0..=1_000_000).contains(&len) {
        return None;
    }
    let n = (len as usize).min(max_chars);
    let mut raw = vec![0u8; n * 2];
    if n > 0 && !read_bytes(obj + header + 4, &mut raw) {
        return None;
    }
    let wide: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let mut s = String::from_utf16_lossy(&wide);
    if n < len as usize {
        s.push('…');
    }
    Some(s)
}

/// SizeOfImage of a loaded PE module, read from its headers.
pub fn module_size(base: usize) -> Option<usize> {
    let e_lfanew = read::<u32>(base + 0x3C)? as usize;
    if read::<u32>(base + e_lfanew)? != 0x0000_4550 {
        return None; // "PE\0\0"
    }
    Some(read::<u32>(base + e_lfanew + 0x50)? as usize)
}

pub fn hexdump(addr: usize, len: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut off = 0;
    while off < len {
        let row = (len - off).min(16);
        let mut buf = vec![0u8; row];
        let line = if read_bytes(addr + off, &mut buf) {
            let hex: Vec<String> = buf.iter().map(|b| format!("{b:02X}")).collect();
            let ascii: String = buf
                .iter()
                .map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' })
                .collect();
            format!("{:016X}  {:<47}  {}", addr + off, hex.join(" "), ascii)
        } else {
            format!("{:016X}  ?? unreadable", addr + off)
        };
        out.push(line);
        off += row;
    }
    out
}
