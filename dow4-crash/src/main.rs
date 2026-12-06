//! dow4-crash: summarize a Unity crash.dmp (exception, faulting thread, its name,
//! module + offset of the crash address, and every thread's name).
//!
//!   dow4-crash PATH\crash.dmp

use minidump::system_info::{Cpu, Os};
use minidump::{Minidump, MinidumpException, MinidumpModuleList, MinidumpSystemInfo, MinidumpThreadList, MinidumpThreadNames, Module};

fn main() {
    let path = std::env::args().nth(1).expect("usage: dow4-crash crash.dmp");
    let dump = Minidump::read_path(&path).expect("read minidump");
    let sys = dump.get_stream::<MinidumpSystemInfo>().ok();
    let (os, cpu) = sys.as_ref().map(|s| (s.os, s.cpu)).unwrap_or((Os::Windows, Cpu::X86_64));
    let modules = dump.get_stream::<MinidumpModuleList>().ok();
    let names = dump.get_stream::<MinidumpThreadNames>().ok();
    let name_of = |tid: u32| names.as_ref().and_then(|n| n.get_name(tid).map(|s| s.to_string())).unwrap_or_default();
    let where_is = |addr: u64| -> String {
        match modules.as_ref().and_then(|m| m.module_at_address(addr)) {
            Some(m) => format!("{}+0x{:X}", m.code_file().rsplit('\\').next().unwrap_or(""), addr - m.base_address()),
            None => "?".into(),
        }
    };

    match dump.get_stream::<MinidumpException>() {
        Ok(exc) => {
            let addr = exc.get_crash_address(os, cpu);
            println!("exception: {:?}", exc.get_crash_reason(os, cpu));
            println!("crash address: 0x{addr:X} ({})", where_is(addr));
            println!("faulting thread: {} \"{}\"", exc.thread_id, name_of(exc.thread_id));
            let params: Vec<String> = exc.raw.exception_record.exception_information[..exc.raw.exception_record.number_parameters as usize]
                .iter()
                .map(|p| format!("0x{p:X}"))
                .collect();
            println!("exception params: {params:?}");
        }
        Err(e) => println!("no exception stream: {e:?}"),
    }
    if let Ok(threads) = dump.get_stream::<MinidumpThreadList>() {
        println!("\nthreads ({}):", threads.threads.len());
        for t in &threads.threads {
            let n = name_of(t.raw.thread_id);
            if !n.is_empty() {
                println!("  {:>6} {}", t.raw.thread_id, n);
            }
        }
    }
}
