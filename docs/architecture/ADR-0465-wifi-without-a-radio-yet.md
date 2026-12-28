# ADR-0465: Wi-Fi: the station's decisions first, a radio later

## Context

Wi-Fi needs a radio driver, a station that joins networks, and proof of the
password. QEMU emulates no Wi-Fi hardware and this project has no physical
adapter to try, so a radio driver written now could not be shown to work.

## Decision

- **Three parts.** The kernel's radio driver moves frames, tunes the channel
  and holds keys for the hardware's AES-CCMP; it decides nothing. A Ring 3
  station chooses the network, proves the password and hands the driver its
  keys, so that neither passwords nor their arithmetic enter the kernel, as
  with TLS (ADR-0462). Above both, a joined network is one more link for the
  stack (ADR-0431), with the same consent, rules and switch (ADR-0464).
- **`user/wlan`** is the station's part that needs no radio: it reads beacons,
  says which offers are safe enough, makes the key of a password, and follows
  the four-way and group handshakes. PBKDF2 and HMAC are ring's; the group
  key's AES key wrap is `aes-kw` over RustCrypto's `aes`.
- **Refused**: WEP, the first WPA, TKIP for the station or the group, sign-on
  by user name, and networks that demand protected management frames, which
  are not spoken yet. An open network is told apart and is the user's choice.
- The keys of a handshake are given out once, whatever is sent again. The
  first message, which nothing proves, changes nothing. A network whose proven
  security differs from its beacon's is left.

## What is not there, and why

- **No radio driver.** The first family is to be Atheros AR9271 on USB: its
  firmware's source is public, while Intel, Realtek and Broadcom adapters run
  closed firmware. It needs USB admitted at normal boot and a physical adapter.
- **No program uses `user/wlan` yet, and nobody can join a Wi-Fi network with
  WolfOS.**
- **No WPA3.** Its key exchange (SAE) needs arithmetic on P-256 points. ring
  does not offer it, and the pure Rust `p256` has had no published audit. A
  WPA3-only network is named as such and refused; one that also offers WPA2 is
  joined with WPA2.
- **No kept password.** Programs may read the whole volume, so a password in a
  file would be everybody's. It waits for sealed storage (WolfVault).
- **No change between Ethernet and Wi-Fi**, as there is nothing to change to.
  The stack already ends connections whose address is gone.

## Evidence

Host tests, and it builds for Ring 3. The handshake is a recorded one between a real access point
and a real station (`wpa2.eapol.cap` of the aircrack-ng project): this
station's second and fourth messages have the real one's bytes, but for the
key length field and the proof over it, and its keys verify the real
messages. The password keys are the standard's own examples. Every bit of the
third message changed, and every shorter length, is refused.
