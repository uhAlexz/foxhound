Frosthound launcher (pre-release)
======================

A compatibility layer that runs one Xbox Series title on Windows.
No game files are included, and none will be: bring your own copy.

What you need
-------------
- Your own copy of the title (its folder with the .exe).
- Windows 11, 64-bit (Windows 10's Direct3D 12 lacks Shader Model 6.6; the
  program says so and stops), a DirectX 12 graphics card with current drivers.
- 32 GB of RAM (the tested run has 27 GB committed: keep the page file on), an
  SSD for the title's files.
- 12 GB of video memory for the Series X profile at 1440p. Less: choose the
  Series S profile ("1080p class").
- Only for DLSS: NVIDIA's Streamline SDK, downloaded by you from NVIDIA
  (github.com/NVIDIA-RTX/Streamline, a release .zip; its licence does not let
  it be shipped here).

Tested on one PC only: RTX 4070 SUPER 12 GB, Ryzen 7 7800X3D, 32 GB RAM,
Windows 11, 1440p, Series X profile, DLSS Quality.

Start
-----
1. Unpack the .zip anywhere. Keep Frosthound.exe and victory.exe together.
2. Start Frosthound.exe. Windows may warn about an unknown publisher (the
   programs are not signed): "More info" > "Run anyway". You can build both
   programs yourself from the source instead (see the repository's README).
3. First start: choose the folder that holds your copy of the title. This is
   asked once. A shortcut "Frosthound" is put on the desktop. If upgrading
   from Foxhound, your settings carry over. Use "Desktop shortcut" in the
   launcher to make a new shortcut if you already had one.
   "Cache folder" (optional): where the translated shaders and compiled
   pipelines are kept (several GB). The default is on drive C:; choose a
   folder on another drive if C: is short of room. They are made again
   there on the next start.
4. Choose your settings in Graphics, Performance, and Advanced, then press
   "Launch game". "Recommended settings" on Home checks this PC: graphics card and
   its memory, monitor resolution and refresh rate, RAM, processor threads
   and Windows' GPU scheduling. It shows what it found and what it would
   set, and sets it only if you agree. Measured on one PC (RTX 4070 SUPER
   12 GB, 1440p); for other hardware its choices are rules, not tests.
   - First time, and after an update of Foxhound: the title's shaders are
     translated behind a loading screen (2 to 5 minutes).
   - Every time: the pipelines earlier runs asked for are compiled (seconds;
     minutes after an update of Foxhound or of the graphics driver).
   - The first time you reach a scene, its pipelines are compiled while you
     play (short hitches). They are remembered; the next start compiles them
     ahead.
5. While playing, F1 opens the settings. Each one says whether it takes
   effect "at once" or "after restart". "Controls", "Restart the game" and
   "Quit the game" are there too.

Controls
--------
A gamepad works. For keyboard and mouse, "Controls" in the launcher or the F1
menu gives every pad function two keys or mouse buttons and sets mouse look
(on/off, sensitivity, invert). Changes apply at once. Defaults: WASD move,
mouse or IJKL look, Enter or Space = A, Backspace = B, X = X, Y = Y,
Esc = Menu, Tab = View, Q/E = bumpers, right/left mouse button or Z/C =
left/right trigger, F or Shift = left stick press, H or middle button = right
stick press, arrow keys = d-pad.

Settings
--------
Resolution       1080p class = Series S profile (lightest, no DLSS);
                 1440p or 4K = Series X profile.
DLSS             Off / DLAA / Quality / Balanced / Performance. NVIDIA only,
                 needs the Streamline folder.
Frame Generation RTX 40 or later, with DLSS. Experimental.
Display          Fullscreen (borderless) / borderless window / window.
VRAM limit       The most video memory the layer plans with. Auto = what
                 Windows reports for your card.
Texture loading  All detail loaded (12 GB or more) / detail on demand.
Frame rate       The title's own 30 fps / a 60 fps target (experimental).
Process priority Normal / above normal / high.
Further switches One NAME=value a line; see the repository's README.

Test runs
---------
Run 12: In Performance, set RAM/VRAM ownership to "Check what can stay in
RAM only (log only)". Launch the game, play for 3 minutes, and send the log.
Run 13: In Performance, set RAM/VRAM ownership to "Address windows in
RAM only (experimental)". Launch the game, play for 3 minutes, and note any
picture problems or stalls.

Run C: In Performance, set RAM/VRAM ownership to "Address windows in
RAM only (experimental)" and Address windows to "4 MB each (tested)".
Launch the game, play for 3 minutes, and send the log.
Run E: After Run C, keep its settings and set Texture read tracking to
"On (experimental)" in Performance. Wait for the
pipelines to build on first start, then take the same route. Report how
quickly models and lighting load, any black or flickering textures, and FPS.

Previous package (Runs F and G):
Run F: In Performance, set Game memory layout to "Per page (experimental)".
This enables in-place reads. Leave every other launcher setting at its default:
RAM/VRAM ownership at
"Copy on both sides (tested)", Address windows at "4 MB each (tested)", and
Texture read tracking at "Off (tested)". Load the same save, set in-game
textures to Low, and take the same route past the robbery. Send the log.
Run G: Only if Run F has FPS or picture problems, repeat it with Game memory
layout set to "Per page, no in-place reads (experimental)". Keep the other
settings, save, and route the same, and send the log.

Current package:
Run H: In Performance, set Game memory layout to "Per page (experimental)"
with budget rules on and in-place reads off. Leave everything else at default.
Use the same save, set in-game textures to Low, and take the same route past
the robbery. Report FPS and send the log.
After Run H, take the same route for a few minutes with Card frame timing
set to "On (log only)". Send the log and restore the setting.
Next, repeat on Run H's settings with Submission order set to "Placed order
and reads on the card (experimental)". Send the log and restore the setting.

For the runs below, take the same route for a few minutes, send each log,
and restore the settings you changed before the next run.

1. Texture size limit (low risk): On Run H's settings, choose "1024 (suggested)"
   in Performance > Texture size limit. Surfaces will look less sharp up
   close. The amount of card memory freed is unknown. A shader reading by
   texel position could make a texture look stretched or offset.
2. Frosthound upscale at normal scene (low to medium risk): Set Resolution
   to the 1080p Series S profile and turn on "Frosthound upscale at normal
   scene (experimental)" in Performance. Keep the other Run H settings.
   The scene stays at 1280x720; Frosthound's simple pass replaces the game's
   upscaler. Edges may shimmer more and the performance gain is unknown.
3. Smaller scene (medium risk): In Graphics, set Resolution to the 1080p
   Series S profile. In Performance, set "Smaller scene (experimental)" to
   "From 960x540 (Frosthound upscale, try first)". Leave the normal-scene
   toggle off and keep the other Run H settings. Only if the picture trembles
   by a pixel, try "Shift -1" or "Shift 0" in "Upscale tremble fix
   (unverified)"; the direction hasn't been verified.
4. Smaller scene fallbacks (high risk): If the prior setup gives no picture
   or breaks, repeat with "From 1920x1080 (experimental)". If that also fails,
   try "From 1280x720 (experimental)". Repeat the same resolution and other
   settings from step 3, with the tremble fix off. The game's upscaler may
   refuse the smaller scene.

Other diagnostic runs: Repeat Run H's settings and route for a few minutes
with one of the changes below. Send each log and restore the setting.
  H5, Texture recheck: "On, every 100 frames (diagnostic)". Shorter spacing
  increases the cost, which has not been measured.
  Write-combine back copies: "Allowed (diagnostic)".
  Texture block compaction: "On (experimental)".
Card-buffer comparison: Only if Run H's log still shows the card over budget,
repeat Run H with VICTORY_CARD_BUFFERS_MB=384 on its own line in Advanced >
Further switches. Send the log and remove that line afterward.
Copy-joining comparison: Only if the card timing run shows Frosthound's own
copies are expensive, repeat the card timing run with VICTORY_CARD_STEPS_JOIN=16384
on its own line in Advanced > Further switches (the default is 4096).
Send the log and remove that line afterward.
Run I: Only if FPS or the picture is worse in Run H, repeat it with Game
memory layout set to "Per page, no budget rules (experimental)". Keep the
other settings, save, and route the same. Report FPS and send the log.

Shader capture: For one run that reaches gameplay, before launching, paste
VICTORY_SHADER_SAVE=C:\FrosthoundShaderCapture
on its own line in Advanced > Further switches (or use another writable
folder). The folder receives every shader the run translates and can get
large. Afterward, send 6b82bc7d22016cb5.compute.cdxil from that folder if
present, and remove the line from Further switches. If a model is invisible,
note where you were and roughly how far into the run it happened.

Engine 74 notes:
  Texture read tracking now uses a separate shader translation cache from
  runs with tracking off. The first run with tracking on translates shaders
  again; the Off default is unchanged.
  The memory line now breaks down live PC memory shared with the card by
  what made the buffers. No setting is needed.
  For comparisons, add one switch per line in Advanced > Further switches:
    VICTORY_AMBIENT_SPECULAR=1,0,1.5
      Try this to cap estimated reflections if floors or glass glare white.
    VICTORY_OWN_UPSCALE=2
      Try this to cap isolated bright texels in Frosthound's upscale.
    VICTORY_OWN_UPSCALE=3
      Try this to blend the preceding frame using the game's motion vectors.
    VICTORY_WAVE_PHASES=1
      On a 32-lane card, try this in a separate run to translate supported
      64-lane compute shaders that share group memory in phases. It is off
      by default and uses a separate translation cache. Send the log.
  Test these as separate changes and remove the line afterward. The normal
  Frosthound upscale toggle still sets 1. Press Enter in Further switches
  to start another line, or paste multiple NAME=value lines at once.

Engine 76 diagnostic: Listing worker timings
  For a separate run to see where the listing workers spend their time,
  add VICTORY_THIN_TIMES=1 in Advanced > Further switches. It needs
  VICTORY_THIN=1, which the launcher enables by default. The log lists the
  costliest kinds of calls per frame. Timing is off by default and adds
  two clock readings per call when on. Send the log, then remove the line.

Where things are
----------------
Settings   %LOCALAPPDATA%\foxhound\launcher.ini
Logs       %LOCALAPPDATA%\foxhound\logs   (attach the newest to a bug report)
Caches     %LOCALAPPDATA%\victory\cache   (shaders and pipelines; safe to delete)
Saves      %LOCALAPPDATA%\victory\data
Controls   %LOCALAPPDATA%\foxhound\controls.txt

Known problems are listed in the release notes and the repository's README.
