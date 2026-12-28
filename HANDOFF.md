# Devir notu (yalnızca yedek dalda)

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
