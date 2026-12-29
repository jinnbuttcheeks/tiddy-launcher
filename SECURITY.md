# Security

## Reporting a problem

Please report security problems privately, through **Security → Report a
vulnerability** on this repository, rather than in a public issue.

## What Tiddy does with its rights

By default Tiddy runs with your ordinary rights, from
`%LOCALAPPDATA%\Programs\Tiddy`, and starts everything it opens with those
same rights. It keeps its settings and lists as JSON in
`%LOCALAPPDATA%\Tiddy`.

**Run as administrator** (Settings tab) is off unless you turn it on. It is
for games that will not start without administrator rights. With it on:

- **Tiddy runs from Program Files.** The copy that Windows starts with
  administrator rights is `%ProgramFiles%\Tiddy\tiddy.exe`, in a folder
  only administrators can change. The task that starts it is defined from
  a file in that same folder. Turning the switch on, and installing a
  version by hand after that, asks for permission once through the usual
  Windows prompt.
- **Almost nothing inherits those rights.** Apps, shortcuts, Store apps,
  the file manager and `steam://` links are started through the Windows
  desktop, so they get ordinary rights. If that is not possible, they are
  not started at all.
- **A game gets administrator rights only if you said so.** The game must
  ask for them itself (its own manifest, or "Run this program as an
  administrator" in its Properties), and you must have approved it once in
  Tiddy. Approved programs are listed in `%ProgramFiles%\Tiddy\allowed.json`,
  which only a program that already has administrator rights can change.
  Tiddy's window cannot be clicked or typed into by programs without those
  rights, so another program cannot give the approval for you.
- **A shortcut is never opened with administrator rights.** Tiddy starts the
  program the shortcut points to, by its path, and only if that program is
  on the approved list.

## Peek's browser

Peek is off unless you turn it on in Settings. Its pages are shown by
WebView2, the engine of Microsoft Edge, in a separate process.

- **It never runs as administrator.** When Tiddy does, the browser is still
  started with ordinary rights.
- **Pages can only open web addresses and files you add.** Downloads,
  permission requests such as camera and location, and links that would
  start another program are refused.
- **It has its own profile,** in `%LOCALAPPDATA%\Tiddy\peek-browser`. It does
  not read another browser's logins, cookies or history. Saving passwords
  and filling in forms are switched off. Cookies from the pages you open are
  kept there until you delete the folder.
- **Updates to the engine** come from Microsoft through Windows, not from
  Tiddy.

## Updates

Tiddy looks for a newer release on GitHub at most once a day and installs one
only when you press the button.

- **The programs are checked before they are used.** They are downloaded over
  HTTPS into memory and compared with the release's `SHA256SUMS`. Only then
  are they written, straight into the folder Tiddy runs from. In
  administrator mode that is Program Files, where no ordinary program can
  swap them afterwards. No Windows prompt appears then, because Tiddy already
  has the rights it needs.
- **What the checksums do not cover.** They come from the same place as the
  programs, and the programs are not signed. They catch a damaged or altered
  download, not a release made by someone who had taken over this
  repository.
- **The version before is kept** beside the new one as `tiddy.old.exe`, and
  Settings can put it back.
- **Your own `curl` settings are ignored.** Tiddy downloads with the `curl`
  that comes with Windows, and does not let a settings file or certificate
  list in your account change how it does so.

## Installing and removing

- **Setup needs no administrator rights** and does not ask for them. It writes
  to the folder you choose, this account's part of the registry, the Start
  menu and, if you want, the Desktop. Only a Tiddy that you have set to run as
  administrator also has a copy under Program Files; Windows asks you before
  that one is updated or removed.
- **`TiddySetup.exe` is `tiddy.exe` with the helper put after its end.** What
  it installs is the release's `tiddy.exe`, byte for byte.
- **A folder outside your own files is made for you alone.** On a PC with
  several accounts the others cannot change Tiddy there. If the folder is
  there already, its access is left as it is.
- **Extras come from their makers.** Tiddy starts winget with your ordinary
  rights, the exact package name and winget's own source. winget checks the
  download; the installers are the makers' own and may ask Windows for
  administrator rights themselves. Nothing is ticked beforehand.
- **Removing deletes only Tiddy's own files, by name.** Anything else in the
  folder stays, and so does the folder then. Settings go only if you tick
  that.

## What remains your call

These follow from what the features are for. They are listed so the choice
is an informed one.

- **An approved game is only as safe as its folder.** Games usually live in
  folders your account can write to. A program running as you could replace
  an approved game's file, and it would start with administrator rights the
  next time you open it from Tiddy. Approve only what you need.
- **Steam as administrator** (Settings tab, off by default, shown only in
  administrator mode). Steam cannot pass a controller to a game that has
  more rights than Steam. With this on, Tiddy keeps Steam running with
  administrator rights, and then everything Steam starts has them, including
  anything another program asks Steam to start. Tiddy only does this for a
  Steam installed under Program Files.
- **The Optimize helper.** Switching off some services needs administrator
  rights, which a small helper holds. It accepts only requests for the items
  in its built-in list, from your own account, and can only set those items
  to a state the list allows. Its record of original values is kept in your
  data folder; a program running as you could alter that record and so
  change what "undo" restores for those items.
- **Accounts.** Administrator mode assumes the account you sign in with is
  an administrator. On a PC where you type another account's password at
  the Windows prompt, do not use it.

## What leaves the PC

By itself, Tiddy sends only the titles of games that have no cover, and for a
game from the Microsoft Store its package name, to the public searches of
Steam's shop and the Microsoft Store. Requests and downloads are HTTPS only,
and Tiddy has no telemetry.

It also asks GitHub once a day for the number of the latest version, unless
**Look for updates** is off in Settings. The request says nothing about you or
the PC; as with any web request, GitHub sees the address it comes from.

With Peek on, the pages you open connect to their own sites and to whatever
those pages load. The engine is Microsoft's and may contact Microsoft as Edge
does, for example to check an address with SmartScreen.
