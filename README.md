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
- **Data**: sort, filter, find and replace, validation lists, duplicate removal, names, notes.
- **Charts**: column, stacked column, bar, line, area, scatter, pie, doughnut.
- **Files**: `.xlsx`, `.csv`, `.tsv`, and its own `.hexa`. Exports `.html`. Prints through the browser.
- **Safety**: undo for 200 steps, unsaved work is stored every 30 seconds and offered after a crash.

Press F1 for the keyboard shortcuts.

## Limits

- Macros, pivot tables, pictures, and references to Excel tables such as `Table1[Qty]` are not supported. HexaGrid
  lists what it cannot keep when it opens such a file, and asks before it saves over it.
- CSV and TSV files hold only the values of one sheet.

## Tests

    cargo test
    set SHOTS=1 && cargo test --test ui     (stores pictures in target\shots)

## Source

| File | Purpose |
|---|---|
| `src/model.rs` | Workbook, sheets, cells, styles |
| `src/formula.rs`, `engine.rs`, `functions.rs`, `scalar.rs` | Parser, recalculation, functions |
| `src/ops.rs` | Edits: insert, paste, fill, sort, filter, replace |
| `src/numfmt.rs`, `cond.rs` | Number formats, conditional formats |
| `src/io.rs`, `xlsx_read.rs`, `xlsx_write.rs` | Files |
| `src/ui/` | Window, grid, editor, dialogs, charts |

Settings and recovery files are in `%APPDATA%\HexaGrid` on Windows, `~/Library/Application Support/HexaGrid` on macOS and
`~/.config/HexaGrid` on Linux.

The macOS and Linux versions contain the Liberation Sans and Phosphor fonts; see `assets/fonts/LICENSES.txt`.

A pushed tag such as `v0.1.0` builds, tests and publishes all three versions (`.github/workflows/release.yml`).
