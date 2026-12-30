# Settings menu (ESC → Vectra)

The layer's settings open from the title's own pause menu, as a page of the title's: its Settings page with our tabs and rows in it. `Cache: NONE`: nothing here touches shaders.

There are two screens over the same rows (`settings/rows.rs`):

- **The page** (`settings/pause/page.rs`) is what the row opens.
- **The drawn menu** (`settings/look.rs`), painted over the game, opens where the page cannot be used, for the first start's question and with View + Menu on a pad.

| File (`crates/vectraseco-hle/src/`) | What it has |
|---|---|
| `scriptevents.rs`, `settings/pause.rs`, `settings/pause/resources.rs` | The "Vectra" row in the title's pause list and its press. Game build 1.0.2.1 only: every byte that is changed or called is checked first, and with one different there is no row |
| `settings/pause/icon.rs` | The row's car icon, drawn with the title's own vector calls when it updates the row's two pictures. The row is told by the event only it raises (`to_vectra_menu`); where anything differs the title's icon named in the resource stays |
| `settings/pause/page.rs` | The page: opening it, its tabs and rows, presses, defaults and questions |
| `settings/pause/page/item.rs`, `settings/pause/page/words.rs` | The rows in the title's memory, and our texts by the numbers the title asks with |
| `settings/pause/page/names.rs` | A value's name written in place of its number |
| `settings/menu.rs` | Open and close, what is held, a key being chosen |
| `settings/rows.rs` | The tabs, the rows, what each row may show on this PC, and setting them |
| `settings/look.rs` | The drawn menu: where things are, drawing, mouse, questions. It fills the output and is opaque; the ground (gradient and palms) is drawn once per size and kept while the screen is open |
| `settings/canvas.rs`, `settings/pointer.rs` | GDI drawing; mouse events from the window's thread |
| `settings/extra.rs`, `settings/recommend.rs`, `settings/share.rs` | Options read at the start, recommended settings, export and import |

## The page

- Our row raises `to_vectra_menu`. The page's hook of the title's event function hands it on as `to_settings` and marks the page as ours (`OURS`) until the title leaves it. Opened from its own row, Settings is the title's: every hook passes the call on.
- While it is ours, the title's functions that fill the tabs and a tab's list get our tabs and rows. The title draws them, moves the focus and plays the sounds.
- Three kinds of row (`item.rs`): a switch, a choice among named values (lists and bars alike) and a press. The title changes the value in the row and calls it back (`changed`); a row's new value or explanation is pushed to the part of the screen that shows it.
- The title's part for a choice writes the value's place ("2 / 5"), not the name it is given. The name goes in as the title writes that text (`fwuiText::ApplyText`, detoured with the rest), and the "/ 5" is hidden. A part belongs to the row whose name is beside it, under an ancestor no taller than a row. A part that is used again with the same number is not written again, so the page asks for it a few pictures after the list is filled or moves. The explanation also says the value now ("Now: …"), should the list show a number.
- The title frees the rows, through the function table each one has. Ours are only pointers after that: `clear` and `fill_tab` forget them first.
- Everything but `stale` and `takes_press` runs on the title's interface thread. `PAGE` is never held over a call of the title's, which may call back.
- A press on a button or a key's row is taken by the input (`takes_press`), as the title has no answer to it, and acted on at the page's next update. A page the title no longer updates takes none, however it was left.
- The title's page keeps a copy of its settings from when it was opened, and gives it back to its settings manager when it is left. Our rows do not change that copy, so on our page it is not given back (`give_back`), and the step that has the title ask whether to save finds no change (`look_changed`). Each row of ours acts at once and is in `settings.ini`.
- Only one of the two screens opens: once the page did, the event that would open the drawn menu is taken and does nothing.
- The title's six ways of restoring defaults are held back while the page is ours, so that none of its own settings changes.
- `install` compares the first bytes of every function it hooks before it changes any. With one different the page is not used at all, and the row opens the drawn menu.

## Rules

- **F10** does nothing, from the first frame. Only in a build where the row cannot be placed (`pause::install` refuses it, before the title runs) does it open the menu, as there is no other way in on a keyboard. Do not tie this to the title having read its pause menu: it reads part of it only at the first pause, and until then F10 opened the menu.
- **One value, one name.** The default is one of the values and is named (in the drawn menu's list, in the page's explanation), never a value beside the others. Choosing it writes nothing to the file.
- **Every row and value is shown on every PC** (`Here` in `rows.rs`), so nobody looks for an option that seems gone. What this PC cannot have (DLSS or Reflex on AMD) is dim, says so and cannot be chosen (the page passes over such values and names them in the explanation); a row without effect as the other options stand (HDR brightness with HDR off, the DualSense's without one) is dim and can still be set.
- **An option set by the environment or the command line** is shown, locked, with "Set in the launcher".
- **Visual quality** (`visual_quality`) stands for several of the title's options at once (`RAISED` and `raised` in `vectraseco-game` `settings.rs`): it raises the title's own value of each, never lowers one, and leaves alone those the player set. The rows of those options then show the raised value as their default. It reaches the title in one hand-over (`menu::change`, `hand_over`), but the 16x texture filter only at the next start: the title's samplers are made once and the card may be reading them. Reflections are left out until their size one level up is seen in a capture (at the full size, two of the title's programs draw dark lines).
- **Ray Regeneration** (`ray_regeneration`, off by default) is `vectraseco-gpu`'s `rayregen`. It takes effect at once and has no variable. Shown as unavailable except on AMD cards that have the denoiser and with its DLL in the `fsr` folder.
- Options left out of the menu stay in `settings.ini` and are read as before.

## Texts

- All in `locales/*.json`: `vectra.<option>.name` and `.about`, `vectra.key.<action>.name`, `vectra.v.*` for values, `vectra.note.*`, `vectra.foot.*`, `vectra.ask.*`, `vectra.group.*` for the page's headings.
- Names have at most 28 characters and no full stop; explanations have at most 150 and end with one. No file names, variables or the layer's inner words. No two values of an option share a name. The tests in `rows.rs` check this in all 11 languages.
- To see every tab without the game, run the ignored test `look_picture` with `VSECO_MENU_SHOT=<folder>` (and `VSECO_LANGUAGE`); it writes `.ppm` pictures.

## Benchmark from the pause menu

The benchmark needs the title running. After **Start**, the layer closes its screen and presses the pause button for the player (at 0.3 s, and once more at 3 s if the scripts still stand). The page first tells the title to close the pause menu, and the button follows 1.5 s later only if it did not; after 10 s it gives up and says so.

The end of a run or a recording opens no menu: a notice at the top says the result for 15 s (`bench.box.done`, or what went wrong) and the game goes on, as the player, the camera and the weather are put back by the title's scripts, which stand still in its pause menu. The page's Benchmark tab keeps the last result. The Esc that stops a run is kept from the title until it is let go.
