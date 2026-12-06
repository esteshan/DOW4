//! dow4-disasm: disassemble GameAssembly.dll functions by RVA.
//!
//!   dow4-disasm [--dll PATH] [--max N] [--dump DUMP.cs] RVA|NAME...
//!
//! RVA is hex (0x327DDF0). NAME is looked up in runtime/dump.cs as
//! `Class::Method` (e.g. `KingArt.BattleLib.Combat.DamageModel::get_CurrentHealth`).
//! Disassembly stops at the first `ret`/`jmp` that ends the function or after
//! --max instructions (default 80). Call targets are annotated with method
//! names from dump.cs when their RVA is known. Quick inspection only; use REA
//! for real decompilation.

use std::collections::HashMap;
use std::path::PathBuf;
use std::{env, fs};

use iced_x86::{Decoder, DecoderOptions, FlowControl, Formatter, Instruction, IntelFormatter};

struct Pe {
    bytes: Vec<u8>,
    image_base: u64,
    /// (virtual address, virtual size, raw pointer, raw size)
    sections: Vec<(u32, u32, u32, u32)>,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

impl Pe {
    fn load(path: &PathBuf) -> Result<Pe, String> {
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let pe = u32_at(&bytes, 0x3C) as usize;
        if u32_at(&bytes, pe) != 0x4550 {
            return Err("not a PE file".into());
        }
        let n_sec = u16_at(&bytes, pe + 6) as usize;
        let opt_size = u16_at(&bytes, pe + 20) as usize;
        let opt = pe + 24;
        let image_base = u64::from_le_bytes(bytes[opt + 24..opt + 32].try_into().unwrap());
        let sec0 = opt + opt_size;
        let sections = (0..n_sec)
            .map(|i| {
                let s = sec0 + i * 40;
                (u32_at(&bytes, s + 12), u32_at(&bytes, s + 8), u32_at(&bytes, s + 20), u32_at(&bytes, s + 16))
            })
            .collect();
        Ok(Pe { bytes, image_base, sections })
    }

    fn slice_at_rva(&self, rva: u32) -> Option<&[u8]> {
        self.sections.iter().find_map(|&(va, vs, rp, rs)| {
            (rva >= va && rva < va + vs.max(rs)).then(|| {
                let off = (rp + (rva - va)) as usize;
                let end = (rp + rs) as usize;
                &self.bytes[off.min(end)..end]
            })
        })
    }
}

/// RVA -> "Class::Method" and "Class::Method" -> RVA, from dump.cs.
fn load_symbols(dump: &PathBuf) -> (HashMap<u32, String>, HashMap<String, u32>) {
    let mut by_rva = HashMap::new();
    let mut by_name = HashMap::new();
    let Ok(text) = fs::read_to_string(dump) else { return (by_rva, by_name) };
    let mut class = String::new();
    for line in text.lines() {
        for kw in ["class ", "struct ", "enum ", "interface "] {
            if let Some(rest) = line.strip_prefix(kw) {
                class = rest.split_whitespace().next().unwrap_or("").to_string();
            }
        }
        if let Some(i) = line.find("// RVA 0x") {
            let rva = u32::from_str_radix(line[i + 9..].trim(), 16).unwrap_or(0);
            let sig = line[..i].trim().trim_end_matches(';');
            let name = sig.split('(').next().unwrap_or("").split_whitespace().last().unwrap_or("");
            let full = format!("{class}::{name}");
            by_rva.entry(rva).or_insert_with(|| full.clone());
            by_name.entry(full).or_insert(rva);
        }
    }
    (by_rva, by_name)
}

fn main() {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let mut take = |flag: &str| -> Option<String> {
        let i = args.iter().position(|a| a == flag)?;
        let v = args.get(i + 1).cloned();
        args.drain(i..(i + 2).min(args.len()));
        v
    };
    let dll = take("--dll").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(r"C:\Program Files (x86)\Steam\steamapps\common\DawnOfWar4\DawnOfWar4\GameAssembly.dll")
    });
    let max: usize = take("--max").and_then(|v| v.parse().ok()).unwrap_or(80);
    let exe_dir = env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_default();
    let dump = take("--dump").map(PathBuf::from).unwrap_or_else(|| exe_dir.join(r"..\..\runtime\dump.cs"));
    if args.is_empty() {
        eprintln!("usage: dow4-disasm [--dll PATH] [--max N] [--dump DUMP.cs] RVA|Class::Method...");
        std::process::exit(2);
    }
    let pe = match Pe::load(&dll) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    let (by_rva, by_name) = load_symbols(&dump);

    for target in &args {
        let rva = if let Some(h) = target.strip_prefix("0x").or_else(|| target.strip_prefix("0X")) {
            u32::from_str_radix(h, 16).ok()
        } else {
            by_name.get(target.as_str()).copied()
        };
        let Some(rva) = rva else {
            println!("== {target}: not found (give an RVA or Class::Method from dump.cs)\n");
            continue;
        };
        let name = by_rva.get(&rva).cloned().unwrap_or_default();
        println!("== RVA 0x{rva:X} {name}");
        let Some(code) = pe.slice_at_rva(rva) else {
            println!("   RVA outside sections\n");
            continue;
        };
        let ip = pe.image_base + rva as u64;
        let mut dec = Decoder::with_ip(64, code, ip, DecoderOptions::NONE);
        let mut fmt = IntelFormatter::new();
        let mut out = String::new();
        let mut ins = Instruction::default();
        let mut max_branch = ip;
        for _ in 0..max {
            if !dec.can_decode() {
                break;
            }
            dec.decode_out(&mut ins);
            out.clear();
            fmt.format(&ins, &mut out);
            let r = (ins.ip() - pe.image_base) as u32;
            let mut note = String::new();
            if matches!(ins.flow_control(), FlowControl::Call | FlowControl::UnconditionalBranch | FlowControl::ConditionalBranch) {
                let t = ins.near_branch_target();
                if t != 0 {
                    let tr = (t - pe.image_base) as u32;
                    if let Some(n) = by_rva.get(&tr) {
                        note = format!("   ; {n}");
                    } else {
                        note = format!("   ; RVA 0x{tr:X}");
                    }
                    if ins.flow_control() == FlowControl::ConditionalBranch {
                        max_branch = max_branch.max(t);
                    }
                }
            }
            println!("   {r:08X}  {out}{note}");
            let ends = matches!(ins.flow_control(), FlowControl::Return | FlowControl::UnconditionalBranch);
            if ends && ins.next_ip() > max_branch {
                break;
            }
        }
        println!();
    }
}
