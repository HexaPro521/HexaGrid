# HexaGrid

HexaGrid is a spreadsheet editor for Windows, Linux, macOS and the browser, written in Rust with egui/eframe.
It is one of the Hexa apps, which look and work alike. `README.md` says what it can do.

## Code
- `model.rs`: workbook, sheets, cells. `formula.rs`, `engine.rs`, `functions.rs`, `scalar.rs`: parser, recalculation, functions.
- `ops.rs`: edits of several cells. `numfmt.rs`, `cond.rs`: formats. `io.rs`, `xlsx_read.rs`, `xlsx_write.rs`: files.
- `ui/`: window, grid, editor, dialogs, charts. `ui/web.rs` with `web/bridge.js`: the browser.

## Checks
- Run `cargo test` before every commit and, after touching `#[cfg]` lines or web code, build the website.
- `tests/calc.rs`, `tests/files.rs`, `tests/ui.rs`. With `SHOTS=1` the last one stores pictures in `target/shots`.
- Website: `web/build.sh` writes `dist/web`.

## Rules
- Its files end in `.hexagrid`. Older `.hexa` files must keep opening.
- The look comes from `vendor/hexa-ui`, a copy of the shared `Software\Shared\hexa-ui`. Never edit the copy: change the
  shared one and run `Software\Shared\sync.ps1`. Without that folder, leave the shared look as it is and say so.
- For colours use `hexa_ui::Palette` or this app's own theme constants. Dark is the default and greys stay neutral.
- It must work on phones: below 620 points (`hexa_ui::narrow`) nothing may stick out, everything works by touch, and the
  `phone` test stays green.
- The Android app is its website in a small shell (`Software\Shared\android`); `release.ps1 -For android` makes it.
- Releases and the website are made only with `Software\release.ps1`. Raise the version in `Cargo.toml` first.
- Commit every finished change once its tests pass. Push and publish only when asked.
- The `target` folder holds only build output.
- The code is public, under 0BSD (`LICENSE`): commit no private data, addresses or keys. After changing a library or font, run
  `python -X utf8 Shared/licence/make.py <App>` in the `Software` folder, which renews `THIRD-PARTY.txt`.
- On the web, eframe draws with `glow` (see `Cargo.toml`), not wgpu, whose WebGL drawing stays empty in Safari on the iPhone simulator.
