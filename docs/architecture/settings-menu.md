# Settings menu (ESC → Vectra)

The layer's settings open from the title's own pause menu. `Cache: NONE`: nothing here touches shaders.

| File (`crates/vectraseco-hle/src/`) | What it has |
|---|---|
| `scriptevents.rs`, `settings/pause.rs`, `settings/pause/resources.rs` | The "Vectra" row in the title's pause list and its press. Game build 1.0.2.1 only: every byte that is changed or called is checked first, and with one different there is no row |
| `settings/pause/icon.rs` | The row's car icon, drawn with the title's own vector calls when it updates the row's two pictures. The row is told by the event only it raises (`to_vectra_menu`); where anything differs the title's icon named in the resource stays |
| `settings/menu.rs` | Open and close, what is held, F10, a key being chosen |
| `settings/rows.rs` | The tabs, the rows, what each row may show on this PC, and setting them |
| `settings/look.rs` | The screen: where things are, drawing, mouse, questions. It fills the output and is opaque; the ground (gradient and palms) is drawn once per size and kept while the screen is open |
| `settings/canvas.rs`, `settings/pointer.rs` | GDI drawing; mouse events from the window's thread |
| `settings/extra.rs`, `settings/recommend.rs`, `settings/share.rs` | Options read at the start, recommended settings, export and import |

## Rules

- **F10**: with the row there, a tap says where the settings are and a hold of 2 seconds opens them. Without the row, F10 opens them at once.
- **One value, one name.** The default is marked in the list (`default`), never a value beside the others. Choosing it writes nothing to the file.
- **Every row and value is shown on every PC** (`Here` in `rows.rs`), so nobody looks for an option that seems gone. What this PC cannot have (DLSS or Reflex on AMD) is dim, says so and cannot be chosen; a row without effect as the other options stand (HDR brightness with HDR off, the DualSense's without one) is dim and can still be set.
- **An option set by the environment or the command line** is shown, locked, with "Set in the launcher".
- Options left out of the menu stay in `settings.ini` and are read as before.

## Texts

- All in `locales/*.json`: `vectra.<option>.name` and `.about`, `vectra.key.<action>.name`, `vectra.v.*` for values, `vectra.note.*`, `vectra.foot.*`, `vectra.ask.*`.
- Names have at most 28 characters and no full stop; explanations have at most 150 and end with one. No file names, variables or the layer's inner words. No two values of an option share a name. The tests in `rows.rs` check this in all 11 languages.
- To see every tab without the game, run the ignored test `look_picture` with `VSECO_MENU_SHOT=<folder>` (and `VSECO_LANGUAGE`); it writes `.ppm` pictures.

## Benchmark from the pause menu

The benchmark needs the title running. After **Start**, the layer closes its screen and presses the pause button for the player (at 0.3 s, and once more at 3 s if the scripts still stand); after 10 s it gives up and says so.
