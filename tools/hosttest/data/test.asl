/*
 * Larp AML yorumlayıcısı test tablosu.
 * Derleme: iasl -p test test.asl  (çıktı: test.aml, depoda hazır bulunur)
 * Gerçek bir dizüstü bilgisayarın tipik ACPI kodunu taklit eder: EC
 * üzerinden pil, kapak ve AC bilgisi, GPE yöntemleri, _Qxx sorguları.
 */
DefinitionBlock ("", "DSDT", 2, "LARP", "TEST", 1)
{
    Name (_S5, Package (0x04) { 0x05, 0x05, Zero, Zero })
    Name (PTSV, Zero)
    Method (_PTS, 1) { PTSV = Arg0 }
    Name (OSYS, Zero)

    // Ana bilgisayarın taklit ettiği G/Ç ve bellek
    OperationRegion (IOR, SystemIO, 0x80, 0x10)
    Field (IOR, ByteAcc, NoLock, Preserve) {
        P80, 8,
        P81, 8,
        Offset (4),
        PW, 16,
        Offset (8),
        BIT0, 1, BIT1, 1, , 2, NIBL, 4,
    }
    OperationRegion (MEM, SystemMemory, 0x1000, 0x100)
    Field (MEM, DWordAcc, NoLock, Preserve) {
        MD0, 32,
        MD1, 32,
        Offset (0x10),
        , 4, MB4, 8,   // DWord içinde hizasız alan
        Offset (0x20),
        MBIG, 128,
    }
    Field (MEM, ByteAcc, NoLock, WriteAsOnes) {
        Offset (0x40), WO, 4,
    }
    // Index/Data çifti
    OperationRegion (IDX, SystemIO, 0x90, 2)
    Field (IDX, ByteAcc, NoLock, Preserve) { INDX, 8, DATA, 8 }
    IndexField (INDX, DATA, ByteAcc, NoLock, Preserve) {
        Offset (0x10), IF10, 8, IF11, 8,
        Offset (0x20), IF20, 16,
    }
    // Banka seçmeli alan
    Field (IOR, ByteAcc, NoLock, Preserve) { Offset (0x0A), BANK, 8 }
    BankField (IOR, BANK, 0x02, ByteAcc, NoLock, Preserve) { Offset (0x0C), BF2, 8 }

    Scope (_SB) {
        Method (_INI) {
            If (CondRefOf (\_OSI)) {
                If (_OSI ("Windows 2015")) { OSYS = 0x07DF }
                If (_OSI ("Linux")) { OSYS = 0x0001 }
            }
        }

        Device (PCI0) {
            Name (_HID, EisaId ("PNP0A08"))
            Name (_CID, EisaId ("PNP0A03"))
            Name (_BBN, Zero)
            Device (LPCB) {
                Name (_ADR, 0x001F0000)
                OperationRegion (LPC, PCI_Config, Zero, 0x100)
                Field (LPC, AnyAcc, NoLock, Preserve) {
                    VID, 16, DID, 16,
                    Offset (0x60), PIRA, 8,
                }

                Device (EC0) {
                    Name (_HID, EisaId ("PNP0C09"))
                    Name (_GPE, 0x17)
                    Name (ECOK, Zero)
                    Name (_CRS, ResourceTemplate () {
                        IO (Decode16, 0x62, 0x62, 0, 1)
                        IO (Decode16, 0x66, 0x66, 0, 1)
                    })
                    Method (_REG, 2) {
                        If (Arg0 == 3) { ECOK = Arg1 }
                    }
                    OperationRegion (ERAM, EmbeddedControl, Zero, 0xFF)
                    Field (ERAM, ByteAcc, Lock, Preserve) {
                        Offset (0x30),
                        ADP, 1,   // AC bağlı
                        LIDS, 1,  // kapak açık
                        , 6,
                        Offset (0x40),
                        BST0, 8,  // pil durumu
                        BRC0, 16, // kalan kapasite
                        BRT0, 16, // oran
                        BVT0, 16, // gerilim
                        BFC0, 16, // tam kapasite
                        BDC0, 16, // tasarım kapasitesi
                        BPR0, 1,  // pil takılı
                    }
                    Method (_Q20) { Notify (^^^^BAT0, 0x80) }
                    Method (_Q21) { Notify (\_SB.ADP1, 0x80) Notify (\_SB.BAT0, 0x80) }
                    Method (_Q2A) { Notify (\_SB.LID0, 0x80) }
                }
            }
        }

        Device (ADP1) {
            Name (_HID, "ACPI0003")
            Method (_PSR) {
                If (\_SB.PCI0.LPCB.EC0.ECOK) { Return (\_SB.PCI0.LPCB.EC0.ADP) }
                Return (One)
            }
        }

        Device (LID0) {
            Name (_HID, EisaId ("PNP0C0D"))
            Method (_LID) { Return (\_SB.PCI0.LPCB.EC0.LIDS) }
        }

        Device (PWRB) {
            Name (_HID, EisaId ("PNP0C0C"))
        }

        Device (BAT0) {
            Name (_HID, EisaId ("PNP0C0A"))
            Name (_UID, One)
            Method (_STA) {
                If (\_SB.PCI0.LPCB.EC0.BPR0) { Return (0x1F) }
                Return (0x0F)
            }
            Name (PBIX, Package () {
                Zero, Zero, 0xFFFFFFFF, 0xFFFFFFFF, One, 0xFFFFFFFF,
                Zero, Zero, 0x64, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF,
                0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF,
                "LARP-PIL", "123", "LION", "Larp A.S."
            })
            Method (_BIX) {
                Local0 = \_SB.PCI0.LPCB.EC0.BDC0
                PBIX [2] = Local0
                PBIX [3] = \_SB.PCI0.LPCB.EC0.BFC0
                PBIX [5] = 11100
                Return (PBIX)
            }
            Name (PBST, Package (4) { 0, 0, 0, 0 })
            Method (_BST) {
                Local1 = \_SB.PCI0.LPCB.EC0.BST0
                PBST [0] = Local1
                PBST [1] = \_SB.PCI0.LPCB.EC0.BRT0
                PBST [2] = \_SB.PCI0.LPCB.EC0.BRC0
                PBST [3] = \_SB.PCI0.LPCB.EC0.BVT0
                Return (PBST)
            }
        }
    }

    Scope (_GPE) {
        Method (_L1D) { Notify (\_SB.PWRB, 0x80) }
        Method (_E05) { P80 = 0x55 }
    }

    // --- Dil özelliklerini sınayan metotlar (sonuçlar RES'e yazılır) ---
    Name (RES, Package (16) {})
    Method (PUT, 2) { RES [Arg0] = Arg1 }
    Method (ARIT, 0) {
        Local0 = 10
        Local1 = (Local0 * 3) + 4       // 34
        Local1 -= 2                     // 32
        Local2 = Local1 / 5             // 6, kalan 2
        Divide (Local1, 5, Local3, Local4)
        Local5 = (Local1 << 2) | 1      // 129
        Local6 = ~Zero
        Local7 = Local1 % 7             // 4
        PUT (0, Local1) PUT (1, Local2) PUT (2, Local3) PUT (3, Local4) PUT (4, Local5)
        PUT (5, Local6) PUT (6, Local7) PUT (7, FindSetLeftBit (0x80)) PUT (8, FindSetRightBit (0x80))
        PUT (9, Local0 ^ 0xFF) PUT (10, ToBCD (1234)) PUT (11, FromBCD (0x1234))
    }
    Method (LOOP, 1) {
        Local0 = Zero
        Local1 = Zero
        While (One) {
            Local0++
            If (Local0 > Arg0) { Break }
            If ((Local0 & 1) == 0) { Continue }
            Local1 += Local0
        }
        Return (Local1)                 // Arg0 = 10 → 1+3+5+7+9 = 25
    }
    Method (FACT, 1) {
        If (Arg0 <= 1) { Return (1) }
        Return (Arg0 * FACT (Arg0 - 1))
    }
    Method (STRS, 0) {
        Local0 = Concatenate ("Larp", "-OS")
        Local1 = SizeOf (Local0)
        Local2 = ToHexString (0xBEEF)
        Local3 = ToDecimalString (1234)
        Local4 = Mid ("merhaba", 3, 4)
        Local5 = ToInteger ("0x1F")
        Local6 = ToInteger ("42")
        Local7 = (Local0 == "Larp-OS")
        PUT (0, Local0) PUT (1, Local1) PUT (2, Local2) PUT (3, Local3) PUT (4, Local4)
        PUT (5, Local5) PUT (6, Local6) PUT (7, Local7)
    }
    Method (BUFS, 0) {
        Name (BUF, Buffer (8) { 1, 2, 3, 4 })
        CreateWordField (BUF, 1, WRD)
        CreateBitField (BUF, 63, TOP)
        CreateField (BUF, 4, 8, MIDF)
        WRD = 0xAABB
        TOP = One
        Local0 = BUF [7]
        Local1 = DerefOf (BUF [2])
        Local2 = SizeOf (BUF)
        Local3 = Concatenate (BUF, Buffer () { 9 })
        PUT (0, BUF) PUT (1, DerefOf (Local0)) PUT (2, Local1) PUT (3, Local2) PUT (4, SizeOf (Local3))
        PUT (5, MIDF) PUT (6, ToBuffer (0x0102))
    }
    Method (PKGS, 1) {
        Local0 = Package () { 1, "iki", Package () { 3, 4 }, Buffer () { 5 } }
        Local1 = DerefOf (DerefOf (Local0 [2]) [1])
        Local0 [0] = 100
        Local2 = Match (Package () { 5, 10, 15, 20 }, MGT, 9, MLT, 16, 0)
        Local3 = ObjectType (Local0)
        Local4 = ObjectType (\_SB.BAT0)
        Local5 = Package (Arg0 + 3) { 7 }
        PUT (0, DerefOf (Local0 [0])) PUT (1, Local1) PUT (2, Local2) PUT (3, Local3) PUT (4, Local4)
        PUT (5, SizeOf (Local5))
    }
    Method (REFS, 0) {
        Name (VAL, 5)
        Local0 = RefOf (VAL)
        INCR (Local0)
        INCR (RefOf (VAL))
        Return (VAL)                    // 7
    }
    Method (INCR, 1) {
        Arg0 = DerefOf (Arg0) + 1
    }
    Method (FLDS, 0) {
        P80 = 0x12
        PW = 0x3456
        BIT1 = One
        NIBL = 0xA
        MD1 = 0xCAFEBABE
        MB4 = 0xFF
        WO = 0x3
        IF11 = 0x77
        IF20 = 0x1234
        BF2 = 0x99
        PUT (0, P80) PUT (1, PW) PUT (2, BIT0) PUT (3, BIT1) PUT (4, NIBL) PUT (5, MD1) PUT (6, MB4)
        PUT (7, IF11) PUT (8, IF20) PUT (9, BF2) PUT (10, \_SB.PCI0.LPCB.VID)
    }
    Method (TYPE, 0) {
        Name (I32, 0xFFFFFFFF)
        I32 = "12"                      // örtük: onaltılık → 0x12
        Return (I32)
    }
}
