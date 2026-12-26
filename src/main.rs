#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! PC-5x86: a mid-1990s midi-tower PC with an AMD Am5x86-133.

use pc5x86::*;

use config::Config;
use machine::Machine;
use std::path::PathBuf;

struct Args {
    config: Option<PathBuf>,
    floppy_a: Option<PathBuf>,
    cdrom: Option<PathBuf>,
    hdd: Option<PathBuf>,
    host_dir: Option<PathBuf>,
    no_host: bool,
    network: bool,
    memory: Option<u32>,
    setup: bool,
    pc: Option<String>,
    headless: bool,
    seconds: f64,
    type_text: Vec<(f64, String)>,
    mouse_moves: Vec<(f64, f64, f64, u8)>,
    screenshot: Option<PathBuf>,
    dump_text: bool,
    fast: bool,
    trace: bool,
    wav: Option<PathBuf>,
    boot: Option<u8>,
    floppy_at: Vec<(f64, PathBuf)>,
}

fn usage() -> ! {
    println!(
        "PC-5x86 emulator (AMD Am5x86-133, S3 Trio64, Sound Blaster 16)\n\n\
         usage: pc5x86 [image] [options]\n\n\
         image                diskette (.img/.ima) or CD (.iso/.cue) image\n\
         --floppy-a IMAGE     diskette image in drive A: (3.5\")\n\
         --cdrom IMAGE        CD-ROM image (.iso or .cue/.bin)\n\
         --hdd IMAGE          hard disk image for C: (created when missing)\n\
         --host-dir FOLDER    host folder offered as drive D:\n\
         --no-host            do not offer a host folder\n\
         --network            network (NAT) on\n\
         --memory MB          installed memory, 2 - 64 MB (default 8)\n\
         --new-pc             set up another PC (name, memory, folder)\n\
         --pc NAME            open this PC (name or folder) without asking\n\
         --config FILE        settings file (default ~/PC5x86/pc5x86.toml)\n\
         --boot a|c|cd        boot from this drive only\n\
         --headless           run without a window (testing)\n\
         --seconds N          headless: emulated seconds to run\n\
         --fast               headless: no authentic disk delays\n\
         --type AT:TEXT       headless: type TEXT at AT seconds (^ = Enter)\n\
         --mouse AT:DX,DY,B   headless: move the mouse at AT seconds\n\
         --floppy-at AT:IMAGE headless: change the diskette at AT seconds\n\
         --screenshot FILE    headless: save the screen as PPM at the end\n\
         --dump-text          headless: print the text screen at the end\n\
         --wav FILE           headless: record the sound output\n\
         --trace              headless: print diagnostics"
    );
    std::process::exit(0)
}

fn parse_args() -> Args {
    let mut a = Args {
        config: None,
        floppy_a: None,
        cdrom: None,
        hdd: None,
        host_dir: None,
        no_host: false,
        network: false,
        memory: None,
        setup: false,
        pc: None,
        headless: false,
        seconds: 10.0,
        type_text: Vec::new(),
        mouse_moves: Vec::new(),
        screenshot: None,
        dump_text: false,
        fast: false,
        trace: false,
        wav: None,
        boot: None,
        floppy_at: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    // paths on the command line are relative to the current directory
    let abs = |p: String| -> PathBuf { std::path::absolute(&p).unwrap_or_else(|_| PathBuf::from(p)) };
    while let Some(s) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| usage());
        match s.as_str() {
            "--config" => a.config = Some(val().into()),
            "--floppy-a" | "-a" => a.floppy_a = Some(abs(val())),
            "--cdrom" => a.cdrom = Some(abs(val())),
            "--hdd" => a.hdd = Some(abs(val())),
            "--host-dir" => a.host_dir = Some(abs(val())),
            "--no-host" => a.no_host = true,
            "--network" => a.network = true,
            "--memory" => a.memory = val().parse().ok(),
            "--new-pc" => a.setup = true,
            "--pc" => a.pc = Some(val()),
            "--headless" => a.headless = true,
            "--seconds" => a.seconds = val().parse().unwrap_or(10.0),
            "--boot" => {
                a.boot = match val().to_ascii_lowercase().as_str() {
                    "a" => Some(4),
                    "c" => Some(3),
                    "cd" => Some(5),
                    _ => usage(),
                }
            }
            "--type" => {
                let v = val();
                let (t, txt) = v.split_once(':').unwrap_or(("0", &v));
                a.type_text.push((t.parse().unwrap_or(0.0), txt.replace('^', "\n")));
            }
            "--mouse" => {
                let v = val();
                if let Some((t, rest)) = v.split_once(':') {
                    let f: Vec<&str> = rest.split(',').collect();
                    let n = |i: usize| f.get(i).and_then(|x| x.trim().parse::<f64>().ok()).unwrap_or(0.0);
                    a.mouse_moves.push((t.parse().unwrap_or(0.0), n(0), n(1), n(2) as u8));
                }
            }
            "--floppy-at" => {
                // "seconds:image" - change the diskette in headless runs
                let v = val();
                if let Some((t, p)) = v.split_once(':') {
                    a.floppy_at.push((t.parse().unwrap_or(0.0), abs(p.to_string())));
                }
            }
            "--screenshot" => a.screenshot = Some(val().into()),
            "--dump-text" => a.dump_text = true,
            "--fast" => a.fast = true,
            "--trace" => a.trace = true,
            "--wav" => a.wav = Some(val().into()),
            "-h" | "--help" => usage(),
            other => {
                if other.starts_with('-') {
                    usage();
                }
                let l = other.to_ascii_lowercase();
                if l.ends_with(".iso") || l.ends_with(".cue") {
                    a.cdrom = Some(abs(other.to_string()));
                } else {
                    a.floppy_a = Some(abs(other.to_string()));
                }
            }
        }
    }
    a
}

fn save_ppm(m: &mut Machine, path: &std::path::Path) {
    let mut f = dev::vga::Frame { width: 0, height: 0, pixels: Vec::new(), blank: false, standby: false, text: false };
    m.bus.dev.vga.render(&mut f);
    let mut out = format!("P6\n{} {}\n255\n", f.width, f.height).into_bytes();
    for p in f.pixels {
        out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
    }
    let _ = std::fs::write(path, out);
}

fn save_wav(samples: &[f32], path: &std::path::Path) {
    let n = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + n as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + n).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&machine::AUDIO_RATE.to_le_bytes());
    out.extend_from_slice(&(machine::AUDIO_RATE * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&n.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    let _ = std::fs::write(path, out);
}

fn main() {
    let args = parse_args();
    let mut base = config::data_dir();
    // held until the program ends: a PC can be open only once
    let mut _lock = None;
    #[cfg(feature = "gui")]
    if !args.headless && args.config.is_none() {
        match pick_pc(&args) {
            Some((dir, l)) => {
                base = dir;
                _lock = Some(l);
            }
            None => return,
        }
    }
    let cfg_path = args.config.clone().unwrap_or_else(|| base.join("pc5x86.toml"));
    let base = cfg_path.parent().map(|p| p.to_path_buf()).unwrap_or(base);
    if !args.headless && args.config.is_some() {
        _lock = profile::lock(&base);
        if _lock.is_none() {
            eprintln!("pc5x86: this PC is already open: {}", base.display());
            std::process::exit(1);
        }
    }
    let mut cfg = if args.headless && args.config.is_none() { Config::default() } else { Config::load_or_create(&cfg_path) };
    if let Some(p) = &args.floppy_a {
        cfg.floppy_a = p.to_string_lossy().to_string();
    }
    if let Some(p) = &args.cdrom {
        cfg.cdrom = p.to_string_lossy().to_string();
    }
    if let Some(p) = &args.hdd {
        cfg.hdd = p.to_string_lossy().to_string();
    }
    if let Some(p) = &args.host_dir {
        cfg.host_dir = p.to_string_lossy().to_string();
    }
    if args.no_host {
        cfg.host_dir.clear();
    }
    if args.network {
        cfg.network = true;
    }
    if let Some(mb) = args.memory {
        cfg.memory_mb = mb.clamp(pc5x86::bus::RAM_MB_MIN, pc5x86::bus::RAM_MB_MAX);
    }

    let mut m = Machine::new();
    if !args.headless {
        for d in ["HOST", "floppies", "cdroms"] {
            let _ = std::fs::create_dir_all(base.join(d));
        }
        if let Ok(saved) = std::fs::read(base.join("cmos.bin")) {
            m.bus.dev.cmos = dev::cmos::Cmos::new(Some(&saved));
        }
    }
    m.set_memory_mb(cfg.memory_mb);
    if let Some(p) = Config::resolve(&base, &cfg.hdd)
        && let Err(e) = m.open_hdd(&p)
    {
        eprintln!("pc5x86: hard disk {}: {}", p.display(), e);
    }
    if let Some(p) = Config::resolve(&base, &cfg.host_dir)
        && let Err(e) = m.open_host_dir(&p, cfg.host_write_back)
    {
        eprintln!("pc5x86: host folder {}: {}", p.display(), e);
    }
    m.attach_cdrom();
    if let Some(p) = Config::resolve(&base, &cfg.floppy_a)
        && let Err(e) = m.insert_floppy(&p)
    {
        eprintln!("pc5x86: diskette {}: {}", p.display(), e);
    }
    if let Some(p) = Config::resolve(&base, &cfg.cdrom)
        && let Err(e) = m.insert_cd(&p)
    {
        eprintln!("pc5x86: CD-ROM {}: {}", p.display(), e);
    }
    let authentic = cfg.authentic_disk_speed && !args.fast;
    m.bus.dev.fdc.authentic = authentic;
    for c in m.bus.dev.ide.iter_mut() {
        c.authentic = authentic;
    }
    m.bus.dev.volume = cfg.volume;
    match pc5x86::net::parse_mac(&cfg.mac_address) {
        Some(mac) => m.bus.dev.ne.set_mac(mac),
        None => eprintln!("pc5x86: mac_address \"{}\" is not valid", cfg.mac_address),
    }
    m.bus.dev.port_forward = cfg.port_forward.clone();
    m.bus.dev.set_network(cfg.network);
    m.bios.boot_override = args.boot;
    m.set_turbo(cfg.turbo);
    m.trace = args.trace;
    m.power_on();

    if args.headless {
        let step = 10_000_000u64; // 10 ms
        let total = (args.seconds * 1e9) as u64;
        let mut typed: Vec<(u64, Vec<u8>)> = Vec::new();
        for (at, txt) in &args.type_text {
            let mut when = (*at * 1e9) as u64;
            let mut rest = txt.as_str();
            while let Some(ch) = rest.chars().next() {
                // {name} types a special key, e.g. {esc}, {ctrl+esc}, {alt+c}
                let codes = match rest.find('}').filter(|_| ch == '{') {
                    Some(end) => {
                        let k = special_key(&rest[1..end]);
                        rest = &rest[end + 1..];
                        k
                    }
                    None => {
                        rest = &rest[ch.len_utf8()..];
                        keymap::type_char(ch)
                    }
                };
                typed.push((when, codes));
                when += 60_000_000;
            }
        }
        let mut recorded: Vec<f32> = Vec::new();
        let started = std::time::Instant::now();
        let mut step_times: Vec<f32> = Vec::new();
        let mut t = 0u64;
        let start_cycles = m.cpu.cycles;
        while t < total {
            t += step;
            let begun = std::time::Instant::now();
            m.run_until(t);
            step_times.push(begun.elapsed().as_secs_f32() * 1000.0);
            for (when, codes) in typed.iter_mut() {
                if *when <= t && !codes.is_empty() {
                    let c: Vec<u8> = std::mem::take(codes);
                    m.key_codes(&c);
                }
            }
            for &(at, dx, dy, b) in &args.mouse_moves {
                let when = (at * 1e9) as u64;
                if when + step > t && when <= t {
                    m.mouse_relative(dx, dy, b);
                }
            }
            for (at, p) in &args.floppy_at {
                let when = (*at * 1e9) as u64;
                if when + step > t && when <= t {
                    if let Err(e) = m.insert_floppy(p) {
                        eprintln!("pc5x86: diskette {}: {}", p.display(), e);
                    }
                }
            }
            m.periodic_host();
            // debugging: PC5X86_SHOTS=prefix:from:every saves screenshots
            if let Ok(spec) = std::env::var("PC5X86_SHOTS") {
                let f: Vec<&str> = spec.split(':').collect();
                if let (Some(pre), Some(from), Some(every)) = (f.first(), f.get(1).and_then(|v| v.parse::<f64>().ok()), f.get(2).and_then(|v| v.parse::<f64>().ok())) {
                    let (from, every) = ((from * 1e9) as u64, ((every * 1e9) as u64).max(step));
                    if t >= from && (t - from) % every < step {
                        save_ppm(&mut m, std::path::Path::new(&format!("{pre}{:06.1}.ppm", t as f64 / 1e9)));
                        let txt = m.screen_text();
                        let v = &m.bus.dev.vga;
                        let nz = (0..0x8000usize).filter(|i| v.vram[i << 2] != 0).count();
                        let nzb = (0x8000..0x10000usize).filter(|i| v.vram[i << 2] != 0).count();
                        eprintln!("shot {:.1} misc {:02X} seq {:02X?} gc {:02X?} crtc {:02X?} attr10 {:02X} 50 {:02X} 67 {:02X} 58 {:02X} 13 {:02X} 43 {:02X} ext31 {:02X} 35 {:02X} 51 {:02X} 6A {:02X} 3A {:02X} 53 {:02X} nz0 {nz} nz1 {nzb} text {:?}", t as f64 / 1e9, v.misc, &v.seq[..5], &v.gc[..9], &v.crtc[..25], v.attr[0x10], v.crtc[0x50], v.crtc[0x67], v.crtc[0x58], v.crtc[0x13], v.crtc[0x43], v.crtc[0x31], v.crtc[0x35], v.crtc[0x51], v.crtc[0x6A], v.crtc[0x3A], v.crtc[0x53], txt.split_whitespace().take(12).collect::<Vec<_>>());
                    }
                }
            }
            if args.trace && t % 500_000_000 == 0 {
                let p = &m.bus.dev.pic;
                eprintln!(
                    "t={:.1}s cs:eip={:04X}:{:08X} vm={} if={} ticks={:02X?} pic m irr {:02X} isr {:02X} imr {:02X}",
                    t as f64 / 1e9, m.cpu.seg[cpu::CS].sel, m.cpu.eip, m.cpu.eflags >> 17 & 1, m.cpu.eflags >> 9 & 1, &m.bus.ram[0x46C..0x46F], p.m.irr, p.m.isr, p.m.imr
                );
            }
            if args.wav.is_some() {
                recorded.extend_from_slice(&m.bus.dev.audio);
            }
            m.bus.dev.audio.clear();
            if m.bios.power_off_request {
                eprintln!("pc5x86: the machine switched itself off (APM)");
                break;
            }
        }
        let el = started.elapsed().as_secs_f64();
        let instr = m.cpu.icount;
        eprintln!(
            "emulated {:.1}s in {:.2}s ({:.1}x), {} instructions ({:.1} MIPS host), {} cycles, CS:EIP={:04X}:{:08X}",
            t as f64 / 1e9,
            el,
            t as f64 / 1e9 / el,
            instr,
            instr as f64 / el / 1e6,
            m.cpu.cycles - start_cycles,
            m.cpu.seg[cpu::CS].sel,
            m.cpu.eip
        );
        // debugging: host time per emulated second (average and worst 10 ms)
        if std::env::var("PC5X86_TIMING").is_ok() {
            for (n, c) in step_times.chunks(100).enumerate() {
                let sum: f32 = c.iter().sum();
                eprintln!("timing {n:4} s: load {:3.0}%  worst step {:5.1} ms  steps over 10 ms: {}", sum / 10.0, c.iter().fold(0f32, |a, &b| a.max(b)), c.iter().filter(|&&v| v > 10.0).count());
            }
        }
        if args.trace {
            let p = &m.bus.dev.pic;
            eprintln!(
                "flags {:08X}  PIC master irr {:02X} isr {:02X} imr {:02X}  slave irr {:02X} isr {:02X} imr {:02X}",
                m.cpu.get_flags(), p.m.irr, p.m.isr, p.m.imr, p.s.irr, p.s.isr, p.s.imr
            );
            let r = &m.bus.ram;
            let v = |n: usize| format!("{:04X}:{:04X}", u16::from_le_bytes([r[n * 4 + 2], r[n * 4 + 3]]), u16::from_le_bytes([r[n * 4], r[n * 4 + 1]]));
            eprintln!("INT 08 {}  INT 1C {}  INT 72 {}  ticks {:02X?}  PIT0 mode {} reload {} counting {}", v(8), v(0x1C), v(0x72), &r[0x46C..0x470], m.bus.dev.pit.ch[0].mode, m.bus.dev.pit.ch[0].reload, m.bus.dev.pit.ch[0].counting);
            let lin = m.cpu.seg[cpu::CS].base.wrapping_add(m.cpu.eip).wrapping_sub(32);
            let mut code = [0u8; 96];
            pc5x86::bios::rd_block(&m.cpu, &mut m.bus, lin, &mut code);
            eprintln!("code at {lin:08X}: {code:02X?}");
            let g = &m.cpu.r;
            eprintln!("EAX={:08X} ECX={:08X} EDX={:08X} EBX={:08X} ESP={:08X} EBP={:08X} ESI={:08X} EDI={:08X}", g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7]);
        }
        if let Ok(p) = std::env::var("PC5X86_DUMP_VRAM") {
            let _ = std::fs::write(p, &m.bus.dev.vga.vram);
        }
        if std::env::var("PC5X86_DUMP_REGS").is_ok() {
            let v = &m.bus.dev.vga;
            eprintln!("misc {:02X} seq {:02X?} gc {:02X?} attr {:02X?} crtc {:02X?} ext {:02X?} sx {:02X?}", v.misc, &v.seq[..5], &v.gc[..9], &v.attr[..21], &v.crtc[..0x19], &v.crtc[0x30..0x70], &v.seq[8..0x20]);
        }
        if let Ok(p) = std::env::var("PC5X86_DUMP_RAM") {
            let _ = std::fs::write(p, &m.bus.ram);
        }
        if args.dump_text {
            print!("{}", m.screen_text());
        }
        if let Some(p) = &args.screenshot {
            save_ppm(&mut m, p);
        }
        if let Some(p) = &args.wav {
            save_wav(&recorded, p);
        }
        // debugging: PC5X86_REALTIME=seconds goes on in real time, the way
        // the window does it, and reports gaps in the sound
        if let Some(s) = std::env::var("PC5X86_REALTIME").ok().and_then(|v| v.parse().ok()) {
            m = real_time(m, s);
        }
        m.power_off();
        return;
    }

    #[cfg(feature = "gui")]
    frontend::run(m, cfg, cfg_path, base);
    #[cfg(not(feature = "gui"))]
    {
        eprintln!("pc5x86: built without window support; use --headless");
        let _ = (cfg, cfg_path, base);
    }
}

fn real_time(m: Machine, seconds: u64) -> Machine {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    let player = Arc::new(Mutex::new(pc5x86::resample::Player::new(44_100.0, 48_000.0)));
    let queue = player.clone();
    let sfx = Arc::new(Mutex::new(pc5x86::sfx::Sfx::new()));
    let mut runner = pc5x86::runner::Runner::start(m, sfx, move |s| queue.lock().unwrap().push(s));
    let begun = Instant::now();
    let mut frame = pc5x86::dev::vga::Frame { width: 0, height: 0, pixels: Vec::new(), blank: false, standby: false, text: true };
    let (mut played, mut lowest, mut wait) = (0u64, usize::MAX, Duration::ZERO);
    let mut icount = runner.machine().cpu.icount;
    for second in 1..=seconds {
        let gaps = player.lock().unwrap().gaps;
        while begun.elapsed() < Duration::from_secs(second) {
            // the sound device: blocks of 512 frames
            while (begun.elapsed().as_secs_f64() * 48_000.0) as u64 > played + 512 {
                let mut p = player.lock().unwrap();
                lowest = lowest.min(p.queued());
                p.begin_block();
                (0..512).for_each(|_| {
                    p.next_frame();
                });
                played += 512;
            }
            // the window, 60 times per second
            if played / 800 != (played.saturating_sub(512)) / 800 {
                let t = Instant::now();
                let mut m = runner.machine();
                wait = wait.max(t.elapsed());
                m.bus.dev.vga.render(&mut frame);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let m = runner.machine();
        let gaps = player.lock().unwrap().gaps - gaps;
        eprintln!("real time {second:3} s: gaps {gaps}  lowest queue {lowest}  {:.0} MIPS  longest wait of the window {:.1} ms", (m.cpu.icount - icount) as f64 / 1e6, wait.as_secs_f64() * 1e3);
        icount = m.cpu.icount;
        (lowest, wait) = (usize::MAX, Duration::ZERO);
    }
    runner.stop();
    std::mem::take(&mut *runner.machine())
}

/// The PC to switch on, reserved for this process. The user chooses it in the
/// start window, unless the command line or `PC5X86_HOME` names it. None
/// when the user does not want to start a PC, or when it goes on in another
/// process.
#[cfg(feature = "gui")]
fn pick_pc(args: &Args) -> Option<(PathBuf, profile::PcLock)> {
    if args.pc.is_some()
        && let Some(exe) = machine_app()
        && std::process::Command::new(exe).args(std::env::args_os().skip(1)).spawn().is_ok()
    {
        return None;
    }
    let named = match (&args.pc, std::env::var_os("PC5X86_HOME")) {
        (Some(what), _) => match profile::find(what) {
            Some(dir) => Some(dir),
            None => {
                eprintln!("pc5x86: there is no PC \"{what}\"");
                std::process::exit(1);
            }
        },
        (None, Some(d)) => {
            let d = PathBuf::from(d);
            let _ = std::fs::create_dir_all(&d);
            Some(d)
        }
        _ => None,
    };
    if let Some(dir) = named {
        let Some(l) = profile::lock(&dir) else {
            rfd::MessageDialog::new().set_title("PC-5x86").set_description(format!("This PC is already open:\n{}", dir.display())).show();
            return None;
        };
        if args.pc.is_some() {
            let _ = profile::set_current(&dir);
        }
        return Some((dir, l));
    }
    // a PC from before PCs had names: offer to name it once
    let registered = std::fs::read_to_string(profile::registry_path()).is_ok();
    let mut rename = profile::current().filter(|_| !registered && !args.setup);
    let mut new = args.setup;
    let mut note = None;
    loop {
        let dir = wizard::run(new, rename.take(), note.take())?;
        new = false;
        // another copy of the program may have been faster
        let Some(l) = profile::lock(&dir) else {
            note = Some("That PC has just been opened.".to_string());
            continue;
        };
        let _ = profile::set_current(&dir);
        if let Some(exe) = machine_app() {
            drop(l);
            let rest = std::env::args_os().skip(1).filter(|a| a != "--new-pc");
            match std::process::Command::new(&exe).args(rest).arg("--pc").arg(&dir).spawn() {
                Ok(_) => return None,
                Err(e) => eprintln!("pc5x86: {}: {e}", exe.display()),
            }
            return profile::lock(&dir).map(|l| (dir, l));
        }
        return Some((dir, l));
    }
}

/// macOS brings a running app to the front instead of starting it a second
/// time. The app itself therefore only shows the start window; the PC runs
/// in a second app inside it, so that the first can be opened again.
#[cfg(feature = "gui")]
fn machine_app() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.parent()?.join("Helpers/PC-5x86 Machine.app/Contents/MacOS/pc5x86");
    p.is_file().then_some(p)
}

/// Scan codes for a named key in `--type` text, with optional
/// ctrl+/alt+/shift+ prefixes.
fn special_key(name: &str) -> Vec<u8> {
    let lower = name.to_ascii_lowercase();
    for (pre, make) in [("ctrl+", 0x1Du8), ("alt+", 0x38), ("shift+", 0x2A)] {
        if let Some(rest) = lower.strip_prefix(pre) {
            let mut v = vec![make];
            v.extend(special_key(rest));
            v.push(make | 0x80);
            return v;
        }
    }
    let plain = |sc: u8| vec![sc, sc | 0x80];
    let ext = |sc: u8| vec![0xE0, sc, 0xE0, sc | 0x80];
    match lower.as_str() {
        "esc" => plain(0x01),
        "tab" => plain(0x0F),
        "enter" => plain(0x1C),
        "space" => plain(0x39),
        "bksp" => plain(0x0E),
        "up" => ext(0x48),
        "down" => ext(0x50),
        "left" => ext(0x4B),
        "right" => ext(0x4D),
        "home" => ext(0x47),
        "end" => ext(0x4F),
        "pgup" => ext(0x49),
        "pgdn" => ext(0x51),
        "del" => ext(0x53),
        f if f.starts_with('f') && f.len() > 1 => match f[1..].parse::<u8>() {
            Ok(n @ 1..=10) => plain(0x3A + n),
            Ok(11) => plain(0x57),
            Ok(12) => plain(0x58),
            _ => Vec::new(),
        },
        s => {
            let mut v = Vec::new();
            for c in s.chars() {
                v.extend(keymap::type_char(c));
            }
            v
        }
    }
}
