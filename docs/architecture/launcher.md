# VectraSeco Launcher

Desktop launcher in `apps/vectraseco-launcher`. `Cache: NONE`. It does not touch `vectraseco-gpu`, `vectraseco-shader`, or `vectraseco-hle`.

The window is Tauri v2 (WebView2) with a Vue 3 + Tailwind UI in `apps/vectraseco-launcher/ui/`. Domain logic stays in Rust: `config.rs`, `runner.rs`, `cache.rs`, `updater.rs`, `host.rs`, `commands.rs`, `benchmarks.rs`, `saves.rs`, `support.rs`, `user_env.rs`, `controls.rs`, `profiles.rs`, `session.rs`, `background.rs`. A gamepad moves the focus (LB/RB change section) while the game is not running; a user picture can sit behind the window. The UI language lives in `ui/src/i18n/` (`pt-BR`, `en`, `es`) with `t()` and an `auto` mapping from `navigator.language`.

The Tauri + Vue plan from the repository root was applied and removed. The launcher v2 cycle (`grok_launcher_v2_plan.md`) was applied and folded here. Headless `prepare-shaders` (runtime R5.2) is documented below; the rest of that `Cache: NONE` cycle is in [GPU bindings](gpu-bindings-and-pso.md) and [AMD RDNA](amd-rdna.md).

---

## Layout on disk

```text
apps/vectraseco-launcher/
├── Cargo.toml
├── build.rs                 # tauri_build::build()
├── tauri.conf.json          # frameless, 980×700 minimum, #0B0D12, frontendDist: ui/dist
├── capabilities/default.json
├── icons/                   # SVG mark + Windows .ico
├── src/
│   ├── main.rs              # Tauri entry, command registration
│   ├── commands.rs          # IPC: init, save, pick folder, launch, cache, paths, releases, benches, zip, saves, support
│   ├── config.rs            # root, game-dir.txt, vectraseco-launcher.json
│   ├── runner.rs            # vectraseco.exe command line, VSECO_* env, session log, prepare-shaders
│   ├── user_env.rs          # <root>\user.env over the profile
│   ├── process.rs           # Win32 ToolHelp + image path: is this install's vectraseco.exe running
│   ├── cache.rs             # cache size/delete; vectraseco-play-*.log; zip-logs; user.env
│   ├── benchmarks.rs        # data\benchmark\results.csv, settings\ and curves\
│   ├── saves.rs             # read-only zip of data\7952987A\saves and storage
│   ├── updater.rs           # release list, signed install, rollback
│   ├── support.rs           # recent logs and backups, file checks, vectraseco recommend
│   └── host.rs              # OS / CPU / RAM / GPU / VRAM for Sistema
└── ui/                      # Vue 3 + Vite + Tailwind (node_modules and dist are gitignored)
    └── src/
        ├── App.vue          # window shell: title bar with section tabs, section outlet, crash banner, footer, modals
        ├── composables/
        │   ├── useLauncher.ts   # reactive state, Tauri listeners, invoke actions
        │   └── useNotices.ts    # what the bell keeps
        ├── components/
        │   ├── sections/    # Home, Settings, Versions, Performance, Support
        │   └── *.vue        # Icon, NoticeBell, NoticeToasts, NoticeItem, ConsoleArt, SunsetScene, Segmented, ReleaseNotes, SettingRow, ToggleSwitch, modal, splash, onboarding, logos
        ├── i18n/            # pt-BR, en, es
        └── types.ts         # IPC contracts
```

The install root is the folder that contains `vectraseco-launcher.exe`, or the parent of `bin` when the exe lives in `bin`. Logs, cache, saves, and `bin\vectraseco.exe` stay in that folder. Use the copy on the desktop (`VectraSeco\`), not the git tree.

`App.vue` calls `useLauncher()` once and provides the result; sections read it with `injectLauncher()`, so the Tauri listeners and the status timer are registered only once.

---

## Contract with `vectraseco.exe`

`--execute` is a boolean flag (never `--execute 1`):

```text
<root>\bin\vectraseco.exe run "<game_dir>\game_scarlett_master.exe" --execute [--console series-x|series-s] [--stream-budget <MB>] [-- -skipToIIS]
<root>\bin\vectraseco.exe prepare-shaders "<game_dir>" --prepare-mode fast
```

`prepare-shaders` (R5.2) warms `cache\shaders` with the same adapter / wave / view-heap keys as Play. It does not map the title or open a window. Stdout is the launcher contract: `PROGRESS n/total` and a final `prepared N/T shaders (hits cached, misses newly translated, P pipelines, S skipped)` line. The launcher uses `fast`: translations only, since the game makes its pipelines itself before it takes input. `--prepare-mode balanced|full` also creates host pipelines (`--pipelines` is `full`). Play stays blocked while it runs.

Fallback is `<root>\vectraseco.exe`. `current_dir` is always `<root>` so `controls.ini`, `locales\`, and `logs\` resolve. Inherited `VSECO_*` and older-prefix keys are stripped before the selected profile is injected.

The child is spawned with `CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW` on Windows. The launcher keeps the process handle in a wait thread and emits `game-exited` with `exit_code`. Closing the launcher does not kill the game. Stdout and stderr go to a new session file, not a console window. A non-zero exit refocuses the window and shows a crash banner (with extra copy for `0x887A0006` and `0x80000003`).

**`user.env`.** Play and shader prewarm read `<root>\user.env` after building the profile, with the format of `bin\launch.ps1`: one `NAME=value` per line, `#` or `;` comment lines, one pair of outer quotes dropped, `NAME=` unsets the variable. It wins over the profile; a `VSECO_X` line also drops the profile's `VSECO_X` unless the file sets that too. An unusable line is skipped. The session log starts with `launcher` lines naming the variables applied and the lines skipped, never their values. `<root>\user.ps1` runs after it in a hidden PowerShell 5.1 with `$here` and `$bin` set; the variables it changes are applied, its output is dropped, and it is stopped after 30 s. `cache\`, `data\` and `logs\` are created before the spawn.

Injected paths:

| Variable | Value |
| --- | --- |
| `VSECO_CACHE_DIR` | `<root>\cache` |
| `VSECO_DATA_DIR` | `<root>\data` |
| `VSECO_DLSS_PATH` | `<root>\bin\dlss` |
| `VSECO_FSR_PATH` | `<root>\bin\fsr` |
| `VSECO_SHADER_REPLACE` | `<root>\bin\shader-replace` |

Always-injected UI switches: `VSECO_DISPLAY_MODE`, `VSECO_FRAME_RATE` (`30` / `40` / `60`, or `240` for unlocked), `VSECO_D3D12_DRED`, `VSECO_D3D12_DEBUG`, `VSECO_SHADER_OPT` (`639` or `127`), `VSECO_TRAINER`, `VSECO_PROMPTS`, `VSECO_DS_TRIGGERS`. `VSECO_D3D12_DRED` is never on by itself: only the saved switch or the crash banner's detailed Play sets it.

Optional overrides (left unset when **Auto**, so `settings.ini` / the Vectra menu still win): `VSECO_LANGUAGE` (when not `auto`), `VSECO_UPSCALER`, `VSECO_UPSCALER_SCALE`, `VSECO_FRAME_GENERATOR`, `VSECO_FRAME_GENERATION`, `VSECO_FSR_FG_VERSION`, `VSECO_ANTILAG2`. Stream budget is a CLI flag (`--stream-budget <MB>`), not an env var.

Play-block and status strings that the UI shows are stable codes (`missing_game_dir`, `missing_game_exe`, `missing_runtime`, `already_running`, `cache_cleared`, …). The frontend translates them.

The Play button shows the playing label while `vectraseco.exe` from this install is running (spawn pid, then ToolHelp + image path).

---

## Session logs, zip-logs, and save backup

Each Play creates `<root>\logs\vectraseco-play-YYYYMMDD-HHMMSS.log` (UTC stamp; `-2`, `-3`, … if the same second is taken). **Pré-aquecer shaders** writes `<root>\logs\vectraseco-prepare-YYYYMMDD-HHMMSS.log` the same way. The **Logs** button opens the newest `vectraseco-play-*.log`, or a leftover `play.log`. `vectraseco.exe startup-report` uses the same newest-file rule.

**ZIP de logs** runs `<root>\bin\vectraseco.exe zip-logs` from the install root adds the settings and the PC's description, and selects the ZIP in Explorer.

**Relatar problema** (`report.rs`, `ReportDialog.vue`) asks what happened and for a sentence, then shows the text and the files. It runs `zip-logs` for a draft, offers the last two session logs and the rest, and writes `logs\vectraseco-relato-*.zip` with what stays ticked; `user.env` starts unticked. It opens the GitHub form `launcher_report.yml` with the text in the address (that file must be on the default branch). Nothing is sent by the launcher.

**NVIDIA profile.** With an NVIDIA card on Windows, Play first runs `vectraseco.exe nv-profile --read` (`nvprofile.rs`, no administrator, at most 5 s). Under 1024 MiB, `NvProfileModal.vue` explains and, on a yes, `nv-profile --mb 2048` runs through `ShellExecuteExW` with `runas`; the launcher waits for it and reads the value again before saying it was applied. 1024 MiB is left as it is. The game opens whatever the answer. A no, or a failure, is kept in the window's `localStorage` (`vectraseco.nvRefused`), so Play does not ask again until the profile was seen in place; the button in Support still applies it. A value that cannot be read only gives a notice. The write and the question have not been tried on an NVIDIA card yet.

After the card is lost, the crash banner offers one Play with DRED on (`launch_game` with `detailed`).

**Backup de saves** zips `<root>\data\7952987A\saves` and `storage` to `<root>\backups\saves-YYYYMMDD-HHMMSS.zip`. The source under `data\` is read-only.

---

## Persistence and cache

- `game-dir.txt`: UTF-8 without BOM. A leading BOM is stripped on read.
- `vectraseco-launcher.json`: `LauncherConfig` with `#[serde(default)]`. Missing keys keep the defaults (Series X, borderless, skip intro, Shader Opt 639, trainer, DualSense, minimize after launch, `language: auto`, picture overrides Auto; DRED and D3D12 Debug off; a `dred` saved without `dred_chosen`, by a version that had it on by default, is read as off). `onboarding_seen` records whether the first-run guide (`Onboarding.vue`: folder, goal, shaders, ready) finished; the footer opens it again.
- Cache delete targets only `<root>\cache`. Junctions and any path that is `data` or `7952987A` are refused. `get_cache_size` uses the same lock.
- If `<root>\user.env` exists, Home says it is active and Settings → Advanced has a button to open it.

---

## Window and identity

Frameless window, 980×700 minimum, resizable and maximizable. Flat sunset look: purple ground `#210A3A`, pink `#FF4A86` for what is selected, yellow `#FFC56B` for Play, orange `#FF8A5C` for the slow-opening notice's icon; Anton for titles. The values are in `ui/src/style.css`. The Vectra menu and the F9 panel keep the older "Vice Dusk" palette. The version in the title bar opens Versions; the Ko-fi button sits beside it.

**Notices.** A notice shows in the corner for 8 seconds of the window being in focus (Play minimizes it), then stays behind the bell in the title bar, which counts the unread ones. `useNotices.ts` keeps the last 30 in the window's `localStorage` (`vectraseco.notices`) as codes, translated when drawn. An event (`notices.post`) stays until closed; a few brief ones, such as "folder opened", are not kept. A situation (`situations` in `useLauncher.ts`: slow opening, newer version, low VRAM on Series X, NVIDIA heap, D3D12 Debug, OneDrive) leaves by itself when it ends and, closed by hand, stays away until then. What blocks Play, progress bars, confirmations and the crash banner stay where they are.

A notice warns that the next opening is slow when no `created-pipelines.bin` exists, or until the first game of a new version has ended. The version last played is in the window's `localStorage` (`vectraseco.playedVersion`).

| Section | Contents |
| --- | --- |
| Home | Game folder, Play with the FPS limit, screen mode and frame generation under it, Series X / S, last session (`last-session.json`), in whose place come a summary when the game closes and, after an update, what is new (`HomeNews.vue`); car colour and scenery (`useGarage.ts`, kept in the window's storage); release notes; after a crash, a one-time safe mode |
| Settings | A goal (`goals.ts`: more FPS, balanced, prettier; each sets the console profile and the upscaler's quality), then Customize: display, controls, keys (`controls.ini`, saved as Custom), profiles (`profiles.json`) and reset, switches for documented `user.env` variables, upscaler, frame generation, the `vectraseco recommend` output; Advanced (closed by default) holds frame generator, FSR FG version, Anti-Lag 2, stream budget, DRED, Shader Opt, D3D12 Debug |
| Versions | Published releases with notes; install or go back |
| Performance | Two benchmark runs compared: a sentence with the result (under 2% is a tie; other routes or frame generation are not compared), numbers, FPS per second, settings that differ; runs can be named (`names.json`) and deleted |
| Support | What to try for each problem (`TroubleGuide.vue`), the report window and Ko-fi; below, recent logs, diagnostics ZIP (logs, settings, PC), save copies by day and restore (`SavesTimeline.vue`; automatic `auto-` copy before each Play, newest 10), old `antigo-` folders (their `data\` is never removed), cache and shader prewarm, file checks, PC details |

## Releases and updates

A release is installable with three assets: `vectraseco-windows.zip`, `checksums.sha256` (`version <tag>` and the zip's SHA-256) and `checksums.sha256.sig` (Ed25519, hex). The launcher refuses to install while `UPDATE_PUBLIC_KEY` in `updater.rs` is `None`. The owner makes the key once and keeps the private file out of the tree:

```powershell
cargo run -p vectraseco-launcher --example sign_release -- keygen <keyfile>
```

The package is staged under `<root>\updates\staging`; only the launcher, `bin\vectraseco.exe`, `bin\shader-replace\`, `LICENSE` and `NOTICE.md` are accepted. The files replaced move to `updates\rollback` (or `rollback-2`, ... while a launcher still open keeps the last one from being deleted), `shader-replace` as a whole folder, and a failed swap moves them back. Installing is refused while the game or a prewarm runs. The release list is kept in `updates\releases.json` for offline use. `RELEASE_SOURCES` in `updater.rs` lists where releases are looked for; after them comes the user's reserve address (`update-source.txt`, https only, set in Versions). The first source that answers is used, for the list and again for the package. A source answers with the array of GitHub's Releases API, which Forgejo and Gitea also send and a plain JSON file can hold (`tag_name`, `published_at`, `body`, `prerelease`, `assets[].name` and `.browser_download_url`). No source is trusted: the package must match the signed manifest. The API needs a repository that users can read without a token.

`KOFI_URL`, `DOCS_URL` and the repository links are constants in `updater.rs`.

---

## Verification

```powershell
npm --prefix apps/vectraseco-launcher/ui run build
cargo check --workspace --features diagnostics
cargo test -p vectraseco-launcher
$env:RUSTFLAGS='-C target-cpu=znver3'; cargo build --profile local -p vectraseco-launcher
```

To look at the screens without building Rust, `npm --prefix apps/vectraseco-launcher/ui run dev` and open `http://localhost:1420/` in a browser. Outside Tauri, a development build answers every command with made-up data from `ui/src/dev/preview.ts`; `?scene=cold`, `update`, `notices`, `no-folder`, `tour` or `crash` picks a situation. `run build` leaves that file out.

Deploy over the existing desktop folder (same filename, never a `v2` copy). Fails if the launcher is still running:

```powershell
pwsh -File apps/vectraseco-launcher/deploy-desktop.ps1
# also replace bin\vectraseco.exe:
pwsh -File apps/vectraseco-launcher/deploy-desktop.ps1 -Runtime
```

Release assets and installer (`-RuntimeDir` supplies the third-party DLLs, which are not in git):

```powershell
pwsh -File apps/vectraseco-launcher/pack-release.ps1 -RuntimeDir <VectraSeco folder> -KeyFile <keyfile>
```

The launcher builds without `target-cpu` and runs on any x86-64 CPU. `vectraseco.exe` builds for `x86-64-v3` (AVX2, FMA, BMI), which the game's own code already needs; on a CPU without it Play is refused with `block.old_processor`. `-PgoProfile <file.profdata>` builds it with a learned profile ([overview.md](overview.md)). `-Zen3` also makes `vectraseco-zen3.zip`, the same package built for AMD Zen 3 and newer, to be unpacked over an existing install. Its name leaves out `windows` because launchers install the first zip that has it. With `makensis` on `PATH` it also builds `installer.nsi`: per user, no administrator rights, `%LOCALAPPDATA%\Programs\VectraSeco`. Uninstalling leaves saves, backups, logs and the user's settings files.

`apps/vectraseco-launcher/ui/node_modules/` and `ui/dist/` must stay gitignored. The local profile embeds the Vite bundle via Tauri `custom-protocol`.

## Errors and slow operations

- Commands that walk or write many files are `#[tauri::command(async)]`. One that changes the install folder or the saves holds `LauncherState::working` (`busy_operation` for a second one), and one that would replace files in use also requires no game, preparation or update.
- The backend returns stable codes (`file_in_use`, `backup_failed`, …) that the window translates from `block.*` / `status.*`.
- State files are written with `cache::write_atomic`. A restore swaps `saves` and `storage` together or neither. Clearing renames `cache` first, so a cache in use is refused whole.
- `updates\rollback` and its numbered siblings are removed at the next start, not during the update: each holds the launcher that was running, and Windows does not delete a running program (error 5).
