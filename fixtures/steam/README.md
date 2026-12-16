# Steam test fixtures

Hand-written samples that follow the documented shape of Steam's public
`appdetails` and `appreviews` JSON and of the store page. They were NOT
captured from live responses (the development sandbox cannot reach Steam),
and their values (IDs, counts, prices, CDN hosts) are made up for testing.
Run the ignored live test to compare against the real service:

    cargo test -- --ignored live_steam
