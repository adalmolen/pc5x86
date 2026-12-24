# Third-party components

PC-5x86 itself is licensed under the GNU General Public License v3.0 (see
`LICENSE`). It includes the components below. Their licences allow use in a
GPL-3.0 program.

## Fonts

The video card fonts in `assets/` come from
[SeaBIOS](https://www.seabios.org/) (`vgasrc/vgafonts.c`), licensed under the
GNU Lesser General Public License v3, and are originally based on the
fntcol16 collection by Joseph Gil. The LGPL text is at
<https://www.gnu.org/licenses/lgpl-3.0.html>.

## Libraries

`vendor/minifb` is a copy of minifb with small changes, mainly for keyboard and
mouse handling; its own licence files are in that folder. The other libraries are downloaded from crates.io when the program is
built. This is the list for all three systems; not every library is in every
package.

| Library | Licence | Source |
| --- | --- | --- |
| alsa v0.11.0 | Apache-2.0/MIT | <https://github.com/diwic/alsa-rs> |
| alsa-sys v0.4.0 | MIT | <https://github.com/diwic/alsa-sys> |
| bitflags v2.13.2 | MIT OR Apache-2.0 | <https://github.com/bitflags/bitflags> |
| block2 v0.6.2 | MIT | <https://github.com/madsmtm/objc2> |
| cfg-if v1.0.5 | MIT OR Apache-2.0 | <https://github.com/rust-lang/cfg-if> |
| coreaudio-rs v0.14.2 | MIT/Apache-2.0 | <https://github.com/RustAudio/coreaudio-rs.git> |
| cpal v0.18.2 | Apache-2.0 | <https://github.com/RustAudio/cpal> |
| dasp_sample v0.11.0 | MIT OR Apache-2.0 | <https://github.com/rustaudio/sample.git> |
| dispatch2 v0.3.1 | Zlib OR Apache-2.0 OR MIT | <https://github.com/madsmtm/objc2> |
| dlib v0.5.3 | MIT | <https://github.com/elinorbgr/dlib> |
| downcast-rs v1.2.1 | MIT/Apache-2.0 | <https://github.com/marcianx/downcast-rs> |
| fastrand v2.5.0 | Apache-2.0 OR MIT | <https://github.com/smol-rs/fastrand> |
| getrandom v0.4.4 | MIT OR Apache-2.0 | <https://github.com/rust-random/getrandom> |
| lazy_static v1.5.1 | MIT OR Apache-2.0 | <https://github.com/rust-lang-nursery/lazy-static.rs> |
| libc v0.2.192 | MIT OR Apache-2.0 | <https://github.com/rust-lang/libc> |
| libloading v0.8.9 | ISC | <https://github.com/nagisa/rust_libloading/> |
| linux-raw-sys v0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | <https://github.com/sunfishcode/linux-raw-sys> |
| log v0.4.35 | MIT OR Apache-2.0 | <https://github.com/rust-lang/log> |
| mach2 v0.6.0 | BSD-2-Clause OR MIT OR Apache-2.0 | <https://github.com/JohnTitor/mach2> |
| memchr v2.8.4 | Unlicense OR MIT | <https://github.com/BurntSushi/memchr> |
| minifb v0.29.1 (patched, vendor/minifb) | MIT OR Apache-2.0 | <https://github.com/emoon/rust_minifb> |
| objc2 v0.6.5 | MIT | <https://github.com/madsmtm/objc2> |
| objc2-app-kit v0.3.2 | Zlib OR Apache-2.0 OR MIT | <https://github.com/madsmtm/objc2> |
| objc2-audio-toolbox v0.3.2 | Zlib OR Apache-2.0 OR MIT | <https://github.com/madsmtm/objc2> |
| objc2-core-audio v0.3.2 | Zlib OR Apache-2.0 OR MIT | <https://github.com/madsmtm/objc2> |
| objc2-core-audio-types v0.3.2 | Zlib OR Apache-2.0 OR MIT | <https://github.com/madsmtm/objc2> |
| objc2-core-foundation v0.3.2 | Zlib OR Apache-2.0 OR MIT | <https://github.com/madsmtm/objc2> |
| objc2-encode v4.1.0 | MIT | <https://github.com/madsmtm/objc2> |
| objc2-foundation v0.3.2 | MIT | <https://github.com/madsmtm/objc2> |
| objc2-uniform-type-identifiers v0.3.2 | Zlib OR Apache-2.0 OR MIT | <https://github.com/madsmtm/objc2> |
| once_cell v1.21.4 | MIT OR Apache-2.0 | <https://github.com/matklad/once_cell> |
| percent-encoding v2.3.2 | MIT OR Apache-2.0 | <https://github.com/servo/rust-url/> |
| pollster v1.0.3 | MIT OR Apache-2.0 | <https://github.com/zesterer/pollster> |
| proc-macro2 v1.0.107 | MIT OR Apache-2.0 | <https://github.com/dtolnay/proc-macro2> |
| quick-xml v0.41.0 | MIT | <https://github.com/tafia/quick-xml> |
| quote v1.0.47 | MIT OR Apache-2.0 | <https://github.com/dtolnay/quote> |
| raw-window-handle v0.6.2 | MIT OR Apache-2.0 OR Zlib | <https://github.com/rust-windowing/raw-window-handle> |
| rfd v0.18.0 | MIT | <https://github.com/PolyMeilex/rfd> |
| rustix v1.1.6 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | <https://github.com/bytecodealliance/rustix> |
| scoped-tls v1.0.1 | MIT/Apache-2.0 | <https://github.com/alexcrichton/scoped-tls> |
| smallvec v1.16.7 | MIT OR Apache-2.0 | <https://github.com/smallvec/smallvec> |
| syn v2.0.119 | MIT OR Apache-2.0 | <https://github.com/dtolnay/syn> |
| tempfile v3.27.0 | MIT OR Apache-2.0 | <https://github.com/Stebalien/tempfile> |
| unicode-ident v1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | <https://github.com/dtolnay/unicode-ident> |
| wayland-backend v0.3.17 | MIT | <https://github.com/smithay/wayland-rs> |
| wayland-client v0.31.15 | MIT | <https://github.com/smithay/wayland-rs> |
| wayland-cursor v0.31.14 | MIT | <https://github.com/smithay/wayland-rs> |
| wayland-protocols v0.32.13 | MIT | <https://github.com/smithay/wayland-rs> |
| wayland-scanner v0.31.11 (proc-macro) | MIT | <https://github.com/smithay/wayland-rs> |
| wayland-sys v0.31.11 | MIT | <https://github.com/smithay/wayland-rs> |
| web-time v1.1.0 | MIT OR Apache-2.0 | <https://github.com/daxpedda/web-time> |
| winapi v0.3.9 | MIT/Apache-2.0 | <https://github.com/retep998/winapi-rs> |
| windows v0.62.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-collections v0.3.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-core v0.62.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-future v0.3.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-implement v0.60.2 (proc-macro) | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-interface v0.59.3 (proc-macro) | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-link v0.2.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-numerics v0.3.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-result v0.4.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-strings v0.5.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-sys v0.61.2 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| windows-threading v0.2.1 | MIT OR Apache-2.0 | <https://github.com/microsoft/windows-rs> |
| x11-dl v2.21.0 | MIT | <https://github.com/AltF02/x11-rs.git> |
| xcursor v0.3.12 | MIT | <https://github.com/esposm03/xcursor-rs> |
