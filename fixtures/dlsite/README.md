# DLsite test fixtures

Hand-written samples. Field names, nesting and value formats follow a live
`product.json` response for RJ266116 (inspected via a web fetch; key list and
value formats such as `locale_price`, protocol-relative image URLs,
`rate_count_detail`, `options`, `image_samples`). All content, IDs, prices and
counts are invented.

Shapes that were NOT observed live and are assumptions:
- `language_editions` entries (the live sample had an empty array),
- `label_name` with a value (it was null in the live sample),
- `work_type_string`, and the work type code meanings.

Run the ignored live test to compare against the real service:

    cargo test -- --ignored live_dlsite
