# Contributing to PC-5x86

Thank you for considering a contribution. All help is welcome: reporting
bugs, suggesting features, and improving the code or the documentation.

## Reporting bugs and suggesting features

* Look in the [Issues](https://github.com/adalmolen/pc5x86/issues) tab first
  to see whether your bug or idea is already there. If not, open a new issue.
* Say which computer and operating system you use, which DOS or Windows
  version and program runs in the emulator, and what you did, expected and
  saw. A screenshot and your `pc5x86.toml` help.
* Do not attach disk images, CD images or other copyrighted software.

## Submitting changes (pull requests)

The `main` branch is protected: every change goes through a pull request.

1. Fork this repository to your own GitHub account.
2. Clone your fork:

   ```bash
   git clone https://github.com/<your-name>/pc5x86.git
   ```

3. Create a branch from `main` with a descriptive name:

   ```bash
   git checkout -b fix/issue-description
   # or, for a new feature:
   git checkout -b feature/feature-name
   ```

4. Make your changes and test them (see below).
5. Commit with a clear message:

   ```bash
   git commit -m "Brief description of what you changed"
   ```

6. Push the branch to your fork:

   ```bash
   git push origin your-branch-name
   ```

7. Open a pull request on the original repository, targeting `main`, and
   fill in the template.

GitHub builds every pull request for macOS, Windows and Linux. The
maintainer reviews it before it is merged. A merge into `main` publishes a
new `latest` release automatically.

## Guidelines

* Keep a pull request small and focused on one bug or feature.
* Follow the style of the code around your change. The source is not
  formatted with rustfmt, so please **do not run `cargo fmt`** on it: that
  would hide your change among thousands of others.
* The emulator is written from scratch. Do not copy code from other
  emulators or network stacks (DOSBox, 86Box, PCem, QEMU, Bochs, slirp and
  so on), whatever their licence. Chip data sheets and other public
  documentation are fine; name your source in a comment.
* Do not add dependencies. The only external libraries are minifb, rfd and
  cpal; discuss an exception in an issue first.
* The program without window and sound must keep building
  (`--no-default-features`).
* Never commit copyrighted software, ROMs, or disk and CD images.
* Texts in the program, the manual and comments are in English.
* Update `README.md` when settings, options or controls change.

## Testing

```bash
cargo test --release --no-default-features   # processor, FPU, sound, network
cargo build --release                        # with window and sound
```

The first command replaces `target/release/pc5x86` by the version without a
window, so build last. The chapter "Starting from the command line" in
`README.md` explains how to run the emulator without a window and take
screenshots.

## Licence of your contribution

PC-5x86 is licensed under the GNU General Public License v3.0 (see
`LICENSE`). By submitting a contribution you agree that it is distributed
under that licence, and you confirm that you have the right to submit it.

## Questions?

Open an issue to discuss your idea before you start.
