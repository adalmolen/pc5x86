//! Runs test386.asm (128 KB ROM build) on the CPU core.
//! usage: t386 test386.bin
use pc5x86::bus::Bus;
use pc5x86::cpu::*;

fn main() {
    let path = std::env::args().nth(1).expect("usage: t386 test386.bin");
    let rom = std::fs::read(path).expect("read rom");
    let mut bus = Bus::new_flat();
    let base = 0x10_0000 - rom.len();
    bus.ram[base..0x10_0000].copy_from_slice(&rom);
    bus.sysrom[0x20000 - rom.len()..].copy_from_slice(&rom);
    let mut cpu = Cpu::new();
    cpu.log_faults = std::env::var_os("T386_FAULTS").is_some();
    let mut post = 0u32;
    let mut text = String::new();
    let mut n: u64 = 0;
    let trace = std::env::var_os("T386_TRACE").is_some();
    let watch: Option<u32> = std::env::var("T386_WATCH")
        .ok()
        .and_then(|v| u32::from_str_radix(&v, 16).ok());
    let mut last = [0u8; 8];
    loop {
        if let Some(w) = watch {
            let cur: [u8; 8] = bus.ram[w as usize..w as usize + 8].try_into().unwrap();
            if cur != last {
                eprintln!(
                    "watch {w:X}: {:02X?} at {:04X}:{:08X} (before {:08X})",
                    cur, cpu.seg[CS].sel, cpu.eip, cpu.eip_start
                );
                last = cur;
            }
        }
        if trace {
            eprintln!("{:04X}:{:08X} post={:02X}", cpu.seg[CS].sel, cpu.eip, post);
        }
        let s = cpu.step(&mut bus);
        n += 1;
        for (p, v) in bus.flat_io.drain(..) {
            match p {
                0x190 => {
                    post = v & 0xFF;
                    eprintln!("POST {:02X}", post);
                }
                0xE9 => text.push(v as u8 as char),
                _ => {}
            }
        }
        if s == Step::Shutdown {
            println!(
                "gdtr {:08X}/{:X} idtr {:08X}/{:X} tr {:04X} base {:08X}",
                cpu.gdtr_base,
                cpu.gdtr_limit,
                cpu.idtr_base,
                cpu.idtr_limit,
                cpu.tr.sel,
                cpu.tr.base
            );
            println!(
                "shutdown (triple fault) at post {post:02X} eip {:08X}",
                cpu.eip
            );
            break;
        }
        if cpu.halted {
            println!(
                "HLT at {:04X}:{:08X}, post code {post:02X} after {n} instructions",
                cpu.seg[CS].sel, cpu.eip
            );
            break;
        }
        if n > 200_000_000 {
            println!("timeout at post {post:02X}");
            break;
        }
    }
    std::fs::write("/tmp/t386.txt", &text).ok();
    println!("{} bytes of text output in /tmp/t386.txt", text.len());
}
