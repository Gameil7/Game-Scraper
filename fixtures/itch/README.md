# itch.io test fixtures

Hand-written pages that follow the markup itch.io game pages are known to use
(the `game_info_panel_widget` "About" table, `itemprop` ratings,
`screenshot_list` lightbox links, `buy_row` price markup, `itch:path` meta).
They were NOT captured from live pages (the development sandbox cannot reach
itch.io), and their IDs, prices, names and image hosts are made up.

- `game_full_paid.html`: a paid game on sale with every field, duplicate and
  non-screenshot images that must be excluded, and a "more games" widget whose
  prices and images must not leak into the result.
- `game_free_minimal.html`: a free game with almost nothing on the page.
- `game_pwyw_variant.html`: a layout without `h1.game_title`/`screenshot_list`,
  JSON-LD data, pay-what-you-want, text-only rating, platform icons.
- `login_required.html`, `password_protected.html`, `adult_gate.html`,
  `bot_check.html`: restricted pages (never worked around).
- `not_found.html`, `unknown_layout.html`: unavailable and unrecognised pages.

Compare against the real site with:

    cargo test -- --ignored live_itch
