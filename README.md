# HexaGrid

A native spreadsheet editor for Windows, macOS and Linux, written in Rust.

## Download

Get the newest version from the **Releases** page:

- **Windows** (64-bit): `HexaGrid-windows-x64.exe`. Run it; there is nothing to install.
- **macOS** 11 or later (Apple and Intel chips): `HexaGrid-macos-universal.zip`. Unpack it and open HexaGrid.app.
- **Linux** (64-bit, glibc 2.35 or later, such as Ubuntu 22.04): `HexaGrid-linux-x64.tar.gz`. Unpack it and run `./hexagrid`.

The programs are not signed. Windows may show a SmartScreen warning: choose *More info*, then *Run anyway*. macOS
blocks the first start: allow it in *System Settings > Privacy & Security*.

## Build and run

    cargo run --release
    cargo run --release -- "C:\path\to\book.xlsx"

The program is `target/release/hexagrid` (`hexagrid.exe` on Windows).

## What it does

- **Formulas**: more than 200 functions, including XLOOKUP, LET, FILTER, SORT and other functions that fill
  several cells. Only the cells affected by a change are recalculated.
- **Entry**: click or use the arrow keys to insert references, coloured references, function completion, argument help,
  F4 for absolute references, fill handle, Alt+Enter for a new line.
- **Format**: fonts, colours, borders, alignment, wrapping, merged cells, number formats, conditional formatting.
- **Data**: sort, filter, summary tables (pivot tables: up to four levels of rows, columns and several values, updated with one click), goal seek (the number that makes a formula give a result), find and replace, validation lists, duplicate removal, a column split into several, names, notes.
- **Finished sheets** to start with: a budget, an invoice, grades and a year calendar. File > New from.
- **Charts**: column, stacked column, bar, line, area, scatter, pie, doughnut. Tiny ones inside a cell with
  `=SPARKLINE(A1:F1, "column")`, which Excel files keep.
- **Files**: its own `.hexagrid` (older versions: `.hexa`), `.xlsx`, `.csv`, `.tsv`. Also opens `.ods`, old `.xls`, `.xlsb` (values and formulas) and lists in `.json`. Exports `.html`. Prints through the browser.
- **Graphics**: drawn on the GPU with Vulkan on Windows and Linux (DirectX 12 as the backup on Windows) and Metal on
  macOS. OpenGL is used only if none of these work. The Help window (F1) shows what is in use.
- **Animations**: short, and never in the way of typing. *View > Animations* turns them off; by default HexaGrid follows
  the system's "reduce motion" setting.
- **Safety**: undo for 200 steps, unsaved work is stored every 30 seconds and offered after a crash.

Press F1 for the keyboard shortcuts.

## Limits

- Macros, pivot tables in Excel files, pictures, and references to Excel tables such as `Table1[Qty]` are not supported. HexaGrid
  lists what it cannot keep when it opens such a file, and asks before it saves over it.
- CSV files keep the separator they had. **File > Separator in CSV files** changes it.
- CSV and TSV files hold only the values of one sheet.

## Tests

    cargo test
    set SHOTS=1 && cargo test --test ui     (stores pictures in target\shots)

## 32-bit computers

    rustup target add i686-pc-windows-msvc
    cargo build --release --target i686-pc-windows-msvc

For Linux, `cargo zigbuild` builds `i686-unknown-linux-gnu.2.31` and `armv7-unknown-linux-gnueabihf.2.31` on any system.
A 32-bit program can use only 2 to 4 GB of memory, so it refuses workbooks with a sheet of more than 128 MB unpacked,
about 3 million filled cells.

## Web version

    web/build.sh    # builds into dist/web

It is live at <https://hexapro521.github.io/HexaGrid/>. `..\release.ps1 HexaGrid -For web`, then `..\release.ps1 HexaGrid -Site`, updates it.

This needs `rustup target add wasm32-unknown-unknown` and `wasm-bindgen` in the version that `Cargo.lock` names.
Files stay in the browser: opening reads them on the page, and saving puts them in the downloads folder.
It draws with WebGPU, or with WebGL 2 where that is missing. `web/bridge.js` holds the browser side.

## Graphics speed

    cargo run --release --example gpu_bench

Set `WGPU_BACKEND` to `vulkan`, `dx12`, `metal` or `gl` to compare them. The same variable works for HexaGrid itself.

## Source

| File | Purpose |
|---|---|
| `src/model.rs` | Workbook, sheets, cells, styles |
| `src/formula.rs`, `engine.rs`, `functions.rs`, `scalar.rs` | Parser, recalculation, functions |
| `src/templates.rs` | The finished sheets |
| `src/ops.rs` | Edits: insert, paste, fill, sort, filter, replace |
| `src/numfmt.rs`, `cond.rs` | Number formats, conditional formats |
| `src/io.rs`, `xlsx_read.rs`, `xlsx_write.rs` | Files |
| `src/ui/` | Window, grid, editor, dialogs, charts |

Settings and recovery files are in `%APPDATA%\HexaGrid` on Windows, `~/Library/Application Support/HexaGrid` on macOS and
`~/.config/HexaGrid` on Linux.

The macOS and Linux versions contain the Liberation Sans and Phosphor fonts; see `assets/fonts/LICENSES.txt`.

A pushed tag such as `v0.1.0` builds, tests and publishes all three versions (`.github/workflows/release.yml`).

## Releases

`release.ps1` in the folder above this one makes the downloads of every Hexa app in the same way:

    ..\release.ps1 HexaGrid

They go to `Releases\HexaGrid\<version>` there, as `HexaGrid-<version>-<system>`, with their checksums.
The look (colours, fonts, the gradient, icons) is shared too: change it in `Shared\hexa-ui`, then run
`Shared\sync.ps1`, which updates the copy in `vendor/hexa-ui`.

## Phones

It works by touch on Android (the `.apk` of a release) and on iPhones and iPads (open the website and choose
**Share > Add to Home Screen**).

## Licence

HexaGrid is free and open source under the [BSD Zero Clause License](LICENSE): use it, change it, share it or sell it, for any
purpose. Naming the author is welcome, but not needed. Libraries and fonts by other people keep their own licences, which are
in [THIRD-PARTY.txt](THIRD-PARTY.txt); pass that file on with the app.
