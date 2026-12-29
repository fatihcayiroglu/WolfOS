// Screens as laptops' tables name them (ADR-0510), for model/src/panel_light.rs
// alone. Made into panels.aml.hex the way laptop.asl is.
DefinitionBlock ("panels.aml", "SSDT", 2, "WOLFOS", "PANELS", 1)
{
    Scope (\_SB)
    {
        OperationRegion (LAMP, SystemIO, 0x5E9, 1)
        Field (LAMP, ByteAcc, NoLock, Preserve) { SHIN, 8 }
        Device (PCI0)
        {
            Name (_HID, EisaId ("PNP0A08"))
            Name (_CID, EisaId ("PNP0A03"))
            // Not there on any machine.
            Device (PEGP)
            {
                Name (_ADR, 0x00090000)
                Device (LCD9)
                {
                    Name (_ADR, 0x0400)
                    Method (_BCL) { Return (Package (4) { 100, 50, 50, 100 }) }
                    Method (_BCM, 1) { Store (Arg0, SHIN) }
                }
            }
            Device (IGPU)
            {
                Name (_ADR, 0x00020000)
                Device (LCD0)
                {
                    Name (_ADR, 0x0100)
                    Method (_BCL) { Return (Package (2) { 200, 0xFFFFFFFF }) }
                    Method (_BCM, 1) { Store (Arg0, SHIN) }
                }
                Device (LCD1)
                {
                    Name (_ADR, 0x0400)
                    Method (_BCL) { Return (Package (7) { 100, 20, 20, 60, 100, 180, 0xFFFFFFFF }) }
                    Method (_BCM, 1) { Store (Arg0, SHIN) }
                    Method (_BQC) { Return (100) }
                }
            }
        }
        Device (VGA2)
        {
            Name (_ADR, Zero)
            Device (LCD2)
            {
                Name (_ADR, 0x0400)
                Method (_BCL) { Return (Package (7) { 100, 50, 0, 25, 50, 75, 100 }) }
                Method (_BCM, 1) { Store (Arg0, SHIN) }
                // Says a number that is no level.
                Method (_BQC) { Return (7) }
            }
        }
    }
}
