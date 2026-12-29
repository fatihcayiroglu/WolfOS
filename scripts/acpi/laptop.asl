// A laptop's sensors for QEMU (ADR-0478). What they say comes from the four
// bytes at I/O port 0xe0 of QEMU's `pc-testdev`, which the host writes while
// the machine runs. Made into laptop.aml.hex with
//   iasl laptop.asl && python3 -c "print(open('laptop.aml','rb').read().hex())" > laptop.aml.hex
DefinitionBlock ("laptop.aml", "SSDT", 2, "WOLFOS", "LAPTOP", 1)
{
    Scope (\_SB)
    {
        OperationRegion (STAT, SystemIO, 0xE0, 4)
        Field (STAT, ByteAcc, NoLock, Preserve)
        {
            LEFT, 8,    // of the battery, in percent
            WALL, 1,    // it runs from the wall
            SHUT, 1,    // the lid is closed
            GONE, 1,    // the battery is out
            WILD, 1,    // methods fail
            , 4,
            WARM, 8,    // degrees Celsius
            TURN, 8     // of the fan, in hundreds a minute
        }

        Device (ADP1)
        {
            Name (_HID, "ACPI0003")
            Method (_PSR) { Return (WALL) }
        }

        Device (LID0)
        {
            Name (_HID, EisaId ("PNP0C0D"))
            Method (_LID) { Return (LNot (SHUT)) }
        }

        Device (BAT0)
        {
            Name (_HID, EisaId ("PNP0C0A"))
            Name (PBIF, Package (0x0D)
            {
                0, 50000, 0xFFFFFFFF, 1, 11400, 4000, 2000, 100, 100, "WOLF-1", "0", "LION", "Wolf"
            })
            Name (PBST, Package (4) { 0, 0xFFFFFFFF, 0xFFFFFFFF, 11400 })
            Method (_STA) { If (GONE) { Return (0x0F) } Return (0x1F) }
            Method (_BIF)
            {
                Store (40000, Index (PBIF, 2))
                Return (PBIF)
            }
            Method (_BST)
            {
                If (WILD) { Divide (1, GONE, , Local0) }
                If (WALL)
                {
                    Store (Zero, Index (PBST, 0))
                    If (LLess (LEFT, 100)) { Store (2, Index (PBST, 0)) }
                }
                Else
                {
                    Store (1, Index (PBST, 0))
                    If (LLess (LEFT, 5)) { Store (5, Index (PBST, 0)) }
                }
                Store (10000, Index (PBST, 1))
                Store (Multiply (LEFT, 400), Index (PBST, 2))
                Return (PBST)
            }
        }

        // Its screen says at port 0x5e9 how bright it was made; `pc-testdev`
        // takes 0xe8 to 0xeb for the bytes at 0xe0 too.
        OperationRegion (LAMP, SystemIO, 0x5E9, 1)
        Field (LAMP, ByteAcc, NoLock, Preserve) { SHIN, 8 }
        Device (GFX0)
        {
            Name (_ADR, 0x00010000)
            Name (MODE, 0)
            Method (_DOS, 1) { Store (Arg0, MODE) }
            Device (LCD0)
            {
                Name (_ADR, 0x0400)
                Name (NOWL, 80)
                Method (_BCL) { Return (Package (10) { 100, 60, 5, 10, 25, 40, 60, 80, 90, 100 }) }
                Method (_BQC) { Return (NOWL) }
                Method (_BCM, 1)
                {
                    Store (Arg0, SHIN)
                    Store (Arg0, NOWL)
                }
            }
        }

        Device (FAN0)
        {
            Name (_HID, EisaId ("PNP0C0B"))
            Name (SPIN, Package (3) { 0, 1, 0 })
            Method (_FST)
            {
                Store (Multiply (TURN, 100), Index (SPIN, 2))
                Return (SPIN)
            }
        }
    }

    ThermalZone (\_TZ.THM0)
    {
        Method (_TMP) { Return (Add (2732, Multiply (\_SB.WARM, 10))) }
        Method (_PSV) { Return (Add (2732, 850)) }
        Method (_CRT) { Return (Add (2732, 1050)) }
    }
}
