# ADR-0433: Time of day, and checking the volume

## Decision

- The desktop reads the PC's real-time clock chip (ports 0x70 and 0x71) when it
  starts and every ten minutes, unless the ACPI FADT says there is none. A
  reading counts only between two updates of the chip, seen twice alike, with
  its battery good and every field a date that exists; otherwise there is no
  clock and nothing guesses one. The chip is never written.
- Between readings the 100 Hz tick counts. A reading within a second of the
  count changes nothing, so time does not step back for rounding.
- The chip is taken to hold UTC. The user sets a zone with `date zone +HH:MM`,
  kept in `settings.conf`; the status bar shows hours and minutes there, and
  `date` the whole of it.
- Programs ask with system call 73, `TIME`: seconds since 1970 in UTC (0) or in
  the user's zone (1), `-ENODEV` without a clock. With 2 it is hundredths of a
  second in UTC, which begin with the ticks: programs that show finer time than
  seconds need not find out where in the second they are (ADR-0560). The SDK turns them into a date
  (`wolf_date_at`, `Date::at`). `run today` prints one.
- `disk check` reads every file of the volume against its checksum
  (`Volume::verify`, ADR-0207, used until now only by boot proofs) and names the
  damaged ones. It repairs nothing.

## Evidence

`qemu_desktop_clock_smoke.py`, part of `make desktop-session-smoke`: a clock 25
seconds before 2027, read by a Ring 3 program in three zones before and after
the year ends, the lines taken from the disk's image on the host; then one bit
of a saved file flipped in that image, which `disk check` reports. Host tests
cover BCD and binary, 12 and 24 hours, a chip caught in the middle of a change,
absent and dead chips, and every day of 400 years.

## Limits

- A zone is a fixed offset: no daylight saving time or place names.
- A chip set to local time, as some PCs dual-booting Windows have, shows that
  time in zone `+00:00`; its UTC is then wrong.
- The century is taken to be 2000 to 2099.
- WolfFS files carry no times, and nothing sets the clock, by hand or by network.
- No physical machine's clock was read.
