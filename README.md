# PC-5x86: a mid-1990s 486 PC as an application

PC-5x86 recreates a fictional mid-1990s midi-tower PC with an AMD Am5x86-133
processor, 8 MB of memory (2 to 64 MB in the settings), a 512 MB hard disk, an S3 Trio64 PCI video card,
a Sound Blaster 16, a 4x CD-ROM drive, a 3½" diskette drive, a mouse and a
network card. It comes with its own 17" SVGA monitor on the screen, a beige
tower with a red MHz display, LEDs and buttons, and the sounds of the fans,
hard disk, diskette and CD-ROM drives. You install your own MS-DOS 6.22 on
it (and if you like Windows 3.11 or Windows 95) and run real DOS programs
and games.

It is a self-contained program written in Rust with the help of Claude.ai
(Opus 5.5). There is no DOSBox, 86Box, PCem, QEMU, Bochs or any other
emulator inside: the processor, BIOS, video card, sound card, disks and the
network are all written from scratch.

## Ready to run

There is nothing to install or build.

* **macOS** (Apple Silicon and Intel, macOS 11 or newer): unzip
  `pc5x86-macos-universal.zip` and drag **PC-5x86** to Applications. The app
  is not registered with Apple, so the first time macOS will not simply open
  it. Right-click (or Control-click) the app, choose **Open** and then
  **Open** again. If that does not work, go to System Settings > Privacy &
  Security and click **Open Anyway**. After that it starts with a normal
  double-click.
* **Windows** (10 and 11, 64-bit): unzip `pc5x86-windows-x64.zip` and
  double-click `pc5x86.exe`. If Windows SmartScreen shows a warning, click
  **More info** and then **Run anyway**. The first time you switch the
  network on, Windows Firewall may ask whether PC-5x86 may use the network:
  allow it.
* **Linux** (x86_64 or ARM64, any distribution from about 2014 onwards):
  unpack `pc5x86-linux-x86_64.tar.gz` (or `-arm64`) and run `./pc5x86`. It
  works with X11 and Wayland (mouse capture needs X11 or XWayland). Sound
  uses ALSA (present on virtually every desktop, also with PulseAudio or
  PipeWire).

## What is emulated

| Component | Emulation |
|---|---|
| Processor | AMD Am5x86-133 (486 class): real, protected and virtual-8086 mode, paging, 16 KB write-back cache, built-in FPU. Turbo off gives roughly a 25 MHz 486 |
| Memory | 8 MB by default (`memory_mb`, 2 - 64 MB): 640 KB conventional + the rest extended, A20 via the keyboard controller and port 92h |
| Chipset | PCI host bridge, two 8259 interrupt controllers, 8254 timer, two 8237 DMA controllers, CMOS clock with battery-backed settings |
| Hard disk C: | 512 MB IDE (1040 cylinders, 16 heads, 63 sectors, LBA), file `hdd-c.img` |
| Diskette A: | 3½" 1.44 MB (also 720 KB) |
| CD-ROM | 4x ATAPI drive on the secondary IDE channel: ISO and CUE/BIN images, CD audio, El Torito boot |
| Video | S3 Trio64 (PCI, 4 MB): VGA text and graphics, mode X, VESA (VBE 2.0) modes up to 1024x768 in 256, 32,768, 65,536 or 16.7 million colours, linear frame buffer, hardware cursor, 2D engine, DPMS stand-by |
| Sound | Sound Blaster 16 (DSP 4.05, 8- and 16-bit DMA, CT1745 mixer, OPL3 FM music, MPU-401 port) at A220 I5 D1 H5 P330, plus the PC speaker |
| Mouse | PS/2 mouse, plus a mouse driver built into the BIOS (INT 33h) |
| Network | NE2000-compatible card at I/O 300h, IRQ 10, connected to the internet through a built-in NAT router (off by default) |
| Ports | Two serial ports (COM1, COM2), one parallel port |
| Extra disk D: | A folder on your own computer, as a hard disk in DOS |

The processor has been tested with the SingleStepTests suites (80386 real
mode: 99.99% bit-exact; 80286: 99.8%), the complete test386.asm suite, and
an own set of over 8,000 floating point test vectors including the famous
Pentium FDIV case (which the Am5x86 gets right).

## That 1990s feeling

* An Award-style BIOS start-up screen with a memory count up to the
  installed memory (8192 KB by default), a
  summary table and a list of PCI devices. Press **Del** for BIOS Setup.
* The monitor: an off-white 17" SVGA monitor with a power LED that turns
  orange in stand-by. 1024x768 is shown pixel for pixel; every other mode
  fills the picture like a real CRT does, with a short blank-and-jump on
  each mode switch.
* The picture tube (can be switched off): fine scanlines, slightly curved
  glass with a reflection, a shadow mask, a moment to warm up, a degauss
  thump when switched on, and a picture that collapses to a dot when
  switched off.
* The tower: red seven-segment display showing 133 (or 25 with turbo off),
  LEDs for power, turbo and hard disk (the hard disk LED flickers with real
  disk activity), turbo and reset buttons, a big power button, a CD-ROM
  drive with a tray that opens and closes, and a 3½" diskette drive.
* Disks run at the speed of the time (can be switched off): the diskette
  drive steps and hums, the hard disk spins up and chatters, the CD-ROM
  spins up and its tray motor whirrs.

## Controls

| What | How |
|---|---|
| Control panel | **F12** |
| Insert or eject a diskette | Click the diskette drive |
| Insert or eject a CD | Click the CD-ROM drive, or its small eject button |
| Power | Click the large button on the tower |
| Turbo (133 MHz / 25 MHz) | Click the TURBO button, or use the control panel |
| Reset (cold boot) | Click the RESET button |
| Warm boot | Ctrl+Alt+Del, or via the control panel |
| Monitor on/off | Click the monitor's power button |
| Release a captured mouse | **Ctrl+F12** |

The control panel (F12) has: insert or eject a diskette, a new blank
diskette, insert or eject a CD, network on/off, write the host folder now,
turbo, unlimited speed, CRT look, drive and fan sounds, volume, mouse
capture, Ctrl+Alt+Del, reset, power and quit. Use the arrow keys and Enter,
or click; Esc closes it.

You can resize the window; the proportions stay correct.

## The mouse

PC-5x86 has two ways to use your mouse:

* **Hover mode** (DOS programs that use the built-in mouse driver): as soon
  as your mouse is over the monitor's picture, it is the PC's mouse. You do
  not need to load MOUSE.COM; programs and games that look for a mouse
  (INT 33h) find the BIOS driver straight away. It can be switched off in
  BIOS Setup.
* **Capture mode** (Windows 3.11, Windows 95, CTMOUSE or MOUSE.COM, which
  talk to the PS/2 mouse themselves): click in the picture and the mouse is
  captured: your pointer disappears and all movement goes to the PC. Press
  **Ctrl+F12** (or switch to another window) to release it.

## BIOS Setup

Press **Del** during the memory count. Setup lets you set the date and time,
the diskette drive, see the IDE drives, choose the boot order (A: then C:,
C: then A:, CD-ROM first, ...), switch the built-in mouse driver, turbo and
quick POST on or off, and load the defaults. **F10** saves and restarts,
**Esc** leaves without saving. The settings are kept in `cmos.bin`.

## Where everything is

When you start PC-5x86, a window lists your PCs. Choose one and press
**Enter** (or double-click it) to open it, or choose **New PC** to make
another. The first time there is nothing to open yet, so you start with a
new PC.

A new PC needs a name and an amount of memory. It gets its own folder with
that name in your home folder, with its own hard disk and settings, for
example:

* Windows: `C:\Users\<you>\Retro 486`
* macOS: `/Users/<you>/Retro 486`
* Linux: `/home/<you>/Retro 486`

The name also appears in the window title.

You can have several PCs open at the same time: start PC-5x86 again, or
choose **Open or set up another PC...** in the F12 menu. A PC that is
already open is marked in the list and cannot be opened a second time.

The list shows every folder in your home folder that contains a
`pc5x86.toml`. A PC you do not want any more disappears from the list when
you delete or move its folder.

If you used PC-5x86 before this version, your existing `PC5x86` folder is
kept: the window then first asks for a name and renames the folder (press
Esc to keep it as it is).

The PC's folder contains:

* `pc5x86.toml`: the settings (see below).
* `hdd-c.img`: hard disk C: (512 MB). Created empty.
* `cmos.bin`: the BIOS Setup settings.
* `pc5x86.lock`: an empty file that shows whether the PC is open.
* `HOST`: this folder is hard disk **D:** in DOS.
* `floppies` and `cdroms`: the default folders for diskette and CD images.

The PC used last is remembered in `current-pc.txt` in
`~/Library/Application Support/PC-5x86` (macOS), `%APPDATA%\PC-5x86`
(Windows) or `~/.config/pc5x86` (Linux). To use a different folder for one
start, set the environment variable `PC5X86_HOME`.

## Step by step

### 1. Installing MS-DOS 6.22

MS-DOS 6.22 is Microsoft software and is therefore not included. You need
your own installation diskettes as image files (`.img`, `.ima` or `.vfd`,
three 1.44 MB diskettes).

1. Put the images in the `floppies` folder.
2. Start PC-5x86, click the diskette drive and choose **Disk 1**.
3. Click the RESET button. The PC boots from the diskette and Setup starts.
4. Choose to configure the unallocated disk space. Setup partitions C:,
   restarts (press Enter) and formats the full 512 MB.
5. When Setup asks for the next diskette, click the diskette drive twice
   (eject, then insert the next one) and press Enter.
6. When Setup is finished, eject the diskette and press Enter (or click
   RESET). The PC now boots from C:.

As long as C: has not been partitioned, the host folder D: stays hidden, so
Setup cannot mistake it for drive C:. After partitioning, D: appears.

Then edit `C:\CONFIG.SYS` and `C:\AUTOEXEC.BAT` (for example with `EDIT`):

```
REM CONFIG.SYS
DEVICE=C:\DOS\HIMEM.SYS
DEVICE=C:\DOS\EMM386.EXE NOEMS
DOS=HIGH,UMB
FILES=40
BUFFERS=20
```

```
REM AUTOEXEC.BAT
SET BLASTER=A220 I5 D1 H5 P330 T6
```

### 2. The CD-ROM in DOS

DOS needs an ATAPI CD-ROM driver and MSCDEX. The driver is not included;
any generic ATAPI driver works, for example OAKCDROM.SYS (it is on many
Windows 95/98 boot diskettes). Copy it to `C:\CDROM` and add:

```
REM CONFIG.SYS
DEVICEHIGH=C:\CDROM\OAKCDROM.SYS /D:MSCD001
LASTDRIVE=Z
```

```
REM AUTOEXEC.BAT
LH C:\DOS\MSCDEX.EXE /D:MSCD001
```

The CD-ROM gets the first free drive letter after D: (usually E:).

You can also boot from a CD: put a bootable CD image in the drive and choose
"CD-ROM, C:, A:" as the boot order in BIOS Setup (or start with
`--boot cd`).

### 3. Windows for Workgroups 3.11

Install from your own diskettes. Afterwards, in Windows Setup choose the
display driver for the **S3 Trio64** (from the S3 driver diskette) for
800x600 in 256 or 65,536 colours, the **Sound Blaster 16** driver
(port 220, IRQ 5, DMA 1 and 5) and the **PS/2 mouse**. In Windows, click
the picture to capture the mouse.

The best display driver is S3's own Windows 3.1 driver for the Trio64
(version 1.69.02, for example from
[DOS Days](https://www.dosdays.co.uk/topics/Manufacturers/s3_downloads.php)):
640x480 up to 1024x768 in 256, 32K, 64K or 16.7 million colours, with
the 2D engine drawing. Install it with Windows Setup ("Other display"),
or copy `S3TRIO.DRV`, `VDDS3764.386` and `VGA_ENG.3GR` and set
`screen-size` and `color-format` in the `[DISPLAY]` section of
`SYSTEM.INI`.

For 1024x768 in 65,536 or 16.7 million colours without a vendor driver,
the free VESA driver [vbesvga.drv](https://github.com/PluMGMK/vbesvga.drv)
works well: run its `SETUP.EXE` from DOS and pick 1024x768 with 16 or 24
bits. It needs no changes to the PC; it uses the linear frame buffer of
the VESA BIOS.

Without extra drivers, Windows Setup's "VGA" and "Super VGA (800x600,
16 colors)" work. The "Super VGA ... 256 colors" entries are for chips of
other makers and do not find this card; use the S3 driver (or vbesvga.drv
with 8 bits) for 256 colours instead. For MIDI music add the "Ad Lib" driver in Control
Panel > Drivers (it plays through the card's FM chip) and keep the MIDI
Mapper on the "Ad Lib" setup.

Windows 3.1 also works with `EMM386` and `DOS=HIGH,UMB` in `CONFIG.SYS`.

### 4. The network

The network is off by default: the card is there, but no cable is plugged
in. Switch it on in the control panel (F12, "Network (NAT)"). The PC then
sits behind a small router of its own:

| | |
|---|---|
| PC address (via DHCP) | 10.0.2.15 |
| Gateway | 10.0.2.2 (this is also your own computer) |
| DNS server | 10.0.2.3 |
| Netmask | 255.255.255.0 |

* **DOS**: load the Crynwr NE2000 packet driver (`NE2000 0x60 10 0x300`) and
  use mTCP: `DHCP`, then `PING`, `HTGET`, `FTP` (passive mode) and so on.
* **Windows for Workgroups 3.11**: install Microsoft TCP/IP-32 with the
  NE2000 compatible adapter (I/O 300h, IRQ 10) and DHCP.
* **Windows 95**: add the "NE2000 Compatible" adapter (I/O 300h, IRQ 10)
  with TCP/IP and "Obtain an IP address automatically".

Ping works to every address (the answers are generated by PC-5x86 when the
address is reachable). Incoming connections can be forwarded with
`port_forward` in the settings, for example `port_forward = ["tcp:2121:21"]`
forwards port 2121 on your computer to the FTP server in the PC.

### 5. Windows 95 (optional)

Windows 95 can be installed from a CD image: boot from a Windows 95 boot
diskette with CD-ROM support (or from the CD itself, with the boot order on
CD-ROM) and run `SETUP` from the CD. To make the PC still start in DOS,
edit `C:\MSDOS.SYS` after installation (`ATTRIB -R -S -H C:\MSDOS.SYS`) and
set:

```
[Options]
BootGUI=0
```

Then `WIN` starts Windows 95 from the DOS prompt. Windows 95 can switch the
PC off itself (APM).

Upgrading an existing Windows 3.1 installation also works: start `SETUP`
from the CD inside Windows 3.1. Windows 95 recognises the S3 Trio64 by itself
and runs it at 640x480 with 256 colours; under Display Properties you can
pick a higher resolution or more colours afterwards. The hard disk uses
Windows 95's own 32-bit driver (no "MS-DOS compatibility mode"), and the
Sound Blaster 16 works with the driver Windows 95 installs. The MS-DOS
Prompt runs in a window or full screen (Alt+Enter). Known issue: after
switching a DOS box from full screen back to a window, its next output can
land on the desktop; close and reopen the prompt if that happens.

## The host folder D:

* Everything in the `HOST` folder appears in DOS on D:, with short 8.3
  names (`My document.txt`, for example, becomes `MYDOCU~1.TXT`).
* What DOS writes to D: is written back to the folder on your computer: new
  and changed files, new folders and deletions. This happens as soon as DOS
  has not written to D: for one second, via the control panel ("Write host
  folder (D:) now") and when quitting.
* A file on your computer is only deleted if DOS deletes it and it has not
  been changed on your computer since the start.
* Files you put in `HOST` while PC-5x86 is running show up after a cold
  boot (reset button, or off and on).
* D: is as large as its contents plus 64 MB of free space (at most 2 GB).
* To make D: read-only, set `host_write_back = false`.

## Settings (`pc5x86.toml`)

| Setting | Meaning | Default |
|---|---|---|
| `name` | name of the PC (window title) | chosen at set-up |
| `hdd` | image for C: | `hdd-c.img` |
| `floppy_a` | diskette at start-up | empty |
| `cdrom` | CD image at start-up | empty |
| `host_dir` | folder for D: (empty = no D:) | `HOST` |
| `host_write_back` | write changes on D: back | `true` |
| `network` | network (NAT) on | `false` |
| `port_forward` | incoming connections, e.g. `["tcp:8080:80"]` | `[]` |
| `mac_address` | the network card's address | `52:54:00:12:34:56` |
| `authentic_disk_speed` | disks as fast as in 1995 | `true` |
| `memory_mb` | installed memory in MB, 2 - 64; takes effect at the next start | `8` |
| `turbo` | 133 MHz (off: about 25 MHz) | `true` |
| `unlimited_speed` | run as fast as your computer can | `false` |
| `drive_sounds` | fan and drive sounds | `true` |
| `volume` | volume 0.0 to 1.0 | `0.8` |
| `crt_effect` | scanlines and glass effect | `true` |
| `window_scale` | 2.0 = window twice as large | `1.0` |
| `floppy_dir`, `cdrom_dir` | start folders for the file dialogs | `floppies`, `cdroms` |

Paths are relative to the PC's folder unless they are absolute. The
settings and the chosen images are saved when you quit.

## Starting from the command line

```
pc5x86                          normal start
pc5x86 game.img                 with game.img in drive A:
pc5x86 win95.iso                with a CD in the CD-ROM drive
pc5x86 --hdd other.img          a different hard disk image for C:
pc5x86 --host-dir ~/dosgames    a different folder as D:
pc5x86 --no-host                without D:
pc5x86 --network                with the network on
pc5x86 --boot a|c|cd            boot only from this drive
pc5x86 --config file.toml       a different settings file
pc5x86 --memory 16              16 MB of memory for this start
pc5x86 --new-pc                 set up another PC
pc5x86 --pc "Retro 486"         open this PC without asking
pc5x86 --help                   all options
```

For testing there is a headless mode: `--headless --seconds N` runs without
a window, `--type "SECONDS:TEXT"` types text (`^` is Enter, `{esc}`,
`{ctrl+esc}`, `{alt+c}`, `{f8}`, `{down}` and the like are special keys), `--mouse
"SECONDS:DX,DY,BUTTONS"` moves the mouse, `--screenshot file.ppm`,
`--dump-text` and `--wav file.wav` save the result, `--fast` skips the
authentic disk delays and `--trace` prints diagnostics. The environment
variables `PC5X86_TRACE_INT10`, `_INT13`, `_INT33`, `_ROM`, `_NET`, `_FDC`,
`_IRQ`, `_FPU`, `_SB` and `_S3CMD` print more; `PC5X86_SHOTS=prefix:from:every`
saves a screenshot every few seconds of emulated time, `PC5X86_TRACE_IO=SECONDS`
prints all port I/O from that moment and `PC5X86_CLOCK=UNIX_SECONDS` fixes the
real-time clock so that runs repeat exactly. At the end of a headless run
`PC5X86_DUMP_RAM=file` and `PC5X86_DUMP_VRAM=file` save memory and
`PC5X86_DUMP_REGS=1` prints the video registers.

## Building it yourself (not needed)

You need Rust (https://rustup.rs). Then:

```
cargo build --release
```

The program is then in `target/release/pc5x86` (Windows:
`target\release\pc5x86.exe`).

* **Windows**: installing Rust with rustup is enough (choose the default
  MSVC toolchain with the Visual Studio Build Tools).
* **macOS**: first install the Xcode command line tools
  (`xcode-select --install`).
* **Linux** (Debian/Ubuntu):
  `sudo apt install build-essential pkg-config libasound2-dev libx11-dev libxkbcommon-dev libwayland-dev`

Building without window and sound (for tests):
`cargo build --release --no-default-features`.

The only external libraries are minifb (window, a patched copy in
`vendor/minifb`), rfd (file dialogs) and cpal (sound).
`.github/workflows/build.yml` builds the program for all three systems.

## Known limitations

* The keyboard follows the US layout, like MS-DOS without `KEYB`.
* No synthesiser behind the MPU-401 MIDI port (use FM music).
* The CD-ROM drive reads only; it cannot burn.
* The network has no IPv6.
* Speed: the processor is an interpreter that counts 486 clock cycles. On a
  2.1 GHz server core it runs CPU-heavy programs at about 80% of a real
  Am5x86-133; an Apple Silicon Mac comes to about full speed. If your
  computer cannot keep up, the emulated processor gets somewhat slower, but
  the clock, music and sound keep their normal pace.

## Contributing

PC-5x86 is open source and contributions are welcome: bug reports, code and
documentation. Read `CONTRIBUTING.md` first. All changes go through a pull
request to the `main` branch at https://github.com/adalmolen/pc5x86.

## Licenses

* This emulator: Copyright (C) 2026 The PC-5x86 authors. Licensed under the
  GNU General Public License v3.0 (GPL-3.0), see `LICENSE`. It comes without
  any warranty. The source code is at https://github.com/adalmolen/pc5x86.
* Video card fonts: from SeaBIOS (vgasrc/vgafonts.c, LGPL), originally based
  on the fntcol16 collection by Joseph Gil.
* Libraries: see `THIRD_PARTY.md`.
* All product names mentioned (AMD, Am5x86, S3, Trio64, Sound Blaster,
  Creative, NE2000, Microsoft, MS-DOS, Windows and others) are trademarks of
  their respective owners. The PC-5x86 is a fictional machine; this is an
  independent, non-commercial hobby project not affiliated with any of
  them.
