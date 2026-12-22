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
        "PC-5x86 emulator (AMD Am5x86-133, 8 MB, S3 Trio64, Sound Blaster 16)\n\n\
         usage: pc5x86 [image] [options]\n\n\
         image                diskette (.img/.ima) or CD (.iso/.cue) image\n\
         --floppy-a IMAGE     diskette image in drive A: (3.5\")\n\
         --cdrom IMAGE        CD-ROM image (.iso or .cue/.bin)\n\
         --hdd IMAGE          hard disk image for C: (created when missing)\n\
         --host-dir FOLDER    host folder offered as drive D:\n\
         --no-host            do not offer a host folder\n\
         --network            network (NAT) on\n\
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
    let abs =
        |p: String| -> PathBuf { std::path::absolute(&p).unwrap_or_else(|_| PathBuf::from(p)) };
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
                a.type_text
                    .push((t.parse().unwrap_or(0.0), txt.replace('^', "\n")));
            }
            "--mouse" => {
                let v = val();
                if let Some((t, rest)) = v.split_once(':') {
                    let f: Vec<&str> = rest.split(',').collect();
                    let n = |i: usize| {
                        f.get(i)
                            .and_then(|x| x.trim().parse::<f64>().ok())
                            .unwrap_or(0.0)
                    };
                    a.mouse_moves
                        .push((t.parse().unwrap_or(0.0), n(0), n(1), n(2) as u8));
                }
            }
            "--floppy-at" => {
                // "seconds:image" - change the diskette in headless runs
                let v = val();
                if let Some((t, p)) = v.split_once(':') {
                    a.floppy_at
                        .push((t.parse().unwrap_or(0.0), abs(p.to_string())));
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
    let mut f = dev::vga::Frame {
        width: 0,
        height: 0,
        pixels: Vec::new(),
        blank: false,
        standby: false,
        text: false,
    };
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
    let base = config::data_dir();
    let cfg_path = args
        .config
        .clone()
        .unwrap_or_else(|| base.join("pc5x86.toml"));
    let base = cfg_path.parent().map(|p| p.to_path_buf()).unwrap_or(base);
    let mut cfg = if args.headless && args.config.is_none() {
        Config::default()
    } else {
        Config::load_or_create(&cfg_path)
    };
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

    let mut m = Machine::new();
    if !args.headless {
        for d in ["HOST", "floppies", "cdroms"] {
            let _ = std::fs::create_dir_all(base.join(d));
        }
        if let Ok(saved) = std::fs::read(base.join("cmos.bin")) {
            m.bus.dev.cmos = dev::cmos::Cmos::new(Some(&saved));
        }
    }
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
            for ch in txt.chars() {
                typed.push((when, keymap::type_char(ch)));
                when += 60_000_000;
            }
        }
        let mut recorded: Vec<f32> = Vec::new();
        let started = std::time::Instant::now();
        let mut t = 0u64;
        let start_cycles = m.cpu.cycles;
        while t < total {
            t += step;
            m.run_until(t);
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
            if args.trace && t % 500_000_000 == 0 {
                let p = &m.bus.dev.pic;
                eprintln!(
                    "t={:.1}s cs:eip={:04X}:{:08X} vm={} if={} ticks={:02X?} pic m irr {:02X} isr {:02X} imr {:02X}",
                    t as f64 / 1e9,
                    m.cpu.seg[cpu::CS].sel,
                    m.cpu.eip,
                    m.cpu.eflags >> 17 & 1,
                    m.cpu.eflags >> 9 & 1,
                    &m.bus.ram[0x46C..0x46F],
                    p.m.irr,
                    p.m.isr,
                    p.m.imr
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
        if args.trace {
            let p = &m.bus.dev.pic;
            eprintln!(
                "flags {:08X}  PIC master irr {:02X} isr {:02X} imr {:02X}  slave irr {:02X} isr {:02X} imr {:02X}",
                m.cpu.get_flags(),
                p.m.irr,
                p.m.isr,
                p.m.imr,
                p.s.irr,
                p.s.isr,
                p.s.imr
            );
            let r = &m.bus.ram;
            let v = |n: usize| {
                format!(
                    "{:04X}:{:04X}",
                    u16::from_le_bytes([r[n * 4 + 2], r[n * 4 + 3]]),
                    u16::from_le_bytes([r[n * 4], r[n * 4 + 1]])
                )
            };
            eprintln!(
                "INT 08 {}  INT 1C {}  INT 72 {}  ticks {:02X?}  PIT0 mode {} reload {} counting {}",
                v(8),
                v(0x1C),
                v(0x72),
                &r[0x46C..0x470],
                m.bus.dev.pit.ch[0].mode,
                m.bus.dev.pit.ch[0].reload,
                m.bus.dev.pit.ch[0].counting
            );
            let base = m.cpu.seg[cpu::CS].base.wrapping_add(m.cpu.eip) as usize;
            if base + 32 < m.bus.ram.len() {
                eprintln!("code {:02X?}", &m.bus.ram[base..base + 32]);
            }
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
