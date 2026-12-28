# Devir notu (yalnızca yedek dalda)

## Güncelleme 2026-12-28 (3) — depolama paketi

- PR #694 (`18e38e2`, ADR-0468..0472) P0'da. O bitene kadar yeni depolama commit'leri yalnızca bu yedekte; PR dalına GÖNDERME.
- **ADR-0473 bitti**: beklemeyen NVMe/AHCI/IDE sürücüleri, 4+4 paralel komut, FUA, denetleyici yeniden başlatma. Model 19/19, QEMU nvme/ahci/slow/protected/install geçti. Tam `make test` paket sonunda.
- **ADR-0474 bitti**: dosya okumaları masaüstünü bekletmiyor (yavaş diskte 1,8 s okuma, en çok 19 ms bekletme).
- **ADR-0475 ve 0476 yazıldı** (dürüst kayıt durumu, SYNC çağrısı, `disk eject`, çökme sonrası otomatik denetim, yük sınaması). PR 694 main'e birleşti (f583448). Kalan: dört sürümün sınamaları, önce/sonra ölçümü, `make test`, yeni PR.

## Güncelleme 2026-12-28 (2)

- PR #693 merge edildi (`9b0e6485`); main P0 koşusu 52369567064 izleniyor.
- ADR-0470 WolfDeviceManager bitti (`ff356d5`): host testleri, üç makineli QEMU testi, protected-desktop ve pcie-hotplug testleri geçti; `make test` 0 hata.
- `658e0905` (Codex, SMBIOS uzunluğu) `90c316e` olarak alındı; regresyon testi geçti.
- protected-desktop testi işlemci aşırı yüklenince (3 meşgul döngü) hem 2fd75d2'de hem 0470'te `play exit=7` ile kalıyor: eskiden beri olan ana makine açlığı, 0470 kaynaklı değil. Boş makinede geçiyor.
- **ADR-0471 bitti**: WolfFS altında arkadan yazma kuyruğu (NVMe, AHCI, IDE). 8 yazma/s diskte kopyalama masaüstünü 2,28 s yerine 0,13 s tutuyor. Güç kesme, reddedilen superblock, yavaş disk + ses + ağ testleri QEMU'da geçti. `disk sync` komutu eklendi.
- Main P0 (`9b0e6485`, koşu 52369567064) yeşil. 0468-0471 PR olarak P0'a gönderildi.
- PR #694 (`e6437140`) P0'da. **ADR-0472** (okumalar 8 blokluk, 1 MiB önbellek) yalnızca yerelde ve bu yedekte; PR dalına CI bitince/merge sonrası gönderilecek.
- Sıradaki: USB/AMD-Vi/touchpad, WolfPower.

Güncelleme: 2026-12-28. Bu dosya `backup/vigilant-curie` dalındadır; çalışma
dalı `claude/vigilant-curie-djd7ef`, main'e giden yol PR'dır.

## Durum

| Commit | Konu | Durum |
|---|---|---|
| 82d46c4 | main (PR 692) | main P0 KIRMIZI: `protected-desktop-smoke`, yavaş diskte ses |
| a6decf9 | ADR-0467, yavaş diskte ses | PR 693; uyarı denetimi yeşil, P0 sürüyor |
| 07d4251 | ADR-0468, tekerlek ve değiştirici tuşlar | sıradaki PR; tam `make test` bekliyor |
| (dal ucu) | ADR-0469, WolfDeviceProfile | sıradaki PR; tam `make test` bekliyor |

## Koşulan testler

- ADR-0467: `protected_desktop_smoke` eski çekirdekte kalıyor, yenide 6 önyükleme geçiyor; `make test` temiz.
- ADR-0468: `terminal_window` 96/96, resim duman testi geçti.
- ADR-0469: model 6/6, kabuk 65/65, ayarlar 12/12, `qemu_desktop_device_smoke.py` 7/7.
- Yığın çerçevesi en büyük 32264 / 32768 bayt: `desktop` işlevine yer az, yeni yerel değişken ekleme.

## Önceki oturumdan kurtarılamayanlar

Uzakta commit yok, yeniden yapılacak: normal önyüklemede USB girişi, depolama
ve hub; hot-plug kurtarma; USB tekerleği; AMD-Vi ile VT-d ortak aygıt oturumu;
AMD-Vi arkasında disk, Ethernet, ses ve USB; USB sesin masaüstüne bağlanması;
HDA ile USB kulaklık arasında geçiş; dokunmatik yüzey; HID kuyruğu düzeltmesi.
Alt+Shift+Tab düzeltmesi ADR-0468'de yeniden yapıldı.

## Sıradaki işler

1. PR 693 yeşil olunca merge et, main P0'ı doğrula.
2. WolfDeviceManager: envanter, sürücü ve aygıt durumları, IOMMU/DMA göstergesi, güvenli sıfırlama ve çıkarma, hot-plug bildirimi.
3. Yukarıdaki kayıp USB ve AMD-Vi işleri; sonra WolfPower ve diğer paketler.
4. Paket sonunda tam P0 ve uyarı denetimi (PR ile).

Boş ADR numarası: 0470. QEMU kanıtı fiziksel donanım desteği değildir.
