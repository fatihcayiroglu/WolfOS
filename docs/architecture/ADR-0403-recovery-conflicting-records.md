# ADR-0403: Recovery refuses conflicting same-generation boot records

Two CRC-valid boot records with the same generation may match exactly
(e.g. a duplicated record). If they disagree, neither position on disk
nor CRC validity establishes which history is authoritative. Previously
the first slot won, even if it recorded a different security floor.

Refuse a conflicting equal-generation pair, in either order. Boot volume
loading returns the existing NoRecord refusal, so no slot starts and no
record is written. Identical records and ordinary newer-generation
selection retain their prior behavior. This changes neither signing keys
nor the anti-rollback policy. CRC validity is not cryptographic
authentication and the persistent floor still needs its established
trust model.

Unit tests cover both copy orders and identical copies. The boot-volume
test checks that the conflict refuses boot with no disk writes.
