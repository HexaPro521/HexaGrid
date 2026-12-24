# HexaGrid

A native spreadsheet editor for Windows, written in Rust.

## Build and run

    cargo run --release
    cargo run --release -- "C:\path\to\book.xlsx"

The program is `target\release\hexagrid.exe`. It is a single file and needs no installer.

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

Settings and recovery files are in `%APPDATA%\HexaGrid`.
