# WolfBrowser: bounded navigation state (P6 prototype)

This independent user-space component is an initial P6 implementation, not a working browser or a kernel module. It does not alter the current DMA/driver workstream.

- Up to 32 history entries per tab; target text is limited to 2048 UTF-8 bytes.
- Only the current request for the same tab can complete; failed, stale, replayed and foreign completions cannot change history.
- Back/forward commit only when the request succeeds. A successful new navigation truncates forward history.
- Tab and request identifiers fail closed on exhaustion. Tickets are process-local, not persistent or cryptographic capabilities.
- The state requires a user-space allocator and serialized event-loop ownership. Memory exhaustion handling and cross-process messages are future work.

Targets are deliberately opaque; this is NOT a URL parser, origin policy, redirect validator, network client, renderer, or sandbox. A future loader must supply standards-compliant URL parsing, canonical final addresses (including redirects), secure TLS/DNS transport and isolated rendering. No scripts, network requests, or untrusted HTML are executed by this prototype.

Host verification: `rustc --edition=2024 --test user/wolfbrowser/navigation.rs -o /tmp/wolfbrowser_navigation_tests && /tmp/wolfbrowser_navigation_tests`. The existing `make test` gate runs the same tests. CI and human review are required; physical hardware/browser execution are not claimed.
