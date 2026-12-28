// What AML can compute, one method for each kind of operation (ADR-0478).
// operators.expected holds what ACPICA's own interpreter, acpiexec 20230628,
// returned for each; model/src/aml_vm.rs is tested against it. Made into
// operators.aml.hex the way laptop.asl is.
DefinitionBlock ("operators.aml", "DSDT", 2, "WOLFOS", "OPERATOR", 1)
{
  Name (BUF0, Buffer (8) {1,2,3,4,5,6,7,8})
  Name (PKG0, Package () {1, "two", Buffer(){3,3}, Package(){4,5}, BUF0, 0x1234})
  Name (INT0, 0x1122334455667788)
  Name (STR0, "hello")
  CreateDWordField (BUF0, 2, DW00)
  CreateField (BUF0, 3, 7, BF07)
  CreateField (BUF0, 3, 40, BF40)
  CreateBitField (BUF0, 9, BIT0)
  OperationRegion (RAMR, SystemMemory, 0x10000, 0x100)
  Field (RAMR, ByteAcc, NoLock, Preserve) { FA, 3, FB, 13, FC, 32, Offset(0x10), FD, 128, FE, 1, , 6, FF, 9 }
  Field (RAMR, DWordAcc, NoLock, WriteAsOnes) { Offset(0x40), GA, 5, GB, 40 }
  Field (RAMR, ByteAcc, NoLock, Preserve) { Offset(0x80), IDX, 8, DAT, 8, BNK, 8 }
  IndexField (IDX, DAT, ByteAcc, NoLock, Preserve) { Offset(5), XA, 4, XB, 12 }
  BankField (RAMR, BNK, 3, ByteAcc, NoLock, Preserve) { Offset(0x90), YA, 8 }
  Method (ADD3, 3) { Return (Arg0 + Arg1 * Arg2) }
  Method (REC, 1) { If (Arg0 == 0) { Return (0) } Return (Arg0 + REC (Arg0 - 1)) }
  Method (SETB, 1) { Arg0 [1] = 0x99 }
  Method (SETR, 1) { Arg0 = 0x77 }
  Method (TA00) { Return (ADD3 (2, 3, 4)) }
  Method (TA01) { Return (REC (10)) }
  Method (TA02) { Return (DW00) }
  Method (TA03) { Return (BF07) }
  Method (TA04) { Return (BF40) }
  Method (TA05) { DW00 = 0xAABBCCDD  Return (BUF0) }
  Method (TA06) { BF07 = 0x55  BIT0 = 1  Return (BUF0) }
  Method (TA07) { Return (PKG0) }
  Method (TA08) { Local0 = DerefOf (PKG0 [3]) Local0 [0] = 9 Return (PKG0) }
  Method (TA09) { PKG0 [1] = "changed longer than before" Return (PKG0) }
  Method (TA10) { SETB (BUF0) Return (BUF0) }
  Method (TA11) { Local0 = 1 SETR (RefOf (Local0)) Return (Local0) }
  Method (TA12) { FA = 5 FB = 0x1ABC FC = 0xDEADBEEF Return (Package(){FA, FB, FC}) }
  Method (TA13) { Return (FC) }
  Method (TA14) { FD = Buffer(16){1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16} FE = 1 FF = 0x155 Return (FD) }
  Method (TA15) { Return ((FE << 16) | FF) }
  Method (TA16) { GA = 0x11 GB = 0x123456789A Return (GB) }
  Method (TA17) { Return (GA) }
  Method (TA18) { XA = 7 XB = 0x456 Return ((IDX << 8) | DAT) }
  Method (TA19) { YA = 0x42 Return ((BNK << 8) | YA) }
  Method (TA20) { Return (Concatenate ("ab", 0x1F)) }
  Method (TA21) { Return (Concatenate (0x1F, 2)) }
  Method (TA22) { Return (Concatenate (Buffer(){1,2}, "xy")) }
  Method (TA23) { Return (ToHexString (0x1F)) }
  Method (TA24) { Return (ToDecimalString (1234)) }
  Method (TA25) { Return (ToHexString (Buffer(){1,0xAB,255})) }
  Method (TA26) { Return (ToDecimalString (Buffer(){1,20,255})) }
  Method (TA27) { Return (ToInteger ("0x1F")) }
  Method (TA28) { Return (ToInteger ("123")) }
  Method (TA29) { Return (ToBuffer ("abc")) }
  Method (TA30) { Return (ToString (Buffer(){0x41,0x42,0,0x43}, Ones)) }
  Method (TA31) { Return (Mid ("abcdef", 2, 3)) }
  Method (TA32) { Return (Mid (Buffer(){1,2,3,4}, 1, 9)) }
  Method (TA33) { Return (SizeOf (PKG0)) }
  Method (TA34) { Return (ObjectType (BUF0) | (ObjectType (PKG0) << 4) | (ObjectType (TA00) << 8) | (ObjectType (RAMR) << 12) | (ObjectType (FA) << 16) | (ObjectType(DW00) << 20)) }
  Method (TA35) { Local0 = 0 Local1 = 0 While (Local0 < 10) { Local0++ If (Local0 == 3) { Continue } If (Local0 == 8) { Break } Local1 += Local0 } Return (Local1) }
  Method (TA36) { Divide (17, 5, Local0, Local1) Return ((Local0 << 8) | Local1) }
  Method (TA37) { Return (FindSetLeftBit (0x50)) }
  Method (TA38) { Return (FindSetRightBit (0x50)) }
  Method (TA39) { Return (Match (Package(){1,5,9,12}, MGT, 4, MLT, 10, 0)) }
  Method (TA40) { Return (FromBCD (0x1234)) }
  Method (TA41) { Return (ToBCD (1234)) }
  Method (TA42) { Return ("abc" < "abd") }
  Method (TA43) { Return (Buffer(){1,2} == Buffer(){1,2}) }
  Method (TA44) { INT0 = "12" Return (INT0) }
  Method (TA45) { STR0 = 0x12 Return (STR0) }
  Method (TA46) { BUF0 = 0x55 Return (BUF0) }
  Method (TA47) { CopyObject ("now a string", INT0) Return (INT0) }
  Method (TA48) { Name (LOC, Package(3){1,2}) LOC [2] = LOC [0] Return (LOC) }
  Method (TA49) { If (CondRefOf (\_SB.NONE, Local0)) { Return (1) } If (CondRefOf (TA00)) { Return (2) } Return (3) }
  Method (TA50) { Local0 = "\\STR0" Return (DerefOf (Local0)) }
  Method (TA51) { Switch (ToInteger (3)) { Case (1) { Return (1) } Case (Package(){2,3}) { Return (23) } Default { Return (9) } } Return (0) }
  Method (TA52) { Return (1 << 70) }
  Method (TA53) { Return (0 - 1) }
  Method (TA54) { Return (ConcatenateResTemplate (ResourceTemplate () { IRQNoFlags () {5} }, ResourceTemplate () { IO (Decode16, 0x62, 0x62, 0, 1) })) }
  Method (TA55) { Local0 = Package(){1,2} Local1 = Local0 Local1[0] = 7 Return (Local0) }
  Method (TA56) { Return (ToInteger (Buffer(){1,2,3})) }
  Method (TA57) { Return (Concatenate (Buffer(){1,2}, 5)) }
  Method (TA58) { Return (!0) }
  Method (TA59) { Local0 = RefOf (INT0) Return (DerefOf (Local0)) }
  Method (TA60) { Return ("5" + 1) }
  Method (TA61) { Return ("" == "") }
  Method (TA62) { Local0 = Buffer (4) {} Local0 [2] = 0x1FF Return (Local0) }
  Method (TA63) { Return (Concatenate ("n", Buffer(){1,0xAB})) }
  Method (TA64) { Return (_OSI ("Windows 2015") & 0xFF) }
  Method (TA65) { Return (_REV) }
  Method (TA66) { Return (Package(){ToInteger("  42"), ToInteger("0"), ToDecimalString(0)}) }
}
