# Performance

How Tiddy is measured, what it costs today, and what must not get worse.
All figures were measured on 28 December 2026 on one PC (Windows 11, 240 Hz
display, 18 games and 139 apps unless a line says otherwise). They are
medians unless marked. "Before" is the last build before the work on 3.0.

## Measuring

| What | Command |
|---|---|
| Single operations, with made-up libraries | `cargo run --release --example lab` |
| The same, failing when a budget is exceeded | `cargo run --release --example lab -- --check docs/budgets.txt` |
| This PC's own library and pictures | `cargo run --release --example lab -- --this-pc` |
| The whole program | `scripts\perf-lab.ps1 -Exe target\release\tiddy.exe -Tag after` |
| Leaks, 10,500 interactions | the same with `-Stress 500 -Check` |
| A large library | the same with `-Games 1000 -Cover some.jpg` |

A whole-program run takes about a minute, the leak check about four. The
script starts its own copy with its own data folder and refuses to run
while a full-screen window is in front. The `bench` command it uses exists
only when Tiddy is started with the `--control` test hook.

Two things to know when reading the numbers:

- "Handed over" and "settled" times include waiting for the display. They
  come in steps of one refresh (4.17 ms at 240 Hz) and change with the state
  of the display, so compare only runs made one after the other, alternating
  the two builds. "Interface code" and "search" times are Tiddy's own work.
- None of these figures is input-to-light latency. That needs a camera or a
  sensor on the screen and has not been measured.

## Results

| Measurement | Before | After |
|---|---|---|
| Open until the library is up to date | 180.2 ms | 9.2 ms |
| The same with 1,000 made-up games | 205.7 ms | 21.5 ms |
| Open until drawn | 1.90 ms | 1.73 ms |
| Tab switch, interface code per frame, median / P95 | 87.1 / 1,002 µs | 38.7 / 261 µs |
| Search as typed, this library | 16.3 µs | 4.4 µs |
| Search as typed, 1,000 made-up games | 60.4 µs | 12.2 µs |
| Search 6,000 entries for `s` | 1,426 µs | 0.5 µs |
| Search 6,000 entries for `zom` | 487 µs | 66 µs |
| Read 1,000 Steam games | 431 ms | 72 ms |
| Read 5,000 shortcuts | 108 ms | 7.7 ms |
| Merge 5,000 apps | 311 ms | 2.3 ms |
| Sort 1,000 games by last played | 1,035 µs | 338 µs |
| Draw Apps with 5,000 apps | 117 µs | 40 µs |
| Load 24 covers | 30.1 ms | 30.2 ms |
| Start to first frame, 24 starts each, alternating | 278.9 ms | 275.6 ms |
| Memory at rest, private / video | 81.6 / 31.0 MB | 81.5 / 31.0 MB |
| Program file | 8.87 MB | 8.91 MB |

The last four are unchanged: their differences are within the noise.

Leak check, two rounds of 250 opens, 2,500 tab switches and 2,500 searches:

| | Before the rounds | After round 1 | After round 2 |
|---|---|---|---|
| Private memory | 110.6 MB | 110.9 MB | 111.0 MB |
| Video memory | 67.5 MB | 67.5 MB | 67.5 MB |
| Handles | 799 | 777 | 765 |
| Threads | 36 | 29 | 25 |

At rest Tiddy used 15.6 ms of processor time in 15 s in one run and none in
the others. 15.6 ms is the smallest amount Windows reports.

## Targets

| Target | State |
|---|---|
| Cached search under 1 ms | Met: 4.4 µs, longest of 5,000 was 110.5 µs |
| Cached tab switch under 2 ms | Met for Tiddy's own work. The picture reaches the display queue in 8.3 ms, two refreshes |
| Warm response under 5 ms | Met until drawn (1.7 ms). 8.2 ms until handed to the display, for the same reason |
| Warm start under 100 ms | Not possible with a window drawn by the graphics card. Tiddy's own code takes about 10 ms; Windows and the driver take about 200 ms to give out a window and adapter and 60 ms for a device. Tiddy starts at sign-in and stays loaded, so this is paid once |
| No processor use at rest | Met within what Windows can report |
| No loss of frame rate in games | Not measured for this version. It needs a game in front |
| 1,000 times faster | Reached for one case, one-letter search in a large library (about 2,900 times). Other gains run from about 2 times (tab switching) to 130 times (merging a large app list), and work that belongs to Windows or the driver does not change |

## Budgets

`docs/budgets.txt` holds the single operations, at about three times today's
median. The script holds those for the whole program. Raise a budget only
with a reason in the commit message.

## What was changed

| Finding | Cause | Change |
|---|---|---|
| Opening took 180 ms to settle | Every open read all manifests, shortcuts and packaged apps again | `content::Reader` compares file stamps and reads only what changed |
| Merging apps was quadratic | Each app was compared with every other, making new strings each time | Keys are computed once and looked up in a set |
| Search did work per letter for each entry | Names were folded to lower case on every key press | `ui::search::Index` is built once per library |
| Off-screen rows cost time | Every row was laid out | `Grid::showing` gives the visible range |
| Long names were shortened by trial | One text layout per letter removed | One layout, cut where it stops fitting |
| Pictures were kept without limit | No upper bound | 96 MB, least recently used first; newest request is decoded first |
| Tidying continued during a game | It did not look at what was in front | It waits until the full-screen program is gone |

Defects found on the way and fixed: a possible deadlock in the taskbar
guard, an icon handle leak in the tray, settings read as empty when another
program held the file open, a slow cover search overwriting the owner's own
choice, arguments containing spaces split apart when a game is started as
administrator, Peek taking an existing Brave window for its own, and PNG
covers not shown.

## Tried and not kept

- Queueing one frame instead of two: no change in video memory and only
  noise in the timings.
- Optimizing for size: the program shrinks from 9.3 to 6.8 MB, but covers
  load 34 % slower.
- Thin link-time optimization with 16 code units: 11.0 MB and no faster.

Profile-guided optimization has not been tried.

## Still open

- The first read after start takes about 175 ms on a background thread, most
  of it Windows listing packaged apps.
- The taskbar watch looks every 2 s while the taskbar is hidden (10 s during
  a game), and controllers are polled because XInput has no events.
- Taskbar guards are placed once and do not follow a display change.
- A pinned Peek page can stay after its Brave window has closed.
- An app added by hand is dropped when its name matches an existing one.
- `src/pill/mod.rs` is large and does several jobs.
- Two versions of the `windows` crate are linked, one of them through wgpu.
- Not measured: games in front, stretched resolutions, several displays, no
  network, and a rest of many hours.
