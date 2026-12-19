<div align="center">

# Tiddy

**A launcher that lives in a sliver at the top of your screen.**

Rest the pointer on it and your games, apps and PC controls drop down.
Move away and it is gone. Written entirely in Rust for Windows 11.

![Rust](https://img.shields.io/badge/Rust-100%25-b7410e?style=flat-square)
![Windows 11](https://img.shields.io/badge/Windows-11-0078d4?style=flat-square)
![Tests](https://img.shields.io/badge/tests-271%20passing-2ea043?style=flat-square)
![License](https://img.shields.io/badge/license-MIT-8b949e?style=flat-square)
![Controller](https://img.shields.io/badge/controller-supported-6e40c9?style=flat-square)

<br>

<img src="docs/screenshots/home.png" alt="The Home tab: recent games, pinned apps, search" width="720">

</div>

<br>

## What it does

<table>
<tr>
<td width="50%" valign="top">

### Launch
- **Home**: the games you played last and the apps you pinned, nothing else
- **Library**: every game in one grid: Steam, non-Steam shortcuts, Xbox app, anything you add
- **Apps**: every installed app, Store apps included
- **Search**: start typing on Home

</td>
<td width="50%" valign="top">

### Stay out of the way
- Rests as a 5-pixel bar; grows under the pointer
- Opens after a short rest on it, closes the moment you leave
- Sits over borderless games, hides for exclusive full screen
- Never takes the keyboard from a game just because you looked

</td>
</tr>
<tr>
<td width="50%" valign="top">

### Play
- **Covers found for you**, by title, for games that have none
- **Controller in admin games**: Steam is kept running as administrator, so Steam Input reaches games that need those rights
- **Temperatures and frame rate** on the bar while a game is running, from MSI Afterburner

</td>
<td width="50%" valign="top">

### Tune
- **Optimize**: switch off background services and sign-in tasks you do not use, each one undoable
- **Desktop**: arrange icons into groups, keep them tidy, hide the taskbar
- **Power**: sleep, restart, shut down, sign out

</td>
</tr>
</table>

<div align="center">
<img src="docs/screenshots/library.png" alt="The Library tab: every game with its cover" width="720">
</div>

## Install

**Download `tiddy.exe` from the [latest release](../../releases/latest) and
run it.** That is the whole setup. The first run:

- installs Tiddy for your account, in `%LOCALAPPDATA%\Programs\Tiddy`
- has it start when you sign in
- finds your Steam libraries, your non-Steam shortcuts, the Xbox app's
  games and the game folders on your drives
- opens once to say it is ready

No administrator rights, no settings to fill in. Or from PowerShell:

```powershell
irm https://raw.githubusercontent.com/jinnbuttcheeks/tiddy-launcher/main/install.ps1 | iex
```

The script checks both programs against the release's checksums before
installing them.

<details>
<summary>Build it yourself</summary>

```
cargo build --release
target\release\tiddy.exe --install
```

Needs a current stable Rust toolchain on Windows 10 or 11.

</details>

`tiddy.exe --uninstall` stops it starting at sign-in. Hold **Shift** while
it starts to skip it once.

### Optional extras

Tiddy uses these when they are there and works the same without them.

| If you have | Tiddy adds |
|---|---|
| Steam | Your library, your non-Steam shortcuts, covers |
| MSI Afterburner | Temperatures and frame rate on the bar during games |
| RustyFiles | The Files tile opens it instead of File Explorer |
| A controller | Everything, without the keyboard |

## Controls

| Do this | Keyboard and mouse | Controller |
|---|---|---|
| Open or close | Rest on the bar, click it, or `Ctrl+Alt+Home` | Hold View + Menu |
| Move | Arrow keys, mouse | D-pad, left stick |
| Open the focused item | `Enter`, click | A |
| Back, close | `Esc`, move the pointer away | B |
| Switch tab | `Tab`, `Shift+Tab`, click a tab | Bumpers |
| Search | Type on Home | |
| Pin to Home, or unpin | `Del`, right-click | Menu |
| Hide, or show again | `F2`, middle-click | X |
| Move between Apps and Library | `F3` | Left stick click |
| Next cover for a game | `F4` | Right stick click |
| Use your own picture as a cover | `Shift+F4` | |
| Scroll a list | Mouse wheel | |
| Close Tiddy | `Ctrl+Alt+Shift+End` | |

The footer of the panel always shows the keys for the tab you are on, and
switches to controller buttons when you pick up a controller.

Both global hotkeys can be changed in `%LOCALAPPDATA%\Tiddy\settings.json`.

## Choosing what is on Home

Home shows exactly the apps you pin, in the order you pinned them, up to
two rows. Go to **Apps**, focus an app and press `Del` (or Menu on a
controller). A dot marks every pinned app. Press it again to take it off.
Games work the same way from **Library**; pinned games come first on Home,
then the ones you played last.

## Built to cost nothing while you play

Tiddy stays running during games, so its resting state is kept as close to
idle as a running program gets.

- **No steady drawing.** The closed bar is redrawn once a minute for the
  clock, and otherwise only when something on it changes.
- **Readings off the drawing thread.** Temperatures are read by a
  background thread, once a second in a game. A frame is drawn only when
  the text actually changes.
- **Quiet threads.** With no controller connected, the controller thread
  wakes about once a second instead of twenty times. The second-display
  watcher sleeps when there is one display or a full-screen program.
- **Memory handed back.** Thirty seconds after the panel closes, every
  cover and icon is released from graphics memory.
- **No screen capture over a game.** The frosted background is skipped
  when a full-screen program is in front.
- **Nothing on disk or network at rest.** Covers are looked up once per
  game, only when the panel has been opened.

## Safety

- **Optimize never touches** Defender, the firewall, networking, audio,
  graphics or controller drivers. Every change is recorded and can be put
  back from the same screen.
- **Only your game titles leave the PC**, and only to Steam's public shop
  search, to find covers. Downloads are HTTPS only.
- **MSI Afterburner is read, not changed.** Tiddy adds one file to
  RivaTuner's profile folder so the overlay does not draw on Tiddy itself.
- **Running as administrator is off by default.** It is for games that
  will not start without those rights. With it on, Tiddy runs from Program
  Files, starts everything else with ordinary rights, and passes its own
  rights only to games that ask for them and that you approved once.

How this is built, and what stays your call, is in [SECURITY.md](SECURITY.md).

## Command line

None of these opens the panel.

| Flag | What it prints or does |
|---|---|
| `--install`, `--uninstall`, `--autostart-status` | Starting at sign-in |
| `--admin-on`, `--admin-off`, `--admin-status` | Administrator mode |
| `--steam-admin-on`, `--steam-admin-off` | Keeping Steam running as administrator |
| `--dump-home`, `--dump-apps`, `--dump-desktop`, `--dump-pads` | What each part would show |
| `--art` | Looks up missing covers and lists where each came from |
| `--art-pick <game id> <shop id \| none>` | Sets one game's cover by hand |
| `--stats` | The temperature and frame-rate readings as the bar shows them |
| `--dump-trimmer`, `--trimmer-dry-run` | The Optimize list and what a run would change, changing nothing |
| `--control <folder>` | Test hook: drives a second copy from a command file |

## Inside

```
src/
  pill/        the bar, the panel, its shape, hover and full-screen rules
  ui/          grids, search, springs, fonts, the Optimize list
  trimmer/     the Optimize catalog, its helper and its undo journal
  desktop/     reading and arranging desktop icons
  steam.rs     Steam libraries and non-Steam shortcuts
  artwork.rs   covers by title
  afterburner.rs  temperatures and frame rate
  launch.rs    starting games with the right rights
  monitors.rs  displays and where the bar sits on each
  setup.rs     the first run on a new PC
```

```
cargo test
```

271 unit tests.

## License

[MIT](LICENSE)

<div align="center">
<br>
<sub>eframe / egui · the <code>windows</code> crate · no web view, no runtime</sub>
</div>
