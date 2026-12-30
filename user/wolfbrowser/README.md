# WolfBrowser: the history of one tab

`navigation.rs` is the history that WolfBrowser (`user/browse`, ADR-0538) goes back and forward in. The engine that reads and lays out pages is `user/page`.

- Up to 32 history entries per tab; target text is limited to 2048 UTF-8 bytes.
- Only the current request for the same tab can complete; failed, stale, replayed and foreign completions cannot change history.
- Back and forward commit only when the request succeeds. A successful new navigation truncates forward history.
- Tab and request identifiers fail closed on exhaustion. Tickets are process-local, not persistent or cryptographic capabilities.

Targets are opaque here: addresses are taken apart, and redirects followed or refused, in `user/web/src/http.rs` and `user/browse`.

Host verification: `rustc --edition=2024 --test user/wolfbrowser/navigation.rs -o /tmp/wolfbrowser_navigation_tests && /tmp/wolfbrowser_navigation_tests`. The existing `make test` gate runs the same tests.
