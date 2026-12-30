# Changelog

## 0.1.5 (not released yet)

Shaders are compiled again once after this update, so the first start takes longer.

### In the game

- Less work for the processor, in many small cuts: recording and sending the frame, reading game files, sound, controllers and ray tracing's memory. On the test PC, two laps of one benchmark route went from 40.3 to 42.3 FPS on average against 0.1.4; the 1% low did not change. The last changes of this version came after that measure and have only been tried in free play. Results on other PCs will differ.
- Files the game unpacks again and again now take up to 16 GB of the cache folder on an SSD and 8 GB on another drive (it was 4 GB). It still never uses the drive's last 10 GB.
- The threads that record the frame go one step ahead in line for a processor while they work.
- On cards with 14 GB or more, ray tracing keeps its memory while there is room, instead of giving it back and asking again, which held the card for up to 3.5 ms in one frame.
- On cards with under 10 GB, less video memory is left unused between pieces of different sizes. Tried only outside the game.
- The sun's shadow shader was made shorter, with the same result.
- Streaming budget: the menu warns when the chosen size is more than the card has room for, which can halve the frame rate.
- At the end of a benchmark a notice shows the result for 15 seconds and the game goes on. The menu no longer opens by itself, and the Esc that stops a run no longer opens the pause menu.
- With a controller in use, the pointer no longer shows on the map until the mouse is used, and it hides as soon as the map closes.
- Fixed a fault in the shader translator that could stop it on some shaders.
- After the upscaler's mode is changed in the menu, some old data could be used for a moment. Fixed: ten changes in a row in the game, no error in the log.

### Graphics cards

- A card or driver without D3D12 enhanced barriers is now refused with a clear message, in place of a black picture.
- The log says what the graphics driver offers, which helps with problem reports.
- Intel Arc: a fix for the crash while the shaders are made. Tried with Intel's own shader compiler, not yet on a card. A stop later in the game, with ray-traced distant shadows, is still open.

### Launcher

- On NVIDIA cards, Play checks the driver's shader memory. When it is under 1024 MB the launcher explains, asks Windows for permission and sets 2048 MB for VectraSeco only. The game opens even if you say no. Not yet tried on an NVIDIA card.
- DRED, the graphics card's crash recorder, never turns itself on. One left on by an older version is turned off once.

### Tested

- Free play on an RX 9060 XT with a Ryzen 7 5800X3D: over 2 hours on the build before the last fix, and about 10 minutes on the last one, without a crash.
- Not tried: NVIDIA and Intel cards, Radeon RX 6000 and 7000, cards with under 10 GB, the installer and the update from 0.1.4.

## 0.1.4 (2026-12-27)

Shaders are not compiled again after this update. The first start can still take a little longer than usual.

### In the game

- The settings are now in the game's own pause menu: ESC, then Vectra. F10 no longer does anything. Only in a version of the game where the row cannot be added does it still open them.
- Vectra opens a page of the game's own menu, like its Settings page: the game's look, sounds and buttons, eight tabs, one line for each option and its explanation beside it. The game's own settings are not touched from it. Where that page cannot be used, a screen drawn over the game opens instead.
- Each option with several values shows the value's name ("Quality", "FSR 4") on that page, not its number, and the explanation says which one is chosen now.
- Fewer options, without repeated ones: those that did nothing, or that had no visible use, left the menu. They still work in `settings.ini`.
- Every option is shown on every PC. What the card cannot do (DLSS or Reflex on AMD, Anti-Lag 2 on NVIDIA) is named in the explanation, instead of being left out.
- Every text of the menu was written again and is in all 11 languages.
- The Vectra row has its own icon, a car.
- On the Vectra page the key set for confirm (Space as it comes) also starts the benchmark and the other rows that are pressed. Only Enter did.
- Leaving the Vectra page no longer puts the graphics options back as they were when it was opened, until the next start. What you change there stays, and the game no longer asks whether to save it.
- Fixed a crash that could follow a change of a graphics option, or leaving the Vectra page after one: the sun's shadows were still drawn with a shader the game had just let go. After the fix, 17 changes of graphics options and 3 exits from the page gave no crash; the crash was rare, so this is not proof that it is gone.
- The classic look of the menu is gone, and so is its transparency.
- FSR frame generation runs AMD's newest version (4.0) on the RX 9060 line: much less ghosting beside what moves and at the edge of shadows. The RX 9070 line stays on 3.1, and 4.0 can be picked in the launcher.
- Photos taken with the phone are no longer saved black. Those saved before stay black: the picture was never in the file.
- Surfaces the game asks to be sharper from far away get that sharpness, which was left out before.
- New option Visual quality, in ESC, Vectra, Advanced. Console, the default, changes nothing. High raises the shadows of the sun and of lamps one level and filters textures at 16x. Maximum also has long and softer shadows, finer water and sharper distant textures. Both cost FPS, and the texture filter changes at the next start. An option set by itself keeps its value. High and Maximum were switched on in the game; their cost in FPS has not been measured.
- AMD Anti-Lag 2 also works together with FSR frame generation on AMD cards. If the driver refuses, it turns off while frames are generated, as before. Tried on an RX 9060 XT; the difference in delay has not been measured.
- Turning FSR frame generation on no longer freezes the game for 7 to 9 seconds the first time. The graphics driver prepares it in the background, and the game goes on without generated frames until it is ready.
- After more than a second without a new picture, such as in the pause menu, the upscaler (DLSS, FSR, DittoSR) starts from a clean picture, so nothing of the old one trails over the new. It happens in the game; whether the trail is gone has not been judged by eye.
- The lights of distant windows at night wait until the card has picked which to draw, against blinking or missing windows. Not yet checked in the game.
- New option Ray Regeneration, in ESC, Vectra, Advanced, off by default. AMD's denoiser cleans the noise of ray-traced reflections, for about 1 ms of the card's time a frame. Radeon RX 9000 cards only, and only with AMD's denoiser file in the `fsr` folder. The installer brings that file; the launcher's update does not, so run the installer over your install to get it. It runs in the game without errors; a visible gain was not clear in still pictures of a wet night.
- Faster. On the test PC, the same three benchmark routes went from 36.6 to 43.0 FPS on average and from 19.4 to 24.3 in the 1% low, against 0.1.3 (all the changes of this version together; the method is in the README). Results on other PCs will differ.
- Less work for the processor. What each change gains in the game has not been measured:
  - On AMD cards under Windows whose memory the processor can write (Resizable BAR), the game's fast-changing data goes straight there, without a copy in between. Other cards work as before.
  - Files the game unpacks again and again are kept unpacked in the cache folder, up to 4 GB, from the third time on. It never uses the drive's last 10 GB, and if the folder cannot be used the game goes on as before.
  - Sound is turned into its final form eight samples at a time, with the same result.
  - Textures that stream in no longer make every thread look up its buffers again.
  - Textures and buffers a draw is given but does not read are no longer looked up.

### Tested

- One session of 2 h 43 min of free play on an RX 9060 XT, with FSR frame generation 2x and Ray Regeneration on, ended without a crash. Shadows, reflections and phone photos looked normal.
- Not tried before publishing: the installer, the update from 0.1.3, NVIDIA cards and Radeon RX 6000 and 7000.

### Launcher

- After a session in which the graphics card stopped answering, the next five record where it stopped, so a report says what to fix.
- An update no longer stops with "access denied" on `updates\rollback` when the launcher from before the last update is still open. This works for updates started from 0.1.4 on. In an older version, close every launcher window and try again.
- The Fluxer community and its buttons are gone. A problem report opens on GitHub; Ko-fi stays.

## 0.1.3 (2026-12-23)

Shaders are compiled again once after this update, so the first start takes longer.

### Launcher

- A new look: sunset colors, the sections as tabs on top, and Home redrawn, with a car and a scenery to choose.
- Notices stay behind a bell in the title bar, where they can be read later or cleared.
- Settings start from a goal (more FPS, balanced or prettier); the rest is under Customize. FPS limit, screen mode and frame generation can be changed on Home.
- Support starts from the problem and gives the steps for this PC. A problem report takes three steps: the launcher makes the ZIP and opens the form already filled in, or copies the text for Fluxer. It sends nothing itself.
- The first run picks the game folder, a goal and whether to prepare the shaders now.
- Save copies are shown by day, each with a button to go back to it.
- Performance says in a sentence which of two benchmark runs was faster.
- The whole launcher works with a gamepad.
- After an update Home shows what is new, and a notice says when the next opening will be slow.
- Release notes are shown in the launcher's language when they have it, and the launcher accepts a second address for updates. The signature is checked as before.
- DRED is off in new installs. A saved setting stays as it is.
- A Support action that fails now says so.

### In the game

- Compute shaders are about 5% smaller on AMD RDNA 4 cards, with about 7% fewer vector instructions: fewer tests around the console's multiply, cheaper buffer addresses and, on AMD only, the card's own conversion to 16-bit floats.
- Pixel shaders are about 11% smaller on the same cards, with about 11% fewer vector instructions, from the changes above and, on AMD under Windows, a cheaper form of the guard before each texture.
- Less stutter and less work for the processor. On the test PC, the same three benchmark routes went from 34.3 to 36.6 FPS on average and from 14.5 to 19.4 in the 1% low, against 0.1.2 (all the changes of this version together; the method is in the README). Results on other PCs will differ.
  - On AMD under Windows, new textures are uploaded on the card's copy queue, where the driver takes less time to record them.
  - On cards with video memory to spare, more of the textures the game let go are kept, so an area seen again reads fewer of them.
  - Room for new geometry is found through an index, not by walking thousands of small gaps.
  - Small buffer copies are cut from larger blocks of video memory, not created one by one.
  - The game's compressed files are unpacked with libdeflate, 1.2 to 1.4 times as fast on them as the library before it.
  - The performance panel and the benchmark's notice are drawn on a thread of their own, so a frame no longer waits for them.
- Known issue: rare long frames, of about 0.4 seconds in the test runs, can still happen. Their cause is not known yet.

### Diagnostics

- The D3D12 debug layer no longer fills the log with five kinds of harmless warning, and names the barriers behind one kind of error. The game is playable with it on, but still slower.
- A pipeline that takes long to make during play is logged with the step it waited at.

## 0.1.2 (2026-12-22)

Shaders are compiled again once after this update, so the first start takes longer.

### Packages

- `vectraseco-zen3.zip`: the same files built for AMD Zen 3 and newer, to unpack over an existing install. On other processors it may not start. The installer and the launcher's updates use the generic build.

### Launcher

- The shader preparation can be stopped. It now prepares only the shaders: the game makes its pipelines at the menu, from the pairs it really uses.
- Home warns about low video memory on Series X, diagnostics left on and a small NVIDIA shader heap, each with a button to fix it, and says whether the shader cache is ready.
- Support applies the NVIDIA profile, imports a DLSS file already downloaded after checking it, copies the PC's specifications and removes cached images of older versions.
- Settings are split into tabs, the options can be searched, and a saved profile can be updated in place.
- Versions can show stable releases only, and release notes have working links.
- Links and files open directly, not through a command line, so an `&` in one can no longer cut it short or run something else.

### In the game

- A new card shows the progress of the pipelines being made.
- Requested pipelines that share a new shader no longer make the driver compile it twice.

- Fewer crashes and freezes in long or busy sessions: two of the title's stores of draw data (the 20,000-entry pool and the 18 MiB constants heap) get room past the console's sizes. Their use is logged once a minute.
- Streamed textures no longer clear a new buffer for each read: the buffers are reused.
- Ray-traced local shadows: the denoiser divides its 3x3 sum by 9, so lit areas no longer spill into the penumbra bits (banded shadows).
- Low GI: the temporal resolve keeps its history, so the noise settles.
- CAS sharpening on linear HDR no longer leaves white specks on bright edges.
- A shader that reads title memory across a buffer the GPU owns now gets the buffer's bytes there, not older ones. Not yet checked in the game.
- Shaders read neighbouring words of the host's view tables in one load, not one load each.
- Ray-traced local shadows: the lighting reads the unpacked shadow, for smooth penumbras in place of blocky ones. Not yet checked in the game.
- With diagnostics, the log says how long threads waited for the streaming lock.

## 0.1.1 (2026-12-20)

### Launcher

- Updates from inside the launcher: this version can install the next ones, after checking their signature. Coming from 0.1.0, run the installer by hand once.
- DLSS can be downloaded from NVIDIA in the installer or in Support, checked by SHA-256. A failed download keeps the copy already installed.
- The project moved to github.com/peSuperSam/vectraseco.

### In the game

- The F10 menu is a smaller floating card, with the game visible around it.

## 0.1.0 (2026-12-19)

First release of VectraSeco. It starts from larpcity/larp and VIctory and includes work from other community projects: see [NOTICE.md](NOTICE.md).

### Highlights

- A new desktop launcher in English, Portuguese and Spanish, with an installer.
- Less CPU work per frame, aimed at fewer frame drops.
- Automatic save backups before each Play.

### Launcher

- Pick the game folder and play as Series X or Series S.
- Display, upscaler, frame generation and language settings, and settings profiles.
- Keyboard and mouse editor. The launcher itself can be used with a gamepad.
- Save backups: one is made before each Play, the newest 10 are kept, and any can be restored.
- Benchmark page that compares two runs, with their FPS graph and the settings that differ.
- Shader preparation before playing, so less is compiled in the game.
- Support page: recent logs, a diagnostics ZIP, installation check and cache cleaning.
- After a crash: an explanation and a one-time safe mode.
- A new sunset look, shared with the F10 menu and the F9 panel in the game.

### Graphics

- FSR and DLSS upscaling, and frame generation. DLSS needs a supported NVIDIA card and its DLLs.
- Ray tracing: data of a hit is read only when the ray hit something. The old read was undefined and could go wrong on some cards.
- Vendor-specific workarounds are applied by detecting the card, so AMD and NVIDIA use the same download.

### Performance and stability

- Texture lookups no longer share two global locks: threads wait less for each other.
- Textures already in place are not written again, and old ones are destroyed on a separate thread.
- Texture uploads group their GPU barriers instead of issuing one at a time.
- Creating a texture asks the driver for its size only once.
- Indirect draws and constant views repeat less work.
- Debug-only checks were removed from the normal build.
- The log names the slowest pipelines to compile, to guide the next improvements.

### Under the hood

- Settings use the `VSECO_` prefix. The `LARP_` names still work.
- The largest source files of the GPU layer and the shader translator were split into modules, with no intended change in behavior.

### Known issues

- Frame rate drops in heavy areas are expected.
- The first launch, and the first one after an update that changes shaders, compiles shaders and takes longer.
- Windows may show a SmartScreen warning: the installer has no paid certificate.
- Only tested on an AMD card (RX 9060 XT) so far. NVIDIA testing is in progress. On NVIDIA, apply the shader heap fix from the troubleshooting guide first.
- No FPS numbers yet: this version has not been benchmarked.
- Updating from inside the launcher does not work in this version: download the next one from the Releases page.
