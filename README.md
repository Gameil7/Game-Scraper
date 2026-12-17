<div align="center">

# Game Scraper

**Save the details and screenshots of one game from Steam, DLsite or itch.io with a single paste.**

[![Latest release](https://img.shields.io/github/v/release/Gameil7/Game-Scraper?label=release)](https://github.com/Gameil7/Game-Scraper/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux-lightgrey)
![Built with Rust](https://img.shields.io/badge/built%20with-Rust-orange)

<img src="docs/screenshots/steam.png" alt="Game Scraper with a Steam link pasted in" width="640">

</div>

A small native desktop app (Rust + [GPUI](https://www.gpui.rs/), dark theme) for Windows 10/11 and Linux.
Paste a link to **one game** and it saves:

- `game_info.txt`: the game's details, laid out by an editable template
- `Screenshots/`: the game's screenshots only (no trailers, avatars or store art), plus `cover.<ext>`,
  the store's cover image when the store has one

Descriptions are kept short on purpose. The app only reads public pages and public store data.

## Download

Get the latest Windows or Linux build from the
[Releases page](https://github.com/Gameil7/Game-Scraper/releases/latest), unzip it anywhere and run
`game-scraper` (`game-scraper.exe` on Windows). Nothing needs installing.

The program creates its `Scrapped` output folder next to itself, so put it somewhere you can write to.

## Screenshots

| Start | Steam | DLsite | itch.io |
| :---: | :---: | :---: | :---: |
| <img src="docs/screenshots/start.png" width="220"> | <img src="docs/screenshots/steam.png" width="220"> | <img src="docs/screenshots/dlsite.png" width="220"> | <img src="docs/screenshots/itch.png" width="220"> |

The store is detected as you type, and its logo appears as a subtle watermark.

## Features

- **Three stores**: Steam (store API), DLsite (product JSON), itch.io (public game page).
- **Flexible input**: a full game URL, a bare Steam app ID (`620`) or a DLsite code (`RJ01645156`, `RE...`).
- **Live activity list**: steps appear as they are reached (accessing page, extracting information,
  downloading screenshots with a counter, saving information) and finish with the total time taken.
- **Cancel any time**: stopping a scrape removes its unfinished folder. Existing data is never touched.
- **Existing game folder?** You choose: open it, rescrape and replace the old data (only once the new scrape
  has fully succeeded), or keep both.
- **Open Folder** button after a successful scrape.
- **Editable output template** (`template.txt`, see below). The saving step tells you whether your template
  or the built-in default was used.
- **Update check**: click the version in the header to check GitHub for a newer release; the app also checks
  a few seconds after start. An available update turns the label green and opens the releases page when clicked.
- **Gentle on the stores**: one game at a time, a pause between requests, timeouts and size limits.
  No logins, CAPTCHAs, age gates or proxies are used or bypassed; restricted pages are reported, not scraped.
- **Safe file handling**: folder and file names are sanitised for Windows and Linux, files are written
  through temporary names, and nothing is overwritten without your say-so.

## Output

Created next to the program (not the working directory):

```
Scrapped/
  Game Name/
    game_info.txt
    Screenshots/
      01.jpg ...
      cover.jpg
```

- A repeated game gets `Game Name [ID]`, then `Game Name [ID] (2)`, ...
- A DLsite game with a Japanese title gets its RJ code as the folder name (`RJ123456`).
- Failed or cancelled scrapes leave no folder behind.

<details>
<summary>Example <code>game_info.txt</code> (made-up data)</summary>

```text
========================================
GAME INFORMATION
========================================

Title: Example Game
Store: Steam
Store URL: https://store.steampowered.com/app/1/
Game ID: 1
Developer: Example Studio
Developer Link: N/A
Developer Links: N/A
[b]Publishers[/b]: Example Publishing - [url="https://example.com/"]website[/url]
Version: v1.0
Censored: No
Release Date: 2011-04-18
Price: $4.99 (-50%, regular price $9.99)
Genres: Action, Adventure
Tags: N/A
Supported Languages: English, German
Platforms: Windows, macOS
User Rating: N/A
Reviews: 300000

========================================
DESCRIPTION
========================================

A short description of the game.

========================================
SCREENSHOTS
========================================

01.jpg
02.jpg

========================================
SCRAPE INFORMATION
========================================

Date scraped: 2026-12-31 23:59:59 UTC
Scrape status: Completed
Screenshots downloaded: 2/2
```

</details>

## template.txt

Put a `template.txt` (UTF-8) next to the program to change the layout of `game_info.txt`. Without it, the
built-in default (a copy is shipped as `template.txt` in this repository) is used.

Variables are case-insensitive. Missing values become `N/A`. `{{` and `}}` give literal braces, and unknown
names are left as written so typos are easy to spot.

| Variable | Meaning |
| --- | --- |
| `{title}` `{store}` `{store_url}` `{game_id}` | Game title, store name, page URL, store ID |
| `{developer}` `{publisher}` | Names as the store lists them |
| `{dev_link}` | Developer page: DLsite circle page or itch.io creator page (N/A on Steam) |
| `{publishers}` | Steam only, and only if the game has a publisher: a line break, then `[b]Publishers[/b]: Name - [url="site"]website[/url]`. Empty otherwise, so it sits at the end of a line in the template |
| `{pub_link}` | The publisher's website (Steam's `website`) as `[url="site"]website[/url]` |
| `{dev_links}` | All developer links as `[URL='link']site[/URL]`, one per website, separated by ` - `: the store page first, then extras (Patreon, X, ci-en, Gumroad, ...) |
| `{version}` | Game version; `v1.0` when the store gives none |
| `{censored}` | `Yes` for DLsite, `No` for Steam and itch.io |
| `{release_date}` | ISO date, `YYYY-MM-DD` |
| `{price}` `{rating}` `{review_count}` | As shown by the store |
| `{genres}` `{tags}` `{languages}` `{platforms}` | Comma-separated lists |
| `{description}` | Short description |
| `{screenshots}` `{screenshots_downloaded}` `{screenshot_failures}` | Saved files, count, failures |
| `{date_scraped}` `{scrape_status}` | UTC time and how the run ended (including cover/screenshot warnings) |

## Using it

1. Start the program.
2. Paste a game URL, Steam app ID or DLsite code, then press **Scrape** (or Enter).
3. Watch the activity list. When it finishes, press **Open Folder**.

Store logos are read from `assets/stores/{steam,dlsite,itch}.svg` next to the program if present, otherwise
from the copies built into it. The store logos are trademarks of their owners and are used only to show
which store a link belongs to.

## Building from source

You need the stable [Rust toolchain](https://rustup.rs/).

```sh
cargo build --release          # program: target/release/game-scraper (.exe on Windows)
cargo test                     # unit and fixture tests (no network needed)
cargo clippy --all-targets
cargo fmt --all -- --check
```

The release profile is tuned for the smallest binary (size optimisation, LTO, one codegen unit,
`panic = "abort"`, stripped symbols). Expect a slow first build.

**Windows**: install Rust with the MSVC toolchain (Visual Studio Build Tools, "Desktop development with C++").
The icon is embedded automatically.

**Linux**: install the development packages GPUI needs. On Debian/Ubuntu:

```sh
sudo apt-get install pkg-config libfontconfig1-dev libwayland-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libvulkan-dev libxcb1-dev libx11-xcb-dev
```

Live tests that contact the real stores are ignored by default:
`cargo test -- --ignored live_steam live_dlsite live_itch`.

## Contributing

Issues and pull requests are welcome. Please run `cargo fmt --all`, `cargo clippy --all-targets` and
`cargo test` before opening a pull request.

## License

[MIT](LICENSE): free and open-source software. Third-party crates keep their own (permissive) licenses.
