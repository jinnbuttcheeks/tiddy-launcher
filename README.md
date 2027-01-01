<div align="center">

# Tiddy

**A launcher that lives in a sliver at the top of your screen.**

Rest the pointer on it and your games, apps and PC controls drop down.
Move away and it is gone. Written entirely in Rust for Windows 11.

![Rust](https://img.shields.io/badge/Rust-100%25-b7410e?style=flat-square)
![Windows 11](https://img.shields.io/badge/Windows-11-0078d4?style=flat-square)
![Tests](https://img.shields.io/badge/tests-749%20passing-2ea043?style=flat-square)
![License](https://img.shields.io/badge/license-MIT-8b949e?style=flat-square)
![Controller](https://img.shields.io/badge/controller-supported-6e40c9?style=flat-square)

<br>

<img src="docs/screenshots/home.png" alt="The Home tab: recent games, pinned apps, search and the focused game's page" width="860">

</div>

<br>

## What it does

<table>
<tr>
<td width="50%" valign="top">

### Launch
- **Home**: the games you played last and the apps you pinned, in the order you arrange them
- **Library**: every game in one grid: Steam, non-Steam shortcuts, Xbox app, anything you add, filtered to all games, Steam's own or the rest
- **Apps**: every installed app, Store apps included
- **Search**: start typing on Home; it also takes [quick commands](#quick-commands) such as `vol 40` or `tidy`

</td>
<td width="50%" valign="top">

### Stay out of the way
- Rests as a thin sliver at the top edge; grows into a pill with the clock under the pointer
- Opens after a short rest on it, or on a click only if you prefer; closes the moment you leave
- Sits over borderless games, hides for exclusive full screen
- Never takes the keyboard from a game just because you looked
- An icon in the notification area, if you want one

</td>
</tr>
<tr>
<td width="50%" valign="top">

### Play
- **Covers found for you**, by title, for games that have none; step through other covers or use your own picture
- **Controller in admin games**: Steam is kept running as administrator, so Steam Input reaches games that need those rights
- **In-game readings** on the pill while a game is running, from MSI Afterburner: graphics card and processor temperatures, graphics card load and frame rate, each one yours to show or leave out
- **A setup for each game**: its own sound output, a quieter Discord, and your notes
- **Peek**: a guide, wiki or map in the panel or pinned over the game, in a browser of Tiddy's own

</td>
<td width="50%" valign="top">

### Tune
- **Music**: the song that is playing, with its cover and buttons, in the top bar of the panel
- **Sound**: choose the headset or speakers, and set the volume of the PC, each app and the microphone
- **Tasks**: see what is running and what it uses, close or restart it, and get out of a game that hangs
- **Optimize**: switch off background services and sign-in tasks you do not use, each one undoable
- **Desktop**: arrange icons into groups, keep them tidy, hide the taskbar
- **Power**: a menu beside the Power button for sleep, restart, shut down, sign out and closing Tiddy
- **Settings**: the look, the animation, how it opens, what it shows and how it starts, in seven
  sections

</td>
</tr>
</table>

<div align="center">
<img src="docs/screenshots/library.png" alt="The Library tab: every game with its cover" width="860">
</div>

## Install

**Download `TiddySetup.exe` from the [latest release](../../releases/latest)
and run it.** It asks where Tiddy goes and does the rest:

- installs Tiddy in the folder you choose, on any drive in this PC. Without a
  choice that is `%LOCALAPPDATA%\Programs\Tiddy`, on the C drive
- has it start when you sign in and puts it in the Start menu, with a shortcut
  on the Desktop if you want one. Each can be left out
- installs the [extras](#optional-extras) you tick. None is ticked beforehand
- finds your Steam libraries, your non-Steam shortcuts, the Xbox app's
  games and the game folders on your drives

Folders that only administrators can change, such as Program Files, are
refused: Tiddy could not update itself there. Running a newer setup over an
installed Tiddy updates it, or moves it if you choose another folder. Your
settings stay.

Tiddy itself needs no administrator rights, and there are no settings to fill
in. The programs are not signed, so Windows SmartScreen may warn about an unknown publisher; the
release's `SHA256SUMS` lets you check that the download is the one GitHub
built from this code. Or from PowerShell:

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

### Updates

When you open the panel, at most once a day and never over a game, Tiddy asks
GitHub which version is the latest. If yours is older, **Update to …** appears
in the top bar and at the top of **Updates and help** in Settings. Nothing is installed until you
press it. Then Tiddy downloads the new version, compares it with the release's
checksums, puts it in place and restarts. A download that does not match is
thrown away.

The version it replaces is kept. **Go back to Tiddy …** in Settings puts it
back, and if the new one will not open at all, run
`tiddy.exe --go-back` in the folder Tiddy is installed in, or `tiddy.old.exe
--go-back` beside it. **Look for updates** turns the daily check off, and
**Look now** asks right away. Versions up to 0.5.0 do not have this and need
one last update by hand.

Hold **Shift** while Tiddy starts to skip it once.

### Removing it

Tiddy is in Windows' **Settings > Apps > Installed apps** like any other
program. Uninstalling it there closes Tiddy, takes its programs and shortcuts
away and stops it starting at sign-in. If the Optimize tab changed anything
that is still in force, it offers to put that back first. Your settings are
kept unless you tick **Delete my settings too**. The extras stay.

### Optional extras

Tiddy uses these when they are there and works the same without them. The
setup window can install the first four, and so can **Extras** in Settings
later. They are not part of Tiddy's download: winget, the installer that comes
with Windows, fetches each from its own maker, under its maker's licence terms.
For the two after that there is a link to their maker's page.

| If you have | Tiddy adds |
|---|---|
| Steam | Your library, your non-Steam shortcuts, covers |
| Microsoft Edge WebView2, part of Windows 11 | Peek, the browser in the panel |
| MSI Afterburner with RivaTuner | Temperatures, graphics card load and frame rate on the pill during games |
| Spotifast | Spotify inside the Music tab |
| RustyFiles | The Files tile opens it instead of File Explorer |
| VB-CABLE, which is a driver | A virtual microphone for what others hear |
| A controller | Everything, without the keyboard |

## Controls

| Do this | Keyboard and mouse | Controller |
|---|---|---|
| Open or close | Rest on the pill, click it, click the tray icon, or `Ctrl+Alt+Home` | Hold View + Menu |
| Move | Arrow keys, mouse | D-pad, left stick |
| Open the focused item | `Enter`, click | A |
| Run it as administrator, once | `Ctrl+Enter`, twice | Right trigger, twice |
| Always run it as administrator, or stop | `Ctrl+Del` (twice to turn on) | Left trigger (twice to turn on) |
| Back, close | `Esc`, move the pointer away | B |
| Switch tab | `Tab`, `Shift+Tab`, click a tab | Bumpers |
| A game's setup and notes | `F6`, or click **Setup and notes** on Home | Y on Home |
| Power menu | Click the Power button, or `Tab` one stop past Settings | Bumpers, one stop past Settings |
| Search | Type on Home | |
| Everything you can do with a game or an app, in a menu | Right-click, `Shift+F10` | |
| Pin to Home, or unpin | `Del` | Menu |
| Arrange the pins on Home | `Alt` and an arrow key, or drag a pin | Left stick click, then the D-pad |
| Hide | `F2`, middle-click | X |
| Open Peek, once it is on | `Alt+Q` | |
| Pin Peek's page over the game, or take it away | `Alt+Shift+Q` | |
| Move between Apps and Library | `F3` | Left stick click |
| Change the Library's filter | `F5`, click the filter | Y |
| Change a volume on Sound | Left and right arrow keys, drag the slider | D-pad |
| Mute on Sound | `M`, click the speaker | A |
| Move between volumes and outputs on Sound | `F5` | Y |
| Open Tasks | `Ctrl+Shift+F10` | |
| When a game hangs | `Ctrl+Shift+F12` | |
| Close the app in focus on Tasks | `Del`, middle-click, its × | X |
| End it by force, after a question | `Shift+Del` | LT |
| Close an open app on Home, or see its menu | `Del`, `Shift+F10` | X, ≡ |
| Sort, look again, hold the list still on Tasks | `F3`, `F5`, `F4` | Left stick click, Y, right stick click |
| Play or pause the music | `Ctrl+Space`, click the button | Right stick down |
| Song before, next song | `Ctrl+Left`, `Ctrl+Right`, click the buttons | Right stick left, right |
| Next cover for a game | `F4` | Right stick click |
| Use your own picture as a cover | `Shift+F4` | |
| Scroll a list | Mouse wheel | |
| Close Tiddy | `Ctrl+Alt+Shift+End`, or Quit in the tray icon's menu | |

The footer of the panel always shows the keys for the tab you are on, and
switches to controller buttons when you pick up a controller.

The hotkeys can be changed in `%LOCALAPPDATA%\Tiddy\settings.json`.

## Quick commands

Type these into the search on Home. Type `?` to see a few of them.

| Type | What it does |
|---|---|
| `vol 40`, `vol up`, `mute` | Changes the volume of the PC |
| `mixer` | Opens the Sound tab |
| `temp` | Says the temperatures and the frame rate |
| `tidy`, `put back` | Arranges the desktop icons, or puts them back |
| `bar` | Shows or hides the taskbar |
| `dl`, `docs`, `pics`, `vids` | Opens that folder |
| `tasks` | Opens the Tasks tab |
| `close` and an app's name | Asks that app to close, as its own close button does |
| `sleep`, `restart`, `shutdown`, `sign out` | What they say |
| `play` and a song, `like`, `shuffle`, `repeat` | With [Spotifast](#spotifast) on this PC |

Whatever ends something asks for a second press first. Short names find
games and apps too, and what you picked for the same letters comes first the
next time.

## The right-click menu

Right-click a game or an app, on Home, in the Library, in Apps or in the
search results, and pick from the list: play or open it, pin it to Home or
take it off, move it on Home, open its setup and notes, run it as
administrator, change its cover, move it between Apps and Library, or open
the folder it is in. Only what works for that item is listed.

**Remove from Tiddy** takes it out of Tiddy and nothing else: nothing is
uninstalled or deleted. It is gone from Home, the Library, Apps and search.
To bring it back, open **Settings**, **Hidden items** and choose it there;
the row is there only while something is hidden.

## Choosing what is on Home

Home shows exactly the apps you pin, up to two rows. Go to **Apps**, focus
an app and press `Del` (or Menu on a controller). A dot marks every pinned
app. Press it again to take it off. Games work the same way from
**Library**; pinned games come first on Home, then the ones you played
last.

New pins join the end of the row. To arrange them, focus a pin on Home and
press `Alt` with an arrow key to move it one place, or a row with `Alt+Up`
and `Alt+Down`. With the mouse, drag a pin and drop it where a bar marks
the gap it will land in. On a controller, click the left stick to pick the
pin up, move it with the D-pad and press A to put it down. The order is
kept for next time. The Files tile always stays last.

## A setup and notes for each game

Focus a game on **Home** or in the **Library** and press `F6` (Y on a
controller, on Home). The page that opens holds what Tiddy changes while
that game runs, and your notes for it. Everything is off until you turn it
on, for that game only.

- **Sound output.** Windows uses the headset or speakers you choose.
- **Turn an app down.** One app, such as Discord, is quieter. It is never
  turned up, and if you change its volume during the game, yours stays.
- **Show first in Peek.** The saved page that shows when you open Peek
  during the game.
- **Start as administrator.** The same switch as `Ctrl+Del`.

The setup starts when the game comes to the front, however you started it,
and goes back a few seconds after the game closes or as soon as Tiddy
does. What was set before is written to disk first, so it also goes back
after a crash, the next time Tiddy starts. If the app that was turned down
is closed by then, its volume goes back when it is opened again.

Tiddy asks Windows only which program is in front and when it ends. It
does not touch the game. Windows has no documented way for a program to
choose the sound output, so Tiddy uses the call Windows' own sound settings
use, and checks afterwards that it worked.

Notes and setups are kept in `%LOCALAPPDATA%\Tiddy\profiles.json`, on this
PC only.

## Sound

The **Sound** tab lists the outputs on the left and the volumes on the
right: the whole PC, each app that has sound open, and the microphone.
Pick an output and press `Enter` to use it for everything, calls included.
Changing the volume of something muted turns it back on.

A change made elsewhere, such as with the volume keys, shows at once.
Windows tells Tiddy about it, so nothing is checked on a timer, and Tiddy
listens only while the tab is on screen. For this page it reads names and
levels, never the sound itself.

### What others hear

**Others hear**, at the top of the tab, sends your microphone and the apps
you choose to a virtual microphone, which you then pick as the microphone in
Discord or a game. Each has its own volume, which does not change what you
hear.

Windows has no way to make a virtual microphone without a driver, and Tiddy
installs none. It uses one that is already there: Steam's *Steam Streaming
Microphone*, or VB-CABLE. Steam's has to be set to the same format as its
speaker end once; the page says which and opens the right settings.

- Nothing is sent until you turn on **Send**, and no app until you choose it.
  Turning Send off, or closing Tiddy, forgets which apps were sent.
- `Ctrl+Alt+M` mutes everything others hear, in any program, while you still
  hear it. Change it with `mute_sent_hotkey` in `settings.json`. It is
  registered only while something is sent.
- The pill turns orange while others can hear an app.
- Voice chat programs are never sent, so nobody hears themselves. Neither are
  Steam and the desktop, whose sound includes that of everything they started.
- An app that closes is no longer sent. A microphone that is unplugged is
  used again when it is back.
- An app that is muted or at 0% in Windows has no sound to send.
- The sound stays on this PC and is never recorded.

## Tasks

The **Tasks** tab lists the apps that have a window open, each with
everything it started folded into one row. Type to search by name, window
title or process number, and click a column to sort by it.

- **Background** holds the programs without a window. What belongs to
  Windows is folded away in a part of its own.
- **Overview** shows what the whole PC uses, and what uses the most.
- **Close** asks the app, as its own close button does, so it can ask about
  unsaved work. If it stays open or does not respond, Tiddy says so and
  leaves the rest to you.
- **End task** and **End process tree** close by force. They first show every
  process they would end, with its number, and start on Cancel.
- **Restart** is offered for games and apps that Tiddy itself can start. It
  asks the app to close and starts it once it is gone.
- **Right-click** also has minimize, restore, the file's folder, its
  properties, copying its number or path, and pinning it to Home.

### Open apps on Home

Below the pinned apps, **Home** shows the icons of the apps that are open:
games first, then the apps you open from Tiddy most often.

- **Click** switches to an app, and **middle-click** or `Del` asks it to
  close. A game, or an app with several windows, asks you first. Nothing is
  ended by force from a click.
- **Right-click** has the rest: minimize, restart, end task, properties, and
  the app's row on the Tasks tab.
- Rest the pointer on an icon to see its windows, its memory and how long it
  has been running.
- **Leave off Home** in the right-click menu keeps an app out of the row.
  **Settings**, **Hidden items** brings it back.

**Settings**, **Open apps on Home** turns the row off, or adds a small close
button to the icon under the pointer. The row is part of Tasks and goes with
it.

### Prepare for a game

The **Prepare** page closes several apps at once. There are two lists,
**Competitive** and **Casual**. Both start empty: tick the open apps to close
and the list in use remembers them, across updates of those apps as well.

**Close Selected** first shows which apps close, what they use now and what
stays open. Then each is asked to close, as by its own close button. One with
unsaved work can ask about it and stays open until you answer; none is ever
ended by force. Afterwards Tiddy says which ones are still open. Not all the
memory they used may become free, and a game may not run faster.

Right-click an app and choose **Protect from Prepare** to keep it open
whatever the lists say. Games, what comes with Windows, security and
anti-cheat programs, and anything that Windows does not identify always stay
open. An app without a window is not listed, since it cannot be asked to
close.

### Open them again afterwards

When a game, or anything else that filled the screen, has ended, the pill
grows and offers to open the apps again that **Close Selected** closed:

- **Reopen** opens them. One that is open already is left alone.
- **Choose** shows the list, to tick which ones to open.
- **Not now** puts the offer away. It also goes by itself after 20 seconds.

The list stays under **Reopen** on the Prepare page until Tiddy exits; it is
never written to disk. An app you closed on its own from Tasks is on it too,
but not ticked. Nothing is opened without a press, and Tiddy says so if an
app does not open.

Only the app is opened: unsaved work cannot come back, and neither can the
documents that were open unless the app brings them back itself. Tiddy starts
an app as it does from its own list, so one that it does not know how to
start is named and stays closed. An app that took more than a few seconds to
close, because it asked about unsaved work, is not on the list. A game played
in a window does not bring the offer up.

**Offer to reopen apps after a game** in Settings turns the offer off.

### When a game hangs

When a game, or anything else that fills the screen, has not answered for
30 seconds, the pill grows and says so, with three buttons:

- **Wait** puts the notice away. If the game still does not answer, it comes
  back after twice as long.
- **Close** asks the game to close, as its own close button does.
- **End task** ends it by force, after a second press. What was not saved is
  lost.

The notice goes away by itself if the game answers again. Tiddy never closes
a game by itself. Windows is asked whether the window answers; nothing is
added to the game. A long loading screen can look the same, so
**Say when a game hangs** in Settings sets the time, from 10 seconds to two
minutes, or turns the notice off. It cannot be shown over a game in
exclusive full screen.

`Ctrl+Shift+F12` opens a page about the app that was in front: whether it
responds, what it uses, and large buttons to go back, close it, end it,
restart it or open Windows' own Task Manager. If Tiddy itself does not
answer within two seconds, Windows' Task Manager opens by itself. The page
is an ordinary window on top: it cannot appear over a game in exclusive full
screen without the game leaving the screen, nor over Windows' secure
screens.

### What it leaves alone

Tiddy never ends Windows' critical processes and services, protected
processes, security software, anti-cheat programs, the desktop's own shell
or itself, and never closes anything by itself. Windows is asked what a
process is; a name can only add protection, never take it away. Before
anything is ended, Tiddy checks that it is still the same process.

A dash means that Windows does not give the figure. Traffic per program is
not listed, because reading it takes a system-wide trace. **I/O** counts all
that a program reads and writes, not only the disk.

Settings turns the tab off, changes its two shortcuts and sets how often it
looks. The list is read only while the tab is on screen.

## Music

While a player has a song on, the panel's top bar shows its cover, name
and artist with the buttons for the song before, pause and the next one, on
every tab. The date makes room for it, and it makes room for a search. With
the pointer on the pill, the song shows beside the clock, unless the game
readings are there. A new song never pops up.

It works with every player that reports its songs to Windows, as Spotify
and most browsers do. Windows tells Tiddy when the song changes, so nothing
is checked on a timer, and Tiddy listens only while the pill is under the
pointer or the panel is open. Nothing about your music is saved or sent.
**Settings**, **Show music** turns it off.

### Spotifast

[Spotifast](https://github.com/crmne/spotifast) is a small Spotify player by
other hands. If it is among your apps, Tiddy has a **Music** tab that holds
Spotifast itself: its real window, playlists, search and all, in the panel.
From then on Spotifast is seen in Tiddy only: it has no window on the desktop
and no taskbar button, and it keeps playing while the panel is closed. When
Tiddy closes, the window goes back to the desktop, minimized,
and the next start puts it away again unless you have opened it. If Spotifast is
not running, the tab starts it. While a game has the keyboard, the mouse works at once, and **Type in
Spotifast** gives it the keyboard.

Tiddy can also ask it for more than the three buttons:

- Type `play` and a song into the search on Home, or `play artist`,
  `play album` or `play playlist` and a name. Spotifast plays the best match.
- `like`, `shuffle` and `repeat` do what their buttons in Spotifast do.
- Click the song in the panel's top bar to go to the Music tab.

Tiddy uses the commands Spotifast documents for these, and Spotifast has to
be running for them. The Music tab only moves and hides Spotifast's window and
takes its frame off; nothing is put into the program. Signing in to Spotify happens in Spotifast; Tiddy never sees
the account. Only what you type after `play` is passed on, and Spotifast
searches Spotify for it. Without Spotifast, none of this is shown.

## Peek

Keep a guide, a wiki or a map at hand without leaving the game. Turn on
**Tiddy Peek** in **Settings**, open the Peek tab on the rail and add an
address. The page opens right there in the panel, and goes away with it
when the pointer leaves.

<div align="center">
<img src="docs/screenshots/peek.png" alt="The Peek tab showing a web page inside the panel" width="860">
<br>
<sub>The page shown is the <a href="https://tybayn.github.io/phasmo-cheat-sheet/">Unofficial Phasmophobia Cheat Sheet</a> by its own authors.</sub>
</div>

- **Pin over game** keeps the page in a corner over a borderless game, as a
  picture that takes no clicks. To change its corner, size or opacity, focus
  the page's tab and press `Del` (Menu on a controller).
- **Type in page** gives the page the keyboard. The game gets it back when
  the panel closes; if Windows does not allow that, Tiddy asks for one
  click on the game.
- A page can be for every game or only for one, and each game can have the
  page it shows first.

The browser is Tiddy's own window around WebView2, the engine Microsoft
Edge is built on and that comes with Windows 11. It has no taskbar button,
and it always runs with ordinary rights, even when Tiddy runs as
administrator. It starts when you first look at a page, is muted and paused
while out of sight, and closes after 20 minutes unused or with Tiddy. A
short built-in list blocks the large advertising and tracking networks; it
does not block every advertisement. Pages cannot download files, use the
camera or microphone, or open other programs. Your logins from other
browsers are not there.

Measured in one still scene of Phasmophobia at about 417 frames per second,
three runs of 20 seconds each: with a page open over the game 0.4 % fewer
frames, pinned 0.1 % fewer, and no measurable difference once put away.
Other games, moving pages and a fully loaded graphics card were not
measured. A page takes memory while it is kept: between 123 and 295 MB
paused for the three sites tried.

## Running something as administrator

Focus a game or an app on **Home**, in the **Library** or on **Apps** and
press `Ctrl+Enter` (the right trigger on a controller). The footer asks
you to press again, naming the program that will start and its
arguments; press again within five seconds, on the same item, and it
starts with administrator rights. Moving the focus or waiting cancels it,
and nothing is remembered.

To have an item start that way every time, press `Ctrl+Del` (the left
trigger) twice. From then on plain `Enter` starts it as administrator, and
an **Admin** tag marks it everywhere it shows. Press `Ctrl+Del` once more
to go back to ordinary rights. The choice is kept in the list of approved
programs under Program Files, so only Tiddy running as administrator can
change it; otherwise it says so.

How the program gets the rights depends on Tiddy's own:

- **Tiddy running as administrator** starts the program itself, with no
  prompt from Windows. A shortcut is followed to its program first. When
  an always-elevated item starts this way, a shortcut's arguments and
  working folder are left out, since any program can rewrite a shortcut.
- **Tiddy with ordinary rights** asks Windows, and Windows shows its own
  prompt every time. If you decline, Tiddy says so and starts nothing.

Some items cannot be started this way, and Tiddy says why when you ask:

- **Steam games and non-Steam games added to Steam** start through Steam
  with Steam's rights. Turn on **Steam as administrator** in Settings for
  them.
- **Store apps** are started by Windows in its own way, which has no
  administrator option.
- **Files**, links, documents and scripts are not programs.

## Make it yours

Everything here is on the **Settings** tab, in the sections on its left: Look and
pill, Home and Library, During games, Tasks, Peek and Music, Startup, and
Updates and help. Every choice is kept. Left and right move between the sections
and the choices.

- **Look.** Luxury Dark, a deep neutral charcoal; AMOLED Black, true black
  with nothing lit that need not be; and Liquid Glass, a capsule of dark
  glass that floats just below the top edge with the screen behind it
  blurred through it. Liquid Glass has a **Glass** choice of its own:
  Clear, Frosted or Smoked, from the most of the screen showing through to
  the least.
- **Animation.** Instant, Snappy, Smooth or Dynamic. Instant is the
  default: nothing moves, and every change is drawn in a single frame.
- **Open on hover.** How long the pointer rests on the pill before the
  panel opens, from at once to 0.8 seconds, or a click only.
- **Readings in games.** Whether the pill shows readings while a game is
  running, and which ones: graphics card temperature, processor
  temperature, graphics card load and frame rate. They are small at rest
  and sit beside the clock when the pill grows under the pointer.
- **Hide over games.** Hides the pill whenever a full-screen program is in
  front, borderless ones included. The hotkey and the controller still
  bring it up.
- **Library.** Order the games by the one played last or by name, and
  choose large or small covers. The filter at the top of the Library
  switches between all games, Steam's own and the rest.
- **Tray icon.** On by default. Click it to open or close the panel;
  right-click it for Open Tiddy, Settings and Quit.
- **Start at sign-in** and **Run as administrator.**

Tiddy draws through the graphics card with DirectX 12, presented through
Windows' composition engine. That is what gives the window real
see-through edges, and Liquid Glass depends on it; the blur behind the
glass comes from Windows itself.

## Covers

Games without a cover get one from the internet by themselves, once, with no
account or key: a game from the Microsoft Store gets its own cover from
there, and any other is looked up by title in Steam's shop and the Microsoft
Store. If the one found is wrong, right-click the game and choose **Try
another cover** (`F4` in the Library, right stick click on a controller) to
step through the others, or **Use my own picture** (`Shift+F4`).

## Tidying the desktop

**Desktop** arranges the icons into groups: games and apps from the left,
links, folders and the rest from the right, with the middle kept clear.
**Put icons back** returns them to where they were.

When RustyFiles is the Windows shell instead of Explorer, Tidy arranges the
desktop RustyFiles draws. RustyFiles reads its icon layout only when its
desktop starts, so Tidy writes the new layout and restarts RustyFiles'
desktop for a moment; the taskbar and the desktop disappear briefly and come
back arranged. Tidy and Put back each ask for a second press, the previous
layout is backed up in Tiddy's own folder first (the newest ten are kept),
and nothing happens while a full-screen game is in front. Keep tidy stays
off with RustyFiles, since it would restart the desktop by itself. Other
shells' desktops are not supported yet.

## Power

The Power button sits at the foot of the rail on the left. It opens a
small menu over whatever tab is showing, with Sleep, Restart, Shut down,
Sign out and Close Tiddy. Restart, Shut down and Sign out ask for a
second press before they act, and closing the menu or switching tab
cancels that.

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
  game, only when the panel has been opened. Updates are looked for only as
  the panel opens, once a day, and not while a game is in front.
- **No task list in the background.** Processes are read only while the
  Tasks tab or Home's open apps are on screen; the thread ends when you leave.
  On Home it looks for new windows once a second and leaves the rest alone.
- **Nothing from what is off.** Peek has no thread, window or browser until
  you turn it on.

How this is measured, and the results, are in
[docs/performance.md](docs/performance.md).

## Safety

- **Optimize never touches** Defender, the firewall, networking, audio,
  graphics or controller drivers. Every change is recorded and can be put
  back from the same screen.
- **By itself, Tiddy sends only your game titles**, and only to the public
  searches of Steam's shop and the Microsoft Store, to find covers. A Store
  app is looked up by the Store's own name for it. Downloads are HTTPS only.
  There is no telemetry.
- **It asks GitHub once a day for the latest version**, sending nothing about
  you or your PC. A switch in Settings turns that off, and updates are
  installed only when you ask.
- **Peek goes online as any browser does**, only when you turn it on and open
  a page: to the sites you add and whatever those pages load.
- **MSI Afterburner is read, not changed.** Tiddy adds one file to
  RivaTuner's profile folder so the overlay does not draw on Tiddy itself.
- **Running as administrator is off by default.** It is for games that
  will not start without those rights. With it on, Tiddy runs from Program
  Files, starts everything else with ordinary rights, and passes its own
  rights only to games that ask for them and that you approved once, and
  to items you chose to run as administrator.
- **Administrator launches take two presses of a real key or button.**
  The second press must come within five seconds and on the same item.
  A copy of Tiddy running as administrator ignores such presses from its
  test hook. The program is always started by its full path with its
  arguments as a list, never through a search or a command prompt.

How this is built, and what stays your call, is in [SECURITY.md](SECURITY.md).

## Command line

None of these opens the panel; three open a window of their own.

| Flag | What it prints or does |
|---|---|
| `--install`, `--uninstall`, `--autostart-status` | Installing without questions, and starting at sign-in or not |
| `--setup`, `--extras`, `--remove` | Opens the setup window, the extras or the window for removing Tiddy |
| `--make-setup <file>` | Packs this Tiddy and the helper beside it into one setup program |
| `--go-back` | Puts back the version before the last update |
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
  pill/        the pill, the panel, its shape, hover and full-screen rules
  ui/          the looks and their tokens, grids, search, springs, fonts,
               the Optimize list
  tray.rs      the icon in the notification area
  peek/        the browser, the pinned page and the saved references
  profiles/    what changes while a game runs, and putting it back
  commands.rs  the quick commands
  tasks/       reading the running programs, closing and ending them
  router/      what others hear: the virtual microphone and the mixing
  sound.rs, mixer.rs, music.rs  volumes, outputs and the song that is playing
  trimmer/     the Optimize catalog, its helper and its undo journal
  desktop/     reading and arranging desktop icons
  steam.rs     Steam libraries and non-Steam shortcuts
  artwork.rs   covers by title
  afterburner.rs  temperatures and frame rate
  launch.rs    starting games with the right rights
  monitors.rs  displays and where the bar sits on each
  setup.rs     the first run on a new PC
  installer.rs, extras.rs, setup_window.rs  installing, the extras, removing
```

```
cargo test
```

749 automated tests.

## License

[MIT](LICENSE)

<div align="center">
<br>
<sub>eframe / egui · the <code>windows</code> crate · WebView2 for Peek only</sub>
</div>
